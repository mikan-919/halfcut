use std::env;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=exports.def");
    println!("cargo:rerun-if-changed=exports_x86.def");
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "windows" {
        let manifest_dir =
            PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
        let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
        let target_arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
        let def_file = if target_env == "msvc" && target_arch == "x86" {
            "exports_x86.def"
        } else {
            "exports.def"
        };
        let def_path = manifest_dir.join(def_file);
        if target_env == "msvc" {
            println!("cargo:rustc-cdylib-link-arg=/DEF:{}", def_path.display());
        } else {
            println!("cargo:rustc-cdylib-link-arg={}", def_path.display());
        }
    }
}
