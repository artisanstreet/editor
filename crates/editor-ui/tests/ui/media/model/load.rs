use super::*;
use crate::ui::media::source::MediaFailure;
use crate::ui::media::source::MediaLoadError;
use editor_core::runtime;
use std::sync::{Arc, mpsc};
use std::time::Duration;
use tokio::sync::oneshot;

type Reply = oneshot::Sender<Result<Arc<[u8]>, MediaLoadError>>;

const OBJ: &[u8] = b"v 0 0 0\nv 2 0 0\nv 0 1 0\nf 1 2 3\n";
const LIMIT: Duration = Duration::from_secs(10);

struct Fixture {
    assets: ModelAssets,
    fetcher: MediaFetcher,
    calls: mpsc::Receiver<Reply>,
    wake: mpsc::Receiver<()>,
}

impl Fixture {
    fn new() -> Self {
        let (calls, requests) = mpsc::channel();
        let fetcher = MediaFetcher::new("forge", move |_| {
            let (reply, receive) = oneshot::channel();
            calls.send(reply).unwrap();
            Box::pin(async move {
                receive
                    .await
                    .unwrap_or(Err(MediaLoadError::Fetch(MediaFailure::Unreadable(
                        std::sync::Arc::new(std::io::Error::other("unreadable")),
                    ))))
            })
        })
        .owned_by(&[7], 1);
        let assets = ModelAssets::new();
        let (wake, incoming) = mpsc::channel();
        assets
            .loads
            .wake_mailbox()
            .set_waker(Arc::new(move || match wake.send(()) {
                Ok(()) | Err(mpsc::SendError(())) => {}
            }));
        Self {
            assets,
            fetcher,
            calls: requests,
            wake: incoming,
        }
    }
    fn request(
        &self,
        fetcher: &MediaFetcher,
        renderer: RendererCapability,
        format: Option<Format>,
        up: Option<Up>,
        waiter: u64,
    ) -> Option<Result<Arc<LoadedModel>, String>> {
        self.assets.request(
            Some(fetcher),
            &MediaSource::from("shape.obj".to_owned()),
            "model",
            format,
            up,
            renderer,
            waiter,
            Arc::new(|| {}),
        )
    }
    fn reply(&self, bytes: Result<Arc<[u8]>, MediaLoadError>) {
        self.calls.recv_timeout(LIMIT).unwrap().send(bytes).unwrap();
        self.wake.recv_timeout(LIMIT).unwrap();
        assert!(self.assets.drain());
    }
}

#[test]
fn concurrent_waiters_share_one_real_obj_parse() {
    let fixture = Fixture::new();
    let mode = RendererCapability::Software;
    assert!(
        fixture
            .request(&fixture.fetcher, mode, None, None, 1)
            .is_none()
    );
    assert!(
        fixture
            .request(&fixture.fetcher, mode, None, None, 2)
            .is_none()
    );
    fixture.reply(Ok(Arc::from(OBJ)));
    let first = fixture
        .request(&fixture.fetcher, mode, None, None, 1)
        .unwrap()
        .unwrap();
    let second = fixture
        .request(&fixture.fetcher, mode, None, None, 2)
        .unwrap()
        .unwrap();
    assert!(Arc::ptr_eq(&first, &second));
    let Geometry::Software(mesh) = &first.geometry else {
        panic!("expected software geometry")
    };
    assert_eq!(mesh.positions.len(), 3);
    fixture.calls.try_recv().unwrap_err();
}

#[test]
fn capability_format_and_up_select_distinct_cached_results() {
    let fixture = Fixture::new();
    let soft = RendererCapability::Software;
    assert!(
        fixture
            .request(&fixture.fetcher, soft, None, None, 1)
            .is_none()
    );
    fixture.reply(Ok(Arc::from(OBJ)));
    let original = fixture
        .request(&fixture.fetcher, soft, None, None, 1)
        .unwrap()
        .unwrap();
    assert!(
        fixture
            .request(&fixture.fetcher, RendererCapability::Mesh, None, None, 2)
            .is_none()
    );
    fixture.reply(Ok(Arc::from(OBJ)));
    let gpu = fixture
        .request(&fixture.fetcher, RendererCapability::Mesh, None, None, 2)
        .unwrap()
        .unwrap();
    let Geometry::Mesh(mesh) = &gpu.geometry else {
        panic!("expected packed mesh")
    };
    assert_eq!(mesh.vertices().len(), 3);
    assert!(
        fixture
            .request(&fixture.fetcher, soft, Some(Format::Obj), Some(Up::Z), 3)
            .is_none()
    );
    fixture.reply(Ok(Arc::from(OBJ)));
    let z = fixture
        .request(&fixture.fetcher, soft, Some(Format::Obj), Some(Up::Z), 3)
        .unwrap()
        .unwrap();
    let (Geometry::Software(a), Geometry::Software(b)) = (&original.geometry, &z.geometry) else {
        panic!("expected software geometry")
    };
    assert_ne!(a.positions, b.positions);
    assert!(
        fixture
            .request(&fixture.fetcher, soft, Some(Format::Stl), None, 4)
            .is_none()
    );
    fixture.reply(Ok(Arc::from(OBJ)));
    fixture
        .request(&fixture.fetcher, soft, Some(Format::Stl), None, 4)
        .unwrap()
        .expect_err("an OBJ body declared as STL fails to load");
    fixture.calls.try_recv().unwrap_err();
}

#[test]
fn failure_is_cached_and_a_new_revision_fetches_fresh_data() {
    let fixture = Fixture::new();
    let mode = RendererCapability::Software;
    assert!(
        fixture
            .request(&fixture.fetcher, mode, None, None, 1)
            .is_none()
    );
    fixture.reply(Err(MediaLoadError::Fetch(MediaFailure::Missing)));
    assert_eq!(
        fixture
            .request(&fixture.fetcher, mode, None, None, 1)
            .unwrap()
            .err()
            .as_deref(),
        Some("the file does not exist")
    );
    assert_eq!(
        fixture
            .request(&fixture.fetcher, mode, None, None, 2)
            .unwrap()
            .err()
            .as_deref(),
        Some("the file does not exist")
    );
    let next = fixture.fetcher.clone().owned_by(&[7], 2);
    assert!(fixture.request(&next, mode, None, None, 3).is_none());
    fixture.reply(Ok(Arc::from(OBJ)));
    let ready = fixture
        .request(&next, mode, None, None, 3)
        .unwrap()
        .unwrap();
    assert!(matches!(&ready.geometry, Geometry::Software(mesh) if mesh.positions.len() == 3));
    fixture.calls.try_recv().unwrap_err();
}

#[test]
fn removing_owner_cancels_pending_fetch_and_recreation_loads_again() {
    let fixture = Fixture::new();
    let mode = RendererCapability::Software;
    assert!(
        fixture
            .request(&fixture.fetcher, mode, None, None, 1)
            .is_none()
    );
    let mut abandoned = fixture.calls.recv_timeout(LIMIT).unwrap();
    let (cancelled, observed) = mpsc::channel();
    runtime::runtime().spawn(async move {
        abandoned.closed().await;
        match cancelled.send(()) {
            Ok(()) | Err(mpsc::SendError(())) => {}
        }
    });
    fixture.fetcher.retain_resources(&[]);
    observed.recv_timeout(LIMIT).unwrap();
    assert!(
        fixture
            .request(&fixture.fetcher, mode, None, None, 2)
            .is_none()
    );
    fixture.reply(Ok(Arc::from(OBJ)));
    let ready = fixture
        .request(&fixture.fetcher, mode, None, None, 2)
        .unwrap()
        .unwrap();
    assert!(matches!(&ready.geometry, Geometry::Software(mesh) if mesh.positions.len() == 3));
}

#[test]
fn dense_stl_loads_as_a_continuous_surface_including_the_final_faces() {
    let fixture = Fixture::new();
    let request = || {
        fixture.request(
            &fixture.fetcher,
            RendererCapability::Software,
            Some(Format::Stl),
            Some(Up::Y),
            1,
        )
    };
    assert!(request().is_none());
    let side = 256u16;
    let mut data = vec![0; 80];
    data.extend_from_slice(&(2 * u32::from(side).pow(2)).to_le_bytes());
    for row in 0..side {
        for column in 0..side {
            let (x, y) = (f32::from(column), f32::from(row));
            for points in [
                [[x, y], [x + 1.0, y], [x, y + 1.0]],
                [[x + 1.0, y], [x + 1.0, y + 1.0], [x, y + 1.0]],
            ] {
                data.extend_from_slice(&[0; 12]);
                for [px, py] in points {
                    for value in [px, py, 0.0] {
                        data.extend_from_slice(&value.to_le_bytes());
                    }
                }
                data.extend_from_slice(&[0; 2]);
            }
        }
    }
    fixture.reply(Ok(Arc::from(data)));
    let loaded = request().unwrap().unwrap();
    let Geometry::Software(mesh) = &loaded.geometry else {
        panic!("expected software geometry")
    };
    assert!(mesh.positions.len() < usize::from(side).pow(2) * 6);
    assert!(mesh.normals.iter().all(|normal| normal.z > 0.99));
    let area = mesh
        .positions
        .as_chunks::<3>()
        .0
        .iter()
        .map(|[a, b, c]| {
            let (a, b, c) = (a.as_dvec3(), b.as_dvec3(), c.as_dvec3());
            (b - a).cross(c - a).length() * 0.5
        })
        .sum::<f64>();
    assert!((area - 2.0).abs() < 0.02, "surface area {area}");
}
