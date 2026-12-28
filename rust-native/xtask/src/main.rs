//! Build automation for the native Rust Network Tunnel:
//!
//!   cargo xtask verify-tools          check bundled tools against pinned SHA-256
//!   cargo xtask fetch-tools           (re)download pinned archives and verify them
//!   cargo xtask dist [--debug]        verify tools, build the app and stage dist/
//!   cargo xtask installer [--debug]   build the installer around dist/NetworkTunnel.exe
//!   cargo xtask all [--debug]         dist + installer in one go
//!
//! Pinned URLs, archive hashes and extracted-file hashes mirror
//! `scripts/fetch-tools.js` (the 2.0.1 build script). Nothing is downloaded
//! unless `fetch-tools` is needed, and a mismatching archive or file always
//! aborts with a non-zero exit code.

use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use zip::ZipArchive;

struct Extra {
    url: &'static str,
    sha256: &'static str,
    file: &'static str,
}

struct Pick {
    from: &'static str,
    to: &'static str,
    prefix: bool,
}

struct Tool {
    name: &'static str,
    version: &'static str,
    url: &'static str,
    sha256: &'static str,
    picks: &'static [Pick],
    extras: &'static [Extra],
    /// `(relative file, pinned SHA-256)` of the extracted files.
    files: &'static [(&'static str, &'static str)],
}

const TOOLS: &[Tool] = &[
    Tool {
        name: "byedpi",
        version: "0.17.3",
        url:
            "https://github.com/hufrea/byedpi/releases/download/v0.17.3/byedpi-17.3-x86_64-w64.zip",
        sha256: "70d2c94147193cb915f9c6eb5144b8d404dacbcfa90bda2383b6b211afafa456",
        picks: &[Pick {
            from: "ciadpi.exe",
            to: "ciadpi.exe",
            prefix: false,
        }],
        extras: &[Extra {
            url: "https://raw.githubusercontent.com/hufrea/byedpi/v0.17.3/LICENSE",
            sha256: "18c854c6c25dffefe4b522cf1bdf5d15278a25ca785948258bddb94393f575eb",
            file: "LICENSE-byedpi.txt",
        }],
        files: &[
            (
                "ciadpi.exe",
                "eb53ceeeb981cc6735ac24bb1e51e725280b86630e80fdf19ddc4ee4a5b54ef4",
            ),
            (
                "LICENSE-byedpi.txt",
                "18c854c6c25dffefe4b522cf1bdf5d15278a25ca785948258bddb94393f575eb",
            ),
        ],
    },
    Tool {
        name: "goodbyedpi",
        version: "0.2.2",
        url: "https://github.com/ValdikSS/GoodbyeDPI/releases/download/0.2.2/goodbyedpi-0.2.2.zip",
        sha256: "00a2f8b99cd817f8c7fc4c449033015f039d18af213de78cb66bf202277c0628",
        picks: &[
            Pick {
                from: "goodbyedpi-0.2.2/x86_64/",
                to: "",
                prefix: true,
            },
            Pick {
                from: "goodbyedpi-0.2.2/licenses/",
                to: "licenses/",
                prefix: true,
            },
        ],
        extras: &[],
        files: &[
            (
                "goodbyedpi.exe",
                "331ac6c1d22ba5a0a217f3f27d0d823051869cafc8b8ef7f2002fa2accebc74e",
            ),
            (
                "WinDivert.dll",
                "a97859785a2df1d4462e7d48d33ccbd89fedd40dac4970f4afd89e63f59ee1ec",
            ),
            (
                "WinDivert64.sys",
                "53ab28ec00be6e6f8aefa9ee76fc2735e94d7f3f9dbc06eb2b7ac8cd3084a6af",
            ),
            (
                "licenses/LICENSE-getline.txt",
                "ec5f8e03fccb3842cc62ad79ea5f6f6058988e2721a3e6566e8fb72786d485c4",
            ),
            (
                "licenses/LICENSE-goodbyedpi.txt",
                "e03ba41d7fab20700769fe4118bab50d800cb74f990353a05d2f5fff1c228363",
            ),
            (
                "licenses/LICENSE-uthash.txt",
                "d3c6556e48104c31e3e0c62238c749c2a09ca79ee87da50b9cd29c6c9027d57d",
            ),
            (
                "licenses/LICENSE-windivert.txt",
                "e5453b2e71e4c4dcdb89a2539655add3a63202521cf3012b768e8bfeda199312",
            ),
        ],
    },
];

impl Tool {
    fn stamp(&self) -> String {
        let extras: Vec<&str> = self.extras.iter().map(|e| e.sha256).collect();
        format!("{}:{}:{}", self.version, self.sha256, extras.join(","))
    }
}

fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives in <workspace>/xtask")
        .to_path_buf()
}

fn repo_root() -> PathBuf {
    workspace_root()
        .parent()
        .expect("workspace lives in <repo>/rust-native")
        .to_path_buf()
}

fn tools_root() -> PathBuf {
    repo_root().join("vendor").join("tools")
}

fn verify_tools() -> Result<(), String> {
    let root = tools_root();
    for tool in TOOLS {
        let dir = root.join(tool.name);
        let marker = dir.join(".installed");
        let stamp = tool.stamp();
        match fs::read_to_string(&marker) {
            Ok(v) if v == stamp => {}
            Ok(v) => {
                return Err(format!(
                    "{}/.installed has `{}` but the pinned stamp is `{}`. Run `cargo xtask fetch-tools`.",
                    tool.name,
                    v.trim(),
                    stamp
                ))
            }
            Err(_) => {
                return Err(format!(
                    "{} is not installed (missing {}). Run `cargo xtask fetch-tools`.",
                    tool.name,
                    marker.display()
                ))
            }
        }
        verify_files(tool, &dir)?;
        println!(
            "[verify] {} {} OK ({} files verified)",
            tool.name,
            tool.version,
            tool.files.len()
        );
    }
    Ok(())
}

fn verify_files(tool: &Tool, dir: &Path) -> Result<(), String> {
    for (rel, want) in tool.files {
        let path = dir.join(rel);
        let data = fs::read(&path)
            .map_err(|e| format!("{}: missing or unreadable ({e})", path.display()))?;
        let got = sha256_hex(&data);
        if got != *want {
            return Err(format!(
                "{}: SHA-256 mismatch\n  expected {want}\n  got      {got}",
                path.display()
            ));
        }
    }
    Ok(())
}

fn download(url: &str, want_sha: &str) -> Result<Vec<u8>, String> {
    let resp = ureq::get(url)
        .call()
        .map_err(|e| format!("download failed for {url}: {e}"))?;
    let mut buf = Vec::new();
    resp.into_reader()
        .read_to_end(&mut buf)
        .map_err(|e| format!("download failed for {url}: {e}"))?;
    let got = sha256_hex(&buf);
    if got != want_sha {
        return Err(format!(
            "checksum mismatch for {url}\n  expected {want_sha}\n  got      {got}\nThe file is not the one this build was written for, so it was NOT used."
        ));
    }
    Ok(buf)
}

fn fetch_tools() -> Result<(), String> {
    if verify_tools().is_ok() {
        return Ok(());
    }
    let root = tools_root();
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    for tool in TOOLS {
        let dir = root.join(tool.name);
        let marker = dir.join(".installed");
        if fs::read_to_string(&marker)
            .map(|v| v == tool.stamp())
            .unwrap_or(false)
            && verify_files(tool, &dir).is_ok()
        {
            continue;
        }
        println!("[fetch] downloading {} {} ...", tool.name, tool.version);
        let zip_bytes = download(tool.url, tool.sha256)?;
        let mut archive = ZipArchive::new(Cursor::new(&zip_bytes))
            .map_err(|e| format!("{}: archive is not readable: {e}", tool.name))?;
        let staged = tempfile::tempdir_in(&root).map_err(|e| e.to_string())?;
        for i in 0..archive.len() {
            let mut entry = archive
                .by_index(i)
                .map_err(|e| format!("{}: cannot read archive entry {i}: {e}", tool.name))?;
            if entry.is_dir() {
                continue;
            }
            let entry_name = entry.name().to_string();
            for pick in tool.picks {
                let rel = if pick.prefix {
                    match entry_name.strip_prefix(pick.from) {
                        Some(rest) if !rest.is_empty() => format!("{}{}", pick.to, rest),
                        _ => continue,
                    }
                } else {
                    if entry_name != pick.from {
                        continue;
                    }
                    pick.to.to_string()
                };
                if !tool.files.iter().any(|(name, _)| *name == rel) {
                    continue;
                }
                let dest = staged.path().join(&rel);
                if let Some(parent) = dest.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
                }
                let mut out = Vec::new();
                entry
                    .read_to_end(&mut out)
                    .map_err(|e| format!("cannot extract {rel}: {e}"))?;
                fs::write(&dest, &out)
                    .map_err(|e| format!("cannot write {}: {e}", dest.display()))?;
            }
        }
        for extra in tool.extras {
            let data = download(extra.url, extra.sha256)?;
            fs::write(staged.path().join(extra.file), &data)
                .map_err(|e| format!("cannot stage {}: {e}", extra.file))?;
        }
        verify_files(tool, staged.path())?;
        for (rel, _) in tool.files {
            let path = dir.join(rel);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            fs::rename(staged.path().join(rel), &path)
                .map_err(|e| format!("cannot replace {}: {e}", path.display()))?;
        }
        fs::write(&marker, tool.stamp())
            .map_err(|e| format!("cannot write {}: {e}", marker.display()))?;
        println!(
            "[fetch] {} {} verified and installed",
            tool.name, tool.version
        );
    }
    verify_tools()
}

fn run(mut cmd: Command, what: &str) -> Result<(), String> {
    let status = cmd
        .status()
        .map_err(|e| format!("cannot run {what}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{what} failed with {status}"))
    }
}

fn build_app(debug: bool) -> Result<PathBuf, String> {
    let ws = workspace_root();
    let mut cmd = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    cmd.current_dir(&ws).args(["build", "-p", "network-tunnel"]);
    if !debug {
        cmd.arg("--release");
    }
    run(cmd, "cargo build -p network-tunnel")?;
    let profile = if debug { "debug" } else { "release" };
    let exe = ws.join("target").join(profile).join("NetworkTunnel.exe");
    if !exe.is_file() {
        return Err(format!(
            "expected build output {} was not produced",
            exe.display()
        ));
    }
    Ok(exe)
}

fn stage_dist(debug: bool) -> Result<PathBuf, String> {
    let ws = workspace_root();
    let exe = build_app(debug)?;
    let dist = ws.join("dist");
    let folder = dist.join("NetworkTunnel");
    fs::create_dir_all(&folder).map_err(|e| format!("cannot create {}: {e}", folder.display()))?;
    let target = folder.join("NetworkTunnel.exe");
    fs::copy(&exe, &target).map_err(|e| format!("cannot copy app: {e}"))?;
    let notices = repo_root().join("THIRD-PARTY-NOTICES.txt");
    fs::copy(&notices, folder.join("THIRD-PARTY-NOTICES.txt"))
        .map_err(|e| format!("cannot copy notices: {e}"))?;
    println!(
        "[dist] {} ({} bytes, sha256 {})",
        target.display(),
        fs::metadata(&target).map(|m| m.len()).unwrap_or(0),
        sha256_hex(&fs::read(&target).unwrap_or_default())
    );
    Ok(target)
}

fn build_installer(debug: bool) -> Result<(), String> {
    let ws = workspace_root();
    let app = ws
        .join("dist")
        .join("NetworkTunnel")
        .join("NetworkTunnel.exe");
    if !app.is_file() {
        return Err(format!(
            "{} not found; run `cargo xtask dist` first",
            app.display()
        ));
    }
    let notices = repo_root().join("THIRD-PARTY-NOTICES.txt");
    let mut cmd = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    cmd.current_dir(&ws)
        .args(["build", "-p", "network-tunnel-installer"])
        .env("NT_APP_EXE", &app)
        .env("NT_NOTICES", &notices);
    if !debug {
        cmd.arg("--release");
    }
    run(cmd, "cargo build -p network-tunnel-installer")?;
    let profile = if debug { "debug" } else { "release" };
    let built = ws
        .join("target")
        .join(profile)
        .join("NetworkTunnel-Setup.exe");
    let out = ws.join("dist").join("NetworkTunnel-Setup.exe");
    fs::copy(&built, &out).map_err(|e| format!("cannot stage installer: {e}"))?;
    println!(
        "[installer] {} ({} bytes, sha256 {})",
        out.display(),
        fs::metadata(&out).map(|m| m.len()).unwrap_or(0),
        sha256_hex(&fs::read(&out).unwrap_or_default())
    );
    Ok(())
}

fn run_tests() -> Result<(), String> {
    let ws = workspace_root();
    let cargo = || {
        let mut c = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
        c.current_dir(&ws);
        c
    };
    // The real-process integration tests spawn target/<profile>/fake-tool.exe.
    let mut build = cargo();
    build.args(["build", "-p", "test-tools", "--bins"]);
    run(build, "cargo build -p test-tools --bins")?;
    let fake = ws.join("target").join("debug").join("fake-tool.exe");
    if !fake.is_file() {
        return Err(format!("{} was not built", fake.display()));
    }
    let mut test = cargo();
    test.args(["test", "--workspace"])
        .env("NT_FAKE_TOOL", &fake);
    run(test, "cargo test --workspace")
}

fn usage() {
    eprintln!(
        "usage: cargo xtask <command>\n  verify-tools | fetch-tools | test | dist [--debug] | installer [--debug] | all [--debug]"
    );
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let debug = args.iter().any(|a| a == "--debug");
    let command = args
        .iter()
        .find(|a| !a.starts_with("--"))
        .map(String::as_str);
    let result = match command {
        Some("verify-tools") => verify_tools(),
        Some("fetch-tools") => fetch_tools(),
        Some("test") => run_tests(),
        Some("dist") => stage_dist(debug).map(|_| ()),
        Some("installer") => build_installer(debug),
        Some("all") => verify_tools()
            .and_then(|_| stage_dist(debug))
            .and_then(|_| build_installer(debug)),
        _ => {
            usage();
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
