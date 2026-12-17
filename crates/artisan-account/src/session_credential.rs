use sha2::{Digest as _, Sha256};
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionCredential {
    account: String,
}

impl SessionCredential {
    pub const SERVICE: &str = "st.artisan.editor.session";

    pub fn of_editor(dir: &Path, server: &str) -> Self {
        let scope = Sha256::new()
            .chain_update(installation(dir))
            .chain_update([0])
            .chain_update(server.as_bytes())
            .finalize();
        Self {
            account: hex::encode(scope),
        }
    }

    pub fn account(&self) -> &str {
        &self.account
    }
}

#[cfg(not(target_os = "ios"))]
fn installation(dir: &Path) -> &[u8] {
    dir.as_os_str().as_encoded_bytes()
}

#[cfg(target_os = "ios")]
const fn installation(_dir: &Path) -> &'static [u8] {
    b"application"
}
