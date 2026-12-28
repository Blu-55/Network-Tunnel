//! In-process HTTP proxy server (native GreenTunnel equivalent).

use super::dns::DnsResolver;
use super::frag::fragment_client_hello;
use super::http::{
    get_header, parse_request_head, resolve_upstream, split_authority, to_origin_form, HttpRewriter,
};
use super::{GtConfig, SharedLog};
use polling::{Event, Events, Poller};
use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const MAX_HEAD_BYTES: usize = 64 * 1024;
const CONNECTION_ESTABLISHED: &[u8] = b"HTTP/1.1 200 Connection Established\r\n\r\n";
const MAX_CONNECTIONS: usize = 128;
// Share the same socket handles with the relay threads and shutdown path.
type ConnectionSockets = (Arc<TcpStream>, Option<Arc<TcpStream>>);
type Connections = Arc<Mutex<HashMap<u64, ConnectionSockets>>>;
const LISTENER_EVENT: Event = Event::readable(0);

struct RegisteredListener {
    socket: TcpListener,
    poller: Arc<Poller>,
}

impl RegisteredListener {
    fn new(socket: TcpListener) -> std::io::Result<Self> {
        socket.set_nonblocking(true)?;
        let poller = Arc::new(Poller::new()?);
        // SAFETY: this guard unregisters the socket before it is closed.
        unsafe { poller.add(&socket, LISTENER_EVENT)? };
        Ok(Self { socket, poller })
    }
}

impl Drop for RegisteredListener {
    fn drop(&mut self) {
        let _ = self.poller.delete(&self.socket);
    }
}

struct Connection {
    id: u64,
    sockets: Connections,
}

impl Connection {
    fn set_upstream(&self, stream: &Arc<TcpStream>) -> Result<(), String> {
        let mut table = self.sockets.lock().map_err(|e| e.to_string())?;
        let (_, upstream) = table.get_mut(&self.id).ok_or("proxy is stopping")?;
        *upstream = Some(stream.clone());
        Ok(())
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        if let Ok(mut table) = self.sockets.lock() {
            table.remove(&self.id);
        }
    }
}

pub struct GtServer {
    stop: Arc<AtomicBool>,
    poller: Arc<Poller>,
    addr: SocketAddr,
    thread: Option<JoinHandle<()>>,
    log: SharedLog,
    sockets: Connections,
}

impl GtServer {
    /// Binds the listener immediately so bind errors are reported synchronously,
    /// then accepts connections on a background thread.
    pub fn start(cfg: GtConfig, log: SharedLog) -> Result<Self, String> {
        let listener = TcpListener::bind((cfg.host.as_str(), cfg.port))
            .map_err(|e| format!("could not listen on {}:{}: {e}", cfg.host, cfg.port))?;
        let addr = listener
            .local_addr()
            .map_err(|e| format!("local_addr failed: {e}"))?;
        let listener = RegisteredListener::new(listener)
            .map_err(|e| format!("could not monitor proxy listener: {e}"))?;
        let poller = listener.poller.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        let log_thread = log.clone();
        let resolver = Arc::new(DnsResolver::new(cfg.dns.clone()));
        let shared_cfg = Arc::new(cfg);
        let sockets = Connections::default();
        let accepted = sockets.clone();
        let thread = thread::Builder::new()
            .name("gt-proxy-accept".into())
            .spawn(move || {
                log_thread.push(format!(
                    "green-tunnel (native {}) listening on {}",
                    super::GT_VERSION,
                    addr
                ));
                let mut id = 0_u64;
                let mut events = Events::with_capacity(std::num::NonZeroUsize::MIN);
                while !stop_thread.load(Ordering::Relaxed) {
                    events.clear();
                    match listener.poller.wait(&mut events, None) {
                        Ok(0) => continue,
                        Ok(_) => {}
                        Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                        Err(e) => {
                            log_thread.push(format!("proxy listener wait failed: {e}"));
                            break;
                        }
                    }
                    while !stop_thread.load(Ordering::Relaxed) {
                        match listener.socket.accept() {
                            Ok((stream, peer)) => {
                                // Winsock can inherit nonblocking mode from the
                                // listener. Relay workers use blocking I/O with
                                // timeouts; WouldBlock must not become a busy loop.
                                if let Err(error) = stream.set_nonblocking(false) {
                                    log_thread.push(format!("connection {peer}: {error}"));
                                    continue;
                                }
                                let stream = Arc::new(stream);
                                let Ok(mut table) = accepted.lock() else {
                                    break;
                                };
                                if table.len() >= MAX_CONNECTIONS {
                                    continue;
                                }
                                id += 1;
                                table.insert(id, (stream.clone(), None));
                                drop(table);
                                let connection = Connection {
                                    id,
                                    sockets: accepted.clone(),
                                };
                                let cfg = Arc::clone(&shared_cfg);
                                let resolver = Arc::clone(&resolver);
                                let log = log_thread.clone();
                                let _ = thread::Builder::new().name("gt-proxy-conn".into()).spawn(
                                    move || {
                                        if let Err(e) = handle_connection(
                                            stream,
                                            &cfg,
                                            &resolver,
                                            &log,
                                            &connection,
                                        ) {
                                            log.push(format!("connection {peer}: {e}"));
                                        }
                                    },
                                );
                            }
                            Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                            Err(e)
                                if matches!(
                                    e.kind(),
                                    ErrorKind::Interrupted
                                        | ErrorKind::ConnectionAborted
                                        | ErrorKind::ConnectionReset
                                ) =>
                            {
                                continue
                            }
                            Err(e) => {
                                log_thread.push(format!("proxy accept failed: {e}"));
                                return;
                            }
                        }
                    }
                    if let Err(e) = listener.poller.modify(&listener.socket, LISTENER_EVENT) {
                        log_thread.push(format!("could not rearm proxy listener: {e}"));
                        break;
                    }
                }
                log_thread.push("green-tunnel (native) stopped");
            })
            .map_err(|e| format!("failed to start proxy thread: {e}"))?;
        Ok(GtServer {
            stop,
            poller,
            addr,
            thread: Some(thread),
            log,
            sockets,
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn log(&self) -> SharedLog {
        self.log.clone()
    }

    pub fn stop(&mut self) {
        if let Some(t) = self.thread.take() {
            self.stop.store(true, Ordering::Relaxed);
            let _ = self.poller.notify();
            let _ = t.join();
        }
        if let Ok(mut table) = self.sockets.lock() {
            for (_, (client, upstream)) in table.drain() {
                if let Some(upstream) = upstream {
                    let _ = upstream.shutdown(Shutdown::Both);
                }
                let _ = client.shutdown(Shutdown::Both);
            }
        }
    }
}

impl Drop for GtServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn handle_connection(
    client: Arc<TcpStream>,
    cfg: &GtConfig,
    resolver: &DnsResolver,
    log: &SharedLog,
    connection: &Connection,
) -> Result<(), String> {
    let mut client_io = client.as_ref();
    client.set_nodelay(true).ok();
    let connect_timeout = Duration::from_millis(cfg.connect_timeout_ms);
    client
        .set_read_timeout(Some(Duration::from_millis(500)))
        .ok();
    let (raw_head, rest) = read_request_head(client_io, connect_timeout)?;
    let head = parse_request_head(&raw_head)?;

    if head.method.eq_ignore_ascii_case("CONNECT") {
        let (host, port) = split_authority(&head.target, 443)?;
        let ip = resolver.resolve(&host)?;
        let upstream = Arc::new(connect_ip(ip, port, connect_timeout)?);
        let mut upstream_io = upstream.as_ref();
        connection.set_upstream(&upstream)?;
        upstream.set_nodelay(true).ok();
        client_io
            .write_all(CONNECTION_ESTABLISHED)
            .map_err(|e| format!("client write: {e}"))?;
        client_io.flush().ok();

        let hello = if !rest.is_empty() {
            rest
        } else {
            read_chunk(client_io, connect_timeout)?
        };
        let pieces = fragment_client_hello(&hello, cfg.fragment);
        if pieces.len() > 1 {
            let unit = if cfg.fragment.tls_records {
                "records"
            } else {
                "segments"
            };
            log.push(format!(
                "{host}: split ClientHello into {} {}",
                pieces.len(),
                unit
            ));
        }
        for piece in pieces {
            upstream_io
                .write_all(&piece)
                .map_err(|e| format!("upstream write: {e}"))?;
            upstream_io.flush().ok();
            if cfg.fragment.delay_ms > 0 {
                thread::sleep(Duration::from_millis(cfg.fragment.delay_ms));
            }
        }
        tunnel(client, upstream, Duration::from_millis(cfg.idle_timeout_ms));
        return Ok(());
    }

    if head.target.is_empty() {
        return Err("empty request target".into());
    }
    if cfg.https_only {
        let body = "GreenTunnel is running in HTTPS-only mode.\n";
        let resp = format!(
            "HTTP/1.1 403 Forbidden\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        client_io.write_all(resp.as_bytes()).ok();
        client_io.flush().ok();
        return Err("blocked plain HTTP request".into());
    }

    let (host, port) = resolve_upstream(&head, 80)?;
    let ip = resolver.resolve(&host)?;
    let upstream = Arc::new(connect_ip(ip, port, connect_timeout)?);
    connection.set_upstream(&upstream)?;
    upstream.set_nodelay(true).ok();

    // Feed the complete original head + leftover bytes through the rewriter so
    // the first request is rewritten exactly like every keep-alive request.
    let mut initial = Vec::with_capacity(raw_head.len() + 4 + rest.len());
    initial.extend_from_slice(raw_head.as_bytes());
    initial.extend_from_slice(b"\r\n\r\n");
    initial.extend_from_slice(&rest);

    let mut rewriter = HttpRewriter::new();
    let mut up_write = upstream.as_ref();
    for piece in rewriter.transform(&initial)? {
        up_write
            .write_all(&piece)
            .map_err(|e| format!("upstream write: {e}"))?;
    }
    up_write.flush().ok();

    // Downstream: raw relay of origin responses.
    let client_w = client.clone();
    let upstream_read = upstream.clone();
    let idle = Duration::from_millis(cfg.idle_timeout_ms);
    let down = thread::Builder::new()
        .name("gt-http-down".into())
        .spawn(move || raw_copy(&upstream_read, &client_w, idle))
        .map_err(|e| format!("spawn downstream: {e}"))?;

    // Upstream request direction: parse/rewrite heads, forward bodies verbatim.
    let mut buf = [0u8; 16 * 1024];
    let mut last = Instant::now();
    loop {
        if last.elapsed() >= idle {
            break;
        }
        match client_io.read(&mut buf) {
            Ok(0) => {
                for piece in rewriter.flush() {
                    let _ = up_write.write_all(&piece);
                }
                let _ = up_write.flush();
                let _ = up_write.shutdown(Shutdown::Write);
                break;
            }
            Ok(n) => {
                last = Instant::now();
                for piece in rewriter.transform(&buf[..n])? {
                    up_write
                        .write_all(&piece)
                        .map_err(|e| format!("upstream write: {e}"))?;
                }
                up_write.flush().ok();
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => continue,
            Err(_) => {
                let _ = up_write.shutdown(Shutdown::Both);
                break;
            }
        }
    }
    let _ = down.join();
    Ok(())
}

fn read_request_head(
    mut client: &TcpStream,
    timeout: Duration,
) -> Result<(String, Vec<u8>), String> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let started = Instant::now();
    loop {
        if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..pos]).into_owned();
            let rest = buf[pos + 4..].to_vec();
            return Ok((head, rest));
        }
        if buf.len() > MAX_HEAD_BYTES {
            return Err(format!("Request head exceeds {MAX_HEAD_BYTES} bytes"));
        }
        if started.elapsed() > timeout && !buf.is_empty() {
            return Err("timed out reading request head".into());
        }
        match client.read(&mut chunk) {
            Ok(0) => return Err("Client closed before sending a complete request head".into()),
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                if started.elapsed() > timeout {
                    return Err("timed out reading request head".into());
                }
            }
            Err(e) => return Err(format!("read error: {e}")),
        }
    }
}

fn read_chunk(mut client: &TcpStream, timeout: Duration) -> Result<Vec<u8>, String> {
    let mut buf = vec![0u8; 16 * 1024];
    let started = Instant::now();
    loop {
        match client.read(&mut buf) {
            Ok(0) => return Err("Client closed before sending any payload".into()),
            Ok(n) => {
                buf.truncate(n);
                return Ok(buf);
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                if started.elapsed() > timeout {
                    return Err("timed out waiting for client payload".into());
                }
            }
            Err(e) => return Err(format!("read error: {e}")),
        }
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn connect_ip(ip: IpAddr, port: u16, timeout: Duration) -> Result<TcpStream, String> {
    TcpStream::connect_timeout(&SocketAddr::new(ip, port), timeout)
        .map_err(|e| format!("connect {ip}:{port} failed: {e}"))
}

fn tunnel(client: Arc<TcpStream>, upstream: Arc<TcpStream>, idle: Duration) {
    let client_write = client.clone();
    let upstream_read = upstream.clone();
    let down = thread::Builder::new()
        .name("gt-tunnel-down".into())
        .spawn(move || raw_copy(&upstream_read, &client_write, idle));
    raw_copy(&client, &upstream, idle);
    if let Ok(handle) = down {
        let _ = handle.join();
    }
}

fn raw_copy(mut src: &TcpStream, mut dst: &TcpStream, idle: Duration) {
    // A blocking read wakes for data, timeout, or shutdown. There is no need
    // to wake twice a second for every idle browser connection.
    if src
        .set_read_timeout(Some(idle.max(Duration::from_millis(1))))
        .is_err()
    {
        let _ = src.shutdown(Shutdown::Both);
        let _ = dst.shutdown(Shutdown::Both);
        return;
    }
    let mut buf = [0u8; 16 * 1024];
    loop {
        match src.read(&mut buf) {
            Ok(0) => {
                let _ = dst.shutdown(Shutdown::Write);
                break;
            }
            Ok(n) => {
                if dst.write_all(&buf[..n]).is_err() {
                    let _ = src.shutdown(Shutdown::Both);
                    let _ = dst.shutdown(Shutdown::Both);
                    break;
                }
                let _ = dst.flush();
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => {
                let _ = src.shutdown(Shutdown::Both);
                let _ = dst.shutdown(Shutdown::Both);
                break;
            }
        }
    }
}

/// Convenience for tests and callers that only need the proxy address.
pub fn default_resolver(settings: super::dns::DnsSettings) -> DnsResolver {
    DnsResolver::new(settings)
}

#[allow(dead_code)]
fn _head_host(head: &super::http::RequestHead) -> Option<&str> {
    get_header(head, "host")
}

#[allow(dead_code)]
fn _origin(head: &super::http::RequestHead) -> Result<super::http::RequestHead, String> {
    to_origin_form(head)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn config() -> GtConfig {
        GtConfig {
            port: 0,
            quiet: true,
            ..Default::default()
        }
    }

    fn echo_server() -> (u16, JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let h = thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                if let Ok(n) = s.read(&mut buf) {
                    if n > 0 {
                        let _ = s.write_all(&buf[..n]);
                    }
                }
            }
        });
        (port, h)
    }

    fn read_until_closed(s: &mut TcpStream) -> Vec<u8> {
        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        s.set_read_timeout(Some(Duration::from_secs(3))).ok();
        loop {
            match s.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => out.extend_from_slice(&buf[..n]),
            }
        }
        out
    }

    fn read_http_head(s: &mut TcpStream) -> String {
        let mut out = Vec::new();
        let mut byte = [0u8; 1];
        s.set_read_timeout(Some(Duration::from_secs(3))).ok();
        while s.read_exact(&mut byte).is_ok() {
            out.push(byte[0]);
            if out.ends_with(b"\r\n\r\n") {
                break;
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    #[test]
    fn connect_tunnel_echoes_payload_unchanged() {
        let (echo_port, echo_handle) = echo_server();
        let server = GtServer::start(config(), SharedLog::new()).unwrap();
        let mut client = TcpStream::connect(server.local_addr()).unwrap();
        write!(
            client,
            "CONNECT 127.0.0.1:{echo_port} HTTP/1.1\r\nHost: 127.0.0.1:{echo_port}\r\n\r\n"
        )
        .unwrap();
        let head = read_http_head(&mut client);
        assert!(head.starts_with("HTTP/1.1 200"), "head={head:?}");
        let payload = b"GET / HTTP/1.1\r\nHost: x\r\n\r\n";
        client.write_all(payload).unwrap();
        let mut got = vec![0u8; payload.len()];
        client
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        client.read_exact(&mut got).unwrap();
        assert_eq!(&got, payload);
        let _ = echo_handle.join();
    }

    #[test]
    fn connect_tunnel_fragments_client_hello_and_preserves_bytes() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let echo_port = listener.local_addr().unwrap().port();
        let received = Arc::new(std::sync::Mutex::new(Vec::new()));
        let received_thread = Arc::clone(&received);
        let handle = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_millis(800))).ok();
            let mut total = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                match s.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        total.extend_from_slice(&buf[..n]);
                        // 3 records of 5+40, 5+40, 5+35 bytes = 130 bytes
                        if total.len() >= 130 {
                            break;
                        }
                    }
                }
            }
            *received_thread.lock().unwrap() = total.clone();
            let _ = s.write_all(&total);
        });
        let cfg = GtConfig {
            port: 0,
            quiet: true,
            fragment: super::super::frag::FragmentSettings {
                enabled: true,
                size: 40,
                tls_records: true,
                delay_ms: 0,
            },
            ..Default::default()
        };
        let server = GtServer::start(cfg, SharedLog::new()).unwrap();
        let mut client = TcpStream::connect(server.local_addr()).unwrap();
        write!(
            client,
            "CONNECT 127.0.0.1:{echo_port} HTTP/1.1\r\nHost: 127.0.0.1:{echo_port}\r\n\r\n"
        )
        .unwrap();
        let head = read_http_head(&mut client);
        assert!(head.starts_with("HTTP/1.1 200"));
        let mut hello = vec![0u8; 120];
        hello[0] = 0x16;
        hello[1] = 0x03;
        hello[2] = 0x01;
        hello[3..5].copy_from_slice(&115u16.to_be_bytes());
        hello[5] = 0x01;
        for (i, b) in hello.iter_mut().enumerate().skip(6) {
            *b = (i % 251) as u8;
        }
        client.write_all(&hello).unwrap();
        let mut got = vec![0u8; 130];
        client
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        client.read_exact(&mut got).unwrap();
        // The upstream receives valid re-framed records (3 records of 5+40, 5+40, 5+35)
        let _ = handle.join();
        let received = received.lock().unwrap().clone();
        assert_eq!(received.len(), 3 * 5 + 120 - 5);
        assert_eq!(&received[0..3], &[0x16, 0x03, 0x01]);
        // Echoed stream is the re-framed records, not the original single record
        assert_eq!(got.len(), received.len());
        assert_eq!(got, received);
    }

    #[test]
    fn plain_http_proxy_rewrites_absolute_form_and_relays_body() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin_port = listener.local_addr().unwrap().port();
        let seen = Arc::new(std::sync::Mutex::new(String::new()));
        let seen_thread = Arc::clone(&seen);
        let handle = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            while s.read_exact(&mut byte).is_ok() {
                head.push(byte[0]);
                if head.ends_with(b"\r\n\r\n") {
                    break;
                }
            }
            let mut body = [0u8; 5];
            s.read_exact(&mut body).unwrap();
            *seen_thread.lock().unwrap() = String::from_utf8_lossy(&head).into_owned();
            let body_text = String::from_utf8_lossy(&body).into_owned();
            let _ = write!(
                s,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body_text.len(),
                body_text
            );
        });
        let server = GtServer::start(config(), SharedLog::new()).unwrap();
        let mut client = TcpStream::connect(server.local_addr()).unwrap();
        write!(
            client,
            "POST http://127.0.0.1:{origin_port}/submit?x=1 HTTP/1.1\r\nHost: 127.0.0.1:{origin_port}\r\nProxy-Connection: keep-alive\r\nContent-Length: 5\r\n\r\nhello"
        )
        .unwrap();
        let mut response = Vec::new();
        client
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut buf = [0u8; 1024];
        loop {
            match client.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    response.extend_from_slice(&buf[..n]);
                    if response.windows(5).any(|w| w == b"hello") && response.starts_with(b"HTTP/")
                    {
                        // got response body
                        if response.ends_with(b"hello") {
                            break;
                        }
                    }
                }
            }
        }
        let _ = handle.join();
        let seen = seen.lock().unwrap().clone();
        assert!(
            seen.starts_with("POST /submit?x=1 HTTP/1.1\r\n"),
            "seen={seen:?}"
        );
        assert!(!seen.to_ascii_lowercase().contains("proxy-connection"));
        let response_text = String::from_utf8_lossy(&response);
        assert!(
            response_text.starts_with("HTTP/1.1 200 OK"),
            "response={response_text:?}"
        );
        assert!(response_text.ends_with("hello"));
    }

    #[test]
    fn https_only_rejects_plain_http() {
        let server = GtServer::start(
            GtConfig {
                port: 0,
                https_only: true,
                quiet: true,
                ..Default::default()
            },
            SharedLog::new(),
        )
        .unwrap();
        let mut client = TcpStream::connect(server.local_addr()).unwrap();
        client
            .write_all(b"GET http://example.com/ HTTP/1.1\r\nHost: example.com\r\n\r\n")
            .unwrap();
        let response = read_until_closed(&mut client);
        let text = String::from_utf8_lossy(&response);
        assert!(text.starts_with("HTTP/1.1 403 Forbidden"), "text={text:?}");
    }

    #[test]
    fn port_already_in_use_reports_error() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let err = GtServer::start(
            GtConfig {
                port,
                ..Default::default()
            },
            SharedLog::new(),
        )
        .err();
        assert!(err.is_some());
        let msg = err.unwrap();
        assert!(msg.contains(&port.to_string()), "msg={msg}");
    }

    #[test]
    fn stop_closes_an_established_connect_tunnel() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let origin = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut payload = [0; 5];
            stream.read_exact(&mut payload).unwrap();
            stream.write_all(&payload).unwrap();
            stream.read(&mut payload)
        });
        let mut server = GtServer::start(config(), SharedLog::new()).unwrap();
        let mut client = TcpStream::connect(server.local_addr()).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        write!(client, "CONNECT 127.0.0.1:{port} HTTP/1.1\r\n\r\n").unwrap();
        assert!(read_http_head(&mut client).contains("200"));
        client.write_all(b"hello").unwrap();
        let mut reply = [0; 5];
        client.read_exact(&mut reply).unwrap();
        assert_eq!(&reply, b"hello");
        server.stop();
        match client.read(&mut reply) {
            Ok(0) => {}
            Err(error) if error.kind() == ErrorKind::ConnectionReset => {}
            other => panic!("tunnel did not close on disconnect: {other:?}"),
        }
        match origin.join().unwrap() {
            Ok(0) => {}
            Err(error) if error.kind() == ErrorKind::ConnectionReset => {}
            other => panic!(
                "origin did not close on disconnect: {other:?}; {}",
                server.log().tail(10)
            ),
        }
    }

    #[test]
    fn stop_releases_the_listening_port() {
        let mut server = GtServer::start(config(), SharedLog::new()).unwrap();
        let addr = server.local_addr();
        server.stop();
        // The port must be free again immediately after stop returns.
        let rebind = TcpListener::bind(addr);
        assert!(rebind.is_ok(), "port was not released: {:?}", rebind.err());
    }
}
