use super::{Forge, KeepForgeError, Owner, Surroundings, keep, program, same_program};
use std::{
    ops::ControlFlow,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

const LIVENESS: Duration = Duration::from_secs(90);
const STEP: Duration = Duration::from_secs(2);
const QUIET_STEPS: u32 = 30;

#[cfg(unix)]
const SCRIPT: &str = "#!/bin/sh\ncd \"${0%/*}\"\necho started >> starts\necho $$ > forge.pid\nwhile :; do sleep 1; done\n";
#[cfg(windows)]
const SCRIPT: &str = "@echo off\r\ncd /d \"%~dp0\"\r\necho started>> starts\r\npowershell -NoProfile -NonInteractive -Command \"[IO.File]::WriteAllText('forge.pid', (Get-CimInstance Win32_Process -Filter ('ProcessId=' + $PID)).ParentProcessId)\"\r\n:loop\r\nping -n 2 127.0.0.1 > nul\r\ngoto loop\r\n";

fn fake_forge(folder: &Path) -> Forge {
    let program = folder.join(if cfg!(windows) { "forge.cmd" } else { "forge" });
    std::fs::write(&program, SCRIPT).expect("write the program");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
            .expect("make the program runnable");
    }
    Forge {
        program,
        data: folder.to_owned(),
        log: folder.join("forge.log"),
        process_record: folder.join("forge.pid"),
    }
}

fn crash(process: u32) {
    let process = process.to_string();
    let killed = if cfg!(windows) {
        Command::new("taskkill")
            .args(["/f", "/t", "/pid", &process])
            .output()
    } else {
        Command::new("kill").args(["-9", &process]).output()
    }
    .expect("end the process");
    assert!(killed.status.success(), "{killed:?}");
}

#[derive(Clone, Copy, Debug)]
enum Scene {
    BeforeTheCrash,
    AfterTheCrash { crashed: u32 },
    Quiet { restarted: u32, steps: u32 },
}

struct Story {
    folder: PathBuf,
    real: Instant,
    now: Duration,
    scene: Scene,
}

impl Story {
    fn serving(&self) -> Option<u32> {
        let recorded = std::fs::read_to_string(self.folder.join("forge.pid")).ok()?;
        let process = recorded.trim().parse().ok()?;
        program(process)
            .expect("look at the process")
            .map(|_| process)
    }
}

impl Surroundings for Story {
    type End = u32;

    fn owner(&mut self) -> Result<Owner, KeepForgeError> {
        Ok(Owner::SignedOut)
    }

    fn now(&self) -> Duration {
        self.now
    }

    fn pause(&mut self) -> ControlFlow<u32> {
        assert!(self.real.elapsed() < LIVENESS, "stuck at {:?}", self.scene);
        std::thread::sleep(Duration::from_millis(20));
        self.now += STEP;
        self.scene = match (self.scene, self.serving()) {
            (Scene::BeforeTheCrash, Some(process)) => {
                crash(process);
                Scene::AfterTheCrash { crashed: process }
            }
            (Scene::AfterTheCrash { crashed }, Some(process)) if process != crashed => {
                Scene::Quiet {
                    restarted: process,
                    steps: 0,
                }
            }
            (Scene::Quiet { restarted, steps }, Some(process)) => {
                assert_eq!(process, restarted, "the restarted Forge is left alone");
                if steps == QUIET_STEPS {
                    return ControlFlow::Break(restarted);
                }
                Scene::Quiet {
                    restarted,
                    steps: steps + 1,
                }
            }
            (scene @ (Scene::BeforeTheCrash | Scene::AfterTheCrash { .. }), _) => scene,
            (Scene::Quiet { .. }, None) => panic!("the restarted Forge keeps running"),
        };
        ControlFlow::Continue(())
    }

    fn is_forge(&self, _running: &Path) -> bool {
        true
    }
}

#[test]
fn a_crashed_forge_is_started_again_once() {
    let folder = tempfile::tempdir().expect("a folder");
    let forge = fake_forge(folder.path());
    let mut story = Story {
        folder: folder.path().to_owned(),
        real: Instant::now(),
        now: Duration::ZERO,
        scene: Scene::BeforeTheCrash,
    };
    let last = keep(&forge, &mut story).expect("Forge is kept");
    crash(last);
    let starts = std::fs::read_to_string(folder.path().join("starts")).expect("Forge started");
    assert_eq!(starts.lines().count(), 2, "one start and one restart");
}

#[test]
fn a_process_that_took_over_forges_old_number_is_not_forge() {
    let forge = Path::new("/apps/Forge/forge");
    assert!(same_program(forge, Path::new("/data/binaries/01/forge")));
    assert!(!same_program(forge, Path::new("/usr/sbin/cron")));
}
