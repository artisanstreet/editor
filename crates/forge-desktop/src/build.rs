use std::{
    env,
    ffi::OsStr,
    fmt, io,
    path::{Path, PathBuf},
};

const CPP_RUNTIME: &str = "libstdc++.a";

enum BuildError {
    Headers(pkg_config::Error),
    CppRuntime(io::Error),
}

impl fmt::Debug for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Headers(error) => write!(f, "find headers: {error}"),
            Self::CppRuntime(error) => write!(f, "find {CPP_RUNTIME}: {error}"),
        }
    }
}

impl From<pkg_config::Error> for BuildError {
    fn from(error: pkg_config::Error) -> Self {
        Self::Headers(error)
    }
}

fn carry_cpp_runtime() -> io::Result<()> {
    let found = cc::Build::new()
        .cpp(true)
        .get_compiler()
        .to_command()
        .arg(format!("-print-file-name={CPP_RUNTIME}"))
        .output()?
        .stdout;
    let found = String::from_utf8(found)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let archive = Path::new(found.trim());
    if !archive.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "the C++ compiler has no static runtime",
        ));
    }
    let folder =
        PathBuf::from(env::var_os("OUT_DIR").expect("invariant: Cargo sets OUT_DIR")).join("cpp");
    std::fs::create_dir_all(&folder)?;
    std::fs::write(folder.join(CPP_RUNTIME), std::fs::read(archive)?)?;
    println!("cargo:rustc-link-search=native={}", folder.display());
    Ok(())
}

fn main() -> Result<(), BuildError> {
    if env::var_os("CARGO_CFG_TARGET_OS").as_deref() != Some(OsStr::new("linux")) {
        return Ok(());
    }
    let headers = pkg_config::Config::new()
        .cargo_metadata(false)
        .atleast_version("0.3.44")
        .probe("libpipewire-0.3")?;
    println!("cargo:rerun-if-changed=src/pipewire.h");
    println!("cargo:rerun-if-changed=src/wayland/stream.c");
    cc::Build::new()
        .file("src/wayland/stream.c")
        .includes(&headers.include_paths)
        .std("gnu11")
        .compile("desktop_stream");
    if env::var_os("CARGO_FEATURE_PORTAL").is_some() {
        println!("cargo:rerun-if-changed=src/shared/platform/linux/portal/screen.c");
        cc::Build::new()
            .file("src/shared/platform/linux/portal/screen.c")
            .includes(headers.include_paths)
            .std("gnu11")
            .compile("desktop_screen");
    }
    let offers = |feature| env::var_os(feature).is_some();
    let linux = Path::new("src/shared/platform/linux");
    if offers("CARGO_FEATURE_DRM") {
        let source = linux.join("drm/render.c");
        println!("cargo:rerun-if-changed={}", source.display());
        cc::Build::new()
            .file(source)
            .std("gnu11")
            .compile("desktop_render");
    }
    if offers("CARGO_FEATURE_VIDEO") {
        let headers = pkg_config::Config::new()
            .cargo_metadata(false)
            .atleast_version("1.10")
            .probe("libva")?;
        let source = linux.join("video/vaapi.c");
        println!("cargo:rerun-if-changed={}", source.display());
        cc::Build::new()
            .file(source)
            .includes(headers.include_paths)
            .std("gnu11")
            .compile("desktop_vaapi");
        carry_cpp_runtime().map_err(BuildError::CppRuntime)?;
    }
    println!("cargo:rustc-link-lib=dl");
    Ok(())
}
