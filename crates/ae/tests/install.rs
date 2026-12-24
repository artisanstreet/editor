#[cfg(unix)]
mod tests {
    use artisan_paths::App;
    use std::net::TcpStream;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output};
    use std::time::Duration;
    use test_support::net::PortReservation;
    use test_support::sandbox::{artisan_install, artisan_street, forge_runtime, isolate};

    const BROKEN_FORGE: &str = "#!/bin/sh\nif [ \"$1\" = \"--schema-version\" ]; then echo '{\"schema\":999,\"recall_index\":1}'; exit 0; fi\necho 'this Forge cannot start' >&2\nexit 3\n";
    const NO_SYSTEMD: &str = "#!/bin/sh\nexit 1\n";
    const NO_LAUNCHD_JOB: &str = "#!/bin/sh\nexit 113\n";
    const EMPTY_KEYCHAIN: &str = "#!/bin/sh\nexit 44\n";
    const LINGERING: &str = "#!/bin/sh\necho yes\n";
    #[cfg(target_os = "linux")]
    const SYSTEMD: &str = "#!/bin/sh\nexit 0\n";

    fn forge_binary() -> PathBuf {
        let forge = test_support::built_binary!("ae").with_file_name("forge");
        assert!(
            forge.is_file(),
            "{} is missing; build it first (`cargo build -p forge`)",
            forge.display()
        );
        forge
    }

    fn script(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().expect("a script has a folder"))
            .expect("create the script folder");
        std::fs::write(path, text).expect("write the script");
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
            .expect("make the script runnable");
    }

    enum Listen {
        AnyPort,
        Reserved(PortReservation),
    }

    impl Listen {
        fn configured(&self) -> String {
            match self {
                Self::AnyPort => "127.0.0.1:0".to_owned(),
                Self::Reserved(port) => port.address().to_string(),
            }
        }
    }

    #[cfg(target_os = "macos")]
    struct DiskWithoutClones {
        folder: PathBuf,
    }

    #[cfg(target_os = "macos")]
    impl DiskWithoutClones {
        fn as_folder(folder: &Path) -> Self {
            let image = folder.with_extension("sparseimage");
            let hdiutil = |command: &mut Command| {
                let output = command.output().expect("run hdiutil");
                assert!(output.status.success(), "{output:?}");
            };
            hdiutil(
                Command::new("hdiutil")
                    .args(["create", "-quiet", "-size", "1g", "-fs", "HFS+"])
                    .args(["-type", "SPARSE", "-volname", "without clones"])
                    .arg(&image),
            );
            hdiutil(
                Command::new("hdiutil")
                    .args(["attach", "-quiet", "-nobrowse", "-mountpoint"])
                    .arg(folder)
                    .arg(&image),
            );
            Self {
                folder: folder.to_owned(),
            }
        }
    }

    #[cfg(target_os = "macos")]
    impl Drop for DiskWithoutClones {
        fn drop(&mut self) {
            let detached = Command::new("hdiutil")
                .args(["detach", "-quiet", "-force"])
                .arg(&self.folder)
                .status();
            assert!(
                std::thread::panicking()
                    || detached
                        .as_ref()
                        .is_ok_and(std::process::ExitStatus::success),
                "detach {}: {detached:?}",
                self.folder.display()
            );
        }
    }

    #[cfg(not(target_os = "macos"))]
    struct DiskWithoutClones {
        _memory: tempfile::TempDir,
    }

    #[cfg(not(target_os = "macos"))]
    impl DiskWithoutClones {
        fn as_folder(folder: &Path) -> Self {
            let memory = tempfile::tempdir_in("/dev/shm").expect("create a folder in memory");
            std::fs::remove_dir(folder).expect("clear the place of the folder in memory");
            std::os::unix::fs::symlink(memory.path(), folder).expect("link the folder in memory");
            Self { _memory: memory }
        }
    }

    enum DataDisk {
        Any,
        WithoutClones,
    }

    struct Sandbox {
        _data_disk: Option<DiskWithoutClones>,
        root: tempfile::TempDir,
        installed: PathBuf,
        listen: Listen,
    }

    impl Sandbox {
        fn new() -> Self {
            Self::with_previous(&forge_binary(), Listen::AnyPort)
        }

        fn released() -> Self {
            Self::with_previous(
                &released_forge(),
                Listen::Reserved(PortReservation::loopback()),
            )
        }

        fn with_previous(previous: &Path, listen: Listen) -> Self {
            let sandbox = Self::without_forge(listen);
            test_support::executable::install(previous, &sandbox.installed);
            sandbox
        }

        fn without_forge(listen: Listen) -> Self {
            Self::without_forge_on(&DataDisk::Any, listen)
        }

        fn without_forge_on(disk: &DataDisk, listen: Listen) -> Self {
            let root = tempfile::Builder::new()
                .prefix("artisan-install-rollback ")
                .tempdir()
                .expect("create the sandbox");
            let app = App::Forge.dir_under(&artisan_street(root.path()));
            let data = app.join("data");
            std::fs::create_dir_all(&data).expect("create Forge's data folder");
            let data_disk = match disk {
                DataDisk::Any => None,
                DataDisk::WithoutClones => Some(DiskWithoutClones::as_folder(&data)),
            };
            let installed = app.join(App::Forge.binary_name());
            std::fs::write(
                data.join("config.json"),
                format!(r#"{{"listen": "{}"}}"#, listen.configured()),
            )
            .expect("write Forge's config");
            script(&root.path().join("bin/systemctl"), NO_SYSTEMD);
            script(&root.path().join("bin/launchctl"), NO_LAUNCHD_JOB);
            script(&root.path().join("bin/security"), EMPTY_KEYCHAIN);
            script(&root.path().join("bin/loginctl"), LINGERING);
            script(
                &root.path().join("bin/crontab"),
                &format!(
                    "#!/bin/sh\ncase \"$1\" in\n-l) if [ -f '{table}' ]; then cat '{table}'; else echo 'no crontab for tester' >&2; exit 1; fi;;\n-) cat > '{table}';;\n*) exit 2;;\nesac\n",
                    table = root.path().join("crontab").display()
                ),
            );
            Self {
                _data_disk: data_disk,
                root,
                installed,
                listen,
            }
        }

        fn command(&self, args: &[&str]) -> Command {
            let mut command = Command::new(test_support::built_binary!("ae"));
            command.args(args);
            isolate(&mut command, self.root.path());
            let path = std::env::var_os("PATH").unwrap_or_default();
            let mut paths = vec![self.root.path().join("bin")];
            paths.extend(std::env::split_paths(&path));
            command
                .env(
                    "PATH",
                    std::env::join_paths(paths).expect("join the PATH entries"),
                )
                .env_remove("DBUS_SESSION_BUS_ADDRESS")
                .env_remove("XDG_CURRENT_DESKTOP");
            command
        }

        #[cfg(target_os = "linux")]
        fn install_forge_here(&self, desktop: Option<&str>) -> Output {
            let stage = self.stage_forge(&forge_binary());
            let mut install = self.command(&[
                "install", "--editor", "none", "--forge", "here", "--yes", "--from", &stage,
            ]);
            if let Some(desktop) = desktop {
                install.env("XDG_CURRENT_DESKTOP", desktop);
            }
            install.output().expect("run ae")
        }

        #[cfg(target_os = "linux")]
        fn crontab(&self) -> PathBuf {
            self.root.path().join("crontab")
        }

        #[cfg(target_os = "linux")]
        fn installed_here(&self) -> PathBuf {
            App::Forge
                .dir_under(&artisan_install(self.root.path()))
                .join(App::Forge.binary_name())
        }

        fn ae(&self, args: &[&str]) -> Output {
            self.command(args).output().expect("run ae")
        }

        fn install_lock(&self) -> std::fs::File {
            let street = artisan_street(self.root.path());
            let mut name = street
                .file_name()
                .expect("the install folder has a name")
                .to_owned();
            name.push(".install.lock");
            let path = street.with_file_name(name);
            std::fs::create_dir_all(path.parent().expect("the lock has a folder"))
                .expect("create the lock's folder");
            std::fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .read(true)
                .write(true)
                .open(path)
                .expect("open the install lock")
        }

        fn ae_behind(
            &self,
            installing: std::fs::File,
            args: &[&str],
            meanwhile: impl FnOnce(),
        ) -> (std::process::ExitStatus, String) {
            use std::io::BufRead as _;
            let mut child = self
                .command(args)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .expect("run ae");
            let stderr = child.stderr.take().expect("ae's stderr is piped");
            let (send, lines) = std::sync::mpsc::channel();
            let reader = std::thread::spawn(move || {
                for line in std::io::BufReader::new(stderr)
                    .lines()
                    .map_while(Result::ok)
                {
                    if send.send(line).is_err() {
                        break;
                    }
                }
            });
            let deadline = std::time::Instant::now() + test_support::wait::LIVENESS;
            let mut said = String::new();
            while !said.contains("Waiting for another installer to finish") {
                let left = deadline.saturating_duration_since(std::time::Instant::now());
                let Ok(line) = lines.recv_timeout(left) else {
                    drop(installing);
                    child.wait().expect("wait for ae");
                    panic!("ae never waited for the installer holding the lock: {said}");
                };
                said.push_str(&line);
                said.push('\n');
            }
            meanwhile();
            drop(installing);
            let status = child.wait().expect("wait for ae");
            reader.join().expect("read ae's output");
            said.extend(lines.try_iter().map(|line| line + "\n"));
            (status, said)
        }

        fn stage_forge(&self, forge: &Path) -> String {
            let stage = self.root.path().join("stage").join(std::env::consts::OS);
            std::fs::create_dir_all(&stage).expect("create the stage");
            test_support::executable::install(
                &test_support::built_binary!("ae"),
                &stage.join("ae"),
            );
            test_support::executable::install(forge, &stage.join(App::Forge.binary_name()));
            self.root
                .path()
                .join("stage")
                .to_string_lossy()
                .into_owned()
        }

        fn logs(&self) -> String {
            use std::fmt::Write as _;
            let mut folders = vec![self.root.path().to_owned()];
            let mut logs = String::new();
            while let Some(folder) = folders.pop() {
                let entries = std::fs::read_dir(&folder)
                    .and_then(Iterator::collect::<std::io::Result<Vec<_>>>)
                    .unwrap_or_else(|error| panic!("list {}: {error}", folder.display()));
                for path in entries.iter().map(std::fs::DirEntry::path) {
                    if path.is_dir() {
                        folders.push(path);
                    } else if path.extension().is_some_and(|extension| extension == "log") {
                        let log = std::fs::read(&path)
                            .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
                        write!(
                            logs,
                            "\n{}:\n{}",
                            path.display(),
                            String::from_utf8_lossy(&log)
                        )
                        .expect("append a log");
                    }
                }
            }
            logs
        }

        fn listening(&self) -> bool {
            let answers =
                |address| TcpStream::connect_timeout(&address, Duration::from_millis(250)).is_ok();
            match &self.listen {
                Listen::AnyPort => {
                    let path = forge_runtime(self.root.path()).join("gateway.json");
                    match std::fs::read(path) {
                        Ok(bytes) => serde_json::from_slice::<forge_http::upgrade::Gateway>(&bytes)
                            .is_ok_and(|gateway| answers(gateway.address)),
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
                        Err(error) => panic!("read the gateway Forge recorded: {error}"),
                    }
                }
                Listen::Reserved(port) => answers(port.address()),
            }
        }

        fn forge_log(&self) -> PathBuf {
            if cfg!(target_os = "linux") {
                self.root
                    .path()
                    .join("state/artisan-street/forge/forge.log")
            } else {
                self.installed.with_file_name("data").join("forge.log")
            }
        }

        fn forge_install_dir(&self) -> PathBuf {
            App::Forge.dir_under(&artisan_install(self.root.path()))
        }

        fn start_installed(&self) {
            let data = self.installed.with_file_name("data");
            let mut command = Command::new("sh");
            command
                .args([
                    "-c",
                    r#""$0" --log "$1" </dev/null >/dev/null 2>&1 & echo $!"#,
                ])
                .arg(&self.installed)
                .arg(data.join("forge.log"));
            isolate(&mut command, self.root.path());
            let output = command.output().expect("start the installed Forge");
            let pid: u32 = String::from_utf8_lossy(&output.stdout)
                .trim()
                .parse()
                .expect("the shell names the installed Forge's process");
            let listens = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                test_support::wait::wait_until(
                    "the installed Forge to listen",
                    test_support::wait::LIVENESS,
                    || self.listening(),
                );
            }));
            assert!(
                listens.is_ok(),
                "the installed Forge never listened: {}",
                self.logs()
            );
            std::fs::write(data.join("forge.pid"), pid.to_string())
                .expect("record the released Forge as the earlier ae did");
        }
    }

    impl Drop for Sandbox {
        fn drop(&mut self) {
            drop(self.ae(&["forge", "stop"]));
        }
    }

    #[test]
    fn remote_desktop_setup_says_when_this_build_does_not_carry_it() {
        let sandbox = Sandbox::without_forge(Listen::AnyPort);
        let ran = sandbox.root.path().join("forge-ran");
        script(
            &sandbox.installed,
            &format!("#!/bin/sh\ntouch '{}'\nexit 17\n", ran.display()),
        );
        std::fs::write(sandbox.installed.with_file_name("version"), "0.0.5\n")
            .expect("record the installed version");
        for command in [&["desktop", "install"][..], &["forge", "install-screen"]] {
            let setup = sandbox.ae(&[&["--json"], command].concat());
            assert_eq!(setup.status.code(), Some(1), "{setup:?}");
            let reply: serde_json::Value =
                serde_json::from_slice(&setup.stdout).expect("one JSON result");
            assert_eq!(reply["error"]["code"], "desktop_not_carried", "{reply}");
        }
        assert!(!ran.exists(), "setting up remote desktop ran Forge");
    }

    #[test]
    fn a_forge_update_that_cannot_start_puts_the_previous_forge_back_running() {
        let sandbox = Sandbox::new();
        let started = sandbox.ae(&["forge", "start"]);
        assert!(
            started.status.success(),
            "the previous Forge starts: {}",
            String::from_utf8_lossy(&started.stderr)
        );
        let stage = sandbox.root.path().join("stage").join(std::env::consts::OS);
        std::fs::create_dir_all(&stage).expect("create the stage");
        test_support::executable::install(&test_support::built_binary!("ae"), &stage.join("ae"));
        script(&stage.join(App::Forge.binary_name()), BROKEN_FORGE);

        let update = sandbox.ae(&[
            "install",
            "--editor",
            "none",
            "--forge",
            "here",
            "--yes",
            "--from",
            &sandbox.root.path().join("stage").to_string_lossy(),
        ]);

        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&update.stdout),
            String::from_utf8_lossy(&update.stderr)
        );
        assert!(!update.status.success(), "the update fails: {said}");
        assert!(
            said.contains("the previous Forge is back in place and running"),
            "{said}"
        );
        assert_eq!(
            std::fs::read(&sandbox.installed).expect("read the installed Forge"),
            std::fs::read(forge_binary()).expect("read the previous Forge"),
            "the previous Forge binary is back"
        );
        assert!(sandbox.listening(), "the previous Forge serves again");
    }

    #[test]
    fn the_earlier_install_is_removed_only_once_the_new_one_is_in_place() {
        let sandbox = Sandbox::new();
        let earlier = sandbox.root.path().join("data/artisan/bin/ae");
        script(&earlier, "#!/bin/sh\necho the earlier ae\n");
        let stage = sandbox.root.path().join("stage").join(std::env::consts::OS);
        std::fs::create_dir_all(&stage).expect("create the stage");
        test_support::executable::install(&test_support::built_binary!("ae"), &stage.join("ae"));
        script(&stage.join(App::Forge.binary_name()), BROKEN_FORGE);
        let install = || {
            sandbox.ae(&[
                "install",
                "--editor",
                "none",
                "--forge",
                "here",
                "--yes",
                "--from",
                &sandbox.root.path().join("stage").to_string_lossy(),
            ])
        };

        let failed = install();

        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&failed.stdout),
            String::from_utf8_lossy(&failed.stderr)
        );
        assert!(!failed.status.success(), "the install fails: {said}");
        assert!(
            earlier.is_file(),
            "a failed install leaves the earlier one runnable: {said}"
        );

        test_support::executable::install(&forge_binary(), &stage.join(App::Forge.binary_name()));
        let installed = install();

        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&installed.stdout),
            String::from_utf8_lossy(&installed.stderr)
        );
        assert!(installed.status.success(), "the install succeeds: {said}");
        assert!(
            !earlier.exists(),
            "the earlier install goes once the new one runs: {said}"
        );
    }

    const RELEASED_SCHEMA: usize = 26;
    const RELEASED_DATABASE: &[u8] =
        include_bytes!("../../forge-store/tests/fixtures/released/schema-26.sqlite3.gz");

    fn released_forge() -> PathBuf {
        let legacy = test_support::built_binary!("ae")
            .with_file_name("examples")
            .join("legacy_forge");
        assert!(
            legacy.is_file(),
            "{} is missing; build it first (`cargo build -p ae --examples`)",
            legacy.display()
        );
        legacy
    }

    fn schema_of(database: &Path) -> usize {
        rusqlite::Connection::open(database)
            .expect("open Forge's database")
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .expect("read the schema version")
    }

    fn released_database() -> Vec<u8> {
        use std::io::Read as _;
        let mut released = Vec::new();
        flate2::read::GzDecoder::new(RELEASED_DATABASE)
            .read_to_end(&mut released)
            .expect("unpack the released database");
        released
    }

    #[test]
    fn a_first_update_that_fails_after_upgrading_the_database_puts_the_released_forge_back_running()
    {
        let sandbox = Sandbox::released();
        let data = App::Forge
            .dir_under(&artisan_street(sandbox.root.path()))
            .join("data");
        let database = data.join("forge.sqlite3");
        std::fs::write(&database, released_database())
            .expect("give the released Forge its database");
        sandbox.start_installed();
        let stage = sandbox.root.path().join("stage").join(std::env::consts::OS);
        std::fs::create_dir_all(&stage).expect("create the stage");
        test_support::executable::install(&test_support::built_binary!("ae"), &stage.join("ae"));
        script(
            &stage.join(App::Forge.binary_name()),
            &format!(
                "#!/bin/sh\nexec '{}' --listen 192.0.2.1:9 \"$@\"\n",
                forge_binary().display()
            ),
        );

        let update = sandbox.ae(&[
            "install",
            "--editor",
            "none",
            "--forge",
            "here",
            "--yes",
            "--from",
            &sandbox.root.path().join("stage").to_string_lossy(),
        ]);

        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&update.stdout),
            String::from_utf8_lossy(&update.stderr)
        );
        assert!(!update.status.success(), "the update fails: {said}");
        assert!(
            said.contains("the previous Forge is back in place and running"),
            "{said}"
        );
        assert_eq!(
            schema_of(&database),
            RELEASED_SCHEMA,
            "the released Forge has its own database again"
        );
        assert!(
            data.join(format!(
                "forge.sqlite3.rolled-back-from-{}-0",
                forge_store::Store::schema_version()
            ))
            .is_file(),
            "the upgraded database is kept beside it"
        );
        assert!(sandbox.listening(), "the released Forge serves again");
    }

    fn update_where_files_cannot_be_cloned(
        incoming: impl FnOnce(&Path),
        judge: impl FnOnce(&Sandbox, &Path, &Output, &str),
    ) {
        let sandbox = Sandbox::without_forge_on(
            &DataDisk::WithoutClones,
            Listen::Reserved(PortReservation::loopback()),
        );
        test_support::executable::install(&released_forge(), &sandbox.installed);
        let data = sandbox.installed.with_file_name("data");
        let database = data.join("forge.sqlite3");
        std::fs::write(&database, released_database())
            .expect("give the released Forge its database");
        rusqlite::Connection::open(&database)
            .and_then(|conn| conn.pragma_update(None, "journal_mode", "WAL"))
            .expect("log ahead as a running Forge does");
        std::fs::File::options()
            .write(true)
            .open(&database)
            .and_then(|file| {
                file.set_modified(std::time::SystemTime::now() - Duration::from_hours(1))
            })
            .expect("date the last checkpoint");
        sandbox.start_installed();
        let stage = sandbox.stage_forge(&forge_binary());
        incoming(
            &Path::new(&stage)
                .join(std::env::consts::OS)
                .join(App::Forge.binary_name()),
        );

        let update = sandbox.ae(&[
            "install", "--editor", "none", "--forge", "here", "--yes", "--from", &stage,
        ]);

        let said = said(&update);
        let left: Vec<String> = std::fs::read_dir(&data)
            .expect("list the data folder")
            .map(|entry| {
                entry
                    .expect("read an entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .filter(|name| name.contains("copied-ahead") || name.contains(".partial"))
            .collect();
        assert_eq!(left, Vec::<String>::new(), "{said}");
        let logged = std::fs::read_to_string(sandbox.forge_log()).expect("read Forge's log");
        assert!(
            logged
                .contains("backed the database up from the copy made while the previous Forge ran"),
            "the new Forge used the copy ae made: {said}\n{logged}"
        );
        judge(&sandbox, &database, &update, &said);
    }

    #[test]
    fn on_a_disk_without_clones_the_new_forge_backs_up_from_the_copy_made_while_the_old_one_ran() {
        update_where_files_cannot_be_cloned(
            |_the_new_forge| {},
            |sandbox, database, update, said| {
                assert!(update.status.success(), "{said}");
                assert_eq!(schema_of(database), forge_store::Store::schema_version());
                assert_eq!(
                    schema_of(
                        &database.with_file_name(format!("forge.sqlite3.schema-{RELEASED_SCHEMA}"))
                    ),
                    RELEASED_SCHEMA
                );
                assert!(sandbox.listening(), "the new Forge serves: {said}");
            },
        );
    }

    #[test]
    fn a_failed_start_lets_go_of_the_copied_database_before_the_released_one_is_restored() {
        update_where_files_cannot_be_cloned(
            |new_forge| {
                std::fs::remove_file(new_forge).expect("take the new Forge out of the release");
                script(
                    new_forge,
                    &format!(
                        "#!/bin/sh\nexec '{}' --listen 192.0.2.1:9 \"$@\"\n",
                        forge_binary().display()
                    ),
                );
            },
            |sandbox, database, update, said| {
                assert!(!update.status.success(), "the update fails: {said}");
                assert!(
                    said.contains("the previous Forge is back in place and running"),
                    "{said}"
                );
                assert_eq!(schema_of(database), RELEASED_SCHEMA);
                assert!(sandbox.listening(), "the released Forge serves again");
            },
        );
    }

    #[cfg(target_os = "linux")]
    fn unit_in_force_while_updating(running: impl FnOnce(&mut serde_json::Value)) -> String {
        use forge_http::upgrade::{AtStop, Gateway};
        use forge_runs::runtime::{Member, PROTOCOL};
        let sandbox = Sandbox::without_forge(Listen::AnyPort);
        let forge = sandbox.installed_here();
        std::fs::create_dir_all(sandbox.forge_install_dir()).expect("create the install folder");
        test_support::executable::install(&released_forge(), &forge);
        let data = sandbox.installed.with_file_name("data");
        std::fs::write(data.join("forge.sqlite3"), released_database())
            .expect("give the released Forge its database");
        let address = "127.0.0.1:9".parse().expect("fixed socket address");
        let mut gateway = serde_json::to_value(Gateway {
            id: "gateway-1".into(),
            pid: std::process::id(),
            control: "http://127.0.0.1:9".into(),
            token: "gateway-token".into(),
            address,
            binary: std::env::current_exe().expect("the test binary path"),
            protocol: PROTOCOL,
            backend: Member {
                id: "generation-1".into(),
                control: "http://127.0.0.1:9".into(),
                token: "backend-token".into(),
                address,
                pid: std::process::id(),
                protocol: PROTOCOL,
                schema: RELEASED_SCHEMA,
            },
            at_stop: AtStop::EndsProcesses,
        })
        .expect("encode the gateway record");
        running(&mut gateway);
        let runtime = data.join("runtime");
        std::fs::create_dir_all(&runtime).expect("create Forge's runtime folder");
        std::fs::write(runtime.join("gateway.json"), gateway.to_string())
            .expect("write the gateway record");
        let lock = std::fs::File::create(runtime.join("gateway.lock")).expect("create the lock");
        lock.lock().expect("hold the lock a running gateway holds");
        let unit = sandbox
            .root
            .path()
            .join("config/systemd/user/artisan-forge.service");
        std::fs::create_dir_all(unit.parent().expect("a unit has a folder"))
            .expect("create the unit folder");
        std::fs::write(
            &unit,
            format!(
                "[Service]\nExecStart=\"{}\"\nTimeoutStopSec=30\nKillMode=mixed\nSendSIGKILL=no\n",
                forge.display()
            ),
        )
        .expect("write the unit of 0.0.4");
        let at_stop = sandbox.root.path().join("unit-at-stop");
        script(
            &sandbox.root.path().join("bin/systemctl"),
            &format!(
                "#!/bin/sh\nif [ \"$2\" = stop ]; then cp '{}' '{}'; fi\nexit 0\n",
                unit.display(),
                at_stop.display()
            ),
        );

        let installed = sandbox.install_forge_here(None);

        assert!(installed.status.success(), "{}", said(&installed));
        std::fs::read_to_string(at_stop).expect("ae stopped Forge's service")
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn systemd_ends_what_a_released_gateway_leaves_and_only_waits_for_one_that_ends_everything() {
        let released = unit_in_force_while_updating(|gateway| {
            gateway
                .as_object_mut()
                .expect("a gateway record is an object")
                .remove("at_stop")
                .expect("0.0.4 never wrote this");
        });
        assert!(released.contains("KillMode=control-group\n"), "{released}");
        assert!(!released.contains("SendSIGKILL=no"), "{released}");

        let current = unit_in_force_while_updating(|_gateway| {});
        assert!(current.contains("KillMode=mixed\n"), "{current}");
        assert!(!current.contains("SendSIGKILL=no"), "{current}");
    }

    fn a_failed_first_start_puts_the_released_forge_back_without_the_new_database(
        before: Option<&[u8]>,
    ) {
        let sandbox = Sandbox::released();
        let data = App::Forge
            .dir_under(&artisan_street(sandbox.root.path()))
            .join("data");
        let database = data.join("forge.sqlite3");
        if let Some(before) = before {
            std::fs::write(&database, before).expect("leave the database the release had");
        }
        let stage = sandbox.root.path().join("stage").join(std::env::consts::OS);
        std::fs::create_dir_all(&stage).expect("create the stage");
        test_support::executable::install(&test_support::built_binary!("ae"), &stage.join("ae"));
        script(
            &stage.join(App::Forge.binary_name()),
            &format!(
                "#!/bin/sh\nexec '{}' --listen 192.0.2.1:9 \"$@\"\n",
                forge_binary().display()
            ),
        );

        let update = sandbox.ae(&[
            "install",
            "--editor",
            "none",
            "--forge",
            "here",
            "--yes",
            "--from",
            &sandbox.root.path().join("stage").to_string_lossy(),
        ]);

        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&update.stdout),
            String::from_utf8_lossy(&update.stderr)
        );
        assert!(!update.status.success(), "the update fails: {said}");
        assert!(
            said.contains("the previous Forge is back in place and running"),
            "{said}"
        );
        assert!(
            data.join(format!(
                "forge.sqlite3.rolled-back-from-{}-0",
                forge_store::Store::schema_version()
            ))
            .is_file(),
            "the database the failed Forge made is kept aside: {said}"
        );
        assert!(
            !database.exists(),
            "the released Forge starts without a database, as it had none: {said}"
        );
        assert!(sandbox.listening(), "the released Forge serves again");
    }

    #[test]
    fn a_failed_update_of_a_forge_that_never_made_a_database_starts_it_without_the_new_one() {
        a_failed_first_start_puts_the_released_forge_back_without_the_new_database(None);
    }

    #[test]
    fn a_failed_update_of_a_forge_with_an_empty_database_starts_it_without_the_new_one() {
        a_failed_first_start_puts_the_released_forge_back_without_the_new_database(Some(b""));
    }

    #[test]
    fn an_update_that_cannot_read_the_database_version_leaves_the_released_forge_running() {
        let sandbox = Sandbox::released();
        let database = App::Forge
            .dir_under(&artisan_street(sandbox.root.path()))
            .join("data")
            .join("forge.sqlite3");
        std::fs::write(&database, released_database())
            .expect("give the released Forge its database");
        sandbox.start_installed();
        std::fs::write(&database, "not a database").expect("damage the database file");
        let stage = sandbox.root.path().join("stage").join(std::env::consts::OS);
        std::fs::create_dir_all(&stage).expect("create the stage");
        test_support::executable::install(&test_support::built_binary!("ae"), &stage.join("ae"));
        test_support::executable::install(&forge_binary(), &stage.join(App::Forge.binary_name()));

        let update = sandbox.ae(&[
            "install",
            "--editor",
            "none",
            "--forge",
            "here",
            "--yes",
            "--from",
            &sandbox.root.path().join("stage").to_string_lossy(),
        ]);

        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&update.stdout),
            String::from_utf8_lossy(&update.stderr)
        );
        assert!(!update.status.success(), "the update fails: {said}");
        assert!(said.contains("storage version"), "{said}");
        assert!(
            sandbox.listening(),
            "the released Forge still serves: {said}"
        );
    }

    #[test]
    fn an_update_that_keeps_forge_updates_one_whose_version_file_is_missing() {
        let sandbox = Sandbox::new();
        let forge = App::Forge.dir_under(&artisan_street(sandbox.root.path()));
        let data = forge.join("data");
        assert!(
            !forge.join("version").exists(),
            "an interrupted install left Forge without its version file"
        );
        let scratch = data.join("scratch/existing-file");
        std::fs::create_dir_all(scratch.parent().expect("scratch folder")).expect("create scratch");
        std::fs::write(&scratch, "user work").expect("save work before upgrading");
        std::fs::write(data.join("forge.log"), "legacy diagnostics\n").expect("save a legacy log");
        let stage = sandbox.root.path().join("stage").join(std::env::consts::OS);
        std::fs::create_dir_all(&stage).expect("create the stage");
        test_support::executable::install(&test_support::built_binary!("ae"), &stage.join("ae"));
        test_support::executable::install(&forge_binary(), &stage.join(App::Forge.binary_name()));

        let update = sandbox.ae(&[
            "install",
            "--editor",
            "none",
            "--forge",
            "keep",
            "--yes",
            "--from",
            &sandbox.root.path().join("stage").to_string_lossy(),
        ]);

        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&update.stdout),
            String::from_utf8_lossy(&update.stderr)
        );
        assert!(update.status.success(), "the update succeeds: {said}");
        assert!(
            sandbox.forge_install_dir().join("version").is_file(),
            "the installed Forge was updated too: {said}"
        );
        assert!(sandbox.listening(), "the updated Forge serves: {said}");
        assert_eq!(
            std::fs::read_to_string(&scratch).expect("durable scratch file"),
            "user work"
        );
        if cfg!(target_os = "linux") {
            assert!(!sandbox.installed.exists(), "the old binary was retired");
            assert!(
                sandbox
                    .root
                    .path()
                    .join("config/artisan-street/forge/config.json")
                    .is_file()
            );
            assert!(
                std::fs::read_to_string(
                    sandbox
                        .root
                        .path()
                        .join("state/artisan-street/forge/forge.log")
                )
                .expect("new log path")
                .contains("legacy diagnostics")
            );
            assert!(
                forge_runtime(sandbox.root.path())
                    .join("gateway.json")
                    .is_file()
            );
            assert!(!data.join("forge.pid").exists());
        }
    }

    #[test]
    fn an_update_after_an_install_cut_short_between_its_renames_still_updates_forge() {
        let sandbox = Sandbox::new();
        let forge = App::Forge.dir_under(&artisan_street(sandbox.root.path()));
        std::fs::rename(&sandbox.installed, forge.join(".old-0-forge"))
            .expect("the cut-short install had moved Forge aside");
        std::fs::write(
            forge.join(".install-journal"),
            r#"{"entries":[{"name":"forge","aside":".old-0-forge"}],"before":{"Forge":{"database":"Nothing"}}}"#,
        )
        .expect("the cut-short install had recorded the move");
        let stage = sandbox.root.path().join("stage").join(std::env::consts::OS);
        std::fs::create_dir_all(&stage).expect("create the stage");
        test_support::executable::install(&test_support::built_binary!("ae"), &stage.join("ae"));
        test_support::executable::install(&forge_binary(), &stage.join(App::Forge.binary_name()));

        let update = sandbox.ae(&[
            "install",
            "--editor",
            "none",
            "--forge",
            "keep",
            "--yes",
            "--from",
            &sandbox.root.path().join("stage").to_string_lossy(),
        ]);

        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&update.stdout),
            String::from_utf8_lossy(&update.stderr)
        );
        assert!(update.status.success(), "the update succeeds: {said}");
        assert!(
            said.contains("Put back the Forge files an interrupted install left half replaced"),
            "{said}"
        );
        assert!(
            sandbox.forge_install_dir().join("version").is_file(),
            "Forge was updated, not dropped from the update: {said}"
        );
        assert!(!forge.join(".install-journal").exists());
        assert!(sandbox.listening(), "the updated Forge serves: {said}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_online_update_stages_executables_outside_the_runtime_directory() {
        let sandbox = Sandbox::without_forge(Listen::AnyPort);
        let stage = sandbox.stage_forge(&forge_binary());
        let install = || {
            sandbox.ae(&[
                "install", "--editor", "none", "--forge", "here", "--yes", "--from", &stage,
            ])
        };
        let first = install();
        assert!(first.status.success(), "{}", said(&first));
        let runtime = forge_runtime(sandbox.root.path());
        let gateway = || {
            let record =
                std::fs::read(runtime.join("gateway.json")).expect("read the Forge gateway");
            serde_json::from_slice::<forge_http::upgrade::Gateway>(&record)
                .expect("decode the Forge gateway")
        };
        let before = gateway();
        let update = install();
        assert!(update.status.success(), "{}", said(&update));
        let after = gateway();
        assert_ne!(after.id, before.id, "the replacement gateway took over");
        assert_eq!(
            after.address, before.address,
            "existing clients keep their listener"
        );
        assert!(
            after
                .binary
                .starts_with(artisan_install(sandbox.root.path()).join("forge-upgrades"))
        );
        assert!(
            sandbox.listening(),
            "the exec-capable staging location serves the replacement"
        );
    }

    fn said(output: &Output) -> String {
        format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    }

    fn install_from_nowhere(sandbox: &Sandbox) -> Output {
        sandbox.ae(&[
            "install",
            "--editor",
            "none",
            "--forge",
            "keep",
            "--yes",
            "--from",
            &sandbox
                .root
                .path()
                .join("no release here")
                .to_string_lossy(),
        ])
    }

    fn cut_short_first_update(sandbox: &Sandbox) -> PathBuf {
        let forge = App::Forge.dir_under(&artisan_street(sandbox.root.path()));
        let database = forge.join("data").join("forge.sqlite3");
        std::fs::write(&database, released_database())
            .expect("give the released Forge its database");
        std::fs::write(
            forge.join(".install-journal"),
            format!(
                r#"{{"entries":[{{"name":"forge","aside":".old-0-forge"}}],"before":{{"Forge":{{"database":{{"Schema":{RELEASED_SCHEMA}}}}}}}}}"#
            ),
        )
        .expect("the cut-short install had recorded the released database");
        std::fs::rename(&sandbox.installed, forge.join(".old-0-forge"))
            .expect("the cut-short install had moved the released Forge aside");
        test_support::executable::install(&forge_binary(), &sandbox.installed);
        database
    }

    #[test]
    fn starting_forge_after_a_first_update_was_cut_short_puts_the_released_forge_back_first() {
        let sandbox = Sandbox::released();
        let database = cut_short_first_update(&sandbox);
        let forge = App::Forge.dir_under(&artisan_street(sandbox.root.path()));

        let started = sandbox.ae(&["forge", "start"]);

        let said = said(&started);
        assert!(started.status.success(), "{said}");
        assert!(
            said.contains("Put back the Forge files an interrupted install left half replaced"),
            "{said}"
        );
        assert_eq!(
            std::fs::read(&sandbox.installed).expect("read the installed Forge"),
            std::fs::read(released_forge()).expect("read the released Forge"),
            "the released Forge binary is back: {said}"
        );
        assert_eq!(
            schema_of(&database),
            RELEASED_SCHEMA,
            "the new Forge never upgraded the released database: {said}"
        );
        assert!(!forge.join(".install-journal").exists(), "{said}");
        assert!(
            sandbox.listening(),
            "the released Forge serves again: {said}"
        );
    }

    #[test]
    fn a_first_update_cut_short_after_the_new_forge_upgraded_the_database_is_rolled_back_by_the_next_ae()
     {
        let sandbox = Sandbox::released();
        let database = cut_short_first_update(&sandbox);
        let forge = App::Forge.dir_under(&artisan_street(sandbox.root.path()));
        let data = forge.join("data");
        sandbox.start_installed();
        assert_eq!(
            schema_of(&database),
            forge_store::Store::schema_version(),
            "the new Forge upgraded the database before the install was cut short"
        );

        let recovered = install_from_nowhere(&sandbox);

        let said = said(&recovered);
        assert!(
            !recovered.status.success(),
            "there is nothing to install from: {said}"
        );
        assert!(
            said.contains("Put back the Forge files an interrupted install left half replaced"),
            "{said}"
        );
        assert_eq!(
            std::fs::read(&sandbox.installed).expect("read the installed Forge"),
            std::fs::read(released_forge()).expect("read the released Forge"),
            "the released Forge binary is back: {said}"
        );
        assert_eq!(
            schema_of(&database),
            RELEASED_SCHEMA,
            "the released Forge has its own database again: {said}"
        );
        assert!(
            data.join(format!(
                "forge.sqlite3.rolled-back-from-{}-0",
                forge_store::Store::schema_version()
            ))
            .is_file(),
            "the upgraded database is kept beside it: {said}"
        );
        assert!(!forge.join(".install-journal").exists(), "{said}");
        assert!(
            sandbox.listening(),
            "the released Forge serves again: {said}"
        );
    }

    #[test]
    fn a_record_of_an_interrupted_install_that_cannot_be_read_says_how_out_and_never_blocks_uninstalling()
     {
        let sandbox = Sandbox::new();
        let forge = App::Forge.dir_under(&artisan_street(sandbox.root.path()));
        let journal = forge.join(".install-journal");
        std::fs::write(&journal, "{\"entries\":[").expect("leave a record that doesn't read");

        let blocked = install_from_nowhere(&sandbox);

        let told = said(&blocked);
        assert!(!blocked.status.success(), "{told}");
        assert!(told.contains(&journal.display().to_string()), "{told}");
        assert!(told.contains("ae services uninstall forge"), "{told}");

        let removed = sandbox.ae(&["uninstall", "forge", "--yes"]);

        assert!(removed.status.success(), "{}", said(&removed));
        assert!(!sandbox.installed.exists(), "Forge was uninstalled");
        assert!(!journal.exists(), "the record went with it");
    }

    #[test]
    fn a_version_file_that_cannot_be_read_neither_blocks_repairing_nor_uninstalling_forge() {
        let sandbox = Sandbox::new();
        let forge = App::Forge.dir_under(&artisan_street(sandbox.root.path()));
        let version = forge.join("version");
        std::fs::create_dir(&version).expect("leave a version that doesn't read as a file");
        let stage = sandbox.root.path().join("stage").join(std::env::consts::OS);
        std::fs::create_dir_all(&stage).expect("create the stage");
        test_support::executable::install(&test_support::built_binary!("ae"), &stage.join("ae"));
        test_support::executable::install(&forge_binary(), &stage.join(App::Forge.binary_name()));

        let repaired = sandbox.ae(&[
            "install",
            "--editor",
            "none",
            "--forge",
            "keep",
            "--yes",
            "--from",
            &sandbox.root.path().join("stage").to_string_lossy(),
        ]);

        assert!(
            repaired.status.success(),
            "{}",
            String::from_utf8_lossy(&repaired.stderr)
        );
        let version = sandbox.forge_install_dir().join("version");
        assert!(version.is_file(), "the repair wrote Forge's version");

        std::fs::remove_file(&version).expect("drop the repaired version");
        std::fs::create_dir(&version).expect("leave a version that doesn't read as a file");
        let removed = sandbox.ae(&["uninstall", "forge", "--yes"]);

        assert!(
            removed.status.success(),
            "{}",
            String::from_utf8_lossy(&removed.stderr)
        );
        assert!(!sandbox.installed.exists(), "Forge was uninstalled");
    }

    #[test]
    fn an_installer_waiting_since_before_an_uninstall_still_keeps_the_next_one_out() {
        let sandbox = Sandbox::new();
        let stage = sandbox.stage_forge(&forge_binary());
        let waiting = sandbox.install_lock();

        let removed = sandbox.ae(&["uninstall", "forge", "--yes"]);
        assert!(removed.status.success(), "{}", said(&removed));
        waiting
            .lock()
            .expect("the waiting installer gets the lock after the uninstall");
        let (installed, told) = sandbox.ae_behind(
            waiting,
            &[
                "install", "--editor", "none", "--forge", "here", "--yes", "--from", &stage,
            ],
            || {},
        );

        assert!(installed.success(), "{told}");
        assert!(
            sandbox
                .forge_install_dir()
                .join(App::Forge.binary_name())
                .is_file(),
            "Forge is installed: {told}"
        );
    }

    #[test]
    fn an_install_waiting_on_one_that_dies_mid_swap_puts_its_files_back_before_installing() {
        let sandbox = Sandbox::new();
        let forge = App::Forge.dir_under(&artisan_street(sandbox.root.path()));
        let stage = sandbox.stage_forge(&forge_binary());
        let dying = sandbox.install_lock();
        dying.lock().expect("the dying installer holds the lock");

        let (installed, told) = sandbox.ae_behind(
            dying,
            &[
                "install", "--editor", "none", "--forge", "keep", "--yes", "--from", &stage,
            ],
            || {
                std::fs::rename(&sandbox.installed, forge.join(".old-0-forge"))
                    .expect("the dying installer moved Forge aside");
                std::fs::write(
                    forge.join(".install-journal"),
                    r#"{"entries":[{"name":"forge","aside":".old-0-forge"}],"before":{"Forge":{"database":"Nothing"}}}"#,
                )
                .expect("the dying installer recorded the move");
            },
        );

        assert!(installed.success(), "{told}");
        assert!(
            told.contains("Put back the Forge files an interrupted install left half replaced"),
            "{told}"
        );
        assert!(!forge.join(".install-journal").exists(), "{told}");
        assert!(sandbox.listening(), "the updated Forge serves: {told}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_first_forge_install_that_cannot_start_leaves_no_login_service_behind() {
        let sandbox = Sandbox::without_forge(Listen::AnyPort);
        script(
            &sandbox.root.path().join("bin/systemctl"),
            "#!/bin/sh\ncase \"$2\" in is-active) exit 3;; *) exit 0;; esac\n",
        );
        script(
            &sandbox.root.path().join("bin/journalctl"),
            "#!/bin/sh\nexit 0\n",
        );
        let stage = sandbox.stage_forge(&forge_binary());

        let failed = sandbox.ae(&[
            "install", "--editor", "none", "--forge", "here", "--yes", "--from", &stage,
        ]);

        let said = said(&failed);
        assert!(
            !failed.status.success(),
            "Forge never becomes active: {said}"
        );
        assert!(
            !sandbox.installed.exists(),
            "Forge's files are gone again: {said}"
        );
        let unit = sandbox
            .root
            .path()
            .join("config/systemd/user/artisan-forge.service");
        assert!(
            !unit.exists(),
            "no unit starts the missing Forge at login: {said}"
        );
    }

    fn ae_only_stage(sandbox: &Sandbox) -> String {
        let stage = sandbox.root.path().join("stage").join(std::env::consts::OS);
        std::fs::create_dir_all(&stage).expect("create the stage");
        test_support::executable::install(&test_support::built_binary!("ae"), &stage.join("ae"));
        sandbox
            .root
            .path()
            .join("stage")
            .to_string_lossy()
            .into_owned()
    }

    #[test]
    fn an_installer_run_for_another_one_never_deletes_an_ae_that_isnt_artisans() {
        let sandbox = Sandbox::new();
        let theirs = sandbox.root.path().join("home/.local/bin/ae");
        script(&theirs, "#!/bin/sh\necho my own ae\n");
        let stage = ae_only_stage(&sandbox);

        let applied = sandbox.ae(&[
            "install", "--apply", "--editor", "none", "--forge", "none", "--from", &stage,
        ]);

        assert!(!applied.status.success(), "the install stops to ask");
        assert!(
            String::from_utf8_lossy(&applied.stderr).contains("--yes"),
            "{}",
            String::from_utf8_lossy(&applied.stderr)
        );
        assert_eq!(
            std::fs::read_to_string(&theirs).expect("their ae is still there"),
            "#!/bin/sh\necho my own ae\n"
        );

        let agreed = sandbox.ae(&[
            "install", "--apply", "--yes", "--editor", "none", "--forge", "none", "--from", &stage,
        ]);
        assert!(
            agreed.status.success(),
            "{}",
            String::from_utf8_lossy(&agreed.stderr)
        );
        assert!(
            theirs
                .symlink_metadata()
                .expect("ae is linked")
                .is_symlink(),
            "with --yes, Artisan's ae takes the place"
        );
    }

    #[test]
    fn an_installer_without_the_editor_keeps_the_installed_one() {
        let sandbox = Sandbox::new();
        let editor = App::Editor
            .dir_under(&artisan_install(sandbox.root.path()))
            .join(App::Editor.binary_name());
        script(&editor, "#!/bin/sh\necho the installed editor\n");
        let before = std::fs::read(&editor).expect("the Editor is installed");

        let applied = sandbox.ae(&["install", "--apply", "--editor", "keep", "--forge", "none"]);

        assert!(applied.status.success(), "{}", said(&applied));
        assert!(artisans_ae(&sandbox).is_file(), "ae itself is installed");
        assert_eq!(
            std::fs::read(&editor).expect("the Editor is still installed"),
            before
        );
    }

    fn artisans_ae(sandbox: &Sandbox) -> PathBuf {
        App::Ae
            .dir_under(&artisan_install(sandbox.root.path()))
            .join(App::Ae.binary_name())
    }

    fn install_ae_only(sandbox: &Sandbox, stage: &str, yes: bool) -> Output {
        let mut args = vec!["install", "--apply", "--editor", "none", "--forge", "none"];
        if yes {
            args.push("--yes");
        }
        args.extend(["--from", stage]);
        sandbox.ae(&args)
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn updating_a_custom_install_keeps_its_prefix_and_moves_its_location_setting() {
        let sandbox = Sandbox::without_forge(Listen::AnyPort);
        let chosen = sandbox.root.path().join("custom Artisan install");
        let old = artisan_street(sandbox.root.path()).join("location");
        std::fs::write(&old, format!("{}\n", chosen.display())).expect("write legacy location");
        let stage = ae_only_stage(&sandbox);
        let output = install_ae_only(&sandbox, &stage, true);
        assert!(output.status.success(), "{}", said(&output));
        let stored = sandbox.root.path().join("config/artisan-street/location");
        assert_eq!(
            std::fs::read_to_string(stored)
                .expect("read the migrated location")
                .trim(),
            chosen.to_str().expect("UTF-8 temp path")
        );
        assert_eq!(
            std::fs::read_link(sandbox.root.path().join("home/.local/bin/ae"))
                .expect("read the updated ae launcher"),
            chosen.join("ae/ae")
        );
    }

    #[test]
    fn an_ae_link_from_a_dotfile_manager_is_only_replaced_with_consent() {
        let sandbox = Sandbox::new();
        let dotfiles = sandbox.root.path().join("home/dotfiles/bin/ae");
        script(&dotfiles, "#!/bin/sh\necho my own ae\n");
        let link = sandbox.root.path().join("home/.local/bin/ae");
        std::fs::create_dir_all(link.parent().expect("the link has a folder"))
            .expect("create ~/.local/bin");
        std::os::unix::fs::symlink(&dotfiles, &link).expect("link the dotfile ae");
        let stage = ae_only_stage(&sandbox);

        let applied = install_ae_only(&sandbox, &stage, false);

        assert!(!applied.status.success(), "the install stops to ask");
        assert!(
            String::from_utf8_lossy(&applied.stderr).contains("--yes"),
            "{}",
            String::from_utf8_lossy(&applied.stderr)
        );
        assert_eq!(
            std::fs::read_link(&link).expect("their link is still there"),
            dotfiles
        );

        let agreed = install_ae_only(&sandbox, &stage, true);

        assert!(
            agreed.status.success(),
            "{}",
            String::from_utf8_lossy(&agreed.stderr)
        );
        assert_eq!(
            std::fs::read_link(&link).expect("ae is linked"),
            artisans_ae(&sandbox)
        );
        assert_eq!(
            std::fs::read_to_string(&dotfiles).expect("their ae itself is untouched"),
            "#!/bin/sh\necho my own ae\n"
        );
    }

    fn consent_to_replace(contents: &str) -> String {
        use sha2::Digest as _;
        format!("file:{}", hex::encode(sha2::Sha256::digest(contents)))
    }

    #[test]
    fn consent_handed_over_from_an_interactive_install_replaces_only_the_ae_it_was_given_for() {
        const THEIRS: &str = "#!/bin/sh\necho my own ae\n";
        let sandbox = Sandbox::new();
        let theirs = sandbox.root.path().join("home/.local/bin/ae");
        script(&theirs, THEIRS);
        let stage = ae_only_stage(&sandbox);
        let handed_over = |found: &str| {
            sandbox.ae(&[
                "install",
                "--apply",
                "--editor",
                "none",
                "--forge",
                "none",
                "--replace-ae",
                &theirs.to_string_lossy(),
                "--replace-ae-found",
                found,
                "--from",
                &stage,
            ])
        };

        let changed_since = handed_over(&consent_to_replace("#!/bin/sh\necho an older ae\n"));

        assert!(
            !changed_since.status.success(),
            "consent given for another file doesn't cover this one"
        );
        assert!(
            String::from_utf8_lossy(&changed_since.stderr).contains("--yes"),
            "{}",
            String::from_utf8_lossy(&changed_since.stderr)
        );
        assert_eq!(
            std::fs::read_to_string(&theirs).expect("their ae is still there"),
            THEIRS
        );

        let agreed = handed_over(&consent_to_replace(THEIRS));

        assert!(
            agreed.status.success(),
            "{}",
            String::from_utf8_lossy(&agreed.stderr)
        );
        assert_eq!(
            std::fs::read_link(&theirs).expect("ae is linked"),
            artisans_ae(&sandbox)
        );
    }

    #[test]
    fn a_failed_install_keeps_the_ae_that_isnt_artisans_and_a_successful_one_replaces_it() {
        let sandbox = Sandbox::new();
        let theirs = sandbox.root.path().join("home/.local/bin/ae");
        script(&theirs, "#!/bin/sh\necho my own ae\n");
        let blocker = App::Ae.dir_under(&artisan_install(sandbox.root.path()));
        std::fs::create_dir_all(blocker.parent().expect("install prefix"))
            .expect("create the installation prefix");
        std::fs::write(&blocker, "in the way of ae's folder").expect("block ae's folder");
        let stage = ae_only_stage(&sandbox);

        let failed = install_ae_only(&sandbox, &stage, true);

        assert!(!failed.status.success(), "the install fails");
        assert_eq!(
            std::fs::read_to_string(&theirs).expect("their ae is still there"),
            "#!/bin/sh\necho my own ae\n"
        );

        std::fs::remove_file(&blocker).expect("clear the way");
        let installed = install_ae_only(&sandbox, &stage, true);

        assert!(
            installed.status.success(),
            "{}",
            String::from_utf8_lossy(&installed.stderr)
        );
        assert_eq!(
            std::fs::read_link(&theirs).expect("ae is linked"),
            artisans_ae(&sandbox)
        );
    }

    fn recording(sandbox: &Sandbox, program: &str, body: &str) -> PathBuf {
        let calls = sandbox.root.path().join(format!("{program}-calls"));
        script(
            &sandbox.root.path().join("bin").join(program),
            &format!("#!/bin/sh\necho \"$@\" >> '{}'\n{body}\n", calls.display()),
        );
        calls
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn uninstalling_forge_unloads_its_launchd_job_and_leaves_another_installs_job_loaded() {
        for (program, unloads) in [(None, true), (Some("/Users/else/Forge/forge"), false)] {
            let sandbox = Sandbox::new();
            let running = program.map_or_else(
                || sandbox.installed.display().to_string(),
                ToOwned::to_owned,
            );
            let unloaded = sandbox.root.path().join("launchd-unloaded");
            let calls = recording(
                &sandbox,
                "launchctl",
                &format!(
                    "case \"$1\" in\nbootout) : > '{unloaded}';;\nprint) if [ -f '{unloaded}' ]; then exit 113; fi; echo '\tprogram = {running}';;\nesac",
                    unloaded = unloaded.display()
                ),
            );

            let removed = sandbox.ae(&["uninstall", "forge", "--yes"]);

            assert!(removed.status.success(), "{}", said(&removed));
            let calls = std::fs::read_to_string(calls).expect("ae asked launchd about Forge");
            assert_eq!(
                calls.lines().any(|call| call.starts_with("bootout gui/")
                    && call.ends_with("/com.artisanstreet.forge")),
                unloads,
                "{running}: {calls}"
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn only_a_purge_deletes_the_sign_in_this_editor_saved_in_the_keychain() {
        let sandbox = Sandbox::new();
        let editor = App::Editor.dir_under(&artisan_street(sandbox.root.path()));
        let data = editor.join("data");
        std::fs::create_dir_all(&data).expect("create the Editor's data folder");
        let install = || {
            script(&editor.join(App::Editor.binary_name()), "#!/bin/sh\n");
        };
        std::fs::write(
            data.join("account.json"),
            r#"{"in_keychain":true,"base_url":"https://core.example"}"#,
        )
        .expect("write the Editor's account file");
        let calls = recording(&sandbox, "security", "");

        install();
        let kept = sandbox.ae(&["uninstall", "editor", "--yes"]);
        assert!(kept.status.success(), "{}", said(&kept));
        assert!(!calls.exists(), "keeping the data keeps the sign-in");

        install();
        let purged = sandbox.ae(&["uninstall", "editor", "--purge", "--yes"]);

        assert!(purged.status.success(), "{}", said(&purged));
        let credential =
            artisan_account::SessionCredential::of_editor(&data, "https://core.example");
        assert_eq!(
            std::fs::read_to_string(calls).expect("ae deleted the sign-in"),
            format!(
                "delete-generic-password -s st.artisan.editor.session -a {}\n",
                credential.account()
            )
        );
        assert!(!data.exists(), "the Editor's data is gone");
    }

    #[cfg(target_os = "macos")]
    fn launchd(sandbox: &Sandbox, bootstrap: &str) -> PathBuf {
        let state = sandbox.root.path().join("launchd");
        recording(
            sandbox,
            "launchctl",
            &format!(
                r#"state='{state}'
case "$1" in
print)
    [ -f "$state.program" ] || exit 113
    printf '\tprogram = %s\n' "$(cat "$state.program")"
    if [ -f "$state.pid" ]; then printf '\tpid = %s\n' "$(cat "$state.pid")"; fi;;
bootstrap)
    {bootstrap}
    [ -f "$state.program" ] && exit 5
    agent=$3
    set --
    while IFS= read -r argument; do set -- "$@" "$argument"; done <<ARGUMENTS
$(sed -n '/<array>/,/<\/array>/p' "$agent" | sed -n 's/^[[:space:]]*<string>\(.*\)<\/string>$/\1/p' | sed 's/&lt;/</g;s/&gt;/>/g;s/&amp;/\&/g')
ARGUMENTS
    printf '%s' "$1" > "$state.program"
    "$@" > /dev/null 2>&1 &
    echo $! > "$state.pid";;
bootout)
    [ -f "$state.program" ] || exit 3
    if [ -f "$state.pid" ]; then kill -TERM "$(cat "$state.pid")"; fi
    rm -f "$state.program" "$state.pid";;
esac"#,
                state = state.display()
            ),
        )
    }

    #[cfg(target_os = "macos")]
    fn agent(sandbox: &Sandbox) -> PathBuf {
        sandbox
            .root
            .path()
            .join("home/Library/LaunchAgents/com.artisanstreet.forge.plist")
    }

    #[cfg(target_os = "macos")]
    fn install_forge(sandbox: &Sandbox) -> Output {
        let stage = sandbox.stage_forge(&forge_binary());
        sandbox.ae(&[
            "install", "--editor", "none", "--forge", "here", "--yes", "--from", &stage,
        ])
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn an_installed_forge_runs_under_launchd_with_its_log_and_stopping_it_unloads_the_job() {
        let sandbox = Sandbox::without_forge(Listen::AnyPort);
        let calls = launchd(&sandbox, "");

        let installed = install_forge(&sandbox);

        assert!(installed.status.success(), "{}", said(&installed));
        assert!(sandbox.listening(), "launchd started Forge");
        let log = App::Forge
            .dir_under(&artisan_street(sandbox.root.path()))
            .join("data/forge.log");
        let definition = std::fs::read_to_string(agent(&sandbox)).expect("read the launch agent");
        assert!(
            definition.contains(&format!(
                "<string>--log</string>\n\t\t<string>{}</string>",
                log.display()
            )),
            "{definition}"
        );
        assert!(
            log.is_file(),
            "the Forge launchd started writes the log status points at"
        );
        let asked = std::fs::read_to_string(&calls).expect("ae asked launchd to start Forge");
        assert!(
            asked.lines().any(|call| call.starts_with("bootstrap gui/")
                && call.ends_with(&agent(&sandbox).display().to_string())),
            "{asked}"
        );

        let stopped = sandbox.ae(&["forge", "stop"]);

        assert!(stopped.status.success(), "{}", said(&stopped));
        assert!(!sandbox.listening(), "Forge stopped");
        let asked = std::fs::read_to_string(&calls).expect("ae asked launchd to stop Forge");
        assert!(
            asked.lines().any(|call| call.starts_with("bootout gui/")
                && call.ends_with("/com.artisanstreet.forge")),
            "a job left loaded would be started again by launchd: {asked}"
        );

        let started = sandbox.ae(&["forge", "start"]);

        assert!(started.status.success(), "{}", said(&started));
        assert!(sandbox.listening(), "launchd started Forge again");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn starting_forge_renews_an_agent_from_before_it_was_supervised_and_keeps_its_path() {
        let sandbox = Sandbox::new();
        launchd(&sandbox, "");
        std::fs::create_dir_all(agent(&sandbox).parent().expect("the agent has a folder"))
            .expect("create the LaunchAgents folder");
        std::fs::write(
            agent(&sandbox),
            format!(
                "<plist version=\"1.0\">\n<dict>\n\t<key>Label</key><string>com.artisanstreet.forge</string>\n\t<key>ProgramArguments</key>\n\t<array>\n\t\t<string>{}</string>\n\t</array>\n\t<key>EnvironmentVariables</key>\n\t<dict>\n\t\t<key>PATH</key><string>/opt/tools/bin:/usr/bin:/bin</string>\n\t</dict>\n\t<key>RunAtLoad</key><true/>\n</dict>\n</plist>\n",
                sandbox.installed.display()
            ),
        )
        .expect("write the earlier agent");

        let started = sandbox.ae(&["forge", "start"]);

        assert!(started.status.success(), "{}", said(&started));
        assert!(sandbox.listening(), "launchd started Forge");
        let renewed = std::fs::read_to_string(agent(&sandbox)).expect("read the launch agent");
        assert!(renewed.contains("<key>KeepAlive</key>"), "{renewed}");
        assert!(renewed.contains("<string>--log</string>"), "{renewed}");
        assert!(
            renewed.contains("<key>PATH</key><string>/opt/tools/bin:/usr/bin:/bin</string>"),
            "{renewed}"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_forge_launchd_cannot_start_still_starts_and_says_it_is_not_supervised() {
        let sandbox = Sandbox::without_forge(Listen::AnyPort);
        launchd(
            &sandbox,
            "echo 'Bootstrap failed: 125: Domain does not support specified action' >&2; exit 125",
        );

        let installed = install_forge(&sandbox);

        let told = said(&installed);
        assert!(installed.status.success(), "{told}");
        assert!(sandbox.listening(), "Forge started without launchd");
        assert!(
            told.contains("isn't restarted if it stops unexpectedly"),
            "{told}"
        );
        assert!(told.contains("Domain does not support"), "{told}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn without_systemd_or_a_desktop_forge_starts_from_cron_and_uninstalling_removes_only_its_line()
    {
        let sandbox = Sandbox::without_forge(Listen::AnyPort);
        let backup = "0 3 * * * /usr/local/bin/backup\n";
        std::fs::write(sandbox.crontab(), backup).expect("give the user a crontab");

        let installed = sandbox.install_forge_here(None);

        let told = said(&installed);
        assert!(installed.status.success(), "{told}");
        assert!(
            told.contains("starts when this computer starts (cron)"),
            "{told}"
        );
        let table = std::fs::read_to_string(sandbox.crontab()).expect("read the crontab");
        let line = table
            .strip_prefix(backup)
            .expect("the user's own job stays first");
        assert!(line.starts_with("@reboot "), "{table}");
        assert!(
            line.contains(&format!("'{}' --log '", sandbox.installed_here().display())),
            "{table}"
        );
        assert!(
            line.contains(&format!(
                "XDG_DATA_HOME='{}'",
                sandbox.root.path().join("data").display()
            )),
            "Forge finds the same data after a restart: {table}"
        );

        let again = sandbox.install_forge_here(None);
        assert!(again.status.success(), "{}", said(&again));
        assert_eq!(
            std::fs::read_to_string(sandbox.crontab())
                .expect("read the crontab")
                .matches("@reboot")
                .count(),
            1,
            "installing twice starts Forge once"
        );

        let removed = sandbox.ae(&["uninstall", "forge", "--yes"]);
        assert!(removed.status.success(), "{}", said(&removed));
        assert_eq!(
            std::fs::read_to_string(sandbox.crontab()).expect("read the crontab"),
            backup
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_desktop_install_never_needs_access_to_cron_unless_ae_added_a_job() {
        let sandbox = Sandbox::without_forge(Listen::AnyPort);
        let calls = recording(
            &sandbox,
            "crontab",
            "echo 'Access to crontab denied by policy' >&2; exit 1",
        );

        let installed = sandbox.install_forge_here(Some("GNOME"));
        assert!(installed.status.success(), "{}", said(&installed));
        assert!(said(&installed).contains("starts when you log in to the desktop"));
        let removed = sandbox.ae(&["uninstall", "forge", "--yes"]);
        assert!(removed.status.success(), "{}", said(&removed));
        assert!(!calls.exists(), "neither operation needs the user's jobs");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn switching_from_cron_to_the_desktop_preserves_a_users_job_for_the_same_binary() {
        let sandbox = Sandbox::without_forge(Listen::AnyPort);
        let user_job = format!(
            "@reboot '{}' --log '/tmp/private.log' --listen 127.0.0.1:12345\n",
            sandbox.installed_here().display()
        );
        std::fs::write(sandbox.crontab(), &user_job).expect("write the user's Forge job");

        let installed = sandbox.install_forge_here(None);
        assert!(installed.status.success(), "{}", said(&installed));
        let table = std::fs::read_to_string(sandbox.crontab()).expect("read both jobs");
        assert!(
            table.contains(&user_job) && table.lines().count() == 2,
            "{table}"
        );

        let switched = sandbox.install_forge_here(Some("GNOME"));
        assert!(switched.status.success(), "{}", said(&switched));
        assert_eq!(
            std::fs::read_to_string(sandbox.crontab()).expect("read the user's job"),
            user_job
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_unsuccessful_cron_write_does_not_leave_a_job_to_remove() {
        let sandbox = Sandbox::without_forge(Listen::AnyPort);
        let calls = recording(
            &sandbox,
            "crontab",
            r#"case "$1" in
                -l) echo '0 1 * * * /bin/backup';;
                -) cat >/dev/null; echo 'Write denied' >&2; exit 1;;
            esac"#,
        );
        let installed = sandbox.install_forge_here(None);
        assert!(installed.status.success(), "{}", said(&installed));
        assert!(
            said(&installed).contains("Write denied"),
            "{}",
            said(&installed)
        );

        let removed = sandbox.ae(&["uninstall", "forge", "--yes"]);
        assert!(removed.status.success(), "{}", said(&removed));
        assert_eq!(
            std::fs::read_to_string(calls).expect("read crontab arguments"),
            "-l\n-\n"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_existing_matching_job_is_not_claimed_on_install() {
        let sandbox = Sandbox::without_forge(Listen::AnyPort);
        let installed = sandbox.install_forge_here(None);
        assert!(installed.status.success(), "{}", said(&installed));
        let job = std::fs::read_to_string(sandbox.crontab()).expect("read the startup job");
        let removed = sandbox.ae(&["uninstall", "forge", "--yes"]);
        assert!(removed.status.success(), "{}", said(&removed));

        std::fs::write(sandbox.crontab(), &job).expect("give the user a matching job");
        let reinstalled = sandbox.install_forge_here(None);
        assert!(reinstalled.status.success(), "{}", said(&reinstalled));
        let removed = sandbox.ae(&["uninstall", "forge", "--yes"]);
        assert!(removed.status.success(), "{}", said(&removed));
        assert_eq!(
            std::fs::read_to_string(sandbox.crontab()).expect("read the preserved job"),
            job
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_crontab_that_cannot_be_read_safely_is_never_replaced() {
        for failure in [
            "echo 'no crontab access is allowed' >&2; exit 1",
            "printf '0 3 * * * /opt/\\377\\n'",
        ] {
            let sandbox = Sandbox::without_forge(Listen::AnyPort);
            let calls = recording(&sandbox, "crontab", failure);
            let installed = sandbox.install_forge_here(None);
            assert!(installed.status.success(), "{}", said(&installed));
            assert!(
                said(&installed).contains("start it with `ae forge start` after a restart"),
                "{}",
                said(&installed)
            );
            assert_eq!(
                std::fs::read_to_string(calls).expect("read crontab arguments"),
                "-l\n"
            );
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn in_a_desktop_session_without_systemd_forge_starts_with_the_session_until_uninstalled() {
        let sandbox = Sandbox::without_forge(Listen::AnyPort);
        let entry = sandbox
            .root
            .path()
            .join("config/autostart/artisan-forge.desktop");

        let installed = sandbox.install_forge_here(Some("GNOME"));

        let told = said(&installed);
        assert!(installed.status.success(), "{told}");
        assert!(
            told.contains("starts when you log in to the desktop"),
            "{told}"
        );
        let text = std::fs::read_to_string(&entry).expect("read the startup entry");
        assert!(
            text.contains(&format!(
                "Exec=\"{}\" --log \"",
                sandbox.installed_here().display()
            )),
            "{text}"
        );
        assert!(
            !sandbox.crontab().exists(),
            "the session starts Forge alone"
        );

        let removed = sandbox.ae(&["uninstall", "forge", "--yes"]);
        assert!(removed.status.success(), "{}", said(&removed));
        assert!(!entry.exists(), "nothing starts the removed Forge");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn with_neither_systemd_a_desktop_nor_cron_the_install_says_forge_must_be_started_by_hand() {
        let sandbox = Sandbox::without_forge(Listen::AnyPort);
        std::fs::remove_file(sandbox.root.path().join("bin/crontab")).expect("remove crontab");
        let mut install = sandbox.command(&[
            "install",
            "--editor",
            "none",
            "--forge",
            "here",
            "--yes",
            "--from",
            &sandbox.stage_forge(&forge_binary()),
        ]);
        install.env("PATH", sandbox.root.path().join("bin"));

        let installed = install.output().expect("run ae");

        let told = said(&installed);
        assert!(installed.status.success(), "{told}");
        assert!(
            told.contains("start it with `ae forge start` after a restart"),
            "{told}"
        );
    }

    #[cfg(target_os = "linux")]
    fn user() -> String {
        String::from_utf8(
            Command::new("id")
                .arg("-un")
                .output()
                .expect("ask for the user's name")
                .stdout,
        )
        .expect("the user's name is text")
        .trim()
        .to_owned()
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_systemd_install_keeps_forge_running_without_a_login_and_undoes_only_what_it_turned_on() {
        for (lingering, turns_on) in [("no", true), ("yes", false)] {
            let sandbox = Sandbox::without_forge(Listen::AnyPort);
            script(&sandbox.root.path().join("bin/systemctl"), SYSTEMD);
            let calls = recording(
                &sandbox,
                "loginctl",
                &format!("if [ \"$1\" = show-user ]; then echo {lingering}; fi"),
            );

            let installed = sandbox.install_forge_here(None);

            let told = said(&installed);
            assert!(installed.status.success(), "{told}");
            assert!(
                told.contains("starts when this computer starts (systemd)"),
                "{told}"
            );
            let enabling = format!("--no-ask-password enable-linger {}\n", user());
            let asked = std::fs::read_to_string(&calls).expect("ae asked about lingering");
            assert_eq!(asked.contains(&enabling), turns_on, "{lingering}: {asked}");

            let removed = sandbox.ae(&["uninstall", "forge", "--yes"]);
            assert!(removed.status.success(), "{}", said(&removed));
            let disabling = format!("--no-ask-password disable-linger {}\n", user());
            let asked = std::fs::read_to_string(&calls).expect("ae asked about lingering");
            assert_eq!(asked.contains(&disabling), turns_on, "{lingering}: {asked}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_install_that_may_not_turn_lingering_on_still_succeeds_and_says_how_to() {
        let sandbox = Sandbox::without_forge(Listen::AnyPort);
        script(&sandbox.root.path().join("bin/systemctl"), SYSTEMD);
        let calls = recording(
            &sandbox,
            "loginctl",
            "case \"$1\" in show-user) echo no;; *) echo 'Interactive authentication required.' >&2; exit 1;; esac",
        );

        let installed = sandbox.install_forge_here(None);

        let told = said(&installed);
        assert!(installed.status.success(), "{told}");
        assert!(told.contains("starts at login (systemd)"), "{told}");
        assert!(
            told.contains(&format!("sudo loginctl enable-linger {}", user())),
            "{told}"
        );
        assert!(
            told.contains("Interactive authentication required."),
            "{told}"
        );

        let removed = sandbox.ae(&["uninstall", "forge", "--yes"]);
        assert!(removed.status.success(), "{}", said(&removed));
        assert!(
            !std::fs::read_to_string(&calls)
                .expect("ae asked about lingering")
                .contains("disable-linger"),
            "ae leaves lingering it never turned on alone"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_forge_installed_in_wsl_is_started_by_windows_at_sign_in_until_it_is_uninstalled() {
        let sandbox = Sandbox::without_forge(Listen::AnyPort);
        script(
            &sandbox.root.path().join("bin/powershell.exe"),
            "#!/bin/sh\necho True True True\n",
        );
        let registry = recording(
            &sandbox,
            "reg.exe",
            "if [ \"$1\" = query ]; then exit 0; fi",
        );
        let stage = sandbox.stage_forge(&forge_binary());

        let installed = sandbox
            .command(&[
                "install", "--editor", "none", "--forge", "here", "--yes", "--from", &stage,
            ])
            .env("WSL_DISTRO_NAME", "Ubuntu-24.04")
            .output()
            .expect("run ae");

        let told = said(&installed);
        assert!(installed.status.success(), "{told}");
        assert!(
            told.contains("starts when you sign in to Windows"),
            "{told}"
        );
        let run_key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
        assert_eq!(
            std::fs::read_to_string(&registry).expect("ae wrote the sign-in entry"),
            format!(
                "add {run_key} /v Artisan Forge (Ubuntu-24.04) /d conhost.exe --headless wsl.exe -d \"Ubuntu-24.04\" --exec sh -c \"cd && .local/bin/ae forge start; exec tail -f /dev/null\" /f\n"
            )
        );

        let removed = sandbox
            .command(&["uninstall", "forge", "--yes"])
            .env("WSL_DISTRO_NAME", "Ubuntu-24.04")
            .output()
            .expect("run ae");

        assert!(removed.status.success(), "{}", said(&removed));
        assert!(
            std::fs::read_to_string(&registry)
                .expect("ae removed the sign-in entry")
                .ends_with(&format!(
                    "delete {run_key} /v Artisan Forge (Ubuntu-24.04) /f\n"
                )),
            "the removed Forge is no longer started at sign-in"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn uninstalling_the_last_forge_closes_only_its_present_windows_and_wsl_rules() {
        use base64::Engine as _;

        let sandbox = Sandbox::new();
        recording(&sandbox, "reg.exe", "exit 0");
        recording(&sandbox, "wsl.exe", "exit 0");
        let powershell = recording(
            &sandbox,
            "powershell.exe",
            r#"case "$6" in
                Test-Path*) echo False ;;
                *Start-Process*) touch "$CLOSED" ;;
                *Get-NetFirewallRule*)
                    if [ -e "$CLOSED" ]; then echo False True False
                    elif echo "$6" | grep -q ArtisanForgeDirectPorts; then echo False True True
                    else echo True True False; fi ;;
                *) exit 1 ;;
            esac"#,
        );
        let removed = sandbox
            .command(&["uninstall", "forge", "--yes"])
            .env("WSL_DISTRO_NAME", "Ubuntu-24.04")
            .env("CLOSED", sandbox.root.path().join("closed"))
            .output()
            .expect("run ae");
        let told = said(&removed);
        assert!(removed.status.success(), "{told}");
        let calls = std::fs::read_to_string(powershell).expect("firewall calls");
        let mut scripts = calls
            .lines()
            .filter_map(|line| line.split_once("'-EncodedCommand','"))
            .map(|(_, payload)| {
                let encoded = payload.split_once('\'').expect("encoded PowerShell").0;
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(encoded)
                    .unwrap();
                let units = bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .copied()
                    .map(u16::from_le_bytes)
                    .collect::<Vec<_>>();
                String::from_utf16(&units).unwrap()
            });
        let removal = scripts.next().expect("ask for elevation once");
        assert!(scripts.next().is_none());
        let commands = removal
            .split("; ")
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(
            commands,
            std::collections::BTreeSet::from([
                "Remove-NetFirewallRule -Name 'ArtisanForgeDirect'",
                "Remove-NetFirewallHyperVRule -Name 'ArtisanForgeDirectPortsWsl'",
            ]),
            "{told}"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn uninstall_keeps_shared_rules_if_it_finds_windows_forge_or_cannot_rule_out_another_forge() {
        for (windows, sibling) in [("True", false), ("", false), ("False", true)] {
            let sandbox = Sandbox::new();
            recording(&sandbox, "reg.exe", "exit 0");
            recording(
                &sandbox,
                "wsl.exe",
                if sibling {
                    r#"if [ "$1" = --list ]; then printf 'D\000e\000b\000i\000a\000n\000'; else exit 5; fi"#
                } else {
                    "exit 0"
                },
            );
            let powershell = recording(
                &sandbox,
                "powershell.exe",
                r#"case "$6" in
                    Test-Path*) echo "$WINDOWS_FORGE" ;;
                    *Get-NetFirewallRule*) echo True True True ;;
                    *) exit 1 ;;
                esac"#,
            );
            let removed = sandbox
                .command(&["uninstall", "forge", "--yes"])
                .env("WSL_DISTRO_NAME", "Ubuntu-24.04")
                .env("WINDOWS_FORGE", windows)
                .output()
                .expect("run ae");
            let told = said(&removed);
            assert!(removed.status.success(), "{told}");
            assert!(told.contains("Kept the Windows firewall rules"), "{told}");
            if powershell.exists() {
                let calls = std::fs::read_to_string(powershell).expect("firewall calls");
                assert!(!calls.contains("Start-Process"), "{told}");
            }
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_wsl_install_that_cannot_reach_windows_says_so_and_falls_back_to_what_linux_offers() {
        let sandbox = Sandbox::without_forge(Listen::AnyPort);
        script(
            &sandbox.root.path().join("bin/powershell.exe"),
            "#!/bin/sh\necho True True True\n",
        );
        script(
            &sandbox.root.path().join("bin/reg.exe"),
            "#!/bin/sh\necho 'Exec format error' >&2\nexit 126\n",
        );
        let stage = sandbox.stage_forge(&forge_binary());

        let installed = sandbox
            .command(&[
                "install", "--editor", "none", "--forge", "here", "--yes", "--from", &stage,
            ])
            .env("WSL_DISTRO_NAME", "Ubuntu")
            .output()
            .expect("run ae");

        let told = said(&installed);
        assert!(installed.status.success(), "{told}");
        assert!(
            told.contains("Windows won't start Forge in Ubuntu when you sign in"),
            "{told}"
        );
        assert!(
            told.contains("starts when this computer starts (cron)"),
            "{told}"
        );
    }
}
