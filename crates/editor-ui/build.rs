use std::{collections::BTreeMap, env, fmt::Write as _, fs, path::PathBuf};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Tokens {
    colors: BTreeMap<String, [[f32; 4]; 2]>,
    shadows: BTreeMap<String, Vec<[f32; 5]>>,
    horizon: Vec<(f32, u8, u8, u8)>,
    pixels: BTreeMap<String, f32>,
    text: BTreeMap<String, (f32, f32, u16)>,
}

fn constant(key: &str) -> String {
    assert!(
        key.bytes().all(|c| c.is_ascii_lowercase() || c == b'-'),
        "invariant: {key} is a kebab-case design token"
    );
    key.replace('-', "_").to_ascii_uppercase()
}

fn visibility(key: &str) -> &'static str {
    if key.starts_with("button-") {
        "pub(crate)"
    } else {
        "pub"
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    artisan_payload::embed("ARTISAN_FFMPEG_PAYLOAD", "ffmpeg.gz")?;
    artisan_payload::embed("ARTISAN_FFPROBE_PAYLOAD", "ffprobe.gz")?;
    let tokens: Tokens = serde_json::from_str(include_str!("src/ui/carved/tokens.json"))?;
    let mut source = String::new();
    for (key, colors) in tokens.colors {
        let [light, dark] =
            colors.map(|[l, c, h, a]| format!("Oklch::new({l:?}, {c:?}, {h:?}).with_alpha({a:?})"));
        writeln!(
            source,
            "pub(crate) const {}: [Oklch; 2] = [{light}, {dark}];",
            constant(&key)
        )?;
    }
    for (key, layers) in tokens.shadows {
        writeln!(
            source,
            "pub(crate) const {}: &[[f32; 5]] = &{layers:?};",
            constant(&key)
        )?;
    }
    writeln!(
        source,
        "pub(crate) const HORIZON: &[(f32, u8, u8, u8)] = &{:?};",
        tokens.horizon
    )?;
    for (key, pixels) in tokens.pixels {
        writeln!(
            source,
            "{} const {}: f32 = {pixels:?};",
            visibility(&key),
            constant(&key)
        )?;
    }
    for (key, (size, line, weight)) in tokens.text {
        writeln!(
            source,
            "{} const {}: Type = Type::sans({size:?}, {line:?}, {weight});",
            visibility(&key),
            constant(&key)
        )?;
    }
    let output = PathBuf::from(env::var_os("OUT_DIR").expect("invariant: cargo sets OUT_DIR"));
    fs::write(output.join("carved.rs"), source)?;
    aqua_shader_build::compile_dir("src/ui/attachment_tile")?;
    Ok(())
}
