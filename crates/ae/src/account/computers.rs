use super::{AccountFileError, account_path, load_account, membership, runtime};
use crate::{paths::LocateError, report, ui};
use artisan_account::network::NetworkError;
use serde::Serialize;

#[derive(Debug, thiserror::Error)]
pub(crate) enum ListError {
    #[error(transparent)]
    Locate(#[from] LocateError),
    #[error(transparent)]
    Read(#[from] AccountFileError),
    #[error("This computer isn't paired. Run `ae account login` to pair it.")]
    Unpaired,
    #[error("build the account client")]
    Client(#[source] NetworkError),
    #[error("start the account runtime")]
    Runtime(#[source] std::io::Error),
    #[error("list computers from {machine_id}")]
    Fetch {
        machine_id: String,
        #[source]
        source: Box<NetworkError>,
    },
}

#[derive(Serialize)]
struct Computer {
    current: bool,
    id: String,
    label: String,
}

fn cell(value: &str) -> String {
    value.replace(char::is_control, " ")
}

pub(super) fn list(core: Option<&str>, json: bool) -> Result<(), ListError> {
    let account = load_account(&account_path()?)?;
    let client = membership::machine_client(core, &account)
        .map_err(ListError::Client)?
        .ok_or(ListError::Unpaired)?;
    let machines = runtime()
        .map_err(ListError::Runtime)?
        .block_on(client.reachable_machines())
        .map_err(|source| ListError::Fetch {
            machine_id: client.machine_id().to_owned(),
            source: Box::new(source),
        })?;
    let mut computers: Vec<_> = machines
        .into_iter()
        .map(|machine| Computer {
            current: machine.id == client.machine_id(),
            id: machine.id,
            label: machine.label,
        })
        .collect();
    computers.sort_by(|a, b| (!a.current, &a.label, &a.id).cmp(&(!b.current, &b.label, &b.id)));
    if json {
        report::write(&computers);
    } else if computers.is_empty() {
        ui::print("No computers are paired with this account.");
    } else {
        let rows: Vec<_> = computers
            .iter()
            .map(|computer| {
                let here = if computer.current {
                    "This computer"
                } else {
                    ""
                };
                vec![cell(&computer.label), cell(&computer.id), here.to_owned()]
            })
            .collect();
        ui::print(ui::table(&["Name", "Computer ID", ""], &rows));
    }
    Ok(())
}
