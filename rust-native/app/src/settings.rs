//! Settings path, legacy migration, malformed recovery and atomic writes.
//!
//! The legacy PowerShell app stored `%APPDATA%\NetworkTunnel\settings.json` with
//! PascalCase keys and no schema version. We keep reading that file in place,
//! preserve unknown top-level keys, and write a versioned document atomically.

use crate::model::{AppEntry, Mode, Settings, SCHEMA_VERSION};
use serde_json::{Map, Value};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

pub fn settings_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("NetworkTunnel")
}

pub fn settings_file() -> PathBuf {
    settings_dir().join("settings.json")
}

#[derive(Debug, Clone, PartialEq)]
pub struct LoadOutcome {
    pub settings: Settings,
    /// Non-fatal information, e.g. that a malformed file was backed up.
    pub note: Option<String>,
    /// True when the file had no `AutoConnect` key (2.0.1 derived it from the
    /// Startup-folder shortcut). The engine fills it from the autostart state.
    pub auto_connect_missing: bool,
}

fn value_as_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn value_as_bool(v: &Value) -> Option<bool> {
    match v {
        Value::Bool(b) => Some(*b),
        Value::String(s) => match s.to_ascii_lowercase().as_str() {
            "true" | "1" => Some(true),
            "false" | "0" => Some(false),
            _ => None,
        },
        Value::Number(n) => n.as_i64().map(|i| i != 0),
        _ => None,
    }
}

/// Reads a `Settings` from a parsed legacy/modern JSON object. Unknown keys are
/// ignored for the in-memory model; [`parse_preserving_unknown`] keeps them for
/// writes so migration never destroys data it does not understand.
pub fn settings_from_object(obj: &Map<String, Value>) -> Settings {
    let mut s = Settings::default();

    // Keys are matched case-insensitively so "Proxy" (2.0.1) and "proxy"
    // (versioned schema) both work.
    let get = |name: &str| -> Option<&Value> {
        obj.iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v)
    };

    if let Some(v) = get("Preset").and_then(value_as_string) {
        if crate::model::preset(&v).is_some() {
            s.preset = v;
        }
    }
    if let Some(v) = get("Cmd").and_then(value_as_string) {
        s.cmd = v;
    }
    if let Some(v) = get("Proxy").and_then(value_as_string) {
        s.proxy = v;
    }
    if let Some(v) = get("Mode").and_then(value_as_string) {
        s.mode = if v.eq_ignore_ascii_case("apps") {
            Mode::Apps
        } else {
            Mode::Whole
        };
    }
    if let Some(v) = get("RestartOpen").and_then(value_as_bool) {
        s.restart_open = v;
    }
    if let Some(v) = get("AutoConnect").and_then(value_as_bool) {
        s.auto_connect = v;
    }
    if let Some(v) = get("MinTray").and_then(value_as_bool) {
        s.min_tray = v;
    }
    if let Some(v) = get("ExitTray").and_then(value_as_bool) {
        s.exit_tray = v;
    }
    if let Some(v) = get("PortCheckDone").and_then(value_as_bool) {
        s.port_check_done = v;
    }
    if let Some(Value::Object(ports)) = get("PresetPorts") {
        for (name, value) in ports {
            if crate::model::preset(name).is_some() {
                if let Some(port) = value
                    .as_u64()
                    .and_then(|p| u16::try_from(p).ok())
                    .filter(|p| *p > 0)
                {
                    s.preset_ports.insert(name.clone(), port);
                }
            }
        }
    }
    // 2.0.1 wrote no schemaVersion at all; treat that layout as schema 1 so
    // the caller reports a migration. A newer/unknown version is clamped to
    // the current one and unknown keys are preserved by save_to().
    s.schema_version = match get("schemaVersion").or_else(|| get("SchemaVersion")) {
        Some(v) => v.as_u64().unwrap_or(1).min(SCHEMA_VERSION as u64) as u32,
        None => 1,
    };
    if let Some(Value::Array(arr)) = get("Apps") {
        for item in arr {
            if let Value::Object(a) = item {
                let av = |name: &str| -> Option<String> {
                    a.iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case(name))
                        .and_then(|(_, v)| value_as_string(v))
                };
                let path = av("Path").unwrap_or_default();
                if path.is_empty() {
                    continue;
                }
                let aumid = av("Aumid").filter(|v| !v.is_empty());
                let label = av("Label").filter(|v| !v.is_empty()).unwrap_or_else(|| {
                    Path::new(&path)
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default()
                });
                let name = av("Name").filter(|v| !v.is_empty()).unwrap_or_else(|| {
                    Path::new(&path)
                        .file_name()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default()
                });
                let _ = s.add_app(AppEntry {
                    name,
                    path,
                    label,
                    aumid,
                });
            }
        }
    }
    // Legacy compatibility: "Start with Windows" implied auto-connect on very
    // old versions; 2.0.1 wrote AutoConnect explicitly. Only apply the fallback
    // when AutoConnect is absent and StartWithWindows/auto is true.
    if get("AutoConnect").is_none() {
        if let Some(v) = get("StartWithWindows").and_then(value_as_bool) {
            if v {
                s.auto_connect = true;
            }
        }
    }
    s
}

/// Merge `settings` onto the original object so unknown keys survive a rewrite.
fn merge_into(base: Map<String, Value>, s: &Settings) -> Value {
    let mut out = base;
    // Remove case-variants of keys we manage so we never emit duplicates.
    let managed = [
        "schemaVersion",
        "Preset",
        "Cmd",
        "Proxy",
        "Mode",
        "RestartOpen",
        "AutoConnect",
        "MinTray",
        "ExitTray",
        "PortCheckDone",
        "PresetPorts",
        "Apps",
    ];
    out.retain(|k, _| !managed.iter().any(|m| k.eq_ignore_ascii_case(m)));
    out.insert("schemaVersion".into(), Value::from(SCHEMA_VERSION));
    out.insert("Preset".into(), Value::String(s.preset.clone()));
    out.insert("Cmd".into(), Value::String(s.cmd.clone()));
    out.insert("Proxy".into(), Value::String(s.proxy.clone()));
    out.insert(
        "Mode".into(),
        Value::String(match s.mode {
            Mode::Whole => "whole".into(),
            Mode::Apps => "apps".into(),
        }),
    );
    out.insert("RestartOpen".into(), Value::Bool(s.restart_open));
    out.insert("AutoConnect".into(), Value::Bool(s.auto_connect));
    out.insert("MinTray".into(), Value::Bool(s.min_tray));
    out.insert("ExitTray".into(), Value::Bool(s.exit_tray));
    out.insert("PortCheckDone".into(), Value::Bool(s.port_check_done));
    out.insert(
        "PresetPorts".into(),
        Value::Object(
            s.preset_ports
                .iter()
                .map(|(name, port)| (name.clone(), Value::from(*port)))
                .collect(),
        ),
    );
    let apps: Vec<Value> = s
        .apps
        .iter()
        .map(|a| {
            serde_json::json!({ "Name": a.name, "Path": a.path, "Label": a.label, "Aumid": a.aumid })
        })
        .collect();
    out.insert("Apps".into(), Value::Array(apps));
    Value::Object(out)
}

/// Loads settings from `path`, recovering from corruption by backing up the
/// unreadable file next to the original and returning defaults.
pub fn load_from(path: &Path) -> LoadOutcome {
    let raw = match fs::read_to_string(path) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return LoadOutcome {
                settings: Settings::default(),
                note: None,
                auto_connect_missing: false,
            }
        }
        Err(e) => {
            return LoadOutcome {
                settings: Settings::default(),
                note: Some(format!("Could not read settings: {e}")),
                auto_connect_missing: false,
            }
        }
    };
    match serde_json::from_str::<Value>(&raw) {
        Ok(Value::Object(obj)) => {
            let auto_connect_missing = !obj.keys().any(|k| k.eq_ignore_ascii_case("AutoConnect"));
            let mut s = settings_from_object(&obj);
            let from = s.schema_version;
            let note = if from < SCHEMA_VERSION {
                Some(format!(
                    "Migrated settings from schema {from} to {SCHEMA_VERSION} (original keys preserved)."
                ))
            } else {
                None
            };
            s.schema_version = SCHEMA_VERSION;
            LoadOutcome {
                settings: s,
                note,
                auto_connect_missing,
            }
        }
        Ok(_) | Err(_) => {
            let backup = path.with_extension(format!("json.corrupt-{}.bak", unix_secs()));
            let backup_note = match fs::copy(path, &backup) {
                Ok(_) => format!(
                    "Settings file was malformed; backed up to {}",
                    backup.display()
                ),
                Err(e) => format!("Settings file was malformed and could not be backed up: {e}"),
            };
            LoadOutcome {
                settings: Settings::default(),
                note: Some(backup_note),
                auto_connect_missing: false,
            }
        }
    }
}

/// Atomically writes `settings` to `path`, preserving unknown top-level keys
/// found in the existing file.
pub fn save_to(path: &Path, settings: &Settings) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("create settings dir: {e}"))?;
    }
    let existing_raw = fs::read_to_string(path).ok();
    let existing_obj = existing_raw
        .as_deref()
        .and_then(|r| serde_json::from_str::<Value>(r).ok())
        .and_then(|v| match v {
            Value::Object(o) => Some(o),
            _ => None,
        });
    // Back up the original 2.0.1 (unversioned or older-schema) document once,
    // before the first time a new schema is written over it.
    if let (Some(raw), Some(obj)) = (existing_raw.as_deref(), existing_obj.as_ref()) {
        let from = obj
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("schemaVersion"))
            .and_then(|(_, v)| v.as_u64())
            .unwrap_or(1)
            .min(SCHEMA_VERSION as u64) as u32;
        if from < SCHEMA_VERSION {
            let backup = path.with_extension(format!("json.schema-v{from}.bak"));
            if !backup.exists() {
                fs::write(&backup, raw).map_err(|e| format!("backup settings: {e}"))?;
            }
        }
    }
    let base = existing_obj.unwrap_or_default();
    let doc = merge_into(base, settings);
    let mut bytes =
        serde_json::to_vec_pretty(&doc).map_err(|e| format!("serialize settings: {e}"))?;
    bytes.push(b'\n');
    let tmp = path.with_extension(format!("json.tmp-{}", std::process::id()));
    {
        let mut f = fs::File::create(&tmp).map_err(|e| format!("create temp settings: {e}"))?;
        f.write_all(&bytes)
            .map_err(|e| format!("write temp settings: {e}"))?;
        f.sync_all()
            .map_err(|e| format!("sync temp settings: {e}"))?;
    }
    // On Windows fs::rename replaces an existing file when using MoveFileEx
    // semantics; std::fs::rename maps to MoveFileExW with REPLACE_EXISTING.
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("replace settings: {e}")
    })
}

fn unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn migrates_legacy_210_settings_without_loss() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let legacy = r#"{
            "Preset": "ByeDPI (SOCKS proxy)",
            "Cmd": "ciadpi.exe -i 127.0.0.1 -p 1080",
            "Proxy": "socks=127.0.0.1:1080",
            "Mode": "apps",
            "RestartOpen": true,
            "AutoConnect": true,
            "MinTray": false,
            "ExitTray": true,
            "Apps": [
                {"Name": "brave.exe", "Path": "C:\\Program Files\\Brave\\brave.exe", "Label": "Brave", "Aumid": null},
                {"Name": "discord.exe", "Path": "C:\\Apps\\Discord\\Discord.exe", "Label": "Discord", "Aumid": "Discord!App"}
            ]
        }"#;
        fs::write(&path, legacy).unwrap();
        let out = load_from(&path);
        let s = out.settings;
        assert_eq!(s.preset, "ByeDPI (SOCKS proxy)");
        assert_eq!(s.proxy, "socks=127.0.0.1:1080");
        assert_eq!(s.mode, Mode::Apps);
        assert!(s.restart_open && s.auto_connect && s.exit_tray && !s.min_tray);
        assert_eq!(s.apps.len(), 2);
        assert_eq!(s.apps[0].label, "Brave");
        assert_eq!(s.apps[1].aumid.as_deref(), Some("Discord!App"));
        assert!(out.note.unwrap().contains("Migrated"));
    }

    #[test]
    fn malformed_json_is_backed_up_and_defaults_returned() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("settings.json");
        fs::write(&path, "{ this is not json").unwrap();
        let out = load_from(&path);
        assert_eq!(out.settings, Settings::default());
        assert!(out.note.unwrap().contains("malformed"));
        let backups: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".corrupt-"))
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(
            fs::read_to_string(backups[0].path()).unwrap(),
            "{ this is not json"
        );
    }

    #[test]
    fn missing_file_returns_defaults_without_error() {
        let dir = tempdir().unwrap();
        let out = load_from(&dir.path().join("missing.json"));
        assert_eq!(out.settings, Settings::default());
        assert!(out.note.is_none());
    }

    #[test]
    fn save_is_versioned_and_preserves_unknown_keys() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("settings.json");
        fs::write(
            &path,
            r#"{"Preset":"GreenTunnel (proxy)","CustomUserKey":"keep me"}"#,
        )
        .unwrap();
        let mut s = load_from(&path).settings;
        s.auto_connect = true;
        s.port_check_done = true;
        s.preset_ports.insert("GreenTunnel (proxy)".into(), 8001);
        s.add_app(AppEntry {
            name: "brave.exe".into(),
            path: r"C:\Program Files\Brave\brave.exe".into(),
            label: "Brave".into(),
            aumid: None,
        });
        save_to(&path, &s).unwrap();
        let v: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["schemaVersion"], SCHEMA_VERSION);
        assert_eq!(v["CustomUserKey"], "keep me");
        assert_eq!(v["AutoConnect"], true);
        assert_eq!(v["PortCheckDone"], true);
        assert_eq!(v["PresetPorts"]["GreenTunnel (proxy)"], 8001);
        assert_eq!(v["Apps"][0]["Label"], "Brave");
        let reloaded = load_from(&path).settings;
        assert_eq!(reloaded, s);
        // No temp files left behind.
        let leftovers: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty());
    }

    #[test]
    fn duplicate_apps_are_deduplicated_case_insensitively() {
        let mut s = Settings::default();
        let entry = AppEntry {
            name: "Brave.exe".into(),
            path: r"C:\Apps\Brave.exe".into(),
            label: "Brave".into(),
            aumid: None,
        };
        assert!(s.add_app(entry.clone()));
        let mut dup = entry.clone();
        dup.path = r"c:\apps\brave.exe".into();
        assert!(!s.add_app(dup));
        assert_eq!(s.apps.len(), 1);
        assert!(s.remove_app(0));
        assert!(!s.remove_app(0));
    }
}
