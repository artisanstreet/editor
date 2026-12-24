use super::Keep;
use crate::sys::{ps_quote, ps_string};
use std::path::Path;

pub(super) const NAME: &str = "Artisan Forge before sign-in";

fn quoted(argument: &str) -> String {
    let slashes = argument.len() - argument.trim_end_matches('\\').len();
    format!("\"{argument}{}\"", "\\".repeat(slashes))
}

pub(super) fn registration(service: &Path, keep: &Keep) -> String {
    let arguments = keep
        .arguments()
        .iter()
        .map(|argument| quoted(argument))
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "$ErrorActionPreference = 'Stop'; \
         $action = New-ScheduledTaskAction -Execute {service} -Argument {arguments}; \
         $trigger = New-ScheduledTaskTrigger -AtStartup; \
         $owner = New-ScheduledTaskPrincipal -UserId {user} -LogonType S4U -RunLevel Limited; \
         $settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries \
         -ExecutionTimeLimit ([TimeSpan]::Zero) -RestartCount 999 -RestartInterval (New-TimeSpan -Minutes 1) \
         -MultipleInstances IgnoreNew -Priority 5; \
         Register-ScheduledTask -TaskName {name} -Description {about} -Action $action -Trigger $trigger \
         -Principal $owner -Settings $settings -Force | Out-Null; \
         Start-ScheduledTask -TaskName {name}",
        service = ps_quote(service),
        arguments = ps_string(&arguments),
        user = ps_string(&keep.user),
        name = ps_string(NAME),
        about = ps_string(
            "Runs Artisan Forge while its owner is signed out, and hands it over at sign-in."
        ),
    )
}
