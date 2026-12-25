use super::{
    identity::Caller,
    pad::{PadOrder, PadReport, say},
    places,
};
use crate::ipc::HelperRole;
use std::{
    io::{BufRead as _, BufReader},
    os::{fd::AsFd as _, unix::net::UnixStream},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::Arc,
    time::Duration,
};

const RETRY: Duration = Duration::from_secs(1);

struct Residence<E> {
    program: PathBuf,
    ended: E,
}

impl<E: Fn(Option<&str>) + Send + Sync + 'static> Residence<E> {
    fn start(self: &Arc<Self>, role: HelperRole) -> std::io::Result<u32> {
        let mut child = Command::new(&self.program)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()?;
        let process = child.id();
        tracing::info!(process, ?role, "started a desktop helper");
        let residence = Arc::clone(self);
        std::thread::Builder::new()
            .name("desktop-helper".to_owned())
            .spawn(move || residence.attend(&mut child))?;
        Ok(process)
    }

    fn attend(&self, child: &mut Child) {
        let output = child
            .stdout
            .take()
            .expect("invariant: a desktop helper has piped output");
        let mut last = None;
        for line in BufReader::new(output).lines() {
            match line {
                Ok(line) => last = Some(line),
                Err(error) => {
                    tracing::warn!(process = child.id(), %error, "read a desktop helper");
                    break;
                }
            }
        }
        match child.wait() {
            Ok(status) => tracing::info!(process = child.id(), %status, "a desktop helper ended"),
            Err(error) => {
                tracing::warn!(process = child.id(), %error, "wait for a desktop helper");
            }
        }
        (self.ended)(last.as_deref());
    }

    fn serve(self: &Arc<Self>) -> std::io::Result<()> {
        let stream = UnixStream::connect(places::session_socket())?;
        let server = Caller::of(stream.as_fd()).map_err(std::io::Error::other)?;
        if server.user() != 0 {
            return Err(std::io::Error::other(format!(
                "account {} serves the desktop agents, not the desktop service",
                server.account()
            )));
        }
        tracing::info!("connected to the desktop service");
        for line in BufReader::new(&stream).lines() {
            let PadOrder::Start { number, role } = serde_json::from_str(&line?)?;
            let report = match self.start(role) {
                Ok(process) => PadReport::Started { number, process },
                Err(error) => PadReport::Failed {
                    number,
                    reason: error.to_string(),
                },
            };
            say(&stream, &report)?;
        }
        Ok(())
    }
}

pub fn reside(program: PathBuf, ended: impl Fn(Option<&str>) + Send + Sync + 'static) -> ! {
    let residence = Arc::new(Residence { program, ended });
    let mut connected = true;
    loop {
        match residence.serve() {
            Ok(()) => {
                connected = true;
                tracing::info!("the desktop service left");
            }
            Err(error) if connected => {
                connected = false;
                tracing::warn!(%error, "wait for the desktop service");
            }
            Err(error) => tracing::debug!(%error, "still waiting for the desktop service"),
        }
        std::thread::sleep(RETRY);
    }
}
