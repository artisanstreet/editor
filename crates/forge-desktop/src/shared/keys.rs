use artisan_api::desktop::shared::PhysicalKey;

const MAIN: usize = 0x95 - 0x04;

#[cfg(any(test, all(feature = "platform", any(target_os = "linux", windows))))]
const EVDEV: [u16; MAIN] = [
    30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50, 49, 24, 25, 16, 19, 31, 20, 22, 47, 17, 45,
    21, 44, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 28, 1, 14, 15, 57, 12, 13, 26, 27, 43, 43, 39, 40, 41,
    51, 52, 53, 58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 87, 88, 99, 70, 119, 110, 102, 104,
    111, 107, 109, 106, 105, 108, 103, 69, 98, 55, 74, 78, 96, 79, 80, 81, 75, 76, 77, 71, 72, 73,
    82, 83, 86, 127, 116, 117, 183, 184, 185, 186, 187, 188, 189, 190, 191, 192, 193, 194, 134,
    138, 130, 132, 128, 129, 131, 137, 133, 135, 136, 113, 115, 114, 0, 0, 0, 121, 0, 89, 93, 124,
    92, 94, 95, 0, 0, 0, 122, 123, 90, 91, 85,
];
#[cfg(any(test, all(feature = "platform", any(target_os = "linux", windows))))]
const EVDEV_MODIFIERS: [u16; 8] = [29, 42, 56, 125, 97, 54, 100, 126];

const NONE: u16 = u16::MAX;
const MAC: [u16; MAIN] = [
    0, 11, 8, 2, 14, 3, 5, 4, 34, 38, 40, 37, 46, 45, 31, 35, 12, 15, 1, 17, 32, 9, 13, 7, 16, 6,
    18, 19, 20, 21, 23, 22, 26, 28, 25, 29, 36, 53, 51, 48, 49, 27, 24, 33, 30, 42, 42, 41, 39, 50,
    43, 47, 44, 57, 122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111, 105, 107, 113, 114,
    115, 116, 117, 119, 121, 124, 123, 125, 126, 71, 75, 67, 78, 69, 76, 83, 84, 85, 86, 87, 88,
    89, 91, 92, 82, 65, 10, 110, NONE, 81, 105, 107, 113, 106, 64, 79, 80, 90, NONE, NONE, NONE,
    NONE, NONE, NONE, NONE, NONE, NONE, NONE, NONE, NONE, NONE, NONE, NONE, 74, 72, 73, NONE, NONE,
    NONE, 95, NONE, 94, NONE, 93, NONE, NONE, NONE, NONE, NONE, NONE, 104, 102, NONE, NONE, NONE,
];
const MAC_MODIFIERS: [u16; 8] = [59, 56, 58, 55, 62, 60, 61, 54];

fn look_up(key: PhysicalKey, main: &[u16], modifiers: &[u16]) -> Option<u16> {
    match key.usage() {
        usage @ 0xe0..=0xe7 => modifiers.get(usize::from(usage - 0xe0)),
        usage => main.get(usize::from(usage.checked_sub(4)?)),
    }
    .copied()
}

#[cfg(any(test, all(feature = "platform", any(target_os = "linux", windows))))]
pub(super) fn evdev(key: PhysicalKey) -> Option<u16> {
    look_up(key, &EVDEV, &EVDEV_MODIFIERS).filter(|code| *code != 0)
}

pub(super) fn mac(key: PhysicalKey) -> Option<u16> {
    look_up(key, &MAC, &MAC_MODIFIERS).filter(|code| *code != NONE)
}

pub(super) fn from_mac(code: u16) -> Option<PhysicalKey> {
    (0x04..=0xe7)
        .flat_map(PhysicalKey::try_from)
        .find(|key| mac(*key) == Some(code))
}

#[cfg(any(test, all(feature = "platform", windows)))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ScanCode {
    pub(super) code: u16,
    pub(super) extended: bool,
}

#[cfg(any(test, all(feature = "platform", windows)))]
pub(super) fn scan_code(key: PhysicalKey) -> Option<ScanCode> {
    let (code, extended) = match evdev(key)? {
        69 => (0x45, true),
        code @ (1..=83 | 86..=88) => (code, false),
        89 => (0x73, false),
        90 => (0x78, false),
        91 => (0x77, false),
        92 => (0x79, false),
        93 => (0x70, false),
        94 => (0x7b, false),
        96 => (0x1c, true),
        97 => (0x1d, true),
        98 => (0x35, true),
        99 => (0x37, true),
        100 => (0x38, true),
        102 => (0x47, true),
        103 => (0x48, true),
        104 => (0x49, true),
        105 => (0x4b, true),
        106 => (0x4d, true),
        107 => (0x4f, true),
        108 => (0x50, true),
        109 => (0x51, true),
        110 => (0x52, true),
        111 => (0x53, true),
        113 => (0x20, true),
        114 => (0x2e, true),
        115 => (0x30, true),
        116 => (0x5e, true),
        117 => (0x59, false),
        119 => (0x45, false),
        121 => (0x7e, false),
        122 => (0x72, false),
        123 => (0x71, false),
        124 => (0x7d, false),
        125 => (0x5b, true),
        126 => (0x5c, true),
        127 => (0x5d, true),
        code @ 183..=193 => (code - 183 + 0x64, false),
        194 => (0x76, false),
        _ => return None,
    };
    Some(ScanCode { code, extended })
}

#[cfg(test)]
#[path = "../../tests/shared/keys.rs"]
mod tests;
