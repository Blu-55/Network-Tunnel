//! Build-time verification of the bundled third-party tools.
//!
//! Every bundled file is checked against a pinned SHA-256 before it is packed
//! into the embedded bundle. A modified, missing or substituted file stops the
//! build — the app never ships unverified tool binaries. The pinned hashes are
//! the hashes of the files extracted by `scripts/fetch-tools.js` from the
//! checksum-pinned upstream archives (see `scripts/fetch-tools.js` and
//! `xtask`).

use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipWriter};
#[path = "../windows-resources.rs"]
mod windows_resources;

/// `(path relative to vendor/tools, pinned SHA-256)`.
const PINNED_TOOLS: &[(&str, &str)] = &[
    (
        "byedpi/ciadpi.exe",
        "eb53ceeeb981cc6735ac24bb1e51e725280b86630e80fdf19ddc4ee4a5b54ef4",
    ),
    (
        "byedpi/LICENSE-byedpi.txt",
        "18c854c6c25dffefe4b522cf1bdf5d15278a25ca785948258bddb94393f575eb",
    ),
    (
        "goodbyedpi/goodbyedpi.exe",
        "331ac6c1d22ba5a0a217f3f27d0d823051869cafc8b8ef7f2002fa2accebc74e",
    ),
    (
        "goodbyedpi/WinDivert.dll",
        "a97859785a2df1d4462e7d48d33ccbd89fedd40dac4970f4afd89e63f59ee1ec",
    ),
    (
        "goodbyedpi/WinDivert64.sys",
        "53ab28ec00be6e6f8aefa9ee76fc2735e94d7f3f9dbc06eb2b7ac8cd3084a6af",
    ),
    (
        "goodbyedpi/licenses/LICENSE-getline.txt",
        "ec5f8e03fccb3842cc62ad79ea5f6f6058988e2721a3e6566e8fb72786d485c4",
    ),
    (
        "goodbyedpi/licenses/LICENSE-goodbyedpi.txt",
        "e03ba41d7fab20700769fe4118bab50d800cb74f990353a05d2f5fff1c228363",
    ),
    (
        "goodbyedpi/licenses/LICENSE-uthash.txt",
        "d3c6556e48104c31e3e0c62238c749c2a09ca79ee87da50b9cd29c6c9027d57d",
    ),
    (
        "goodbyedpi/licenses/LICENSE-windivert.txt",
        "e5453b2e71e4c4dcdb89a2539655add3a63202521cf3012b768e8bfeda199312",
    ),
];

/// Pinned notices copied to the top level of the bundle.
const PINNED_NOTICES: (&str, &str) = (
    "THIRD-PARTY-NOTICES.txt",
    "1fd9b972c5d27c7fd7b9c19c6821ff2cb8926f6843d455b750581cb2432172ef",
);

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
    let repo_root = manifest
        .parent()
        .and_then(Path::parent)
        .expect("app crate lives in <repo>/rust-native/app")
        .to_path_buf();
    let tools_root = repo_root.join("vendor").join("tools");
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    windows_resources::embed(&repo_root, &out_dir, "NetworkTunnel.exe", "Network Tunnel");

    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={}", tools_root.display());
    println!(
        "cargo:rerun-if-changed={}",
        repo_root.join(PINNED_NOTICES.0).display()
    );

    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    for (rel, want) in PINNED_TOOLS {
        let path = tools_root.join(rel);
        let data = match fs::read(&path) {
            Ok(d) => d,
            Err(e) => panic!(
                "bundled tool verification failed: {} is missing or unreadable ({e}).\nRun the pinned tool fetch (see BUILD.md) before building.",
                path.display()
            ),
        };
        let got = sha256_hex(&data);
        if got != *want {
            panic!(
                "bundled tool verification failed: {rel} has SHA-256 {got}, expected {want}. The file is not the pinned build, so the build stops."
            );
        }
        println!("cargo:rerun-if-changed={}", path.display());
        entries.push(((*rel).to_string(), data));
    }
    {
        let (name, want) = PINNED_NOTICES;
        let path = repo_root.join(name);
        let data = match fs::read(&path) {
            Ok(d) => d,
            Err(e) => panic!(
                "bundled notices verification failed: {} is missing or unreadable ({e}).",
                path.display()
            ),
        };
        let got = sha256_hex(&data);
        if got != want {
            panic!(
                "bundled notices verification failed: {name} has SHA-256 {got}, expected {want}."
            );
        }
        entries.push((name.to_string(), data));
    }

    // Deterministic zip (sorted names, fixed timestamp) so the bundle hash in
    // the runtime extraction folder is stable across rebuilds.
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let zip_path = out_dir.join("nt-tools.zip");
    let file = fs::File::create(&zip_path).expect("create nt-tools.zip");
    let mut zip = ZipWriter::new(file);
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .last_modified_time(DateTime::default())
        .unix_permissions(0o644);
    for (name, data) in &entries {
        zip.start_file(name.as_str(), options)
            .unwrap_or_else(|e| panic!("cannot add {name} to embedded bundle: {e}"));
        zip.write_all(data)
            .unwrap_or_else(|e| panic!("cannot write {name} to embedded bundle: {e}"));
    }
    zip.finish().expect("finish embedded bundle");

    let bundle = fs::read(&zip_path).expect("read back nt-tools.zip");
    let hash = sha256_hex(&bundle);
    println!("cargo:rustc-env=NT_BUNDLE_HASH={hash}");
    let mut manifest = fs::File::create(out_dir.join("nt-tools.sha256")).expect("create manifest");
    for (name, data) in &entries {
        writeln!(manifest, "{} {name}", sha256_hex(data)).expect("write manifest");
    }
}
