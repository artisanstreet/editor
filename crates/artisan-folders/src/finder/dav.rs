use crate::catalog::{Catalog, LookupError};
use crate::{Failure, Folder, SourceError};
use axum::{
    Router,
    extract::State,
    http::{HeaderMap, Method, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, utf8_percent_encode};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, UNIX_EPOCH},
};
use xmlwriter::{Indent, Options, XmlWriter};

const RESERVED: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'&')
    .add(b'#')
    .add(b'%')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'\\')
    .add(b'[')
    .add(b']')
    .add(b'{')
    .add(b'}')
    .add(b'\x60')
    .add(b'^')
    .add(b'|');
const CAPABILITIES: [(&str, &str); 2] = [("DAV", "1"), ("Allow", "OPTIONS, PROPFIND, HEAD, GET")];

#[derive(Clone)]
struct Volume {
    catalog: Arc<Mutex<Catalog>>,
    prefix: String,
    host: String,
}

#[derive(Clone, Copy)]
enum Query {
    Metadata,
    Children,
    Exists,
}

fn components(prefix: &str, path: &str) -> Result<Vec<String>, StatusCode> {
    let path = path.strip_prefix(prefix).ok_or(StatusCode::NOT_FOUND)?;
    if path.is_empty() || path == "/" {
        return Ok(Vec::new());
    }
    let path = path.strip_prefix('/').ok_or(StatusCode::NOT_FOUND)?;
    path.strip_suffix('/')
        .unwrap_or(path)
        .split('/')
        .map(|part| {
            let name = percent_decode_str(part)
                .decode_utf8()
                .map_err(|_invalid| StatusCode::BAD_REQUEST)?;
            if matches!(&*name, "" | "." | "..") || name.contains(['/', '\0']) {
                return Err(StatusCode::BAD_REQUEST);
            }
            Ok(name.into_owned())
        })
        .collect()
}

fn element(xml: &mut XmlWriter, tag: &str, value: &str) {
    xml.start_element(tag);
    xml.write_text(&value.replace('&', "&amp;").replace('>', "&gt;"));
    xml.end_element();
}

fn entry(xml: &mut XmlWriter, href: &str, folder: &Folder) {
    xml.start_element("D:response");
    element(xml, "D:href", href);
    xml.start_element("D:propstat");
    xml.start_element("D:prop");
    xml.start_element("D:resourcetype");
    xml.start_element("D:collection");
    xml.end_element();
    xml.end_element();
    element(xml, "D:displayname", &folder.name);
    let seconds = folder.modified.clamp(0, 253_402_300_799).cast_unsigned();
    let modified = httpdate::fmt_http_date(UNIX_EPOCH + Duration::from_secs(seconds));
    element(xml, "D:getlastmodified", &modified);
    element(xml, "D:getcontentlength", "0");
    xml.end_element();
    element(xml, "D:status", "HTTP/1.1 200 OK");
    xml.end_element();
    xml.end_element();
}

fn listing(path: &str, folder: &Folder, children: &[Folder]) -> String {
    let mut xml = XmlWriter::new(Options {
        indent: Indent::None,
        ..Options::default()
    });
    xml.write_declaration();
    xml.start_element("D:multistatus");
    xml.write_attribute("xmlns:D", "DAV:");
    let base = format!("{}/", path.trim_end_matches('/'));
    entry(&mut xml, &base, folder);
    for child in children {
        let encoded = utf8_percent_encode(&child.name, RESERVED);
        entry(&mut xml, &format!("{base}{encoded}/"), child);
    }
    xml.end_document()
}

fn read(
    volume: &Volume,
    query: Query,
    path: &str,
    names: &[String],
) -> Result<Response, LookupError> {
    let (folder, children) = {
        let mut catalog = volume
            .catalog
            .lock()
            .expect("invariant: the Finder catalog is intact");
        let folder = catalog.find(names)?;
        let children = match query {
            Query::Children => catalog.list(folder.id)?,
            Query::Metadata => Arc::from([]),
            Query::Exists => return Ok((StatusCode::OK, CAPABILITIES).into_response()),
        };
        (folder, children)
    };
    Ok((
        StatusCode::MULTI_STATUS,
        CAPABILITIES,
        [(header::CONTENT_TYPE, "application/xml; charset=utf-8")],
        listing(path, &folder, &children),
    )
        .into_response())
}

fn failure(error: LookupError) -> StatusCode {
    match error {
        LookupError::Missing(_)
        | LookupError::Exchange {
            source: SourceError::Declined(Failure::Gone),
            ..
        } => StatusCode::NOT_FOUND,
        LookupError::Exchange {
            source: SourceError::Declined(Failure::Denied),
            ..
        } => StatusCode::FORBIDDEN,
        LookupError::Invalid(_) | LookupError::Outside { .. } | LookupError::Component(_) => {
            StatusCode::BAD_GATEWAY
        }
        error @ LookupError::Exchange { .. } => {
            tracing::warn!(?error, "Cannot load Finder folders");
            StatusCode::SERVICE_UNAVAILABLE
        }
    }
}

async fn request(
    State(volume): State<Volume>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    if headers
        .get(header::HOST)
        .is_none_or(|value| value.as_bytes() != volume.host.as_bytes())
    {
        return Err(StatusCode::NOT_FOUND);
    }
    if method == Method::OPTIONS {
        return Ok((StatusCode::OK, CAPABILITIES).into_response());
    }
    let names = components(&volume.prefix, uri.path())?;
    let query = match method.as_str() {
        "PROPFIND" => match headers.get("depth").map(header::HeaderValue::as_bytes) {
            Some(b"0") => Query::Metadata,
            Some(b"1") => Query::Children,
            _ => return Err(StatusCode::FORBIDDEN),
        },
        "GET" | "HEAD" => Query::Exists,
        _ => return Ok((StatusCode::METHOD_NOT_ALLOWED, CAPABILITIES).into_response()),
    };
    match tokio::task::spawn_blocking(move || read(&volume, query, uri.path(), &names)).await {
        Ok(result) => result.map_err(failure),
        Err(error) => {
            tracing::error!(%error, "Finder folder task failed");
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

pub(super) fn router(catalog: Arc<Mutex<Catalog>>, host: String, prefix: String) -> Router {
    Router::new().fallback(request).with_state(Volume {
        catalog,
        prefix,
        host,
    })
}

#[cfg(test)]
#[path = "../../tests/finder/dav.rs"]
mod tests;
