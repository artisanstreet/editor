use crate::sys;
use base64::Engine as _;
use forge_http::endpoints::{DIRECT_PORT, DirectPort, FALLBACK_DIRECT_PORT};

mod direct;
pub(crate) use direct::{Direct, expected};

const HOST_RULE: &str = "ArtisanForgeDirectPorts";
const WSL_RULE: &str = "ArtisanForgeDirectPortsWsl";
const WSL_VM_CREATOR: &str = "{40E0AC32-46A5-438A-A0B2-2B479E8F2E90}";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rule {
    Host,
    Wsl,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ports {
    Primary,
    Both,
}

impl Ports {
    const fn name(self, rule: Rule) -> &'static str {
        match (self, rule) {
            (Self::Primary, Rule::Host) => "ArtisanForgeDirect",
            (Self::Primary, Rule::Wsl) => "ArtisanForgeDirectWsl",
            (Self::Both, Rule::Host) => HOST_RULE,
            (Self::Both, Rule::Wsl) => WSL_RULE,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct InstalledRule {
    ports: Ports,
    rule: Rule,
}

impl InstalledRule {
    const fn name(self) -> &'static str {
        self.ports.name(self.rule)
    }

    fn removal(self) -> String {
        let command = match self.rule {
            Rule::Host => "Remove-NetFirewallRule",
            Rule::Wsl => "Remove-NetFirewallHyperVRule",
        };
        format!("{command} -Name '{}'", self.name())
    }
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

#[derive(Debug)]
pub(crate) enum Closing {
    NothingOpen,
    Closed,
    StillOpen {
        left: Vec<InstalledRule>,
        elevation: Option<sys::RunError>,
    },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum OtherForgesError {
    #[error("look for Forge in WSL")]
    Distros(#[source] crate::wsl::DistrosError),
    #[error(transparent)]
    Probe(#[from] crate::wsl::StatusInError),
    #[error("Windows did not confirm whether it has a Forge of its own")]
    WindowsAnswer,
    #[error("ask Windows whether it has a Forge of its own")]
    Windows(#[source] sys::RunError),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum FirewallError {
    #[error(
        "read the Windows firewall rules for Forge's direct ports {DIRECT_PORT} and {FALLBACK_DIRECT_PORT}"
    )]
    Read(#[source] sys::RunError),
    #[error("the Windows firewall answered {answer:?} when asked about Forge's direct port")]
    Unreadable { answer: String },
    #[error(
        "Windows kept Forge's direct ports {DIRECT_PORT} and {FALLBACK_DIRECT_PORT} closed for {missing:?}"
    )]
    StillClosed {
        missing: Vec<Rule>,
        #[source]
        elevation: Option<sys::RunError>,
    },
    #[error(
        "Windows kept the firewall rules {} for direct connections to Forge. Remove them from an administrator PowerShell with `{}`",
        names(left),
        removal(left)
    )]
    StillOpen {
        left: Vec<InstalledRule>,
        #[source]
        elevation: Option<sys::RunError>,
    },
}

pub(crate) fn applies() -> bool {
    cfg!(windows) || crate::platform::in_wsl()
}

struct Answer {
    host: bool,
    hyper_v: bool,
    wsl: bool,
}

fn answered(answer: &str) -> Option<Answer> {
    let flags: Vec<bool> = answer
        .split_whitespace()
        .map(|flag| match flag {
            "True" => Some(true),
            "False" => Some(false),
            _ => None,
        })
        .collect::<Option<_>>()?;
    match flags.as_slice() {
        [host, hyper_v, wsl] => Some(Answer {
            host: *host,
            hyper_v: *hyper_v,
            wsl: *wsl,
        }),
        _ => None,
    }
}

fn only(host: bool, wsl: bool) -> Vec<Rule> {
    [host.then_some(Rule::Host), wsl.then_some(Rule::Wsl)]
        .into_iter()
        .flatten()
        .collect()
}

pub(crate) fn missing_rules(answer: &str) -> Option<Vec<Rule>> {
    let answer = answered(answer)?;
    Some(only(!answer.host, answer.hyper_v && !answer.wsl))
}

pub(crate) fn present_rules(answer: &str) -> Option<Vec<Rule>> {
    let answer = answered(answer)?;
    Some(only(answer.host, answer.hyper_v && answer.wsl))
}

fn rules(ports: Ports) -> Result<String, FirewallError> {
    let host = ports.name(Rule::Host);
    let wsl = ports.name(Rule::Wsl);
    sys::powershell(&format!(
        "$host_rule = [bool](Get-NetFirewallRule -Name '{host}' -ErrorAction SilentlyContinue); \
         $hyper_v = [bool](Get-Command Get-NetFirewallHyperVRule -ErrorAction SilentlyContinue); \
         $wsl_rule = $hyper_v -and [bool](Get-NetFirewallHyperVRule -Name '{wsl}' -ErrorAction SilentlyContinue); \
         \"$host_rule $hyper_v $wsl_rule\""
    ))
    .map_err(FirewallError::Read)
}

fn missing() -> Result<Vec<Rule>, FirewallError> {
    let answer = rules(Ports::Both)?;
    missing_rules(&answer).ok_or_else(|| FirewallError::Unreadable {
        answer: answer.trim().to_owned(),
    })
}

fn present() -> Result<Vec<InstalledRule>, FirewallError> {
    let mut installed = Vec::new();
    for ports in [Ports::Both, Ports::Primary] {
        let answer = rules(ports)?;
        let present = present_rules(&answer).ok_or_else(|| FirewallError::Unreadable {
            answer: answer.trim().to_owned(),
        })?;
        installed.extend(
            present
                .into_iter()
                .map(|rule| InstalledRule { ports, rule }),
        );
    }
    Ok(installed)
}

fn names(rules: &[InstalledRule]) -> String {
    rules
        .iter()
        .map(|rule| rule.name())
        .collect::<Vec<_>>()
        .join(" and ")
}

fn removal(rules: &[InstalledRule]) -> String {
    rules
        .iter()
        .map(|rule| rule.removal())
        .collect::<Vec<_>>()
        .join("; ")
}

fn create(rule: Rule) -> String {
    match rule {
        Rule::Host => format!(
            "New-NetFirewallRule -Name '{HOST_RULE}' -DisplayName 'Artisan Forge direct connections' \
             -Direction Inbound -Protocol TCP -LocalPort {DIRECT_PORT},{FALLBACK_DIRECT_PORT} -Profile Private,Domain -Action Allow | Out-Null"
        ),
        Rule::Wsl => format!(
            "New-NetFirewallHyperVRule -Name '{WSL_RULE}' -DisplayName 'Artisan Forge direct connections (WSL)' \
             -Direction Inbound -VMCreatorId '{WSL_VM_CREATOR}' -Protocol TCP -LocalPorts {DIRECT_PORT},{FALLBACK_DIRECT_PORT} \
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

pub(crate) fn open_as_administrator() -> Result<(), FirewallError> {
    if !applies() {
        return Ok(());
    }
    let missing = missing()?;
    if missing.is_empty() {
        return Ok(());
    }
    let script = missing
        .iter()
        .map(|rule| create(*rule))
        .collect::<Vec<_>>()
        .join("; ");
    let elevation = sys::powershell(&script).err();
    let missing = self::missing()?;
    if missing.is_empty() {
        Ok(())
    } else {
        Err(FirewallError::StillClosed { missing, elevation })
    }
}

pub(crate) fn close() -> Result<Closing, FirewallError> {
    let present = present()?;
    if present.is_empty() {
        return Ok(Closing::NothingOpen);
    }
    let elevation = sys::powershell(&elevated(&removal(&present))).err();
    let left = self::present()?;
    if left.is_empty() {
        Ok(Closing::Closed)
    } else {
        Ok(Closing::StillOpen { left, elevation })
    }
}

fn other_forges() -> Result<Vec<String>, OtherForgesError> {
    const COMMAND_NOT_FOUND: i32 = 127;
    let here = std::env::var_os("WSL_DISTRO_NAME");
    let mut others = Vec::new();
    for probe in crate::wsl::probe_all().map_err(OtherForgesError::Distros)? {
        if here.as_deref() == Some(std::ffi::OsStr::new(&probe.distro)) {
            continue;
        }
        match probe.report {
            Ok(report) if report.has(artisan_paths::App::Forge) => {
                others.push(format!("{} (WSL)", probe.distro));
            }
            Ok(_) => {}
            Err(crate::wsl::StatusInError::Failed { status, .. })
                if status.code() == Some(COMMAND_NOT_FOUND) => {}
            Err(error) => return Err(error.into()),
        }
    }
    if crate::platform::in_wsl() {
        let registered = sys::powershell(&format!(
            "Test-Path -LiteralPath {} -ErrorAction Stop",
            sys::ps_string(&crate::platform::uninstall_key(artisan_paths::App::Forge))
        ))
        .map_err(OtherForgesError::Windows)?;
        match registered.trim() {
            "True" => others.push("Windows".to_owned()),
            "False" => {}
            _ => return Err(OtherForgesError::WindowsAnswer),
        }
    }
    Ok(others)
}

fn closed() -> Result<(), FirewallError> {
    match close()? {
        Closing::NothingOpen => Ok(()),
        Closing::Closed => {
            crate::ui::success(
                "Removed Forge's direct connection rules from the Windows firewall.",
            );
            Ok(())
        }
        Closing::StillOpen { left, elevation } => Err(FirewallError::StillOpen { left, elevation }),
    }
}

pub(crate) fn run_after_uninstall() {
    if !applies() {
        return;
    }
    match other_forges() {
        Ok(others) if others.is_empty() => {}
        Ok(others) => {
            crate::ui::info(format!(
                "Kept the Windows firewall rules for direct connections to Forge: Forge in {} still uses them.",
                others.join(" and ")
            ));
            return;
        }
        Err(error) => {
            crate::ui::warning(format!(
                "Kept the Windows firewall rules for direct connections to Forge because another Forge may still use them: {}",
                diagnostics::chain(&error)
            ));
            return;
        }
    }
    crate::ui::step(
        "Removing Forge's direct connection rules from the Windows firewall (Windows asks first)",
    );
    if let Err(error) = closed() {
        crate::ui::warning(diagnostics::chain(&error));
    }
}

fn say(opening: Result<Opening, FirewallError>) -> Result<(), FirewallError> {
    match opening? {
        Opening::AlreadyOpen => {
            crate::ui::info("Forge's direct ports are already open on private networks.");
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
    #[cfg(target_os = "linux")]
    let port = match crate::service::check_health() {
        Ok(health) => health.direct_port.unwrap_or(DirectPort::Primary),
        Err(error) => {
            tracing::debug!(
                error = diagnostics::chain(&error),
                "could not check Forge's direct listener after installation"
            );
            DirectPort::Primary
        }
    };
    #[cfg(not(target_os = "linux"))]
    let port = DirectPort::Primary;
    match expected(port) {
        Ok(Direct::Open) => {}
        Ok(blocked @ (Direct::Blocked { .. } | Direct::Unsure { .. })) => {
            crate::ui::warning(format!(
                "Other computers reach this Forge through ADR until its direct port {} is open: {blocked}",
                port.number()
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
            "Other computers reach this Forge through ADR until its direct ports are open: {}. Run `ae services install` to try again.",
            diagnostics::chain(&error)
        ));
    }
}

#[cfg(test)]
#[path = "../tests/firewall/unit.rs"]
mod tests;
