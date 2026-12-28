//! Native Rust replacement for GreenTunnel 3.0.5 (bundled previously as the
//! `green-tunnel` npm package run on Node).
//!
//! It implements the functionality Network Tunnel used: a local HTTP proxy with
//! `CONNECT` tunnelling, TLS ClientHello fragmentation (TCP-segment split or
//! TLS-record re-framing), plain-HTTP proxying with absolute-form rewriting,
//! DNS over HTTPS / DNS over TLS / plain DNS, configurable host and port, and
//! never touching the OS proxy settings (the app owns the WinINet proxy).

pub mod dns;
pub mod frag;
pub mod http;
pub mod server;

pub use server::GtServer;

use dns::{DnsMode, DnsSettings, Family};
use frag::FragmentSettings;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

pub const GT_VERSION: &str = "3.0.5-rust-native";

/// Bounded in-memory log shared by the embedded proxy and its backend handle.
#[derive(Clone, Default)]
pub struct SharedLog {
    inner: Arc<Mutex<VecDeque<String>>>,
}

impl SharedLog {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn push(&self, line: impl Into<String>) {
        if let Ok(mut log) = self.inner.lock() {
            log.push_back(line.into());
            while log.len() > 200 {
                log.pop_front();
            }
        }
    }
    pub fn tail(&self, lines: usize) -> String {
        match self.inner.lock() {
            Ok(log) => log
                .iter()
                .rev()
                .take(lines)
                .rev()
                .cloned()
                .collect::<Vec<_>>()
                .join("\n"),
            Err(_) => String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GtConfig {
    pub host: String,
    pub port: u16,
    pub https_only: bool,
    pub connect_timeout_ms: u64,
    pub idle_timeout_ms: u64,
    pub fragment: FragmentSettings,
    pub dns: DnsSettings,
    pub quiet: bool,
    pub help: bool,
    pub version: bool,
}

impl Default for GtConfig {
    fn default() -> Self {
        GtConfig {
            host: "127.0.0.1".into(),
            port: 8000,
            https_only: false,
            connect_timeout_ms: 10_000,
            idle_timeout_ms: 120_000,
            fragment: FragmentSettings::default(),
            dns: DnsSettings::default(),
            quiet: false,
            help: false,
            version: false,
        }
    }
}

impl GtConfig {
    /// Parses the same flags as GreenTunnel 3.0.5 (`dist/options.js`).
    pub fn parse_args(args: &[String]) -> Result<Self, String> {
        let mut cfg = GtConfig::default();
        let mut i = 0usize;
        let mut dns_mode: Option<String> = None;
        let mut family: Option<String> = None;
        let mut log_level: Option<String> = None;
        while i < args.len() {
            let arg = &args[i];
            let (flag, inline) = match arg.split_once('=') {
                Some((f, v)) => (f, Some(v.to_string())),
                None => (arg.as_str(), None),
            };
            let mut take_value = |name: &str| -> Result<String, String> {
                if let Some(v) = inline.clone() {
                    Ok(v)
                } else {
                    i += 1;
                    args.get(i)
                        .cloned()
                        .ok_or_else(|| format!("{name} requires a value"))
                }
            };
            match flag {
                "--host" => cfg.host = take_value("--host")?,
                "--port" | "-p" => {
                    let raw = take_value("--port")?;
                    let port: u16 = raw.parse().map_err(|_| {
                        format!("--port must be an integer between 0 and 65535, got {raw}")
                    })?;
                    cfg.port = port;
                }
                "--https-only" => cfg.https_only = true,
                "--fragment" => cfg.fragment.enabled = true,
                "--no-fragment" => cfg.fragment.enabled = false,
                "--tls-records" => cfg.fragment.tls_records = true,
                "--fragment-size" => {
                    let raw = take_value("--fragment-size")?;
                    let v: usize = raw.parse().map_err(|_| {
                        format!("--fragment-size must be a positive integer, got {raw}")
                    })?;
                    if !(1..=16_384).contains(&v) {
                        return Err("--fragment-size must be between 1 and 16384".into());
                    }
                    cfg.fragment.size = v;
                }
                "--fragment-delay" => {
                    let raw = take_value("--fragment-delay")?;
                    let v: u64 = raw.parse().map_err(|_| {
                        format!("--fragment-delay must be between 0 and 60000, got {raw}")
                    })?;
                    if v > 60_000 {
                        return Err("--fragment-delay must be between 0 and 60000".into());
                    }
                    cfg.fragment.delay_ms = v;
                }
                "--dns" => dns_mode = Some(take_value("--dns")?),
                "--doh-url" => cfg.dns.doh_url = take_value("--doh-url")?,
                "--dot-host" => cfg.dns.dot_host = take_value("--dot-host")?,
                "--dot-port" => {
                    let raw = take_value("--dot-port")?;
                    cfg.dns.dot_port = parse_port_range("--dot-port", &raw)?;
                }
                "--dns-server" => cfg.dns.plain_servers.push(take_value("--dns-server")?),
                "--family" => family = Some(take_value("--family")?),
                "--system-proxy" | "--no-system-proxy" => {
                    // Accepted for GreenTunnel CLI compatibility. Network Tunnel's
                    // embedded proxy never writes OS proxy settings: the app owns
                    // the WinINet configuration.
                }
                "--log-level" => log_level = Some(take_value("--log-level")?),
                "--quiet" | "-q" => cfg.quiet = true,
                "--help" | "-h" => cfg.help = true,
                "--version" | "-V" => cfg.version = true,
                other => return Err(format!("Unknown option: {other}")),
            }
            i += 1;
        }
        if let Some(m) = dns_mode {
            cfg.dns.mode = match m.as_str() {
                "doh" => DnsMode::Doh,
                "dot" => DnsMode::Dot,
                "plain" => DnsMode::Plain,
                other => return Err(format!("--dns must be one of doh, dot, plain, got {other}")),
            };
        }
        if let Some(f) = family {
            cfg.dns.family = match f.as_str() {
                "ipv4" => Family::Ipv4,
                "ipv6" => Family::Ipv6,
                "ipv4-first" => Family::Ipv4First,
                "ipv6-first" => Family::Ipv6First,
                other => {
                    return Err(format!(
                        "--family must be one of ipv4, ipv6, ipv4-first, ipv6-first, got {other}"
                    ))
                }
            };
        }
        if let Some(level) = log_level {
            if !matches!(
                level.as_str(),
                "silent" | "error" | "warn" | "info" | "debug" | "trace"
            ) {
                return Err(
                    "--log-level must be one of silent, error, warn, info, debug, trace".into(),
                );
            }
        }
        if cfg.dns.mode == DnsMode::Doh && !cfg.dns.doh_url.starts_with("https://") {
            return Err(format!(
                "dns.dohUrl must use https, got {}",
                cfg.dns.doh_url
            ));
        }
        if cfg.dns.min_ttl_seconds > cfg.dns.max_ttl_seconds {
            return Err("dns.minTtlSeconds must be <= dns.maxTtlSeconds".into());
        }
        Ok(cfg)
    }

    pub fn help_text() -> &'static str {
        "Usage: green-tunnel [options]\n\n  Local HTTP proxy that splits the TLS ClientHello so DPI systems cannot read\n  the SNI, and resolves hostnames over encrypted DNS.\n\nServer\n  --host <ip>              Address to bind          (default: 127.0.0.1)\n  -p, --port <n>           Port to bind, 0 = random (default: 8000)\n  --https-only             Reject plain HTTP requests\n\nFragmentation\n  --no-fragment            Forward the ClientHello untouched\n  --fragment-size <n>      Bytes per piece          (default: 40)\n  --tls-records            Re-frame pieces as valid TLS records\n  --fragment-delay <ms>    Pause between pieces     (default: 0)\n\nDNS\n  --dns <mode>             doh | dot | plain        (default: doh)\n  --doh-url <url>          DoH endpoint             (default: https://cloudflare-dns.com/dns-query)\n  --dot-host <host>        DoT server               (default: 1.1.1.1)\n  --dot-port <n>           DoT port                 (default: 853)\n  --dns-server <ip>        Plain resolver, repeatable\n  --family <pref>          ipv4 | ipv6 | ipv4-first | ipv6-first\n\nOther\n  --no-system-proxy        Accepted for compatibility (this build never changes the OS proxy)\n  --log-level <level>      silent | error | warn | info | debug | trace\n  -q, --quiet              No banner, no logs\n  -h, --help               Show this help\n  -V, --version            Show the version\n"
    }

    pub fn version_text() -> String {
        GT_VERSION.to_string()
    }
}

fn parse_port_range(flag: &str, raw: &str) -> Result<u16, String> {
    match raw.parse::<u16>() {
        Ok(p) if p >= 1 => Ok(p),
        _ => Err(format!(
            "{flag} must be an integer between 1 and 65535, got {raw}"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_bundled_defaults_like_210() {
        let cfg = GtConfig::parse_args(&a(&["--no-system-proxy", "--port", "8123"])).unwrap();
        assert_eq!(cfg.host, "127.0.0.1");
        assert_eq!(cfg.port, 8123);
        assert!(cfg.fragment.enabled);
        assert_eq!(cfg.fragment.size, 40);
        assert!(!cfg.fragment.tls_records);
        assert_eq!(cfg.dns.mode, DnsMode::Doh);
        assert_eq!(cfg.dns.family, Family::Ipv4First);
    }

    #[test]
    fn parses_long_options_and_inline_values() {
        let cfg = GtConfig::parse_args(&a(&[
            "--host=0.0.0.0",
            "-p=9000",
            "--no-fragment",
            "--tls-records",
            "--fragment-size",
            "128",
            "--fragment-delay=5",
            "--https-only",
            "--dns",
            "dot",
            "--dot-host=9.9.9.9",
            "--dot-port",
            "853",
            "--family",
            "ipv6-first",
            "--dns-server",
            "1.1.1.1",
            "--dns-server=8.8.8.8",
            "--log-level",
            "debug",
            "-q",
        ]))
        .unwrap();
        assert_eq!(cfg.host, "0.0.0.0");
        assert_eq!(cfg.port, 9000);
        assert!(!cfg.fragment.enabled);
        assert!(cfg.fragment.tls_records);
        assert_eq!(cfg.fragment.size, 128);
        assert_eq!(cfg.fragment.delay_ms, 5);
        assert!(cfg.https_only);
        assert_eq!(cfg.dns.mode, DnsMode::Dot);
        assert_eq!(cfg.dns.dot_host, "9.9.9.9");
        assert_eq!(cfg.dns.family, Family::Ipv6First);
        assert_eq!(cfg.dns.plain_servers, vec!["1.1.1.1", "8.8.8.8"]);
        assert!(cfg.quiet);
    }

    #[test]
    fn rejects_invalid_options_like_greentunnel() {
        assert!(GtConfig::parse_args(&a(&["--port", "abc"])).is_err());
        assert!(GtConfig::parse_args(&a(&["--port", "70000"])).is_err());
        assert!(GtConfig::parse_args(&a(&["--dns", "bogus"])).is_err());
        assert!(GtConfig::parse_args(&a(&["--family", "bogus"])).is_err());
        assert!(GtConfig::parse_args(&a(&["--fragment-size", "0"])).is_err());
        assert!(GtConfig::parse_args(&a(&["--doh-url", "http://insecure"])).is_err());
        assert!(GtConfig::parse_args(&a(&["--log-level", "loud"])).is_err());
        assert!(GtConfig::parse_args(&a(&["--bogus"])).is_err());
        assert!(GtConfig::parse_args(&a(&["--port"])).is_err());
    }
}
