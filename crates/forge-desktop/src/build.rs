use std::{env, ffi::OsStr};

fn main() -> Result<(), pkg_config::Error> {
    if env::var_os("CARGO_CFG_TARGET_OS").as_deref() != Some(OsStr::new("linux")) {
        return Ok(());
    }
    let headers = pkg_config::Config::new()
        .cargo_metadata(false)
        .atleast_version("0.3.44")
        .probe("libpipewire-0.3")?;
    println!("cargo:rerun-if-changed=src/wayland/stream.c");
    cc::Build::new()
        .file("src/wayland/stream.c")
        .includes(headers.include_paths)
        .std("gnu11")
        .compile("desktop_stream");
    println!("cargo:rustc-link-lib=dl");
    Ok(())
}
