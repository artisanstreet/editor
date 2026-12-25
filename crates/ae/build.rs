use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    artisan_payload::embed("ARTISAN_FORGE_PAYLOAD", "forge.gz")?;
    artisan_payload::embed("ARTISAN_DESKTOP_PAYLOAD", "desktop.gz")?;
    let root = PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR")
            .expect("invariant: cargo sets CARGO_MANIFEST_DIR for every build script"),
    )
    .join("../..");
    let files =
        |names: &[&str]| -> Vec<PathBuf> { names.iter().map(|name| root.join(name)).collect() };
    artisan_payload::embed_notices(
        "forge-notices.gz",
        &root,
        &files(&[
            "LICENSE.md",
            "notices/forge.txt",
            "notices/aws-lc-LICENSE.txt",
            "notices/fff-MIT.txt",
        ]),
    )?;
    artisan_payload::embed_notices(
        "ae-notices.gz",
        &root,
        &files(&[
            "LICENSE.md",
            "notices/ae.txt",
            "notices/forge.txt",
            "notices/aws-lc-LICENSE.txt",
            "notices/fff-MIT.txt",
            "notices/desktop.txt",
            "notices/computer.txt",
            "notices/cua-MIT.txt",
            "notices/cua-driver-THIRD-PARTY.md",
        ]),
    )?;
    build_info::emit();
    Ok(())
}
