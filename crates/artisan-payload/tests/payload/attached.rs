use super::*;

fn carrier(program: &[u8], ae: &[u8], linux_ae: &[u8]) -> Vec<u8> {
    let mut bytes = [program, ae, linux_ae].concat();
    bytes.extend(u64::try_from(ae.len()).unwrap().to_le_bytes());
    bytes.extend(u64::try_from(linux_ae.len()).unwrap().to_le_bytes());
    bytes.extend(MARK);
    bytes
}

#[test]
fn programs_attached_after_the_build_are_written_back_and_runnable() {
    let folder = tempfile::tempdir().unwrap();
    let editor = folder.path().join("editor");
    let written = folder.path().join("written");
    let ae = crate::pack(b"the ae program").unwrap();
    let linux_ae = crate::pack(b"the Linux ae program").unwrap();

    std::fs::write(&editor, carrier(b"the editor", &ae, &linux_ae)).unwrap();
    let attached = read(&editor).unwrap().unwrap();
    attached.ae.write_program(&written).unwrap();
    assert_eq!(std::fs::read(&written).unwrap(), b"the ae program");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&written).unwrap().permissions().mode();
        assert_eq!(mode & 0o111, 0o111);
    }
    attached.linux_ae.unwrap().write_program(&written).unwrap();
    assert_eq!(std::fs::read(&written).unwrap(), b"the Linux ae program");

    std::fs::write(&editor, carrier(b"", &ae, b"")).unwrap();
    assert_eq!(read(&editor).unwrap().unwrap().linux_ae, None);
}

#[test]
fn a_program_without_an_attachment_carries_nothing_and_a_cut_one_is_refused() {
    let folder = tempfile::tempdir().unwrap();
    let editor = folder.path().join("editor");
    assert_eq!(read(&editor).unwrap(), None);
    for bytes in [&b"short"[..], &[7; 4096][..]] {
        std::fs::write(&editor, bytes).unwrap();
        assert_eq!(read(&editor).unwrap(), None);
    }
    let whole = carrier(b"", &[1; 600], &[2; 400]);
    std::fs::write(&editor, &whole[1..]).unwrap();
    assert!(matches!(
        read(&editor),
        Err(ReadAttachedError::Truncated {
            ae: 600,
            linux_ae: 400,
            ..
        })
    ));
}
