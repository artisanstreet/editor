use std::io::{Read, Write};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use tracing::{Event, Subscriber};
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::{Context, Layer};
use tracing_subscriber::registry::LookupSpan;

const CHILD: &str = "DIAGNOSTICS_SUBSCRIBER_CHILD";
const TEST: &str = "subscriber::an_extra_layer_hears_only_its_own_target_and_only_while_listening";
const HEARD_ALL: &str = "the isolation checks ran";
const CHILD_DEADLINE: std::time::Duration = std::time::Duration::from_secs(60);

static LISTENING: AtomicBool = AtomicBool::new(false);
static FILTERED_ARGUMENTS: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Default)]
struct Written(Arc<Mutex<Vec<u8>>>);

impl Write for Written {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'w> MakeWriter<'w> for Written {
    type Writer = Self;

    fn make_writer(&'w self) -> Self {
        self.clone()
    }
}

#[derive(Clone, Default)]
struct Recorder(Arc<Mutex<Vec<String>>>);

impl Recorder {
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn push(&self, heard: String) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(heard);
    }
}

impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for Recorder {
    fn on_new_span(
        &self,
        attrs: &tracing::span::Attributes<'_>,
        _: &tracing::span::Id,
        _: Context<'_, S>,
    ) {
        self.push(format!("span {}", attrs.metadata().target()));
    }

    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        self.push(format!("event {}", event.metadata().target()));
    }
}

fn listening() -> bool {
    LISTENING.load(Ordering::Relaxed)
}

fn filtered_argument() -> usize {
    FILTERED_ARGUMENTS.fetch_add(1, Ordering::Relaxed)
}

fn emit() -> bool {
    let zone = tracing::trace_span!(target: "profile", "zone");
    let _cache = tracing::trace_span!(target: "profile_cache", "warm").entered();
    tracing::trace!(target: "profile", "rebuild");
    tracing::trace!(target: "profile_cache", "warmed");
    tracing::debug!(target: "editor", body = "a response body", "fetched");
    tracing::debug!(target: "editor", cost = filtered_argument(), "filtered");
    tracing::info!(target: "editor", "opened");
    zone.is_disabled()
}

fn hear() {
    let written = Written::default();
    let heard = Recorder::default();
    diagnostics::subscribe_with(
        "info",
        written.clone(),
        diagnostics::ExtraLayer {
            layer: Box::new(heard.clone()),
            target: "profile",
            listening,
        },
    )
    .expect("install the subscriber");

    assert!(
        emit(),
        "a profile span is not even created while nobody listens"
    );
    assert_eq!(
        heard.take(),
        Vec::<String>::new(),
        "nothing reaches the extra layer while it is not listening"
    );
    LISTENING.store(true, Ordering::Relaxed);
    assert!(!emit(), "a profile span is created while listening");
    assert_eq!(
        heard.take(),
        ["span profile", "event profile"],
        "only the extra layer's own target reaches it"
    );
    let open = tracing::trace_span!(target: "profile", "open").entered();
    LISTENING.store(false, Ordering::Relaxed);
    tracing::trace!(target: "profile", "after the viewer left");
    drop(open);
    assert_eq!(
        heard.take(),
        ["span profile"],
        "nothing new reaches the extra layer once it stops listening"
    );
    assert_eq!(
        FILTERED_ARGUMENTS.load(Ordering::Relaxed),
        0,
        "an event the log filter rejects never evaluates its arguments"
    );

    let log = String::from_utf8(
        written
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone(),
    )
    .expect("the log is UTF-8");
    assert_eq!(log.matches("opened").count(), 2, "{log}");
    assert!(!log.contains("rebuild"), "{log}");
    assert!(!log.contains("fetched"), "{log}");
    writeln!(std::io::stdout(), "{HEARD_ALL}").expect("write the completion marker");
}

#[test]
fn an_extra_layer_hears_only_its_own_target_and_only_while_listening() {
    if std::env::var_os(CHILD).is_some() {
        hear();
        return;
    }
    let mut child = Command::new(std::env::current_exe().expect("the test binary path"))
        .args([TEST, "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD, "1")
        .env_remove("RUST_LOG")
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("start the test binary as a child");
    let mut stdout = child.stdout.take().expect("the child's stdout is piped");
    let (finished, reading) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut text = String::new();
        let read = stdout.read_to_string(&mut text).map(|_| text);
        finished
            .send(read)
            .expect("the parent waits for the child's output");
    });
    let stdout = reading
        .recv_timeout(CHILD_DEADLINE)
        .inspect_err(|_| child.kill().expect("stop the stalled child"))
        .expect("the child finishes within its deadline")
        .expect("read the child's output");
    let status = child.wait().expect("reap the child");
    assert!(status.success(), "the child's checks pass: {stdout}");
    assert!(
        stdout.contains(HEARD_ALL),
        "the child ran the isolation checks"
    );
}
