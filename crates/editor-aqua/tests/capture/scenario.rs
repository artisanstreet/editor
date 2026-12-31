use super::{available_pairs, capture_forge};
use test_support::net::SilentListener;

#[test]
fn capture_recovers_when_another_session_takes_the_selected_port() {
    let data = tempfile::tempdir().unwrap();
    let other = SilentListener::bind();
    let candidates = std::iter::once(other.address()).chain(available_pairs());
    crate::core::runtime::runtime().block_on(async {
        let forge = capture_forge(data.path().to_path_buf(), candidates)
            .await
            .unwrap();
        assert_ne!(forge.address, other.address());
        forge.pairing_input().await.unwrap();
        forge.shutdown().await.unwrap();
    });
}
