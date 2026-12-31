use super::*;

fn ctx() -> ChannelCtx {
    ChannelCtx {
        account: "acct_00000000000000000000000000".into(),
        machine: "mch_11111111111111111111111111".into(),
        channel: "exec-1".into(),
    }
}

fn noise_public(secret: [u8; 32]) -> [u8; 32] {
    x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from(secret)).to_bytes()
}

fn cnf_public(secret: &[u8; 32]) -> [u8; 32] {
    ed25519_dalek::SigningKey::from_bytes(secret)
        .verifying_key()
        .to_bytes()
}

const fn classical_forge(ed25519: [u8; 32]) -> ForgeKeys {
    ForgeKeys {
        ed25519,
        ml_dsa: None,
    }
}

fn registered_forge(secret: &[u8; 32]) -> ForgeKeys {
    ForgeKeys {
        ed25519: cnf_public(secret),
        ml_dsa: Some(MlDsaPair::beside_ed25519(secret).key()),
    }
}

const INIT_STATIC: [u8; 32] = [0x11; 32];
const RESP_STATIC: [u8; 32] = [0x22; 32];
const CNF_INIT: [u8; 32] = [0x33; 32];
const CNF_RESP: [u8; 32] = [0x44; 32];

fn shake(init: &mut NoiseChannel, resp: &mut NoiseChannel) -> Result<(), NoiseError> {
    let mut m1 = Vec::new();
    init.next_handshake_message(&mut m1)?;
    resp.receive_handshake_message(&m1)?;
    let mut m2 = Vec::new();
    resp.next_handshake_message(&mut m2)?;
    init.receive_handshake_message(&m2)?;
    let mut m3 = Vec::new();
    init.next_handshake_message(&mut m3)?;
    resp.receive_handshake_message(&m3)
}

fn shaken() -> (NoiseChannel, NoiseChannel) {
    shaken_over(KeyExchange::Hybrid)
}

fn shaken_over(exchange: KeyExchange) -> (NoiseChannel, NoiseChannel) {
    let mut init = NoiseChannel::initiator(exchange, &INIT_STATIC, None, ctx()).unwrap();
    let mut resp = NoiseChannel::responder(&RESP_STATIC, None, ctx());
    shake(&mut init, &mut resp).unwrap();
    assert_eq!(
        (init.phase(), resp.phase()),
        (Phase::Confirm, Phase::Confirm),
        "handshake done"
    );
    (init, resp)
}

fn open_pair() -> (NoiseChannel, NoiseChannel) {
    confirmed(shaken())
}

fn confirmed((mut init, mut resp): (NoiseChannel, NoiseChannel)) -> (NoiseChannel, NoiseChannel) {
    let c1 = init
        .emit_initiator_confirm(&CNF_INIT, Attestation::Ed25519)
        .unwrap();
    let parsed = resp.receive_initiator_confirm(&c1).unwrap();
    assert_eq!(
        parsed.client_key(),
        &cnf_public(&CNF_INIT),
        "client key travels in the confirm"
    );
    resp.accept_initiator_confirm(&parsed).unwrap();
    let c2 = resp.emit_responder_confirm(&CNF_RESP).unwrap();
    init.receive_responder_confirm(&c2, &classical_forge(cnf_public(&CNF_RESP)))
        .unwrap();
    assert_eq!(
        (init.phase(), resp.phase()),
        (Phase::Open, Phase::Open),
        "both open"
    );
    (init, resp)
}

#[test]
fn a_classical_editor_still_opens_a_channel_to_this_forge() {
    let (mut init, mut resp) = confirmed(shaken_over(KeyExchange::Classical));
    let sealed = init.seal(b"from 0.0.6").unwrap();
    assert_eq!(resp.receive_data(&sealed).unwrap(), b"from 0.0.6");
}

#[test]
fn a_forge_without_the_hybrid_handshake_is_recognised_as_classical() {
    let mut editor =
        NoiseChannel::initiator(KeyExchange::Hybrid, &INIT_STATIC, None, ctx()).unwrap();
    let prologue = prologue_bytes(&ctx());
    let mut released_forge = snow::Builder::new(CLASSICAL_PROTOCOL.parse().unwrap())
        .prologue(&prologue)
        .unwrap()
        .local_private_key(&RESP_STATIC)
        .unwrap()
        .build_responder()
        .unwrap();
    let mut first = Vec::new();
    editor.next_handshake_message(&mut first).unwrap();
    let mut buffer = vec![0; MAX_MESSAGE];
    released_forge.read_message(&first, &mut buffer).unwrap();
    let length = released_forge.write_message(&[], &mut buffer).unwrap();
    let refused = editor
        .receive_handshake_message(&buffer[..length])
        .unwrap_err();
    assert!(refused.peer_is_classical(), "{refused:?}");
    assert_eq!(editor.phase(), Phase::Closed);
}

#[test]
fn a_handshake_whose_encapsulated_secret_was_swapped_never_opens() {
    let mut init = NoiseChannel::initiator(KeyExchange::Hybrid, &INIT_STATIC, None, ctx()).unwrap();
    let mut resp = NoiseChannel::responder(&RESP_STATIC, None, ctx());
    let mut first = Vec::new();
    init.next_handshake_message(&mut first).unwrap();
    resp.receive_handshake_message(&first).unwrap();
    let State::Handshake(answering) = &mut resp.state else {
        panic!("the responder is mid-handshake");
    };
    answering.mix(&[0x77; 32]).unwrap();
    let mut second = Vec::new();
    resp.next_handshake_message(&mut second).unwrap();
    init.receive_handshake_message(&second).unwrap();
    let mut third = Vec::new();
    init.next_handshake_message(&mut third).unwrap();
    assert!(
        resp.receive_handshake_message(&third).is_err(),
        "the session opened without agreeing on the ML-KEM secret"
    );
}

#[test]
fn a_registered_forge_and_its_client_prove_both_of_their_keys() {
    let (mut init, mut resp) = shaken();
    let c1 = init
        .emit_initiator_confirm(&CNF_INIT, Attestation::WithMlDsa)
        .unwrap();
    let parsed = resp.receive_initiator_confirm(&c1).unwrap();
    assert_eq!(
        parsed.ml_dsa_hash(),
        Some(MlDsaPair::beside_ed25519(&CNF_INIT).key().hash())
    );
    resp.accept_initiator_confirm(&parsed).unwrap();
    let c2 = resp.emit_responder_confirm(&CNF_RESP).unwrap();
    init.receive_responder_confirm(&c2, &registered_forge(&CNF_RESP))
        .unwrap();
    assert_eq!((init.phase(), resp.phase()), (Phase::Open, Phase::Open));
}

#[test]
fn a_registered_forge_impersonated_with_only_its_ed25519_key_is_refused() {
    for attestation in [Attestation::Ed25519, Attestation::WithMlDsa] {
        let (mut init, mut resp) = shaken();
        let c1 = init.emit_initiator_confirm(&CNF_INIT, attestation).unwrap();
        let parsed = resp.receive_initiator_confirm(&c1).unwrap();
        resp.accept_initiator_confirm(&parsed).unwrap();
        let c2 = resp.emit_responder_confirm(&CNF_RESP).unwrap();
        let forge = ForgeKeys {
            ed25519: cnf_public(&CNF_RESP),
            ml_dsa: Some(MlDsaPair::beside_ed25519(&[0x77; 32]).key()),
        };
        init.receive_responder_confirm(&c2, &forge).unwrap_err();
        assert_eq!(init.phase(), Phase::Closed);
    }
}

#[test]
fn a_client_confirm_with_a_swapped_ml_dsa_key_is_refused() {
    let (mut init, mut resp) = shaken();
    let c1 = init
        .emit_initiator_confirm(&CNF_INIT, Attestation::WithMlDsa)
        .unwrap();
    let mut parsed = resp.receive_initiator_confirm(&c1).unwrap();
    parsed.ml_dsa.as_mut().unwrap().key = MlDsaPair::beside_ed25519(&[0x77; 32]).key();
    resp.accept_initiator_confirm(&parsed).unwrap_err();
    assert_eq!(resp.phase(), Phase::Closed);
}

#[test]
fn data_before_confirmation_is_rejected() {
    let (mut init, mut resp) = shaken();
    assert!(init.seal(b"x").is_err(), "initiator sealed before confirm");
    assert!(resp.seal(b"x").is_err(), "responder sealed before confirm");
}

#[test]
fn a_pinned_peer_static_mismatch_aborts_the_handshake() {
    let mut init =
        NoiseChannel::initiator(KeyExchange::Hybrid, &INIT_STATIC, Some([0x99; 32]), ctx())
            .unwrap();
    let mut resp = NoiseChannel::responder(&RESP_STATIC, None, ctx());
    assert!(shake(&mut init, &mut resp).is_err(), "wrong peer accepted");
    assert_eq!(init.phase(), Phase::Closed, "session left open");
}

#[test]
fn replay_destroys_the_session() {
    let (mut init, mut resp) = open_pair();
    let ct = init.seal(b"once").unwrap();
    resp.receive_data(&ct).unwrap();
    assert!(resp.receive_data(&ct).is_err(), "replay accepted");
    assert_eq!(resp.phase(), Phase::Closed, "session survived a replay");
}

#[test]
fn tampered_confirm_is_rejected() {
    let (mut init, mut resp) = shaken();
    let mut c1 = init
        .emit_initiator_confirm(&CNF_INIT, Attestation::Ed25519)
        .unwrap();
    let last = c1.len() - 1;
    c1[last] ^= 0x01;
    assert!(
        resp.receive_initiator_confirm(&c1).is_err(),
        "tampered confirm accepted"
    );
    assert_eq!(resp.phase(), Phase::Closed, "session survived tampering");
}

#[test]
fn a_confirm_naming_a_key_other_than_its_signer_is_rejected() {
    let (mut init, mut resp) = shaken();
    let c1 = init
        .emit_initiator_confirm(&CNF_INIT, Attestation::Ed25519)
        .unwrap();
    let parsed = resp.receive_initiator_confirm(&c1).unwrap();
    let impostor = InitiatorConfirm {
        client_key: cnf_public(&[0x09; 32]),
        signature: parsed.signature,
        ml_dsa: None,
    };
    assert!(
        resp.accept_initiator_confirm(&impostor).is_err(),
        "a confirm signed by another key was accepted"
    );
    assert_eq!(
        resp.phase(),
        Phase::Closed,
        "session survived a bad binding"
    );
}

#[test]
fn a_frame_for_another_channel_is_rejected() {
    let framed = frame(KIND_DATA, "exec-1", b"hi").unwrap();
    assert_eq!(
        parse_frame(&framed, "exec-1").unwrap(),
        (KIND_DATA, b"hi".as_slice()),
        "own channel"
    );
    assert!(
        parse_frame(&framed, "other").is_err(),
        "foreign channel accepted"
    );
}

#[test]
fn binding_signatures_separate_roles_and_transcripts() {
    let hash = [0xAB; 64];
    let ed = [0x55; 32];
    let public = cnf_public(&ed);
    let signature = bind_sign(&ed, ROLE_INITIATOR, &hash);
    assert!(
        bind_verify(&public, ROLE_INITIATOR, &hash, &signature),
        "own binding"
    );
    assert!(
        !bind_verify(&public, ROLE_RESPONDER, &hash, &signature),
        "role swap"
    );
    assert!(
        !bind_verify(&public, ROLE_INITIATOR, &[0; 64], &signature),
        "other transcript"
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one byte-exact vector replay, handshake to data, read top to bottom"
)]
fn relay_vectors_reproduce_byte_exact() {
    let path = std::env::var("NOISE_FIXTURE_PATH").map_or_else(
        |_unset| test_support::executable::package_dir().join("fixtures/noise-xx.json"),
        std::path::PathBuf::from,
    );
    let fixture: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let field = |name: &str| fixture[name].as_str().unwrap().to_owned();
    assert_eq!(fixture["protocol"], CLASSICAL_PROTOCOL, "protocol");
    let ctx = ChannelCtx {
        account: fixture["ctx"]["account"].as_str().unwrap().into(),
        machine: fixture["ctx"]["machine"].as_str().unwrap().into(),
        channel: fixture["ctx"]["channel"].as_str().unwrap().into(),
    };
    assert_eq!(
        hex::encode(prologue_bytes(&ctx)),
        field("prologue_hex"),
        "prologue"
    );
    let init_pub = noise_public(INIT_STATIC);
    let resp_pub = noise_public(RESP_STATIC);
    assert_eq!(
        hex::encode(init_pub),
        field("init_static_pub"),
        "initiator static"
    );
    assert_eq!(
        hex::encode(resp_pub),
        field("resp_static_pub"),
        "responder static"
    );

    let mut init = NoiseChannel::dial(
        KeyExchange::Classical,
        &INIT_STATIC,
        Some(resp_pub),
        ctx.clone(),
        Some([0x33; 32]),
    )
    .unwrap();
    let mut resp = NoiseChannel::listen(&RESP_STATIC, Some(init_pub), ctx, Some([0x44; 32]));
    let mut m1 = Vec::new();
    init.next_handshake_message(&mut m1).unwrap();
    assert_eq!(hex::encode(&m1), field("m1"), "m1");
    resp.receive_handshake_message(&m1).unwrap();
    let mut m2 = Vec::new();
    resp.next_handshake_message(&mut m2).unwrap();
    assert_eq!(hex::encode(&m2), field("m2"), "m2");
    init.receive_handshake_message(&m2).unwrap();
    let mut m3 = Vec::new();
    init.next_handshake_message(&mut m3).unwrap();
    assert_eq!(hex::encode(&m3), field("m3"), "m3");
    resp.receive_handshake_message(&m3).unwrap();

    let c1 = init
        .emit_initiator_confirm(&[0x55; 32], Attestation::Ed25519)
        .unwrap();
    assert_eq!(
        hex::encode(&c1),
        field("confirm_init_ct"),
        "initiator confirm"
    );
    let parsed = resp.receive_initiator_confirm(&c1).unwrap();
    assert_eq!(
        hex::encode(parsed.client_key()),
        field("init_cnf_pub"),
        "client key"
    );
    resp.accept_initiator_confirm(&parsed).unwrap();

    let c2 = resp.emit_responder_confirm(&[0x66; 32]).unwrap();
    assert_eq!(
        hex::encode(&c2),
        field("confirm_resp_ct"),
        "responder confirm"
    );
    let forge_enrolled = cnf_public(&[0x66; 32]);
    assert_eq!(
        hex::encode(forge_enrolled),
        field("resp_cnf_pub"),
        "enrolled key"
    );
    init.receive_responder_confirm(&c2, &classical_forge(forge_enrolled))
        .unwrap();

    let a = field("plaintext_a");
    let ct_init = init.seal(a.as_bytes()).unwrap();
    assert_eq!(
        hex::encode(&ct_init),
        field("data_init_ct"),
        "initiator data"
    );
    assert_eq!(
        resp.receive_data(&ct_init).unwrap(),
        a.as_bytes(),
        "initiator data opens"
    );
    let b = field("plaintext_b");
    let ct_resp = resp.seal(b.as_bytes()).unwrap();
    assert_eq!(
        hex::encode(&ct_resp),
        field("data_resp_ct"),
        "responder data"
    );
    assert_eq!(
        init.receive_data(&ct_resp).unwrap(),
        b.as_bytes(),
        "responder data opens"
    );
}
