//! Backend resolution: turns the editable Start Command + Proxy Address into
//! a concrete plan the engine can start, with no shell involved.
//!
//! * `green-tunnel ...` runs the embedded native proxy (`native-greentunnel`).
//! * `ciadpi ...` runs the bundled ByeDPI executable (loopback SOCKS default).
//! * `goodbyedpi ...` runs the bundled GoodbyeDPI executable.
//! * anything else runs an external executable plus arguments.
//! * an empty command means the user manages the tool; only the proxy endpoint
//!   is checked and nothing is ever terminated.

use crate::cmdline;
use crate::model::{ProxyAddress, BYEDPI_ARGS, GOODBYEDPI_VERSION};
use crate::platform::Platform;
use native_greentunnel::{GtConfig, GT_VERSION};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct BackendMetadata {
    pub id: &'static str,
    pub display_name: &'static str,
    /// True when Network Tunnel owns a child process that must be stopped.
    pub launches_process: bool,
    pub needs_elevation: bool,
    pub supports_apps: bool,
    /// Absolute executable path (empty for the embedded proxy / external port).
    pub program: String,
    pub args: Vec<String>,
}

#[derive(Debug, Clone)]
pub enum BackendPlan {
    /// Embedded GreenTunnel-compatible proxy, served in-process.
    NativeGt(GtConfig),
    /// Owned child process in a Job Object.
    Process { program: String, args: Vec<String> },
    /// User-managed tool; only the configured endpoint is probed.
    ExternalPort { host: String, port: u16 },
}

#[derive(Debug, Clone)]
pub struct ResolvedBackend {
    pub plan: BackendPlan,
    pub meta: BackendMetadata,
}

/// User-facing error categories (spec section 20). Display text starts with a
/// plain-language explanation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolveError {
    Invalid(String),
    ResourceMissing(String),
}

impl ResolveError {
    pub fn message(&self) -> &str {
        match self {
            ResolveError::Invalid(m) | ResolveError::ResourceMissing(m) => m,
        }
    }
}

pub const MISSING_TOOLS_MSG: &str = "Network Tunnel's built-in tool files were not found.\n\nAn antivirus may have removed them. Allow Network Tunnel in your antivirus and reinstall it.";
pub const GOODBYE_HINT: &str = "GoodbyeDPI stopped right after starting.\n\nIts network driver (WinDivert) is often blocked by antivirus or by Windows security settings such as Memory integrity. Allow it, or use another tool.";

fn missing_tools(what: &str) -> ResolveError {
    ResolveError::ResourceMissing(format!("{MISSING_TOOLS_MSG}\n\nMissing: {what}"))
}

pub fn token_is(token: &str, name: &str) -> bool {
    let t = token.trim_matches('"');
    t.eq_ignore_ascii_case(name) || t.eq_ignore_ascii_case(&format!("{name}.exe"))
}

/// True when a token contains shell syntax the app refuses to execute.
pub fn has_shell_syntax(tokens: &[String]) -> bool {
    tokens.iter().any(|t| {
        let has_pipe = t.contains('|') || t.contains('&') || t.contains('>') || t.contains('<');
        let has_var = {
            // %NAME% style environment expansion (Windows shell)
            let b = t.as_bytes();
            let mut found = false;
            let mut i = 0;
            while i + 2 < b.len() {
                if b[i] == b'%' {
                    if let Some(end) = b[i + 1..].iter().position(|&c| c == b'%') {
                        if end > 0
                            && b[i + 1..i + 1 + end].iter().all(|c| {
                                c.is_ascii_alphanumeric() || *c == b'_' || *c == b'(' || *c == b')'
                            })
                        {
                            found = true;
                            break;
                        }
                    }
                }
                i += 1;
            }
            found
        };
        let cmd_builtin = [
            "cmd",
            "cmd.exe",
            "powershell",
            "powershell.exe",
            "pwsh",
            "pwsh.exe",
        ]
        .iter()
        .any(|c| t.eq_ignore_ascii_case(c));
        has_pipe || has_var || cmd_builtin
    })
}

fn native_gt(
    rest: &[String],
    proxy: Option<&ProxyAddress>,
) -> Result<ResolvedBackend, ResolveError> {
    let mut cfg = GtConfig::parse_args(rest).map_err(ResolveError::Invalid)?;
    if cfg.help {
        return Err(ResolveError::Invalid(GtConfig::help_text().to_string()));
    }
    if cfg.version {
        return Err(ResolveError::Invalid(format!(
            "green-tunnel {GT_VERSION} (native Rust build)"
        )));
    }
    let explicit_port = rest
        .iter()
        .any(|a| a == "--port" || a == "-p" || a.starts_with("--port=") || a.starts_with("-p="));
    if let Some(p) = proxy {
        if let Some(scheme) = p.scheme.as_deref() {
            if scheme != "http" {
                return Err(ResolveError::Invalid(format!(
                    "The built-in GreenTunnel proxy is an HTTP proxy, so the Proxy address must be HOST:PORT or http://HOST:PORT (not {scheme})."
                )));
            }
        }
        if explicit_port {
            if cfg.port == 0 {
                return Err(ResolveError::Invalid(
                    "The START COMMAND uses --port 0 (random), but Network Tunnel needs the proxy port to match the Proxy address. Remove --port or set it to the same port."
                        .into(),
                ));
            }
            if cfg.port != p.port {
                return Err(ResolveError::Invalid(format!(
                    "The START COMMAND uses port {} but the Proxy address uses port {}. Make them match.",
                    cfg.port, p.port
                )));
            }
        } else {
            // GreenTunnel must honor the configured proxy port (2.0.1 passed --port).
            cfg.port = p.port;
        }
    }
    Ok(ResolvedBackend {
        plan: BackendPlan::NativeGt(cfg),
        meta: BackendMetadata {
            id: "greentunnel",
            display_name: "GreenTunnel (native)",
            launches_process: false,
            needs_elevation: false,
            supports_apps: true,
            program: String::new(),
            args: rest.to_vec(),
        },
    })
}

fn bundled_tool(
    tools_dir: Option<&Path>,
    subdir: &str,
    file: &str,
    display: &'static str,
    id: &'static str,
    rest: &[String],
    default_args: Option<Vec<String>>,
) -> Result<ResolvedBackend, ResolveError> {
    let dir: PathBuf = tools_dir
        .ok_or_else(|| missing_tools(&format!("tools\\{subdir}\\{file}")))?
        .to_path_buf();
    let exe = dir.join(subdir).join(file);
    if !exe.is_file() {
        return Err(missing_tools(&exe.display().to_string()));
    }
    let program = absolute_path(&exe);
    let args = if rest.is_empty() {
        default_args.unwrap_or_default()
    } else {
        rest.to_vec()
    };
    Ok(ResolvedBackend {
        plan: BackendPlan::Process {
            program: program.clone(),
            args: args.clone(),
        },
        meta: BackendMetadata {
            id,
            display_name: display,
            launches_process: true,
            needs_elevation: false,
            supports_apps: true,
            program,
            args,
        },
    })
}

fn absolute_path(p: &Path) -> String {
    let full = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let s = full.to_string_lossy().into_owned();
    s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
}

/// Resolves the backend for the given command. `proxy` is the parsed Proxy
/// Address (if any). Returned errors are ready to show in an error dialog.
pub fn resolve(
    cmd: &str,
    proxy: Option<&ProxyAddress>,
    platform: &dyn Platform,
) -> Result<ResolvedBackend, ResolveError> {
    let tokens = cmdline::split_args(cmd.trim());
    if tokens.is_empty() {
        let p = proxy.ok_or_else(|| {
            ResolveError::Invalid("Enter a command, a proxy address, or both.".into())
        })?;
        return Ok(ResolvedBackend {
            plan: BackendPlan::ExternalPort {
                host: p.host.clone(),
                port: p.port,
            },
            meta: BackendMetadata {
                id: "external-managed",
                display_name: "External proxy (you start it)",
                launches_process: false,
                needs_elevation: false,
                supports_apps: true,
                program: String::new(),
                args: Vec::new(),
            },
        });
    }
    let first = tokens[0].clone();
    let rest: Vec<String> = tokens[1..].to_vec();

    if token_is(&first, "green-tunnel") || token_is(&first, "greentunnel") {
        return native_gt(&rest, proxy);
    }
    if token_is(&first, "ciadpi") {
        let tools = platform.tools_dir();
        return bundled_tool(
            tools.as_deref(),
            "byedpi",
            "ciadpi.exe",
            "ByeDPI",
            "byedpi",
            &rest,
            Some(cmdline::split_args(BYEDPI_ARGS)),
        );
    }
    if token_is(&first, "goodbyedpi") {
        let tools = platform.tools_dir();
        return bundled_tool(
            tools.as_deref(),
            "goodbyedpi",
            "goodbyedpi.exe",
            "GoodbyeDPI",
            "goodbyedpi",
            &rest,
            None,
        );
    }

    // External custom command: no shell, explicit absolute executable.
    if has_shell_syntax(&tokens) {
        return Err(ResolveError::Invalid(
            "This start command uses shell syntax (|, &, >, <, %VAR% or cmd/PowerShell). Network Tunnel starts tools directly without a shell, so enter the program and its arguments only."
                .into(),
        ));
    }
    let program_token = first.trim_matches('"');
    let program = platform.resolve_program(program_token).ok_or_else(|| {
        ResolveError::Invalid(format!(
            "Windows cannot find the tool \"{program_token}\".\n\nCheck the START COMMAND or enter the tool's full path."
        ))
    })?;
    Ok(ResolvedBackend {
        plan: BackendPlan::Process {
            program: program.clone(),
            args: rest.clone(),
        },
        meta: BackendMetadata {
            id: "external",
            display_name: "External tool",
            launches_process: true,
            needs_elevation: false,
            supports_apps: true,
            program,
            args: rest,
        },
    })
}

pub fn tools_versions_text() -> String {
    format!(
        "GreenTunnel: native Rust port of {GT_VERSION}\nByeDPI: {}\nGoodbyeDPI: {GOODBYEDPI_VERSION}\nWinDivert: bundled with GoodbyeDPI (LGPLv3)",
        crate::model::BYEDPI_VERSION
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_syntax_is_rejected() {
        assert!(has_shell_syntax(&[
            "tool.exe".into(),
            "|".into(),
            "other".into()
        ]));
        assert!(has_shell_syntax(&[
            "tool.exe".into(),
            "&&".into(),
            "x".into()
        ]));
        assert!(has_shell_syntax(&["cmd.exe".into()]));
        assert!(has_shell_syntax(&[
            "tool.exe".into(),
            "%APPDATA%\\x".into()
        ]));
        assert!(has_shell_syntax(&["tool.exe".into(), "a>b".into()]));
        assert!(!has_shell_syntax(&[
            "tool.exe".into(),
            "--flag".into(),
            "value".into()
        ]));
        assert!(!has_shell_syntax(&[
            r"C:\Program Files\Tool\tool.exe".into(),
            "--proxy".into(),
            "http://127.0.0.1:8080".into()
        ]));
    }

    #[test]
    fn bundled_token_matching() {
        assert!(token_is("green-tunnel", "green-tunnel"));
        assert!(token_is("GreenTunnel.EXE", "greentunnel"));
        assert!(token_is("ciadpi.exe", "ciadpi"));
        assert!(token_is("ciadpi", "ciadpi"));
        assert!(!token_is("my-ciadpi", "ciadpi"));
    }
}
