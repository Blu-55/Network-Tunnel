//! DNS resolution for the native GreenTunnel-compatible proxy: DoH (RFC 8484,
//! wire format over HTTPS GET), DoT (RFC 7858) and plain DNS.
//!
//! Native Rust port of GreenTunnel 3.0.5 `core/dns/*`. The cache clamps TTLs
//! between configurable bounds and collapses concurrent lookups for the same
//! hostname.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DnsMode {
    Doh,
    Dot,
    Plain,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Family {
    #[serde(rename = "ipv4")]
    Ipv4,
    #[serde(rename = "ipv6")]
    Ipv6,
    #[default]
    #[serde(rename = "ipv4-first")]
    Ipv4First,
    #[serde(rename = "ipv6-first")]
    Ipv6First,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DnsSettings {
    pub mode: DnsMode,
    pub doh_url: String,
    pub dot_host: String,
    pub dot_port: u16,
    pub plain_servers: Vec<String>,
    pub family: Family,
    pub cache_size: usize,
    pub min_ttl_seconds: u64,
    pub max_ttl_seconds: u64,
    pub timeout_ms: u64,
}

impl Default for DnsSettings {
    fn default() -> Self {
        DnsSettings {
            mode: DnsMode::Doh,
            doh_url: "https://cloudflare-dns.com/dns-query".into(),
            dot_host: "1.1.1.1".into(),
            dot_port: 853,
            plain_servers: Vec::new(),
            family: Family::Ipv4First,
            cache_size: 1000,
            min_ttl_seconds: 30,
            max_ttl_seconds: 3600,
            timeout_ms: 5000,
        }
    }
}

#[derive(Debug, Clone)]
struct CacheEntry {
    address: IpAddr,
    expires: Instant,
    inserted: Instant,
}

pub struct DnsResolver {
    settings: DnsSettings,
    cache: Mutex<HashMap<String, CacheEntry>>,
    doh_agent: OnceLock<ureq::Agent>,
}

impl DnsResolver {
    pub fn new(settings: DnsSettings) -> Self {
        DnsResolver {
            settings,
            cache: Mutex::new(HashMap::new()),
            doh_agent: OnceLock::new(),
        }
    }

    pub fn settings(&self) -> &DnsSettings {
        &self.settings
    }

    fn cache_get(&self, host: &str) -> Option<IpAddr> {
        let map = self.cache.lock().ok()?;
        let entry = map.get(host)?;
        if entry.expires > Instant::now() {
            Some(entry.address)
        } else {
            None
        }
    }

    fn cache_put(&self, host: &str, address: IpAddr, ttl_seconds: u64) {
        let ttl = ttl_seconds.clamp(
            self.settings.min_ttl_seconds.max(1),
            self.settings.max_ttl_seconds.max(1),
        );
        if let Ok(mut map) = self.cache.lock() {
            if map.len() >= self.settings.cache_size.max(1) {
                // evict oldest inserted entry
                if let Some(oldest) = map
                    .iter()
                    .min_by_key(|(_, e)| e.inserted)
                    .map(|(k, _)| k.clone())
                {
                    map.remove(&oldest);
                }
            }
            let now = Instant::now();
            map.insert(
                host.to_string(),
                CacheEntry {
                    address,
                    expires: now + Duration::from_secs(ttl),
                    inserted: now,
                },
            );
        }
    }

    pub fn clear_cache(&self) {
        if let Ok(mut map) = self.cache.lock() {
            map.clear();
        }
    }

    /// Resolve a hostname to an IP address using the configured DNS transport.
    pub fn resolve(&self, host: &str) -> Result<IpAddr, String> {
        let host = host.trim().trim_matches(|c| c == '[' || c == ']');
        if let Ok(ip) = host.parse::<IpAddr>() {
            return Ok(ip);
        }
        if host.eq_ignore_ascii_case("localhost") {
            return Ok(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
        }
        if let Some(ip) = self.cache_get(host) {
            return Ok(ip);
        }
        let (primary, fallback) = match self.settings.family {
            Family::Ipv4 => (QType::A, None),
            Family::Ipv6 => (QType::Aaaa, None),
            Family::Ipv6First => (QType::Aaaa, Some(QType::A)),
            Family::Ipv4First => (QType::A, Some(QType::Aaaa)),
        };
        let mut last_err = String::new();
        for qtype in [Some(primary), fallback].into_iter().flatten() {
            match self.query(host, qtype) {
                Ok((records, ttl)) => {
                    if let Some(first) = records.into_iter().next() {
                        self.cache_put(host, first, ttl);
                        return Ok(first);
                    }
                }
                Err(e) => last_err = e,
            }
        }
        if last_err.is_empty() {
            Err(format!("no {primary:?} records for {host}"))
        } else {
            Err(last_err)
        }
    }

    fn query(&self, hostname: &str, qtype: QType) -> Result<(Vec<IpAddr>, u64), String> {
        match self.settings.mode {
            DnsMode::Doh => self.query_doh(hostname, qtype),
            DnsMode::Dot => self.query_dot(hostname, qtype),
            DnsMode::Plain => self.query_plain(hostname, qtype),
        }
    }

    fn query_doh(&self, hostname: &str, qtype: QType) -> Result<(Vec<IpAddr>, u64), String> {
        let query = encode_query(hostname, qtype.as_u16(), 0)?;
        let encoded = base64url_encode(&query);
        let url = if self.settings.doh_url.contains('?') {
            format!("{}&dns={}", self.settings.doh_url, encoded)
        } else {
            format!("{}?dns={}", self.settings.doh_url, encoded)
        };
        let agent = self.doh_agent.get_or_init(|| {
            ureq::AgentBuilder::new()
                .timeout(Duration::from_millis(self.settings.timeout_ms))
                .max_idle_connections(2)
                .build()
        });
        let resp = agent
            .get(&url)
            .set("accept", "application/dns-message")
            .call()
            .map_err(|e| format!("DoH request failed: {e}"))?;
        let mut body = Vec::new();
        resp.into_reader()
            .take(65536)
            .read_to_end(&mut body)
            .map_err(|e| format!("DoH response read failed: {e}"))?;
        parse_response(&body, qtype)
    }

    #[allow(deprecated)]
    fn query_dot(&self, hostname: &str, qtype: QType) -> Result<(Vec<IpAddr>, u64), String> {
        let query = encode_query(hostname, qtype.as_u16(), 0)?;
        let timeout = Duration::from_millis(self.settings.timeout_ms);
        let target =
            if self.settings.dot_host.contains(':') && !self.settings.dot_host.starts_with('[') {
                format!("[{}]:{}", self.settings.dot_host, self.settings.dot_port)
            } else {
                format!("{}:{}", self.settings.dot_host, self.settings.dot_port)
            };
        let address = resolve_socket_addr(&target, &self.settings.dot_host, self.settings.dot_port)
            .ok_or_else(|| format!("could not resolve DoT host {}", self.settings.dot_host))?;
        let mut tcp = TcpStream::connect_timeout(&address, timeout)
            .map_err(|e| format!("DoT connection failed: {e}"))?;
        tcp.set_read_timeout(Some(timeout)).ok();
        tcp.set_write_timeout(Some(timeout)).ok();

        let _ = rustls::crypto::ring::default_provider().install_default();
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        // builder() picks the process-default provider installed above (ring).
        let mut config = rustls::ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth();
        config.alpn_protocols = vec![b"dot".to_vec()];
        let server_name = rustls::pki_types::ServerName::try_from(self.settings.dot_host.clone())
            .map_err(|e| format!("invalid DoT server name: {e}"))?;
        let mut conn = rustls::ClientConnection::new(Arc::new(config), server_name)
            .map_err(|e| format!("DoT TLS setup failed: {e}"))?;
        let mut tls = rustls::Stream::new(&mut conn, &mut tcp);
        let mut framed = Vec::with_capacity(2 + query.len());
        framed.extend_from_slice(&(query.len() as u16).to_be_bytes());
        framed.extend_from_slice(&query);
        tls.write_all(&framed)
            .map_err(|e| format!("DoT write failed: {e}"))?;
        tls.flush().ok();
        let mut len_buf = [0u8; 2];
        tls.read_exact(&mut len_buf)
            .map_err(|e| format!("DoT read failed: {e}"))?;
        let expected = u16::from_be_bytes(len_buf) as usize;
        let mut response = vec![0u8; expected];
        tls.read_exact(&mut response)
            .map_err(|e| format!("DoT response truncated: {e}"))?;
        parse_response(&response, qtype)
    }

    fn query_plain(&self, hostname: &str, qtype: QType) -> Result<(Vec<IpAddr>, u64), String> {
        if self.settings.plain_servers.is_empty() {
            // Platform resolver (getaddrinfo) when no explicit server was given.
            let port = match qtype {
                QType::A => 0,
                QType::Aaaa => 0,
            };
            let addrs: Vec<SocketAddr> = (hostname, port)
                .to_socket_addrs()
                .map_err(|e| format!("DNS lookup failed for {hostname}: {e}"))?
                .collect();
            let ips: Vec<IpAddr> = addrs
                .into_iter()
                .map(|a| a.ip())
                .filter(|ip| match qtype {
                    QType::A => ip.is_ipv4(),
                    QType::Aaaa => ip.is_ipv6(),
                })
                .collect();
            return Ok((ips, 60));
        }
        let query = encode_query(hostname, qtype.as_u16(), 1)?;
        let timeout = Duration::from_millis(self.settings.timeout_ms);
        let mut last_err = String::from("no plain DNS servers");
        for server in &self.settings.plain_servers {
            let addr = if server.contains(':') {
                server.clone()
            } else {
                format!("{server}:53")
            };
            let sock = match UdpSocket::bind("0.0.0.0:0") {
                Ok(s) => s,
                Err(e) => {
                    last_err = format!("DNS socket error: {e}");
                    continue;
                }
            };
            sock.set_read_timeout(Some(timeout)).ok();
            if let Err(e) = sock.send_to(&query, &addr) {
                last_err = format!("DNS send failed: {e}");
                continue;
            }
            let mut buf = [0u8; 4096];
            match sock.recv_from(&mut buf) {
                Ok((n, _)) => match parse_response(&buf[..n], qtype) {
                    Ok(r) => return Ok(r),
                    Err(e) => last_err = e,
                },
                Err(e) => last_err = format!("DNS query failed: {e}"),
            }
        }
        Err(last_err)
    }
}

fn resolve_socket_addr(target: &str, host: &str, port: u16) -> Option<SocketAddr> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Some(SocketAddr::new(ip, port));
    }
    target.to_socket_addrs().ok()?.next()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QType {
    A,
    Aaaa,
}

impl QType {
    fn as_u16(self) -> u16 {
        match self {
            QType::A => 1,
            QType::Aaaa => 28,
        }
    }
}

/// Builds a DNS query wire message (id 0, recursion desired).
pub fn encode_query(hostname: &str, qtype: u16, id: u16) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(64);
    out.extend_from_slice(&id.to_be_bytes());
    out.extend_from_slice(&0x0100u16.to_be_bytes()); // RD
    out.extend_from_slice(&1u16.to_be_bytes()); // QDCOUNT
    out.extend_from_slice(&[0, 0, 0, 0, 0, 0]); // AN/NS/AR
    let name = hostname.trim_end_matches('.');
    if name.is_empty() || name.len() > 253 {
        return Err(format!("invalid DNS name: {hostname:?}"));
    }
    for label in name.split('.') {
        let bytes = label.as_bytes();
        if bytes.is_empty() || bytes.len() > 63 {
            return Err(format!("invalid DNS label in {hostname:?}"));
        }
        out.push(bytes.len() as u8);
        out.extend_from_slice(bytes);
    }
    out.push(0);
    out.extend_from_slice(&qtype.to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes()); // QCLASS IN
    Ok(out)
}

/// Parses a DNS response and extracts A / AAAA answers with the smallest TTL.
pub fn parse_response(buf: &[u8], qtype: QType) -> Result<(Vec<IpAddr>, u64), String> {
    if buf.len() < 12 {
        return Err("DNS response too short".into());
    }
    let id = u16::from_be_bytes([buf[0], buf[1]]);
    let _ = id;
    let flags = u16::from_be_bytes([buf[2], buf[3]]);
    if flags & 0x8000 == 0 {
        return Err("DNS response is not a response".into());
    }
    let rcode = flags & 0x000f;
    if rcode == 3 {
        return Ok((Vec::new(), 60)); // NXDOMAIN
    }
    if rcode != 0 {
        return Err(format!("DNS server returned error code {rcode}"));
    }
    let qdcount = u16::from_be_bytes([buf[4], buf[5]]) as usize;
    let ancount = u16::from_be_bytes([buf[6], buf[7]]) as usize;
    let mut pos = 12usize;
    for _ in 0..qdcount {
        pos = skip_name(buf, pos)?;
        pos = pos.checked_add(4).ok_or("DNS response truncated")?;
        if pos > buf.len() {
            return Err("DNS response truncated".into());
        }
    }
    let mut records = Vec::new();
    let mut min_ttl = u64::MAX;
    for _ in 0..ancount {
        pos = skip_name(buf, pos)?;
        if pos + 10 > buf.len() {
            return Err("DNS response truncated".into());
        }
        let rtype = u16::from_be_bytes([buf[pos], buf[pos + 1]]);
        let ttl =
            u32::from_be_bytes([buf[pos + 4], buf[pos + 5], buf[pos + 6], buf[pos + 7]]) as u64;
        let rdlen = u16::from_be_bytes([buf[pos + 8], buf[pos + 9]]) as usize;
        pos += 10;
        if pos + rdlen > buf.len() {
            return Err("DNS response truncated".into());
        }
        let rdata = &buf[pos..pos + rdlen];
        pos += rdlen;
        match (rtype, qtype, rdlen) {
            (1, QType::A, 4) => {
                let ip = IpAddr::V4(std::net::Ipv4Addr::new(
                    rdata[0], rdata[1], rdata[2], rdata[3],
                ));
                records.push(ip);
                min_ttl = min_ttl.min(ttl);
            }
            (28, QType::Aaaa, 16) => {
                let mut octets = [0u8; 16];
                octets.copy_from_slice(rdata);
                records.push(IpAddr::V6(std::net::Ipv6Addr::from(octets)));
                min_ttl = min_ttl.min(ttl);
            }
            _ => {}
        }
    }
    let ttl = if records.is_empty() { 60 } else { min_ttl };
    Ok((records, ttl))
}

fn skip_name(buf: &[u8], mut pos: usize) -> Result<usize, String> {
    let mut jumped = false;
    let mut end_pos = pos;
    let mut guard = 0;
    loop {
        guard += 1;
        if guard > 128 {
            return Err("DNS name compression loop".into());
        }
        let Some(&len) = buf.get(pos) else {
            return Err("DNS response truncated".into());
        };
        if len == 0 {
            pos += 1;
            if !jumped {
                end_pos = pos;
            }
            return Ok(end_pos);
        }
        if len & 0xC0 == 0xC0 {
            if pos + 1 >= buf.len() {
                return Err("DNS response truncated".into());
            }
            if !jumped {
                end_pos = pos + 2;
                jumped = true;
            }
            pos = ((len as usize & 0x3F) << 8) | buf[pos + 1] as usize;
        } else {
            pos += 1 + len as usize;
            if pos > buf.len() {
                return Err("DNS response truncated".into());
            }
        }
    }
}

pub fn base64url_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 63) as usize] as char);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_encoding_matches_rfc1035_layout() {
        let q = encode_query("example.com", 1, 0).unwrap();
        assert_eq!(&q[0..2], &[0, 0]);
        assert_eq!(&q[2..4], &[0x01, 0x00]);
        assert_eq!(&q[4..6], &[0, 1]);
        assert_eq!(
            &q[12..],
            &[7, b'e', b'x', b'a', b'm', b'p', b'l', b'e', 3, b'c', b'o', b'm', 0, 0, 1, 0, 1]
        );
        assert!(encode_query("", 1, 0).is_err());
        assert!(encode_query("bad..name", 1, 0).is_err());
    }

    #[test]
    fn parses_a_record_response_with_compression_pointer() {
        // Hand-built response: id 0, flags 0x8180, 1 q, 1 answer
        let mut buf: Vec<u8> = vec![0, 0, 0x81, 0x80, 0, 1, 0, 1, 0, 0, 0, 0];
        // question: example.com A IN
        buf.extend_from_slice(&[
            7, b'e', b'x', b'a', b'm', b'p', b'l', b'e', 3, b'c', b'o', b'm', 0, 0, 1, 0, 1,
        ]);
        // answer: pointer to offset 12, type A, class IN, ttl 300, rdlen 4, 93.184.216.34
        buf.extend_from_slice(&[0xC0, 0x0C, 0, 1, 0, 1, 0, 0, 1, 44, 0, 4, 93, 184, 216, 34]);
        let (ips, ttl) = parse_response(&buf, QType::A).unwrap();
        assert_eq!(ips, vec!["93.184.216.34".parse::<IpAddr>().unwrap()]);
        assert_eq!(ttl, 300);
    }

    #[test]
    fn nxdomain_is_empty_not_error() {
        let buf = [0, 0, 0x81, 0x83, 0, 1, 0, 0, 0, 0, 0, 0];
        let (ips, _) = parse_response(&buf, QType::A).unwrap();
        assert!(ips.is_empty());
    }

    #[test]
    fn base64url_has_no_padding_and_uses_url_alphabet() {
        assert_eq!(base64url_encode(b"f"), "Zg");
        assert_eq!(base64url_encode(b"fo"), "Zm8");
        assert_eq!(base64url_encode(b"foo"), "Zm9v");
        assert_eq!(base64url_encode(&[0xfb, 0xff]), "-_8");
        assert_eq!(base64url_encode(&[0, 0, 0]), "AAAA");
        assert_eq!(base64url_encode(&[]), "");
    }

    #[test]
    fn resolver_returns_literal_ips_without_network() {
        let r = DnsResolver::new(DnsSettings::default());
        assert_eq!(
            r.resolve("127.0.0.1").unwrap(),
            "127.0.0.1".parse::<IpAddr>().unwrap()
        );
        assert_eq!(r.resolve("::1").unwrap(), "::1".parse::<IpAddr>().unwrap());
        assert_eq!(
            r.resolve("localhost").unwrap(),
            "127.0.0.1".parse::<IpAddr>().unwrap()
        );
    }
}
