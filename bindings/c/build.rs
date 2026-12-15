use std::env;
use std::path::PathBuf;

fn main() {
    let manifest_dir =
        PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set by Cargo"));
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();

    println!("cargo:rerun-if-changed=exports.mac");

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
            // rustc already emits an anonymous version script for Linux cdylibs
            // that exports only `#[no_mangle] pub extern "C"` symbols (`qk_*`)
            // and hides internal Rust symbols. Passing a second named
            // `--version-script` conflicts with GNU ld and is overridden by
            // rustc's exact-match anonymous script under rust-lld.
            println!("cargo:rustc-cdylib-link-arg=-Wl,-soname,libqasmkit_c.so");
        }
        _ => {}
    }
}
