use crate::sys;
use base64::Engine as _;
use forge_http::endpoints::DIRECT_PORT;

mod direct;
pub(crate) use direct::{Direct, expected};

const HOST_RULE: &str = "ArtisanForgeDirect";
const WSL_RULE: &str = "ArtisanForgeDirectWsl";
const WSL_VM_CREATOR: &str = "{40E0AC32-46A5-438A-A0B2-2B479E8F2E90}";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rule {
    Host,
    Wsl,
}

#[derive(Debug)]
pub(crate) enum Opening {
    AlreadyOpen,
    Opened,
    StillClosed {
        missing: Vec<Rule>,
        elevation: Option<sys::RunError>,
    },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum FirewallError {
    #[error("read the Windows firewall rules for Forge's direct port {DIRECT_PORT}")]
    Read(#[source] sys::RunError),
    #[error("the Windows firewall answered {answer:?} when asked about Forge's direct port")]
    Unreadable { answer: String },
    #[error("Windows kept Forge's direct port {DIRECT_PORT} closed for {missing:?}")]
    StillClosed {
        missing: Vec<Rule>,
        #[source]
        elevation: Option<sys::RunError>,
    },
}

pub(crate) fn applies() -> bool {
    cfg!(windows) || crate::platform::in_wsl()
}

pub(crate) fn missing_rules(answer: &str) -> Option<Vec<Rule>> {
    let flags: Vec<bool> = answer
        .split_whitespace()
        .map(|flag| match flag {
            "True" => Some(true),
            "False" => Some(false),
            _ => None,
        })
        .collect::<Option<_>>()?;
    match flags.as_slice() {
        [host, hyper_v, wsl] => Some(
            [
                (!host).then_some(Rule::Host),
                (*hyper_v && !wsl).then_some(Rule::Wsl),
            ]
            .into_iter()
            .flatten()
            .collect(),
        ),
        _ => None,
    }
}

fn missing() -> Result<Vec<Rule>, FirewallError> {
    let answer = sys::powershell(&format!(
        "$host_rule = [bool](Get-NetFirewallRule -Name '{HOST_RULE}' -ErrorAction SilentlyContinue); \
         $hyper_v = [bool](Get-Command Get-NetFirewallHyperVRule -ErrorAction SilentlyContinue); \
         $wsl_rule = $hyper_v -and [bool](Get-NetFirewallHyperVRule -Name '{WSL_RULE}' -ErrorAction SilentlyContinue); \
         \"$host_rule $hyper_v $wsl_rule\""
    ))
    .map_err(FirewallError::Read)?;
    missing_rules(&answer).ok_or_else(|| FirewallError::Unreadable {
        answer: answer.trim().to_owned(),
    })
}

fn create(rule: Rule) -> String {
    match rule {
        Rule::Host => format!(
            "New-NetFirewallRule -Name '{HOST_RULE}' -DisplayName 'Artisan Forge direct connections' \
             -Direction Inbound -Protocol TCP -LocalPort {DIRECT_PORT} -Profile Private,Domain -Action Allow | Out-Null"
        ),
        Rule::Wsl => format!(
            "New-NetFirewallHyperVRule -Name '{WSL_RULE}' -DisplayName 'Artisan Forge direct connections (WSL)' \
             -Direction Inbound -VMCreatorId '{WSL_VM_CREATOR}' -Protocol TCP -LocalPorts {DIRECT_PORT} \
             -Profiles Private,Domain -Action Allow | Out-Null"
        ),
    }
}

fn elevated(script: &str) -> String {
    let utf16: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let encoded = base64::engine::general_purpose::STANDARD.encode(utf16);
    format!(
        "$elevated = Start-Process powershell.exe -Verb RunAs -Wait -PassThru -WindowStyle Hidden \
         -ArgumentList '-NoProfile','-ExecutionPolicy','Bypass','-EncodedCommand','{encoded}'; \
         exit $elevated.ExitCode"
    )
}

pub(crate) fn open() -> Result<Opening, FirewallError> {
    let missing = missing()?;
    if missing.is_empty() {
        return Ok(Opening::AlreadyOpen);
    }
    let script = missing
        .iter()
        .map(|rule| create(*rule))
        .collect::<Vec<_>>()
        .join("; ");
    let elevation = sys::powershell(&elevated(&script)).err();
    let left = self::missing()?;
    if left.is_empty() {
        Ok(Opening::Opened)
    } else {
        Ok(Opening::StillClosed {
            missing: left,
            elevation,
        })
    }
}

fn say(opening: Result<Opening, FirewallError>) -> Result<(), FirewallError> {
    match opening? {
        Opening::AlreadyOpen => {
            crate::ui::info("Forge's direct port is already open on private networks.");
            Ok(())
        }
        Opening::Opened => {
            crate::ui::success("Editors on your network can now reach Forge directly.");
            Ok(())
        }
        Opening::StillClosed { missing, elevation } => {
            Err(FirewallError::StillClosed { missing, elevation })
        }
    }
}

fn hint_after_install() {
    match expected() {
        Ok(Direct::Open) => {}
        Ok(blocked @ (Direct::Blocked { .. } | Direct::Unsure { .. })) => {
            crate::ui::warning(format!(
                "Other computers reach this Forge through ADR until its direct port {DIRECT_PORT} is open: {blocked}"
            ));
        }
        Err(error) => tracing::debug!(
            "couldn't tell whether a firewall blocks Forge's direct port: {}",
            diagnostics::chain(&error)
        ),
    }
}

pub(crate) fn run_after_install() {
    if !applies() {
        hint_after_install();
        return;
    }
    crate::ui::step(
        "Allowing direct connections to Forge on private networks (Windows asks first)",
    );
    if let Err(error) = say(open()) {
        crate::ui::warning(format!(
            "Other computers reach this Forge through ADR until its direct port is open: {}. Run `ae services install` to try again.",
            diagnostics::chain(&error)
        ));
    }
}

#[cfg(test)]
#[path = "../tests/firewall/unit.rs"]
mod tests;
