//! A small HTTP/1.1 client for plain-http servers on this Mac: Glide's MCP server and Ollama's
//! model list. No process to spawn, no TLS; anything remote goes through curl (see `curl.rs`).

use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Where an in-flight request's socket is kept, so another thread can cut it (an interrupt).
pub type CancelSlot = Arc<Mutex<Option<TcpStream>>>;

pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Reply {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

/// `http://host[:port]/path` → (host, port, path).
pub fn split_url(url: &str) -> Result<(String, u16, String), String> {
    let rest = url.strip_prefix("http://").ok_or_else(|| format!("only http:// is supported here: {url}"))?;
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], rest[i..].to_string()),
        None => (rest, "/".to_string()),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if !h.ends_with(']') || h.starts_with('[') => (h, p.parse::<u16>().map_err(|_| format!("bad port in {url}"))?),
        _ => (authority, 80),
    };
    Ok((host.trim_start_matches('[').trim_end_matches(']').to_string(), port, path))
}

/// One request; the connection closes after it. `connect` bounds connecting, `read` each read
/// (`None`: wait as long as it takes, e.g. a tool waiting on the user).
pub fn request(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
    connect: Duration,
    read: Option<Duration>,
    cancel: Option<(&CancelSlot, &dyn Fn() -> bool)>,
) -> Result<Reply, String> {
    let (host, port, path) = split_url(url)?;
    let addrs: Vec<_> = (host.as_str(), port).to_socket_addrs().map_err(|e| format!("can't resolve {host}: {e}"))?.collect();
    // "localhost" may resolve to ::1 first while the server listens on 127.0.0.1 only.
    let mut last = format!("can't connect to {host}:{port}");
    let mut stream = None;
    for a in addrs {
        match TcpStream::connect_timeout(&a, connect) {
            Ok(s) => {
                stream = Some(s);
                break;
            }
            Err(e) => last = format!("can't connect to {host}:{port}: {e}"),
        }
    }
    let mut s = stream.ok_or(last)?;
    let _ = s.set_nodelay(true);
    s.set_read_timeout(read).map_err(|e| e.to_string())?;
    if let Some((slot, should_stop)) = cancel {
        *slot.lock().unwrap_or_else(|p| p.into_inner()) = s.try_clone().ok();
        // Whoever cuts requests either finds this socket in the slot or is seen here.
        if should_stop() {
            self::cancel(slot);
            return Err("stopped".into());
        }
    }
    let result = exchange(&mut s, method, &host, port, &path, headers, body);
    if let Some((slot, _)) = cancel {
        slot.lock().unwrap_or_else(|p| p.into_inner()).take();
    }
    result
}

/// Cut whatever request is using `slot`.
pub fn cancel(slot: &CancelSlot) {
    if let Some(s) = slot.lock().unwrap_or_else(|p| p.into_inner()).take() {
        let _ = s.shutdown(Shutdown::Both);
    }
}

fn exchange(s: &mut TcpStream, method: &str, host: &str, port: u16, path: &str, headers: &[(&str, &str)], body: Option<&[u8]>) -> Result<Reply, String> {
    let host = if host.contains(':') { format!("[{host}]") } else { host.to_string() };
    let mut head = format!("{method} {path} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n");
    for (k, v) in headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    if let Some(b) = body {
        head.push_str(&format!("Content-Length: {}\r\n", b.len()));
    }
    head.push_str("\r\n");
    let mut out = head.into_bytes();
    out.extend_from_slice(body.unwrap_or_default());
    s.write_all(&out).map_err(|e| format!("request failed: {e}"))?;
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).map_err(|e| format!("no answer: {e}"))?;
    parse_reply(&raw)
}

pub fn parse_reply(raw: &[u8]) -> Result<Reply, String> {
    let end = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or("the answer was cut off")?;
    let head = String::from_utf8_lossy(&raw[..end]);
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse::<u16>().ok())
        .ok_or("not an HTTP answer")?;
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect();
    let mut body = raw[end + 4..].to_vec();
    let chunked = headers.iter().any(|(k, v)| k.eq_ignore_ascii_case("transfer-encoding") && v.to_ascii_lowercase().contains("chunked"));
    if chunked {
        body = dechunk(&body);
    }
    Ok(Reply { status, headers, body })
}

fn dechunk(mut b: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(nl) = b.windows(2).position(|w| w == b"\r\n") {
        let size_hex = String::from_utf8_lossy(&b[..nl]);
        let Ok(size) = usize::from_str_radix(size_hex.split(';').next().unwrap_or("").trim(), 16) else { break };
        b = &b[nl + 2..];
        if size == 0 || b.len() < size {
            out.extend_from_slice(&b[..size.min(b.len())]);
            break;
        }
        out.extend_from_slice(&b[..size]);
        b = b.get(size + 2..).unwrap_or_default();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_urls() {
        assert_eq!(split_url("http://127.0.0.1:5000/mcp").unwrap(), ("127.0.0.1".into(), 5000, "/mcp".into()));
        assert_eq!(split_url("http://localhost").unwrap(), ("localhost".into(), 80, "/".into()));
        assert_eq!(split_url("http://[::1]:11434/api/tags").unwrap(), ("::1".into(), 11434, "/api/tags".into()));
        assert!(split_url("https://example.com").is_err());
    }

    #[test]
    fn brackets_ipv6_hosts_and_stops_when_asked() {
        let l = std::net::TcpListener::bind("[::1]:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let got = std::thread::spawn(move || {
            let (mut c, _) = l.accept().unwrap();
            let mut buf = [0u8; 512];
            let n = c.read(&mut buf).unwrap();
            let _ = c.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
            String::from_utf8_lossy(&buf[..n]).to_string()
        });
        request("GET", &format!("http://[::1]:{port}/x"), &[], None, Duration::from_secs(1), Some(Duration::from_secs(2)), None).unwrap();
        assert!(got.join().unwrap().contains(&format!("Host: [::1]:{port}\r\n")));
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", l.local_addr().unwrap());
        let slot = CancelSlot::default();
        assert_eq!(request("GET", &url, &[], None, Duration::from_secs(1), None, Some((&slot, &|| true))).err().as_deref(), Some("stopped"));
    }

    #[test]
    fn reads_plain_and_chunked_replies() {
        let r = parse_reply(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}").unwrap();
        assert_eq!((r.status, r.body.as_slice(), r.header("content-type")), (200, &b"{}"[..], Some("application/json")));
        let r = parse_reply(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nWiki\r\n5\r\npedia\r\n0\r\n\r\n").unwrap();
        assert_eq!(r.body, b"Wikipedia");
    }
}
