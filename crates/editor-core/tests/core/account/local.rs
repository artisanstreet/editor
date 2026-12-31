use editor_core::{
    Ae, Clock, Core, EditorFiles, EntryGate, HostConfig, HostId, HostKind, RelayRoute, Screen,
    Services, SettingsPage, Wsl, runtime::runtime,
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use test_support::editor::{
    account::ScriptedAe,
    forge::{StubForge, TlsServer, empty_state},
    wsl::RecordedWsl,
};
use test_support::wait::{LIVENESS, wait_until};

fn standalone_ae(enrolled: Arc<AtomicBool>) -> Ae {
    Ae::new(ScriptedAe::new(move |args| {
        let refused = |detail: &str| {
            Err(editor_core::AeError::Failed {
                command: args.join(" "),
                detail: detail.to_owned(),
            })
        };
        match args {
            ["pair", "--local", "--standalone"] => refused("this ae cannot invite now"),
            ["pair", "--local", "--standalone=verify"] => {
                if enrolled.load(Ordering::SeqCst) {
                    refused("Forge has joined a fleet")
                } else {
                    Ok(String::new())
                }
            }
            other => panic!("unexpected ae command {other:?}"),
        }
    }))
}

#[test]
fn local_reopens_only_the_same_device_and_can_back_out_of_an_upgrade() {
    let directory = tempfile::tempdir().expect("temporary editor directory");
    let files = EditorFiles {
        dir: directory.path().to_owned(),
    };
    let forge = runtime().block_on(StubForge::serve(empty_state(), axum::Router::new()));
    let enrolled = Arc::new(AtomicBool::new(false));
    let services = Services::new(
        "http://127.0.0.1:1",
        standalone_ae(Arc::clone(&enrolled)),
        RelayRoute::Off,
        Clock::system(),
        Wsl::new(RecordedWsl),
    );
    let open = || Core::with_services(files.clone(), services.clone()).expect("open editor");
    let local = HostConfig {
        id: HostId::local(),
        name: "Studio".to_owned(),
        address: forge.address().to_owned(),
        fingerprint: forge.fingerprint().to_owned().into(),
        kind: HostKind::Local,
    };
    let other = HostId("another".to_owned());
    files
        .update_hosts(|known| {
            known.hosts.push(local.clone());
            known.hosts.push(HostConfig {
                id: other.clone(),
                ..local.clone()
            });
            known.last = Some(other.clone());
        })
        .expect("save two previous connections");
    let mut core = open();
    core.account_mut().use_local();
    core.drain();
    assert_eq!(core.entry_gate(), &EntryGate::Local);
    assert!(!core.account().setup_complete());
    core.connect_machine(&other.0);
    wait_until("verify the standalone Forge", LIVENESS, || {
        core.drain();
        core.host(&local.id).is_some()
    });
    assert_eq!(core.hosts().count(), 1);
    assert!(core.host(&other).is_none());
    assert!(core.account().profile().is_none());
    core.navigate(Screen::Computers);
    assert_eq!(core.screen(), &Screen::Settings(SettingsPage::Account));
    core.account_mut().finish_setup();
    assert!(!core.account().marketplace_allowed());
    core.account_mut().allow_marketplace(true);
    drop(core);

    let mut core = open();
    assert_eq!(core.entry_gate(), &EntryGate::Local);
    assert!(core.account().setup_complete());
    assert!(core.account().marketplace_allowed());
    core.account_mut().upgrade();
    core.drain();
    assert_eq!(core.entry_gate(), &EntryGate::Local);
    assert!(core.account().upgrading());
    assert!(core.account().marketplace_allowed());
    wait_until(
        "keep the Local Forge open while signing in",
        LIVENESS,
        || {
            core.drain();
            core.host(&local.id).is_some()
        },
    );
    core.account_mut().sign_out();
    core.drain();
    assert_eq!(core.entry_gate(), &EntryGate::Local);
    assert!(core.account().marketplace_allowed());
    wait_until("reopen the standalone Forge", LIVENESS, || {
        core.drain();
        core.host(&local.id).is_some()
    });
    core.account_mut().allow_marketplace(false);
    drop(core);
    enrolled.store(true, Ordering::SeqCst);
    let mut reopened = open();
    assert!(!reopened.account().marketplace_allowed());
    wait_until("reject a saved pairing after enrollment", LIVENESS, || {
        reopened.drain();
        reopened.account().last_error().is_some()
    });
    assert!(reopened.host(&local.id).is_none());
}

#[test]
fn local_rejects_an_off_device_invitation_and_a_changed_saved_address() {
    let directory = tempfile::tempdir().expect("temporary editor directory");
    let files = EditorFiles {
        dir: directory.path().to_owned(),
    };
    let services = Services::new(
        "http://127.0.0.1:1",
        Ae::new(ScriptedAe::new(|args| {
            assert_eq!(args, ["pair", "--local", "--standalone"]);
            Ok(serde_json::json!({
                "code": "test",
                "address": "192.0.2.1:47900",
                "forge_certificate": "untrusted"
            })
            .to_string())
        })),
        RelayRoute::Off,
        Clock::system(),
        Wsl::new(RecordedWsl),
    );
    let mut core = Core::with_services(files.clone(), services.clone()).expect("open editor");
    core.account_mut().use_local();
    wait_until("refuse off-device Forge", LIVENESS, || {
        core.drain();
        core.account().last_error().is_some()
    });
    let issue = core.account().last_error().expect("pairing failure");
    assert!(
        issue
            .detail()
            .is_some_and(|text| text.contains("not on this computer")),
        "{issue:?}"
    );
    assert!(core.hosts().next().is_none());
    drop(core);
    files
        .update_hosts(|hosts| {
            hosts.hosts.push(HostConfig {
                id: HostId::local(),
                kind: HostKind::Local,
                name: "Studio".to_owned(),
                address: "192.0.2.1:47900".to_owned(),
                fingerprint: "untrusted".to_owned().into(),
            });
        })
        .expect("replace stored endpoint");
    let mut core = Core::with_services(files, services).expect("restore editor");
    core.drain();
    assert!(core.account().last_error().is_some());
    assert!(core.hosts().next().is_none());
    core.account_mut().cancel_local_setup();
    core.drain();
    assert_eq!(core.entry_gate(), &EntryGate::SignedOut);
}

struct Installed {
    files: EditorFiles,
    services: Services,
    invites: Arc<AtomicUsize>,
    pairings: Arc<AtomicUsize>,
    retired: Arc<Mutex<Vec<String>>>,
    saved: HostConfig,
    _forge: TlsServer,
    _directory: tempfile::TempDir,
}

impl Installed {
    fn with_a_classical_pairing(invited_by: impl Fn(&TlsServer) -> String) -> Self {
        let directory = tempfile::tempdir().expect("temporary editor directory");
        let files = EditorFiles {
            dir: directory.path().to_owned(),
        };
        let pairings = Arc::new(AtomicUsize::new(0));
        let retired = Arc::new(Mutex::new(Vec::new()));
        let (counted, recorded) = (Arc::clone(&pairings), Arc::clone(&retired));
        let router = axum::Router::new()
            .route(
                "/pair",
                axum::routing::post(move || {
                    counted.fetch_add(1, Ordering::SeqCst);
                    std::future::ready(axum::Json(artisan_api::PairResponse {
                        device_id: artisan_api::DeviceId("device".to_owned()),
                    }))
                }),
            )
            .route(
                "/pair/retire",
                axum::routing::post(
                    move |axum::Json(request): axum::Json<artisan_api::RetireCertificate>| {
                        recorded
                            .lock()
                            .expect("record the retired certificate")
                            .push(request.certificate);
                        std::future::ready(axum::http::StatusCode::NO_CONTENT)
                    },
                ),
            );
        let forge = runtime().block_on(TlsServer::serve(router));
        let saved = HostConfig {
            id: HostId::local(),
            name: "Studio".to_owned(),
            address: forge.address().to_owned(),
            fingerprint: forge.fingerprint().into(),
            kind: HostKind::Local,
        };
        files
            .update_hosts(|known| known.hosts.push(saved.clone()))
            .expect("save the pairing an earlier version made");
        let invite = invited_by(&forge);
        let invites = Arc::new(AtomicUsize::new(0));
        let asked = Arc::clone(&invites);
        let services = Services::new(
            "http://127.0.0.1:1",
            Ae::new(ScriptedAe::new(move |args| match args {
                ["pair", "--local", "--standalone=verify"] => Ok(String::new()),
                ["pair", "--local", "--standalone"] => {
                    asked.fetch_add(1, Ordering::SeqCst);
                    Ok(invite.clone())
                }
                other => panic!("unexpected ae command {other:?}"),
            })),
            RelayRoute::Off,
            Clock::system(),
            Wsl::new(RecordedWsl),
        );
        Self {
            files,
            services,
            invites,
            pairings,
            retired,
            saved,
            _forge: forge,
            _directory: directory,
        }
    }

    fn start(&self) -> Core {
        let mut core = Core::with_services(self.files.clone(), self.services.clone())
            .expect("open the Editor");
        core.account_mut().use_local();
        wait_until("open the Local Forge", LIVENESS, || {
            core.drain();
            core.host(&HostId::local()).is_some()
        });
        core
    }

    fn pairing(&self) -> HostConfig {
        let [host] =
            <[HostConfig; 1]>::try_from(self.files.hosts().expect("read the saved pairings").hosts)
                .expect("one pairing stays saved");
        host
    }

    fn retired(&self) -> Vec<String> {
        self.retired
            .lock()
            .expect("read the retired certificates")
            .clone()
    }
}

#[test]
fn a_pairing_moves_to_ml_dsa_and_the_next_start_retires_the_old_certificate() {
    let installed = Installed::with_a_classical_pairing(TlsServer::invite);
    let first = installed.start();
    wait_until("save the ML-DSA pairing", LIVENESS, || {
        matches!(
            installed.pairing().fingerprint,
            artisan_api::ForgePin::MlDsa(_)
        )
    });
    assert!(
        installed.retired().is_empty(),
        "the open connection still uses the old certificate"
    );
    drop(first);

    let _second = installed.start();
    wait_until("retire the old certificate", LIVENESS, || {
        !installed.retired().is_empty()
    });
    let own = installed.files.identities().expect("read the identities");
    assert_eq!(installed.retired(), [own.classical.certificate]);
    assert_eq!(installed.pairings.load(Ordering::SeqCst), 1);
}

#[test]
fn an_invitation_from_another_forge_never_replaces_a_saved_pairing() {
    let another = runtime().block_on(TlsServer::serve(axum::Router::new()));
    let installed = Installed::with_a_classical_pairing(|own| {
        let mut invite: serde_json::Value =
            serde_json::from_str(&own.invite()).expect("read the invitation");
        let foreign: serde_json::Value =
            serde_json::from_str(&another.invite()).expect("read the other invitation");
        invite["forge_certificate"] = foreign["forge_certificate"].clone();
        invite.to_string()
    });
    let asked = |times| {
        wait_until("ask for an invitation", LIVENESS, || {
            installed.invites.load(Ordering::SeqCst) == times
        });
    };
    let _first = installed.start();
    asked(1);
    let _second = installed.start();
    asked(2);
    assert_eq!(installed.pairing(), installed.saved);
    assert_eq!(installed.pairings.load(Ordering::SeqCst), 0);
}
