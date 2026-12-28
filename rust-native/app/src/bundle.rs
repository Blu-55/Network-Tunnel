//! Embedded, verified tools bundle and its versioned per-user extraction.
//!
//! `NetworkTunnel.exe` stays a single portable file: the bundled tools and
//! their notices are embedded at build time (after the pinned SHA-256 checks
//! in `build.rs`) and extracted on first use to
//! `%LOCALAPPDATA%\NetworkTunnel\runtime\<version>-<bundle hash>\`.
//! Extraction goes to a temporary sibling directory, is marked complete with
//! the bundle hash, and is then renamed into place atomically. Later launches
//! reuse the directory only when its marker and file hashes match the build.

use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Deterministic zip built by `build.rs`.
pub const EMBEDDED_BUNDLE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/nt-tools.zip"));
/// SHA-256 of [`EMBEDDED_BUNDLE`], also written into the extraction marker.
pub const BUNDLE_HASH: &str = env!("NT_BUNDLE_HASH");
const FILE_HASHES: &str = include_str!(concat!(env!("OUT_DIR"), "/nt-tools.sha256"));
/// Marker file that makes a versioned extraction directory reusable.
pub const MARKER: &str = ".complete";

/// Root for runtime-extracted files: `%LOCALAPPDATA%\NetworkTunnel\runtime`.
pub fn runtime_root() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    if local.is_empty() {
        return None;
    }
    Some(PathBuf::from(local).join("NetworkTunnel").join("runtime"))
}

/// Directory name for this build's bundle: `<version>-<first 12 hash chars>`.
pub fn bundle_tag() -> String {
    let short = &BUNDLE_HASH[..BUNDLE_HASH.len().min(12)];
    format!("{}-{short}", crate::model::APP_VERSION)
}

/// Ensures the embedded bundle is extracted and verified; returns its folder.
/// `None` means extraction failed (the caller falls back to other locations
/// and the connect flow will report the usual "tool files not found" error).
pub fn ensure_extracted() -> Option<PathBuf> {
    let root = runtime_root()?;
    ensure_in(&root, EMBEDDED_BUNDLE, BUNDLE_HASH).ok()
}

fn files_match(dir: &Path) -> bool {
    FILE_HASHES.lines().all(|line| {
        let Some((expected, name)) = line.split_once(' ') else {
            return false;
        };
        fs::File::open(dir.join(name)).is_ok_and(|mut file| {
            let mut digest = Sha256::new();
            std::io::copy(&mut file, &mut digest).is_ok()
                && format!("{:x}", digest.finalize()) == expected
        })
    })
}

fn reusable(dir: &Path, hash: &str) -> bool {
    fs::read(dir.join(MARKER)).is_ok_and(|marker| marker == hash.as_bytes()) && files_match(dir)
}

/// Extracts `zip_bytes` into `root/<tag>` and returns that directory.
fn ensure_in(root: &Path, zip_bytes: &[u8], hash: &str) -> Result<PathBuf, String> {
    let short = &hash[..hash.len().min(12)];
    let tag = format!("{}-{short}", crate::model::APP_VERSION);
    let final_dir = root.join(&tag);
    if reusable(&final_dir, hash) {
        return Ok(final_dir);
    }
    if format!("{:x}", Sha256::digest(zip_bytes)) != hash {
        return Err("embedded bundle SHA-256 mismatch".into());
    }
    fs::create_dir_all(root).map_err(|e| format!("cannot create {}: {e}", root.display()))?;
    let tmp = tempfile::Builder::new()
        .prefix(".nt-tools-")
        .tempdir_in(root)
        .map_err(|e| format!("cannot create temporary tools directory: {e}"))?;
    extract_zip_into(zip_bytes, tmp.path())?;
    if !files_match(tmp.path()) {
        return Err("extracted tool SHA-256 mismatch".into());
    }
    fs::write(tmp.path().join(MARKER), hash)
        .map_err(|e| format!("cannot write extraction marker: {e}"))?;
    // A stale or partial directory for this exact version+hash is ours to
    // replace; nothing outside `root` is ever removed.
    if final_dir.exists() {
        if reusable(&final_dir, hash) {
            return Ok(final_dir);
        }
        // Move the damaged cache aside before publication. The staging directory
        // also owns the old copy and cleans it up when dropped.
        fs::rename(&final_dir, tmp.path().join("damaged"))
            .map_err(|e| format!("cannot move damaged tools cache: {e}"))?;
    }
    let damaged = tmp.path().join("damaged");
    // Remove the damaged cache before publishing the verified directory.
    if damaged.exists() {
        fs::remove_dir_all(damaged).map_err(|e| format!("cannot remove damaged cache: {e}"))?;
    }
    match fs::rename(tmp.path(), &final_dir) {
        Ok(()) => Ok(final_dir),
        Err(_) => {
            if reusable(&final_dir, hash) {
                // Another launch installed the same bundle concurrently.
                Ok(final_dir)
            } else {
                Err(format!(
                    "cannot move extracted tools into {}",
                    final_dir.display()
                ))
            }
        }
    }
}

fn extract_zip_into(zip_bytes: &[u8], dest: &Path) -> Result<(), String> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(zip_bytes))
        .map_err(|e| format!("embedded bundle is not a readable archive: {e}"))?;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("cannot read embedded bundle entry {i}: {e}"))?;
        if entry.is_dir() {
            continue;
        }
        let rel = entry
            .enclosed_name()
            .ok_or_else(|| format!("unsafe path in embedded bundle: {}", entry.name()))?;
        let out_path = dest.join(&rel);
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
        let mut out = fs::File::create(&out_path)
            .map_err(|e| format!("cannot create {}: {e}", out_path.display()))?;
        std::io::copy(&mut entry, &mut out)
            .map_err(|e| format!("cannot extract {}: {e}", out_path.display()))?;
        out.flush()
            .map_err(|e| format!("cannot flush {}: {e}", out_path.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_bundle_extracts_once_and_is_reused() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = ensure_in(tmp.path(), EMBEDDED_BUNDLE, BUNDLE_HASH).unwrap();
        for rel in [
            "byedpi/ciadpi.exe",
            "byedpi/LICENSE-byedpi.txt",
            "goodbyedpi/goodbyedpi.exe",
            "goodbyedpi/WinDivert.dll",
            "goodbyedpi/WinDivert64.sys",
            "goodbyedpi/licenses/LICENSE-windivert.txt",
            "THIRD-PARTY-NOTICES.txt",
        ] {
            let p = dir.join(rel);
            assert!(p.is_file(), "missing extracted file {rel}");
            assert!(fs::metadata(&p).unwrap().len() > 0, "empty {rel}");
        }
        assert_eq!(fs::read_to_string(dir.join(MARKER)).unwrap(), BUNDLE_HASH);
        // A second call reuses the same folder without rewriting it.
        let marker = dir.join(MARKER);
        let before = fs::metadata(&marker).unwrap().modified().unwrap();
        let again = ensure_in(tmp.path(), EMBEDDED_BUNDLE, BUNDLE_HASH).unwrap();
        assert_eq!(dir, again);
        assert_eq!(before, fs::metadata(&marker).unwrap().modified().unwrap());
        // Only one versioned folder (no temp leftovers) remains.
        let names: Vec<String> = fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names.len(), 1, "unexpected leftovers: {names:?}");
    }

    #[test]
    fn tampered_driver_with_valid_marker_triggers_reextract() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = ensure_in(tmp.path(), EMBEDDED_BUNDLE, BUNDLE_HASH).unwrap();
        fs::write(dir.join("goodbyedpi/WinDivert64.sys"), "tampered").unwrap();
        let again = ensure_in(tmp.path(), EMBEDDED_BUNDLE, BUNDLE_HASH).unwrap();
        assert_eq!(dir, again);
        assert!(files_match(&dir));
        assert_eq!(fs::read_to_string(dir.join(MARKER)).unwrap(), BUNDLE_HASH);
    }

    #[test]
    fn invalid_archive_is_rejected_without_leaving_temp_files() {
        let tmp = tempfile::tempdir().unwrap();
        let err = ensure_in(tmp.path(), b"not a zip file", BUNDLE_HASH).unwrap_err();
        assert!(err.contains("SHA-256 mismatch"), "{err}");
        let leftovers: Vec<String> = fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(leftovers.is_empty(), "leftovers: {leftovers:?}");
    }
}
