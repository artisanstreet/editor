use std::{
    env,
    error::Error,
    path::{Path, PathBuf},
    process::Command,
};

const WINDOWS_MAIN_STACK_BYTES: u32 = 16 * 1024 * 1024;

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-env-changed=EDITOR_COMMIT");
    let commit = env::var("EDITOR_COMMIT")
        .ok()
        .filter(|commit| !commit.is_empty())
        .or_else(|| {
            watch_git_head();
            git(&["rev-parse", "--short=10", "HEAD"])
        })
        .unwrap_or_default();
    println!("cargo:rustc-env=EDITOR_COMMIT={commit}");
    println!(
        "cargo:rustc-env=EDITOR_TARGET={}",
        env::var("TARGET").unwrap_or_default()
    );
    embed_notices()?;
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resources()?;
        reserve_main_stack();
    }
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("ios")
        && env::var("CARGO_CFG_TARGET_ABI").as_deref() == Ok("sim")
    {
        embed_simulator_entitlements()?;
    }
    Ok(())
}

fn reserve_main_stack() {
    let option = if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        "/STACK:"
    } else {
        "-Wl,--stack,"
    };
    println!("cargo:rustc-link-arg-bins={option}{WINDOWS_MAIN_STACK_BYTES}");
}

fn embed_simulator_entitlements() -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-env-changed=EDITOR_IOS_ENTITLEMENTS");
    let entitlements = env::var_os("EDITOR_IOS_ENTITLEMENTS").map_or_else(
        || {
            env::var("CARGO_MANIFEST_DIR")
                .map(|manifest| PathBuf::from(manifest).join("ios/Editor.entitlements"))
        },
        |path| Ok(PathBuf::from(path)),
    )?;
    let encoded = PathBuf::from(env::var("OUT_DIR")?).join("entitlements.der");
    println!("cargo:rerun-if-changed={}", entitlements.display());
    let status = Command::new("xcrun")
        .args(["derq", "query", "--raw", "-f", "xml", "-i"])
        .arg(&entitlements)
        .arg("-o")
        .arg(&encoded)
        .status()?;
    if !status.success() {
        return Err(format!("encode the simulator entitlements: {status}").into());
    }
    for (section, contents) in [
        ("__entitlements", entitlements.as_path()),
        ("__ents_der", encoded.as_path()),
    ] {
        println!(
            "cargo:rustc-link-arg-bins=-Wl,-sectcreate,__TEXT,{section},{}",
            contents.display()
        );
    }
    Ok(())
}

fn embed_notices() -> Result<(), Box<dyn Error>> {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR")?).join("../..");
    let licenses = root.join("crates/editor-assets/licenses");
    println!("cargo:rerun-if-changed={}", licenses.display());
    let mut files = vec![root.join("LICENSE.md")];
    let mut bundled: Vec<PathBuf> = std::fs::read_dir(&licenses)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<_, _>>()?;
    bundled.sort();
    files.extend(bundled);
    files.extend(
        [
            "vendor/mermaid-rs-renderer/LICENSE",
            "notices/editor.txt",
            "notices/ae.txt",
            "notices/forge.txt",
            "notices/desktop.txt",
            "notices/computer.txt",
            "notices/cua-MIT.txt",
            "notices/cua-driver-THIRD-PARTY.md",
            "notices/aws-lc-LICENSE.txt",
            "notices/fff-MIT.txt",
            "notices/ffmpeg-LGPL-2.1.txt",
            "notices/dav1d-BSD.txt",
        ]
        .map(|file| root.join(file)),
    );
    let notices = artisan_payload::embed_notices("notices.gz", &root, &files)?;
    artisan_payload::licences::embed("licences.rs", &notices)?;
    Ok(())
}

fn git(arguments: &[&str]) -> Option<String> {
    let output = Command::new("git").args(arguments).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn watch_git_head() {
    for metadata in ["HEAD", "packed-refs"] {
        watch_git_path(metadata);
    }
    if let Some(reference) = git(&["symbolic-ref", "-q", "HEAD"]) {
        watch_git_path(&reference);
    }
}

fn watch_git_path(name: &str) {
    if let Some(path) = git(&["rev-parse", "--git-path", name]) {
        println!("cargo:rerun-if-changed={path}");
    }
}

fn resource_script(icon: &Path, manifest: &Path) -> String {
    let path = icon.display().to_string().replace('\\', "/");
    let manifest = manifest.display().to_string().replace('\\', "/");
    let version = env!("CARGO_PKG_VERSION");
    let numeric = [
        env!("CARGO_PKG_VERSION_MAJOR"),
        env!("CARGO_PKG_VERSION_MINOR"),
        env!("CARGO_PKG_VERSION_PATCH"),
        "0",
    ]
    .join(",");
    format!(
        "1 ICON \"{path}\"\n\
         1 24 \"{manifest}\"\n\
         1 VERSIONINFO\n\
         FILEVERSION {numeric}\n\
         PRODUCTVERSION {numeric}\n\
         BEGIN\n\
         BLOCK \"StringFileInfo\"\n\
         BEGIN\n\
         BLOCK \"040904B0\"\n\
         BEGIN\n\
         VALUE \"CompanyName\", \"Artisan Street\"\n\
         VALUE \"FileDescription\", \"Artisan Editor\"\n\
         VALUE \"FileVersion\", \"{version}\"\n\
         VALUE \"OriginalFilename\", \"Artisan Editor.exe\"\n\
         VALUE \"ProductName\", \"Artisan Editor\"\n\
         VALUE \"ProductVersion\", \"{version}\"\n\
         END\n\
         END\n\
         BLOCK \"VarFileInfo\"\n\
         BEGIN\n\
         VALUE \"Translation\", 0x409, 1200\n\
         END\n\
         END\n"
    )
}

fn embed_resources() -> Result<(), Box<dyn Error>> {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR")?);
    let icon = manifest.join("../editor-assets/app/artisan-editor.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    let application = manifest.join("../editor-assets/app/artisan-editor.manifest");
    println!("cargo:rerun-if-changed={}", application.display());
    println!("cargo:rerun-if-env-changed=TARGET_WINDRES");
    println!("cargo:rerun-if-env-changed=TARGET_CC");
    let out = PathBuf::from(env::var("OUT_DIR")?);
    let script = out.join("resources.rc");
    std::fs::write(&script, resource_script(&icon, &application))?;
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        embed_resource::compile(&script, embed_resource::NONE).manifest_required()?;
        return Ok(());
    }
    let object = out.join("resources.o");
    let windres =
        env::var("TARGET_WINDRES").unwrap_or_else(|_| "x86_64-w64-mingw32-windres".to_owned());
    let preprocessor = env::var("TARGET_CC").unwrap_or_else(|_| "x86_64-w64-mingw32-cc".to_owned());
    let status = Command::new(&windres)
        .arg(format!("--preprocessor={preprocessor}"))
        .args(["--preprocessor-arg=-E", "--preprocessor-arg=-xc"])
        .arg("--preprocessor-arg=-DRC_INVOKED")
        .arg(&script)
        .args(["-O", "coff", "-o"])
        .arg(&object)
        .status()?;
    if !status.success() {
        return Err(format!("{windres} failed on {}", script.display()).into());
    }
    println!("cargo:rustc-link-arg-bins={}", object.display());
    Ok(())
}
