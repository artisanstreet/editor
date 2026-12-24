const HEADER: [u8; 8] = [0, 255, 255, 255, 255, 255, 255, 0];
const DESCRIPTORS: [usize; 4] = [54, 72, 90, 108];
const NAME: u8 = 0xfc;

pub(super) fn monitor_name(edid: &[u8]) -> Option<String> {
    if !edid.starts_with(&HEADER) {
        return None;
    }
    DESCRIPTORS.iter().find_map(|start| {
        let descriptor = edid.get(*start..start + 18)?;
        if !descriptor.starts_with(&[0, 0, 0, NAME]) {
            return None;
        }
        let text: String = descriptor
            .get(5..)?
            .iter()
            .take_while(|byte| **byte != b'\n')
            .filter(|byte| byte.is_ascii_graphic() || **byte == b' ')
            .map(|byte| char::from(*byte))
            .collect();
        let text = text.trim();
        (!text.is_empty()).then(|| text.to_owned())
    })
}

pub(super) fn serial(edid: &[u8]) -> Option<String> {
    if !edid.starts_with(&HEADER) {
        return None;
    }
    let identity = edid.get(8..18)?;
    Some(identity.iter().fold(String::new(), |mut text, byte| {
        use std::fmt::Write as _;
        write!(text, "{byte:02x}").expect("invariant: writing to a string succeeds");
        text
    }))
}

#[cfg(test)]
#[path = "../../../../tests/platform/linux/device/edid.rs"]
mod tests;
