// Puts assets/icon.res (the zed logo) into zed.exe. The MSVC linker takes .res files directly.
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.res");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if os == "windows" && env == "msvc" {
        let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        println!("cargo:rustc-link-arg-bins={dir}/assets/icon.res");
    }
}
