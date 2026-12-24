use artisan_api::McpServer;
use forge_runs::Refused;
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Deserialize)]
pub(crate) struct Add {
    pub(crate) name: String,
    #[serde(default)]
    command: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    url: Option<String>,
    headers: Option<BTreeMap<String, String>>,
    sse: Option<bool>,
    enabled: Option<bool>,
    #[serde(default)]
    pub(crate) navigate_user: bool,
}

impl Add {
    pub(crate) fn server(self, previous: Option<&McpServer>) -> Result<McpServer, Refused> {
        if self.command.is_empty() == self.url.is_none() {
            return Err(Refused(
                "An MCP server has either a command or a url.".to_owned(),
            ));
        }
        let disabled = self.enabled.map_or_else(
            || previous.is_some_and(|server| server.disabled),
            |enabled| !enabled,
        );
        let Some(url) = self.url else {
            if self.headers.is_some() || self.sse.is_some() {
                return Err(Refused(
                    "headers and sse belong to a url server, not to a command.".to_owned(),
                ));
            }
            return Ok(McpServer {
                name: self.name,
                command: self.command,
                args: self.args,
                env: self.env,
                disabled,
                ..McpServer::default()
            });
        };
        let same_place = previous.filter(|server| server.url.as_deref() == Some(url.as_str()));
        let headers = match self.headers {
            Some(headers) => {
                check_headers(&headers)?;
                headers
            }
            None => same_place.map_or_default(|server| server.headers.clone()),
        };
        Ok(McpServer {
            name: self.name,
            command: self.command,
            args: self.args,
            env: self.env,
            sse: self
                .sse
                .unwrap_or_else(|| same_place.is_some_and(|server| server.sse)),
            url: Some(url),
            headers,
            disabled,
        })
    }
}

fn check_headers(headers: &BTreeMap<String, String>) -> Result<(), Refused> {
    for (name, value) in headers {
        if !is_header_name(name) {
            return Err(Refused(
                "A header name is letters, digits and dashes, such as Authorization.".to_owned(),
            ));
        }
        if value.trim().is_empty() || value.chars().any(char::is_control) {
            return Err(Refused(format!(
                "The value of the header {name} is empty or has a line break in it."
            )));
        }
    }
    Ok(())
}

fn is_header_name(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(
                    byte,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

pub(crate) fn header_names(server: &McpServer) -> String {
    server
        .headers
        .keys()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}
