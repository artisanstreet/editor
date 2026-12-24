use artisan_api::desktop::shared::PhysicalKey;

const NONE: u16 = u16::MAX;
const MAC: [u16; 0x95 - 0x04] = [
    0, 11, 8, 2, 14, 3, 5, 4, 34, 38, 40, 37, 46, 45, 31, 35, 12, 15, 1, 17, 32, 9, 13, 7, 16, 6,
    18, 19, 20, 21, 23, 22, 26, 28, 25, 29, 36, 53, 51, 48, 49, 27, 24, 33, 30, 42, 42, 41, 39, 50,
    43, 47, 44, 57, 122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111, 105, 107, 113, 114,
    115, 116, 117, 119, 121, 124, 123, 125, 126, 71, 75, 67, 78, 69, 76, 83, 84, 85, 86, 87, 88,
    89, 91, 92, 82, 65, 10, 110, NONE, 81, 105, 107, 113, 106, 64, 79, 80, 90, NONE, NONE, NONE,
    NONE, NONE, NONE, NONE, NONE, NONE, NONE, NONE, NONE, NONE, NONE, NONE, 74, 72, 73, NONE, NONE,
    NONE, 95, NONE, 94, NONE, 93, NONE, NONE, NONE, NONE, NONE, NONE, 104, 102, NONE, NONE, NONE,
];

pub(super) fn mac(key: PhysicalKey) -> Option<u16> {
    MAC.get(usize::from(key.usage().checked_sub(4)?))
        .copied()
        .filter(|code| *code != NONE)
}

#[must_use]
pub fn physical(mac: u16) -> Option<PhysicalKey> {
    let index = MAC.iter().position(|code| *code == mac && *code != NONE)?;
    let usage = u16::try_from(index + 4).expect("invariant: the Mac key table fits in u16");
    Some(PhysicalKey::try_from(usage).expect("invariant: the Mac key table lists keyboard keys"))
}
