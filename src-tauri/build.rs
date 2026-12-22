use std::env;
use std::time::{SystemTime, UNIX_EPOCH};

fn main() {
    // One identifier for both architectures, Help, and the diagnostics export.
    // It is build metadata, never a machine ID or a per-installation value.
    println!("cargo:rerun-if-env-changed=GITHUB_RUN_ID");
    println!("cargo:rerun-if-env-changed=GITHUB_RUN_ATTEMPT");
    for path in ["src", "../ui", "../hook", "Cargo.toml", "Cargo.lock"] {
        println!("cargo:rerun-if-changed={path}");
    }
    let build = match (env::var("GITHUB_RUN_ID"), env::var("GITHUB_RUN_ATTEMPT")) {
        (Ok(run), Ok(attempt)) => {
            let run = run.parse::<u64>().expect("numeric GitHub run ID");
            let attempt = attempt.parse::<u32>().expect("numeric GitHub attempt");
            format!("gh{run}.{attempt}")
        }
        _ => {
            let seconds = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            format!("local{seconds}")
        }
    };
    let version = format!("{}+{build}", env!("CARGO_PKG_VERSION"));
    assert!(
        version.len() <= 32,
        "build version exceeds diagnostic limit"
    );
    println!("cargo:rustc-env=BREATHER_BUILD_VERSION={version}");
    tauri_build::build()
}
