use super::keeper::Owner;
use crate::{
    ipc::Account,
    platform::macos::{ConsoleError, signed_in_accounts},
};
use rustix::process::geteuid;

pub(super) type SignedInError = ConsoleError;

pub(super) fn signed_in() -> Result<Owner, SignedInError> {
    let own = Account::new(geteuid().as_raw().to_string());
    Ok(if signed_in_accounts()?.contains(&own) {
        Owner::SignedIn
    } else {
        Owner::SignedOut
    })
}
