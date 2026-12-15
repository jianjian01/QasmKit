use std::env;
use std::path::PathBuf;

fn main() {
    let manifest_dir =
        PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set by Cargo"));
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();

    println!("cargo:rerun-if-changed=exports.mac");
    println!("cargo:rerun-if-changed=exports.map");

    match target_os.as_str() {
        "macos" => {
            let exports = manifest_dir.join("exports.mac");
            println!("cargo:rustc-cdylib-link-arg=-Wl,-install_name,@rpath/libqasmkit_c.dylib");
            println!(
                "cargo:rustc-cdylib-link-arg=-Wl,-exported_symbols_list,{}",
                exports.display()
            );
        }
        "linux" => {
            let exports = manifest_dir.join("exports.map");
            println!(
                "cargo:rustc-cdylib-link-arg=-Wl,--version-script={}",
                exports.display()
            );
        }
        _ => {}
    }
}
