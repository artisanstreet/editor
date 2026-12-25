use super::input::{NAMES, uinput::decode};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fs::{Mode, OFlags, open},
};
use std::{
    collections::BTreeMap,
    os::fd::OwnedFd,
    path::{Path, PathBuf},
    sync::{Condvar, Mutex, MutexGuard, Once},
    time::Duration,
};

const RESCAN: Timespec = Timespec {
    tv_sec: 2,
    tv_nsec: 0,
};
const REST: Duration = Duration::from_millis(100);
const LETTER_Q: u16 = 16;
const LEFT_BUTTON: u16 = 0x110;
const TOOL_PEN: u16 = 0x140;
const TOUCH: u16 = 0x14a;
const MEANINGFUL: [u16; 3] = [1, 2, 3];

static TOUCHES: Mutex<u64> = Mutex::new(0);
static TOUCHED: Condvar = Condvar::new();

pub(super) fn supports(capabilities: &str, code: u16) -> bool {
    let (word, bit) = (usize::from(code / 64), code % 64);
    capabilities
        .split_whitespace()
        .rev()
        .nth(word)
        .and_then(|word| u64::from_str_radix(word, 16).ok())
        .is_some_and(|word| word >> bit & 1 == 1)
}

fn operated_by_a_person(name: &str, keys: &str) -> bool {
    !NAMES.contains(&name.trim())
        && [LETTER_Q, LEFT_BUTTON, TOOL_PEN, TOUCH]
            .iter()
            .any(|code| supports(keys, *code))
}

fn watched() -> Result<Vec<PathBuf>, std::io::Error> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir("/sys/class/input")? {
        let entry = entry?;
        let node = entry.file_name();
        if !node.as_encoded_bytes().starts_with(b"event") {
            continue;
        }
        let about = entry.path().join("device");
        let read = |file: &str| std::fs::read_to_string(about.join(file));
        match read("name").and_then(|name| Ok((name, read("capabilities/key")?))) {
            Ok((name, keys)) if operated_by_a_person(&name, &keys) => {
                found.push(Path::new("/dev/input").join(node));
            }
            Ok(_) => {}
            Err(error) => tracing::debug!(?node, %error, "an input device left"),
        }
    }
    Ok(found)
}

fn moved(device: &OwnedFd) -> Result<bool, rustix::io::Errno> {
    let mut bytes = [0; 24 * 64];
    let length = rustix::io::retry_on_intr(|| rustix::io::read(device, &mut bytes))?;
    Ok(decode(&bytes[..length])
        .iter()
        .any(|event| MEANINGFUL.contains(&event.kind)))
}

fn rescan(devices: &mut BTreeMap<PathBuf, OwnedFd>) {
    let paths = match watched() {
        Ok(paths) => paths,
        Err(error) => {
            tracing::warn!(%error, "list the input devices");
            return;
        }
    };
    devices.retain(|path, _| paths.contains(path));
    for path in paths {
        if devices.contains_key(&path) {
            continue;
        }
        let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK;
        match open(&path, flags, Mode::empty()) {
            Ok(device) => {
                devices.insert(path, device);
            }
            Err(error) => tracing::warn!(?path, %error, "follow an input device"),
        }
    }
}

fn follow() -> ! {
    let mut devices = BTreeMap::new();
    loop {
        rescan(&mut devices);
        let ready: Vec<PathBuf> = {
            let mut polled: Vec<_> = devices
                .values()
                .map(|device| PollFd::new(device, PollFlags::IN))
                .collect();
            if let Err(error) = poll(&mut polled, Some(&RESCAN))
                && error != rustix::io::Errno::INTR
            {
                tracing::warn!(%error, "wait for input devices");
                std::thread::sleep(REST);
            }
            devices
                .keys()
                .zip(&polled)
                .filter(|(_, polled)| !polled.revents().is_empty())
                .map(|(path, _)| path.clone())
                .collect()
        };
        for path in ready {
            let Some(device) = devices.get(&path) else {
                continue;
            };
            match moved(device) {
                Ok(true) => {
                    *count() += 1;
                    TOUCHED.notify_all();
                }
                Ok(false) | Err(rustix::io::Errno::AGAIN) => {}
                Err(error) => {
                    tracing::debug!(?path, %error, "an input device left");
                    devices.remove(&path);
                }
            }
        }
        std::thread::sleep(REST);
    }
}

fn count() -> MutexGuard<'static, u64> {
    TOUCHES
        .lock()
        .expect("invariant: counting touches does not panic")
}

pub(super) fn touches() -> u64 {
    static FOLLOWING: Once = Once::new();
    FOLLOWING.call_once(|| {
        std::thread::spawn(follow);
    });
    *count()
}

pub(super) fn touches_beyond(known: u64, patience: Duration) -> u64 {
    if touches() > known {
        return touches();
    }
    let (count, _) = TOUCHED
        .wait_timeout_while(count(), patience, |count| *count <= known)
        .expect("invariant: counting touches does not panic");
    *count
}

#[cfg(test)]
#[path = "../../../../tests/platform/linux/device/touch.rs"]
mod tests;
