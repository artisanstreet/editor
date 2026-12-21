use super::*;

#[test]
fn status_and_finalize_reads_tolerate_future_fields() {
    let raw = serde_json::json!({
        "request_id": "logreq_1",
        "status": "pending",
        "totp_required": false,
        "email": "a@example.invalid",
        "expires_at": "2030-01-01T00:00:00Z",
        "future": [1],
    });
    let status: MagicStatusResponse = serde_json::from_value(raw).unwrap();
    assert_eq!(status.status, MagicStatus::Pending);
    assert_eq!(status.second_step, SecondStep::None);
    let raw = serde_json::json!({
        "session_id": "sess_1",
        "account_id": "acct_1",
        "expires_at": "t",
        "totp_verified": false,
        "future": 1,
    });
    let finalize: MagicFinalizeResponse = serde_json::from_value(raw).unwrap();
    assert_eq!(finalize.session_id, "sess_1");
}

#[test]
fn every_status_core_sends_decodes_and_an_unknown_one_is_refused() {
    let status = |status: &str| {
        serde_json::from_value::<MagicStatusResponse>(serde_json::json!({
            "request_id": "logreq_1",
            "status": status,
            "totp_required": false,
            "email": "a@example.invalid",
            "expires_at": "2030-01-01T00:00:00Z",
        }))
        .map(|response| response.status)
    };
    assert_eq!(status("pending").unwrap(), MagicStatus::Pending);
    assert_eq!(
        status("email_approved").unwrap(),
        MagicStatus::EmailApproved
    );
    assert_eq!(status("completed").unwrap(), MagicStatus::Completed);
    assert_eq!(status("expired").unwrap(), MagicStatus::Expired);
    status("approved").expect_err("a status Core doesn't send is a decode failure");
}

#[test]
fn secret_is_required_to_finalize() {
    let raw = serde_json::json!({"requestId": "logreq_1"});
    serde_json::from_value::<MagicFinalizeRequest>(raw)
        .expect_err("a finalize request without its secret is refused");
}

#[test]
fn a_logged_redeem_request_never_shows_the_code_or_verifier() {
    let request = DesktopRedeemRequest {
        code: "auth-code-7f3a".to_owned(),
        verifier: "pkce-verifier-9c1d".to_owned(),
    };
    let logged = format!("{request:?}");
    assert!(!logged.contains("auth-code-7f3a"), "{logged}");
    assert!(!logged.contains("pkce-verifier-9c1d"), "{logged}");
}

#[test]
fn logged_sign_in_requests_show_none_of_their_secrets() {
    let logged = format!(
        "{:?} {:?} {:?} {:?}",
        MagicRequestResponse {
            request_id: "logreq_1".to_owned(),
            request_secret: "request-secret".to_owned(),
            expires_at: "t".to_owned(),
        },
        MagicStatusRequest {
            request_id: "logreq_1".to_owned(),
            request_secret: "request-secret".to_owned(),
        },
        PhoneSignInRequest {
            id: "logreq_1".to_owned(),
            secret: "request-secret".to_owned(),
        },
        MagicFinalizeRequest {
            request_id: "logreq_1".to_owned(),
            request_secret: "request-secret".to_owned(),
            totp_code: Some("totp-secret".to_owned()),
            recovery_code: Some("recovery-secret".to_owned()),
            phone_approval: Some("phone-approval".to_owned()),
        },
    );
    for secret in [
        "request-secret",
        "totp-secret",
        "recovery-secret",
        "phone-approval",
    ] {
        assert!(!logged.contains(secret), "{secret} in {logged}");
    }
    assert!(logged.contains("logreq_1"), "{logged}");
}

#[test]
fn the_second_step_comes_from_both_flags_core_sends() {
    let step = |totp_required: bool, phone: Option<bool>| {
        let mut raw = serde_json::json!({
            "request_id": "logreq_1",
            "status": "email_approved",
            "totp_required": totp_required,
            "email": "a@example.invalid",
            "expires_at": "2030-01-01T00:00:00Z",
        });
        if let Some(phone) = phone {
            raw["phone"] = phone.into();
        }
        serde_json::from_value::<MagicStatusResponse>(raw)
            .unwrap()
            .second_step
    };
    assert_eq!(step(false, None), SecondStep::None);
    assert_eq!(step(false, Some(true)), SecondStep::None);
    assert_eq!(step(true, None), SecondStep::Authenticator);
    assert_eq!(step(true, Some(false)), SecondStep::Authenticator);
    assert_eq!(step(true, Some(true)), SecondStep::Phone);
}

#[test]
fn each_proof_finalizes_with_only_its_own_field() {
    let sent = |proof| {
        serde_json::to_value(MagicFinalizeRequest::new(
            "logreq_1".to_owned(),
            "secret".to_owned(),
            proof,
        ))
        .unwrap()
    };
    let base = serde_json::json!({"requestId": "logreq_1", "requestSecret": "secret"});
    let with = |field: &str, value: &str| {
        let mut raw = base.clone();
        raw[field] = value.into();
        raw
    };
    assert_eq!(sent(FinalizeProof::None), base);
    assert_eq!(
        sent(FinalizeProof::Authenticator("123456".to_owned())),
        with("totpCode", "123456")
    );
    assert_eq!(
        sent(FinalizeProof::Recovery("AST-1".to_owned())),
        with("recoveryCode", "AST-1")
    );
    assert_eq!(
        sent(FinalizeProof::Phone("approval".to_owned())),
        with("phoneApproval", "approval")
    );
}

#[test]
fn a_phone_approval_answer_decodes_with_and_without_a_request() {
    let answer = serde_json::from_value::<PhoneSignInResponse>(serde_json::json!({
        "active": {
            "id": "approval",
            "state": "approved",
            "expires_at": "2030-01-01T00:00:00Z",
            "label": "Pixel",
            "totp_enabled": true,
        }
    }))
    .unwrap();
    assert_eq!(
        answer.active,
        Some(PhoneApproval {
            id: "approval".to_owned(),
            state: PhoneApprovalState::Approved,
            label: "Pixel".to_owned(),
            authenticator: true,
            expires_at: "2030-01-01T00:00:00Z".to_owned(),
        })
    );
    let none = serde_json::from_value::<PhoneSignInResponse>(serde_json::json!({"active": null}));
    assert_eq!(none.unwrap().active, None);
}
