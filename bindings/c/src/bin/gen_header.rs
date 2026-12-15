//! Standalone header generator and drift checker for `bindings/c/include/qasmkit.h`.
//!
//! Usage:
//! - `cargo run --locked -p qasmkit-c --features gen-header --bin qasmkit-gen-header -- --write`
//! - `cargo run --locked -p qasmkit-c --features gen-header --bin qasmkit-gen-header -- --check`

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let mode = match args.as_slice() {
        [flag] if flag == "--write" => Mode::Write,
        [flag] if flag == "--check" => Mode::Check,
        _ => {
            eprintln!("Usage: qasmkit-gen-header [--write | --check]");
            return ExitCode::from(2);
        }
    };

    let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let config_path = crate_dir.join("cbindgen.toml");
    let header_path = crate_dir.join("include").join("qasmkit.h");

    let config = match cbindgen::Config::from_file(&config_path) {
        Ok(cfg) => cfg,
        Err(err) => {
            eprintln!(
                "Failed to load cbindgen config {}: {err}",
                config_path.display()
            );
            return ExitCode::FAILURE;
        }
    };

    let bindings = match cbindgen::Builder::new()
        .with_crate(&crate_dir)
        .with_config(config)
        .generate()
    {
        Ok(b) => b,
        Err(err) => {
            eprintln!("cbindgen failed to generate header: {err}");
            return ExitCode::FAILURE;
        }
    };

    let mut generated = Vec::new();
    bindings.write(&mut generated);

    match mode {
        Mode::Write => {
            if let Some(parent) = header_path.parent()
                && let Err(err) = fs::create_dir_all(parent)
            {
                eprintln!("Failed to create {}: {err}", parent.display());
                return ExitCode::FAILURE;
            }
            if let Err(err) = fs::write(&header_path, &generated) {
                eprintln!("Failed to write {}: {err}", header_path.display());
                return ExitCode::FAILURE;
            }
            println!("Wrote {}", header_path.display());
            ExitCode::SUCCESS
        }
        Mode::Check => {
            let existing = match fs::read(&header_path) {
                Ok(bytes) => bytes,
                Err(err) => {
                    eprintln!(
                        "Failed to read {} for drift check: {err}",
                        header_path.display()
                    );
                    return ExitCode::FAILURE;
                }
            };
            if existing == generated {
                println!("Header {} is up to date.", header_path.display());
                ExitCode::SUCCESS
            } else {
                eprintln!(
                    "Header drift detected in {}! Run `cargo run --locked -p qasmkit-c --features gen-header --bin qasmkit-gen-header -- --write`.",
                    header_path.display()
                );
                ExitCode::FAILURE
            }
        }
    }
}

enum Mode {
    Write,
    Check,
}
