//! Embeds the verified portable app and notices into the installer.
//!
//! `cargo xtask all` sets `NT_APP_EXE` to the staged `dist/NetworkTunnel/
//! NetworkTunnel.exe`. For plain workspace builds (`cargo check`, tests) where
//! no staged app exists yet, an empty placeholder is embedded and the built
//! installer reports that it was built without a payload instead of failing
//! the workspace build. A payload that is set but missing or not a PE file
//! stops the build.

use flate2::{write::ZlibEncoder, Compression};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::path::PathBuf;
#[path = "../windows-resources.rs"]
mod windows_resources;

fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let workspace = manifest
        .parent()
        .expect("installer lives in <workspace>/installer");
    let repo = workspace
        .parent()
        .expect("workspace lives in <repo>/rust-native");
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    windows_resources::embed(
        repo,
        &out,
        "NetworkTunnel-Setup.exe",
        "Network Tunnel Setup",
    );

    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=NT_APP_EXE");
    println!("cargo:rerun-if-env-changed=NT_NOTICES");

    let app_src: Option<PathBuf> = match std::env::var_os("NT_APP_EXE") {
        Some(v) => Some(PathBuf::from(v)),
        None => {
            let default = workspace
                .join("dist")
                .join("NetworkTunnel")
                .join("NetworkTunnel.exe");
            if default.is_file() {
                Some(default)
            } else {
                None
            }
        }
    };
    let (payload, sha, app_size) = match app_src {
        Some(src) => {
            let data = fs::read(&src)
                .unwrap_or_else(|e| panic!("cannot read app payload {}: {e}", src.display()));
            if data.len() < 2 || &data[..2] != b"MZ" {
                panic!("app payload {} is not a Windows executable", src.display());
            }
            println!("cargo:rerun-if-changed={}", src.display());
            let sha = sha256_hex(&data);
            let mut encoder = ZlibEncoder::new(Vec::new(), Compression::best());
            encoder.write_all(&data).expect("compress app payload");
            let payload = encoder.finish().expect("finish app payload");
            (payload, sha, data.len())
        }
        None => (Vec::new(), String::new(), 0),
    };
    fs::write(out.join("app_payload.bin"), &payload).expect("write app_payload.bin");

    let notices_src = std::env::var_os("NT_NOTICES")
        .map(PathBuf::from)
        .unwrap_or_else(|| repo.join("THIRD-PARTY-NOTICES.txt"));
    println!("cargo:rerun-if-changed={}", notices_src.display());
    let notices = fs::read(&notices_src)
        .unwrap_or_else(|e| panic!("cannot read notices {}: {e}", notices_src.display()));
    fs::write(out.join("notices.txt"), &notices).expect("write notices.txt");

    println!("cargo:rustc-env=NT_APP_SHA256={sha}");
    println!("cargo:rustc-env=NT_APP_SIZE={app_size}");
}
