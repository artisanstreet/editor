fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu")
    {
        for library in ["stdc++", "gcc_eh", "winpthread"] {
            println!("cargo:rustc-link-lib=static:-bundle={library}");
        }
    }
}
