//! HTTP/1.x helper parsing and the plain-HTTP request rewriter (native port of
//! GreenTunnel 3.0.5 `core/http/{head,rewriter}.js`).

const MAX_HEAD_BYTES: usize = 64 * 1024;
const CRLF: &[u8] = b"\r\n";
const HEAD_TERMINATOR: &[u8] = b"\r\n\r\n";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestHead {
    pub method: String,
    pub target: String,
    pub version: String,
    pub headers: Vec<Header>,
}

fn is_valid_method(m: &str) -> bool {
    !m.is_empty()
        && m.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+.^_`|~-".contains(&b))
}

/// Parse the head of an HTTP/1.x request (request line + fields, no trailing
/// blank line).
pub fn parse_request_head(raw: &str) -> Result<RequestHead, String> {
    let mut lines = raw.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    if request_line.is_empty() {
        return Err("Empty HTTP request line".into());
    }
    let parts: Vec<&str> = request_line.split(' ').filter(|p| !p.is_empty()).collect();
    if parts.len() < 2 {
        return Err(format!("Malformed HTTP request line: {request_line:?}"));
    }
    let method = parts[0].to_string();
    let target = parts[1].to_string();
    let version = parts.get(2).copied().unwrap_or("HTTP/1.1").to_string();
    if !is_valid_method(&method) {
        return Err(format!("Invalid HTTP method: {method:?}"));
    }
    let mut headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let Some(sep) = line.find(':') else {
            return Err(format!("Malformed HTTP header: {line:?}"));
        };
        if sep < 1 {
            return Err(format!("Malformed HTTP header: {line:?}"));
        }
        headers.push(Header {
            name: line[..sep].to_string(),
            value: line[sep + 1..].trim().to_string(),
        });
    }
    Ok(RequestHead {
        method,
        target,
        version,
        headers,
    })
}

pub fn serialize_request_head(head: &RequestHead) -> String {
    let mut out = format!("{} {} {}\r\n", head.method, head.target, head.version);
    for h in &head.headers {
        out.push_str(&h.name);
        out.push_str(": ");
        out.push_str(&h.value);
        out.push_str("\r\n");
    }
    out.push_str("\r\n");
    out
}

pub fn get_header<'a>(head: &'a RequestHead, name: &str) -> Option<&'a str> {
    head.headers
        .iter()
        .find(|h| h.name.eq_ignore_ascii_case(name))
        .map(|h| h.value.as_str())
}

fn is_absolute_form(target: &str) -> bool {
    if let Some(i) = target.find("://") {
        let scheme = &target[..i];
        let mut chars = scheme.chars();
        match chars.next() {
            Some(c) if c.is_ascii_alphabetic() => {
                chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
            }
            _ => false,
        }
    } else {
        false
    }
}

/// Minimal absolute-URI split: scheme://host[:port]/path?query
fn split_absolute(target: &str) -> Result<(String, String), String> {
    let Some(scheme_end) = target.find("://") else {
        return Err(format!("Invalid absolute request target: {target}"));
    };
    let after = &target[scheme_end + 3..];
    let (authority, path) = match after.find(['/', '?', '#']) {
        Some(i) => (&after[..i], &after[i..]),
        None => (after, "/"),
    };
    if authority.is_empty() {
        return Err(format!("Invalid absolute request target: {target}"));
    }
    let path = path.split('#').next().unwrap_or("/");
    let path = if path.is_empty() { "/" } else { path };
    Ok((authority.to_string(), path.to_string()))
}

/// Turn a proxied request into one an origin server will accept: absolute-form
/// target becomes origin-form, proxy-only headers are dropped, and a `Host`
/// header is synthesized if the client relied on the absolute URI.
pub fn to_origin_form(head: &RequestHead) -> Result<RequestHead, String> {
    let mut headers: Vec<Header> = head
        .headers
        .iter()
        .filter(|h| {
            !h.name.eq_ignore_ascii_case("proxy-connection")
                && !h.name.eq_ignore_ascii_case("proxy-authorization")
        })
        .cloned()
        .collect();
    let mut target = head.target.clone();
    if is_absolute_form(&target) {
        let (authority, path) = split_absolute(&target)?;
        target = path;
        if get_header(head, "host").is_none() {
            headers.insert(
                0,
                Header {
                    name: "Host".into(),
                    value: authority,
                },
            );
        }
    }
    Ok(RequestHead {
        method: head.method.clone(),
        target,
        version: head.version.clone(),
        headers,
    })
}

/// Resolve the upstream host and port a proxied request is aimed at.
pub fn resolve_upstream(head: &RequestHead, default_port: u16) -> Result<(String, u16), String> {
    let authority = if is_absolute_form(&head.target) {
        split_absolute(&head.target)?.0
    } else {
        get_header(head, "host").unwrap_or("").to_string()
    };
    split_authority(&authority, default_port)
}

/// Split `host:port`, `[::1]:443` or a bare host.
pub fn split_authority(authority: &str, default_port: u16) -> Result<(String, u16), String> {
    let trimmed = authority.trim();
    if trimmed.is_empty() {
        return Err("Request has no target authority (missing Host header)".into());
    }
    if let Some(inner) = trimmed.strip_prefix('[') {
        let Some(end) = inner.find(']') else {
            return Err(format!("Malformed IPv6 authority: {authority}"));
        };
        let host = inner[..end].to_string();
        let rest = &inner[end + 1..];
        let port = if let Some(p) = rest.strip_prefix(':') {
            parse_port(p, authority)?
        } else {
            default_port
        };
        return Ok((host, port));
    }
    match trimmed.rfind(':') {
        Some(i) => {
            let host = trimmed[..i].to_string();
            if host.contains(':') {
                // bare IPv6 without brackets: treat whole as host
                Ok((trimmed.to_string(), default_port))
            } else {
                Ok((host, parse_port(&trimmed[i + 1..], authority)?))
            }
        }
        None => Ok((trimmed.to_string(), default_port)),
    }
}

fn parse_port(raw: &str, authority: &str) -> Result<u16, String> {
    match raw.parse::<u16>() {
        Ok(p) if p >= 1 => Ok(p),
        _ => Err(format!("Invalid port in authority: {authority}")),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Head,
    BodyLength,
    ChunkSize,
    ChunkData,
    ChunkCrlf,
    Trailers,
    Passthrough,
}

/// Rewrites every request head on a keep-alive proxy connection while
/// forwarding bodies byte-for-byte, tracking Content-Length / chunked framing.
#[derive(Debug)]
pub struct HttpRewriter {
    state: State,
    buffer: Vec<u8>,
    remaining: usize,
}

impl Default for HttpRewriter {
    fn default() -> Self {
        HttpRewriter {
            state: State::Head,
            buffer: Vec::new(),
            remaining: 0,
        }
    }
}

impl HttpRewriter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn transform(&mut self, chunk: &[u8]) -> Result<Vec<Vec<u8>>, String> {
        if self.buffer.len() + chunk.len() > MAX_HEAD_BYTES * 4 && self.state == State::Passthrough
        {
            // fast path for opaque upgraded connections
        }
        self.buffer.extend_from_slice(chunk);
        let mut out = Vec::new();
        loop {
            if self.state == State::Passthrough {
                if !self.buffer.is_empty() {
                    out.push(std::mem::take(&mut self.buffer));
                }
                return Ok(out);
            }
            let progressed = self.step(&mut out)?;
            if !progressed {
                return Ok(out);
            }
        }
    }

    pub fn flush(&mut self) -> Vec<Vec<u8>> {
        if self.buffer.is_empty() {
            Vec::new()
        } else {
            vec![std::mem::take(&mut self.buffer)]
        }
    }

    fn step(&mut self, out: &mut Vec<Vec<u8>>) -> Result<bool, String> {
        match self.state {
            State::Head => self.step_head(out),
            State::BodyLength | State::ChunkData => Ok(self.step_counted(out)),
            State::ChunkSize => self.step_chunk_size(out),
            State::ChunkCrlf => Ok(self.step_chunk_crlf(out)),
            State::Trailers => Ok(self.step_trailers(out)),
            State::Passthrough => Ok(false),
        }
    }

    fn find(&self, needle: &[u8]) -> Option<usize> {
        self.buffer.windows(needle.len()).position(|w| w == needle)
    }

    fn step_head(&mut self, out: &mut Vec<Vec<u8>>) -> Result<bool, String> {
        let Some(end) = self.find(HEAD_TERMINATOR) else {
            if self.buffer.len() > MAX_HEAD_BYTES {
                return Err(format!("HTTP request head exceeds {MAX_HEAD_BYTES} bytes"));
            }
            return Ok(false);
        };
        let raw = String::from_utf8_lossy(&self.buffer[..end]).into_owned();
        self.consume(end + HEAD_TERMINATOR.len());
        let parsed = parse_request_head(&raw)?;
        let head = to_origin_form(&parsed)?;
        out.push(serialize_request_head(&head).into_bytes());
        if get_header(&head, "upgrade").is_some() {
            self.state = State::Passthrough;
            return Ok(!self.buffer.is_empty() || true);
        }
        if let Some(enc) = get_header(&head, "transfer-encoding") {
            if enc.to_ascii_lowercase().contains("chunked") {
                self.state = State::ChunkSize;
                return Ok(true);
            }
        }
        if let Some(len) = get_header(&head, "content-length") {
            let parsed_len = len
                .trim()
                .parse::<usize>()
                .map_err(|_| format!("Invalid Content-Length: {len}"))?;
            self.remaining = parsed_len;
            self.state = if parsed_len > 0 {
                State::BodyLength
            } else {
                State::Head
            };
            return Ok(true);
        }
        self.state = State::Head;
        Ok(true)
    }

    fn step_counted(&mut self, out: &mut Vec<Vec<u8>>) -> bool {
        let take = self.remaining.min(self.buffer.len());
        if take > 0 {
            out.push(self.buffer[..take].to_vec());
            self.consume(take);
            self.remaining -= take;
        }
        if self.remaining > 0 {
            return false;
        }
        self.state = if self.state == State::BodyLength {
            State::Head
        } else {
            State::ChunkCrlf
        };
        true
    }

    fn step_chunk_size(&mut self, out: &mut Vec<Vec<u8>>) -> Result<bool, String> {
        let Some(end) = self.find(CRLF) else {
            if self.buffer.len() > MAX_HEAD_BYTES {
                return Err("Chunk size line is implausibly long".into());
            }
            return Ok(false);
        };
        let line = String::from_utf8_lossy(&self.buffer[..end]).into_owned();
        out.push(self.buffer[..end + CRLF.len()].to_vec());
        self.consume(end + CRLF.len());
        let hex = line.split(';').next().unwrap_or("").trim();
        let size =
            usize::from_str_radix(hex, 16).map_err(|_| format!("Invalid chunk size: {line:?}"))?;
        if size == 0 {
            self.state = State::Trailers;
        } else {
            self.remaining = size;
            self.state = State::ChunkData;
        }
        Ok(true)
    }

    fn step_chunk_crlf(&mut self, out: &mut Vec<Vec<u8>>) -> bool {
        if self.buffer.len() < CRLF.len() {
            return false;
        }
        out.push(self.buffer[..CRLF.len()].to_vec());
        self.consume(CRLF.len());
        self.state = State::ChunkSize;
        true
    }

    fn step_trailers(&mut self, out: &mut Vec<Vec<u8>>) -> bool {
        let Some(end) = self.find(CRLF) else {
            return false;
        };
        out.push(self.buffer[..end + CRLF.len()].to_vec());
        self.consume(end + CRLF.len());
        if end == 0 {
            self.state = State::Head;
        }
        true
    }

    fn consume(&mut self, bytes: usize) {
        self.buffer.drain(..bytes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_rewrites_absolute_form_request() {
        let raw = "GET http://example.com:80/path?q=1 HTTP/1.1\r\nHost: example.com\r\nProxy-Connection: keep-alive\r\nProxy-Authorization: Basic x\r\nX-Test: 1";
        let head = parse_request_head(raw).unwrap();
        assert_eq!(
            resolve_upstream(&head, 80).unwrap(),
            ("example.com".to_string(), 80)
        );
        let origin = to_origin_form(&head).unwrap();
        assert_eq!(origin.target, "/path?q=1");
        assert!(get_header(&origin, "proxy-connection").is_none());
        assert!(get_header(&origin, "proxy-authorization").is_none());
        assert_eq!(get_header(&origin, "host"), Some("example.com"));
        let wire = serialize_request_head(&origin);
        assert!(wire.starts_with("GET /path?q=1 HTTP/1.1\r\n"));
        assert!(wire.ends_with("\r\n\r\n"));
    }

    #[test]
    fn synthesizes_host_when_missing() {
        let head = parse_request_head("GET http://example.org/a HTTP/1.1").unwrap();
        let origin = to_origin_form(&head).unwrap();
        assert_eq!(get_header(&origin, "host"), Some("example.org"));
    }

    #[test]
    fn authority_splitting() {
        assert_eq!(
            split_authority("example.com", 443).unwrap(),
            ("example.com".into(), 443)
        );
        assert_eq!(
            split_authority("example.com:8443", 443).unwrap(),
            ("example.com".into(), 8443)
        );
        assert_eq!(
            split_authority("[::1]:8080", 80).unwrap(),
            ("::1".into(), 8080)
        );
        assert_eq!(split_authority("[::1]", 443).unwrap(), ("::1".into(), 443));
        assert!(split_authority("", 80).is_err());
        assert!(split_authority("example.com:0", 80).is_err());
        assert!(split_authority("example.com:99999", 80).is_err());
    }

    #[test]
    fn rewriter_handles_content_length_bodies_without_mangling() {
        let mut rw = HttpRewriter::new();
        let mut out = Vec::new();
        out.extend(
            rw.transform(
                b"POST http://a.test/upload HTTP/1.1\r\nHost: a.test\r\nContent-Length: 11\r\n\r\n",
            )
            .unwrap(),
        );
        out.extend(rw.transform(b"GET /not-a").unwrap());
        out.extend(rw.transform(b"-request").unwrap());
        out.extend(
            rw.transform(b"GET http://a.test/next HTTP/1.1\r\nHost: a.test\r\n\r\n")
                .unwrap(),
        );
        let joined: Vec<u8> = out.concat();
        let text = String::from_utf8_lossy(&joined);
        assert!(text.contains("POST /upload HTTP/1.1\r\n"));
        assert!(
            text.contains("GET /not-a-requestGET /next HTTP/1.1\r\n"),
            "body must be forwarded verbatim: {text:?}"
        );
    }

    #[test]
    fn rewriter_tracks_chunked_bodies() {
        let mut rw = HttpRewriter::new();
        let mut out = Vec::new();
        out.extend(rw.transform(b"POST http://a.test/c HTTP/1.1\r\nHost: a.test\r\nTransfer-Encoding: chunked\r\n\r\n").unwrap());
        out.extend(rw.transform(b"5\r\nhello\r\n0\r\n\r\n").unwrap());
        out.extend(
            rw.transform(b"GET /after HTTP/1.1\r\nHost: a.test\r\n\r\n")
                .unwrap(),
        );
        let text = String::from_utf8_lossy(&out.concat()).into_owned();
        assert!(text.contains("POST /c HTTP/1.1\r\n"));
        assert!(text.contains("5\r\nhello\r\n0\r\n\r\nGET /after HTTP/1.1\r\n"));
    }

    #[test]
    fn upgrade_switches_to_passthrough() {
        let mut rw = HttpRewriter::new();
        let first = rw
            .transform(
                b"GET http://a.test/ws HTTP/1.1\r\nHost: a.test\r\nUpgrade: websocket\r\n\r\n",
            )
            .unwrap();
        assert_eq!(first.len(), 1);
        let binary = vec![0u8, 1, 2, 3, 255, b'G', b'E', b'T'];
        let second = rw.transform(&binary).unwrap();
        assert_eq!(second, vec![binary]);
    }

    #[test]
    fn rejects_bad_requests() {
        assert!(parse_request_head("BADLINE").is_err());
        assert!(parse_request_head("GET / HTTP/1.1\r\nNoColonHeader").is_err());
        let mut rw = HttpRewriter::new();
        assert!(rw
            .transform(
                b"POST http://a.test/ HTTP/1.1\r\nHost: a.test\r\nContent-Length: nope\r\n\r\n"
            )
            .is_err());
    }
}
