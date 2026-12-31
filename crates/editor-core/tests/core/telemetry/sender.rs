use super::*;
use artisan_account::network::telemetry::TelemetryEvent;

#[test]
fn a_failed_queue_write_cannot_restore_permission_to_send() {
    runtime().block_on(async {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("telemetry.json");
        let id = InstallId::random();
        let consent = Consent {
            usage: true,
            crashes: true,
        };
        let mut sharing = None;
        apply(
            &path,
            &mut sharing,
            Command::Follow {
                id: id.clone(),
                consent,
            },
        )
        .await
        .unwrap();
        apply(
            &path,
            &mut sharing,
            Command::Record(Recorded::new(TelemetryEvent::Opened, artisan_api::now())),
        )
        .await
        .unwrap();
        assert_eq!(
            waiting(&path, sharing.as_ref()).await.unwrap().events.len(),
            1
        );

        let saved = path.with_extension("saved");
        for command in [
            Command::Follow {
                id,
                consent: Consent {
                    usage: false,
                    crashes: true,
                },
            },
            Command::Forget,
        ] {
            std::fs::rename(&path, &saved).unwrap();
            std::fs::create_dir(&path).unwrap();
            assert!(apply(&path, &mut sharing, command).await.is_err());
            std::fs::remove_dir(&path).unwrap();
            std::fs::rename(&saved, &path).unwrap();
            assert!(waiting(&path, sharing.as_ref()).await.is_none());
        }
    });
}
