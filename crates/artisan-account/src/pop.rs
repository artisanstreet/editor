fn admission_message(account: &str, machine: &str, nonce: &str) -> String {
    format!("relay-admit-v1\n{account}\n{machine}\n{nonce}")
}

#[must_use]
pub fn sign_relay_admission(
    secret: &[u8; 32],
    account: &str,
    machine: &str,
    nonce: &str,
) -> [u8; 64] {
    use ed25519_dalek::Signer as _;
    ed25519_dalek::SigningKey::from_bytes(secret)
        .sign(admission_message(account, machine, nonce).as_bytes())
        .to_bytes()
}

#[cfg(test)]
#[path = "../tests/pop/unit.rs"]
mod tests;
