use super::*;
use test_support::{audio::wav, editor::forge::png};

fn pictures(images: &[(u8, Vec<u8>)]) -> Vec<u8> {
    let mut frames = Vec::new();
    for (kind, bytes) in images {
        let mut picture = b"\0image/png\0".to_vec();
        picture.extend([*kind, 0]);
        picture.extend(bytes);
        frames.extend(b"APIC");
        frames.extend(u32::try_from(picture.len()).unwrap().to_be_bytes());
        frames.extend([0, 0]);
        frames.extend(picture);
    }
    let mut tag = b"ID3\x03\0\0".to_vec();
    for shift in [21, 14, 7, 0] {
        tag.push(u8::try_from((frames.len() >> shift) & 127).unwrap());
    }
    tag.extend(frames);
    tag
}

#[test]
fn the_front_cover_is_used_even_when_another_image_precedes_it() {
    let mut file = pictures(&[(4, png(50)), (3, png(200))]);
    file.extend(wav(1, 8_000, &[0; 8_000]));
    let metadata = read(file.into()).unwrap();
    assert_eq!(metadata.duration, Some(Duration::from_secs(1)));
    assert_eq!(
        metadata.artwork.unwrap().pixel_at(0, 0),
        Some([200, 200, 200, 255])
    );
}

#[test]
fn a_wav_can_carry_art_after_the_samples_and_an_odd_sized_chunk() {
    let mut file = wav(1, 8_000, &[0; 4_000]);
    file.extend(b"JUNK\x01\0\0\0X\0id3 ");
    let tag = pictures(&[(3, b"broken".to_vec()), (0, png(70))]);
    file.extend(u32::try_from(tag.len()).unwrap().to_le_bytes());
    file.extend(tag);
    if !file.len().is_multiple_of(2) {
        file.push(0);
    }
    let size = u32::try_from(file.len() - 8).unwrap();
    file[4..8].copy_from_slice(&size.to_le_bytes());
    let metadata = read(file.into()).unwrap();
    assert_eq!(metadata.duration, Some(Duration::from_millis(500)));
    assert_eq!(
        metadata.artwork.unwrap().pixel_at(0, 0),
        Some([70, 70, 70, 255])
    );
}

#[test]
fn a_damaged_picture_leaves_the_track_seekable() {
    let mut file = pictures(&[(3, b"not a picture".to_vec())]);
    file.extend(wav(1, 8_000, &[0; 8_000]));
    let metadata = read(file.into()).unwrap();
    assert_eq!(metadata.duration, Some(Duration::from_secs(1)));
    assert!(metadata.artwork.is_none());
}

#[test]
fn a_large_embedded_tag_keeps_its_front_cover_and_duration() {
    let mut file = wav(1, 8_000, &[0; 4_000]);
    let tag = pictures(&[(4, vec![0; 8 * 1024 * 1024]), (3, png(139))]);
    file.extend(b"id3 ");
    file.extend(u32::try_from(tag.len()).unwrap().to_le_bytes());
    file.extend(tag);
    if !file.len().is_multiple_of(2) {
        file.push(0);
    }
    let size = u32::try_from(file.len() - 8).unwrap();
    file[4..8].copy_from_slice(&size.to_le_bytes());
    let metadata = read(file.into()).unwrap();
    assert_eq!(metadata.duration, Some(Duration::from_millis(500)));
    assert_eq!(
        metadata.artwork.unwrap().pixel_at(0, 0),
        Some([139, 139, 139, 255])
    );
}
