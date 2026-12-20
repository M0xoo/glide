//! HTTP through `/usr/bin/curl` (TLS without a Rust TLS stack, like glide-update).
//!
//! Secrets never go in curl's arguments, which any process can read: the headers (the API key)
//! go in a config read from curl's stdin (`-K -`), the body in a private temp file. `-q` comes
//! first everywhere, so the user's `~/.curlrc` never changes what Glide sends.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

const CURL: &str = "/usr/bin/curl";
/// A stream that sends nothing for this long is dead (`--speed-limit 1 --speed-time`).
const STALL_S: &str = "180";
/// No answer takes longer than this, however it trickles.
const ANSWER_MAX_S: &str = "900";
/// Ends what `-w` appends after a page, so it can be told apart from the page.
const META: &str = "\n\u{1f}GLIDE-META\u{1f}";

/// Where the running curl is kept, so another thread can stop it (an interrupt).
pub type ChildSlot = Arc<Mutex<Option<Child>>>;

pub fn stop(slot: &ChildSlot) {
    if let Some(mut c) = slot.lock().unwrap_or_else(|p| p.into_inner()).take() {
        let _ = c.kill();
        let _ = c.wait();
    }
}

/// Keep `child` where [`stop`] finds it, unless the caller should stop already: whoever stops
/// a request either finds the child here or is seen by `should_stop` right after it's put here.
fn park(slot: &ChildSlot, child: Child, should_stop: &dyn Fn() -> bool) -> bool {
    *slot.lock().unwrap_or_else(|p| p.into_inner()) = Some(child);
    if should_stop() {
        stop(slot);
        return false;
    }
    true
}

/// Take the child back and reap it: `None` if someone stopped it meanwhile.
fn unpark(slot: &ChildSlot) -> Option<Option<i32>> {
    slot.lock().unwrap_or_else(|p| p.into_inner()).take().map(|mut c| {
        let _ = c.kill();
        c.wait().ok().and_then(|s| s.code())
    })
}

#[derive(Debug, PartialEq)]
pub enum Failure {
    /// The server answered with an error status; the body says why.
    Status(u16, String),
    /// No answer: couldn't connect, timed out, or the request was stopped.
    Transport(String),
}

/// A value for curl's config file: quoted, with `"` and `\` escaped.
fn quote(v: &str) -> String {
    let mut q = String::from("\"");
    for ch in v.chars() {
        match ch {
            '"' => q.push_str("\\\""),
            '\\' => q.push_str("\\\\"),
            '\n' | '\r' => {}
            c => q.push(c),
        }
    }
    q.push('"');
    q
}

pub fn config(headers: &[(&str, &str)]) -> String {
    headers.iter().map(|(k, v)| format!("header = {}\n", quote(&format!("{k}: {v}")))).collect()
}

/// Hex from /dev/urandom (names nobody can guess ahead).
pub fn random_hex(bytes: usize) -> String {
    let mut b = vec![0u8; bytes];
    if std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).is_err() {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0) ^ u128::from(std::process::id());
        b.iter_mut().enumerate().for_each(|(i, x)| *x = (t >> (i % 16 * 8)) as u8);
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// A temp file only this user can read, under a name nobody can guess, removed when dropped.
struct BodyFile(PathBuf);

impl BodyFile {
    fn new(body: &[u8]) -> Result<Self, String> {
        let path = std::env::temp_dir().join(format!("glide-api-{}.json", random_hex(12)));
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .map_err(|e| format!("can't write the request: {e}"))?;
        let file = Self(path); // From here on the file goes away whatever happens.
        f.write_all(body).map_err(|e| format!("can't write the request: {e}"))?;
        Ok(file)
    }
}

impl Drop for BodyFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// POST `body` to `url` and hand each line of a successful answer to `on_line` as it arrives
/// (return `false` to stop reading). Error answers come back whole as [`Failure::Status`].
/// `should_stop` is asked once the request is out: if it says stop, the request is cut.
pub fn post_lines(
    url: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    slot: &ChildSlot,
    should_stop: &dyn Fn() -> bool,
    mut on_line: impl FnMut(&str) -> bool,
) -> Result<(), Failure> {
    let file = BodyFile::new(body).map_err(Failure::Transport)?;
    let mut child = Command::new(CURL)
        .args(["-q", "-sS", "-N", "-g", "--include", "--connect-timeout", "10"])
        .args(["--speed-limit", "1", "--speed-time", STALL_S, "--max-time", ANSWER_MAX_S, "-X", "POST", "-K", "-"])
        .arg("--data-binary")
        .arg(format!("@{}", file.0.display()))
        .arg("--url")
        .arg(url)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| Failure::Transport(format!("can't run curl: {e}")))?;
    let (Some(mut stdin), Some(stdout), Some(mut stderr)) = (child.stdin.take(), child.stdout.take(), child.stderr.take()) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(Failure::Transport("curl started without pipes".into()));
    };
    let cfg = config(headers);
    // Drain stderr on the side so a chatty curl never blocks.
    let err_reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s);
        s
    });
    let _ = stdin.write_all(cfg.as_bytes());
    drop(stdin);
    if !park(slot, child, should_stop) {
        let _ = err_reader.join();
        return Err(Failure::Transport("stopped".into()));
    }
    let mut reader = BufReader::new(stdout);
    let status = read_head(&mut reader);
    let result = match status {
        Some(s) if (200..300).contains(&s) => {
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break Ok(()),
                    Ok(_) => {
                        if !on_line(&line) {
                            break Ok(());
                        }
                    }
                }
            }
        }
        Some(s) => {
            let mut rest = String::new();
            let _ = reader.read_to_string(&mut rest);
            Err(Failure::Status(s, rest))
        }
        None => Err(Failure::Transport(String::new())),
    };
    drop(reader);
    let code = unpark(slot);
    let err = err_reader.join().unwrap_or_default();
    drop(file);
    match result {
        Err(Failure::Transport(_)) | Ok(()) if code.is_none() => Err(Failure::Transport("stopped".into())),
        Err(Failure::Transport(_)) => Err(Failure::Transport(curl_error(&err, code.flatten()))),
        // Cut off mid-answer (network dropped, stalled, timed out): say why. Whether what
        // arrived is complete is for the caller to judge from the stream itself.
        Ok(()) if code.flatten().is_some_and(|c| c != 0) && !err.trim().is_empty() => Err(Failure::Transport(curl_error(&err, code.flatten()))),
        other => other,
    }
}

/// Status of the final response head (skipping `100 Continue` and a proxy's `200 Connection
/// established`), leaving the reader at the body.
fn read_head(r: &mut impl BufRead) -> Option<u16> {
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let status: u16 = line.split_whitespace().nth(1)?.parse().ok()?;
        let proxy = line.to_ascii_lowercase().contains("connection established");
        loop {
            let mut h = String::new();
            if r.read_line(&mut h).ok()? == 0 {
                return Some(status);
            }
            if h.trim().is_empty() {
                break;
            }
        }
        if !(100..200).contains(&status) && !proxy {
            return Some(status);
        }
    }
}

fn curl_error(stderr: &str, code: Option<i32>) -> String {
    let line = stderr.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or_default().trim();
    let line = line.trim_start_matches("curl: ");
    match (line.is_empty(), code) {
        (false, _) => line.to_string(),
        (true, Some(c)) => format!("curl failed ({c})"),
        (true, None) => "stopped".into(),
    }
}

/// One web page, as fetched (redirects are the caller's to follow).
#[derive(Debug, Default, PartialEq)]
pub struct Page {
    pub status: u16,
    pub content_type: String,
    /// Where a redirect points, if the page is one.
    pub redirect: String,
    pub body: Vec<u8>,
}

/// A plain GET for web pages: http(s) only (never `file://`), no URL globbing, no redirects
/// followed, at most `max_bytes` kept. `pin` (`::ip:port`, a `--connect-to` for any host)
/// is where curl connects, so a name checked once can't point somewhere else by the time curl
/// looks, however curl itself reads the host (`--resolve` only applies to the spelling curl
/// ends up with: `0177.0.0.1` became 127.0.0.1 and slipped past it). Host header and TLS name
/// stay the URL's.
pub fn get(url: &str, pin: Option<&str>, max_bytes: usize, timeout_s: u32, slot: &ChildSlot, should_stop: &dyn Fn() -> bool) -> Result<Page, String> {
    let mut cmd = Command::new(CURL);
    cmd.args(["-q", "--noproxy", "*", "-sS", "-g", "--compressed", "--proto", "=http,https", "--max-redirs", "0"])
        .args(["--max-time", &timeout_s.to_string(), "-A", "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Safari/605.1.15"])
        .args(["-H", "Accept-Language: en-US,en;q=0.9", "-w", &format!("{META}%{{http_code}}\u{1f}%{{content_type}}\u{1f}%{{redirect_url}}")]);
    if let Some(p) = pin {
        cmd.args(["--connect-to", p]);
    }
    let mut child = cmd
        .args(["--url", url])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("can't run curl: {e}"))?;
    let (Some(stdout), Some(mut stderr)) = (child.stdout.take(), child.stderr.take()) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err("curl started without pipes".into());
    };
    if !park(slot, child, should_stop) {
        return Err("stopped".into());
    }
    let mut out = Vec::new();
    let _ = stdout.take(max_bytes as u64 + 4096).read_to_end(&mut out);
    let code = unpark(slot);
    let mut err = String::new();
    let _ = stderr.read_to_string(&mut err);
    let Some(code) = code else { return Err("stopped".into()) };
    if out.is_empty() && code != Some(0) {
        return Err(curl_error(&err, code));
    }
    Ok(split_page(out, max_bytes))
}

/// Body and what `-w` appended. A page cut at `max_bytes` lost that part: taken as a 200.
fn split_page(mut out: Vec<u8>, max_bytes: usize) -> Page {
    let meta = META.as_bytes();
    let Some(at) = out.windows(meta.len()).rposition(|w| w == meta) else {
        out.truncate(max_bytes);
        return Page { status: 200, body: out, ..Default::default() };
    };
    let tail = String::from_utf8_lossy(&out[at + meta.len()..]).to_string();
    out.truncate(at.min(max_bytes));
    let mut parts = tail.split('\u{1f}');
    Page {
        status: parts.next().and_then(|s| s.trim().parse().ok()).unwrap_or(0),
        content_type: parts.next().unwrap_or_default().to_string(),
        redirect: parts.next().unwrap_or_default().trim().to_string(),
        body: out,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_quotes_headers() {
        assert_eq!(config(&[("Authorization", "Bearer sk-\"x\\")]), "header = \"Authorization: Bearer sk-\\\"x\\\\\"\n");
    }

    #[test]
    fn skips_interim_and_proxy_heads() {
        let raw = "HTTP/1.1 200 Connection established\r\n\r\nHTTP/1.1 100 Continue\r\n\r\nHTTP/2 401\r\ncontent-type: application/json\r\n\r\n{\"error\":1}";
        let mut r = BufReader::new(raw.as_bytes());
        assert_eq!(read_head(&mut r), Some(401));
        let mut rest = String::new();
        r.read_to_string(&mut rest).unwrap();
        assert_eq!(rest, "{\"error\":1}");
    }

    #[test]
    fn splits_a_page_from_what_curl_appended() {
        let mut raw = b"<html>hi</html>".to_vec();
        raw.extend_from_slice(format!("{META}301\u{1f}text/html\u{1f}https://example.com/next").as_bytes());
        let p = split_page(raw, 1000);
        assert_eq!((p.status, p.content_type.as_str(), p.redirect.as_str(), p.body.as_slice()), (301, "text/html", "https://example.com/next", &b"<html>hi</html>"[..]));
        let cut = split_page(b"0123456789".to_vec(), 4);
        assert_eq!((cut.status, cut.body.as_slice()), (200, &b"0123"[..]));
    }

    #[test]
    fn body_files_are_private_unguessable_and_cleaned_up() {
        let f = BodyFile::new(b"{}").unwrap();
        let path = f.0.clone();
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(path.file_name().unwrap().to_string_lossy().len() > "glide-api-.json".len() + 20);
        drop(f);
        assert!(!path.exists());
    }

    /// The pin wins however the URL spells its host, and the Host header stays the URL's.
    #[test]
    fn the_pin_decides_where_curl_connects() {
        use std::io::Write;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = std::thread::spawn(move || {
            let mut hosts = Vec::new();
            for _ in 0..2 {
                let (conn, _) = listener.accept().unwrap();
                let mut r = BufReader::new(conn.try_clone().unwrap());
                let mut line = String::new();
                while r.read_line(&mut line).unwrap() > 2 {
                    if let Some(h) = line.strip_prefix("Host: ") {
                        hosts.push(h.trim().to_string());
                    }
                    line.clear();
                }
                let _ = (&conn).write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
            }
            hosts
        });
        let slot = ChildSlot::default();
        let pin = format!("::127.0.0.1:{port}");
        // Not a lookup of example.com, nor 10.0.0.1 (curl rewrites 0x0a.1 to that): the pin.
        for url in [format!("http://example.com:{port}/"), format!("http://0x0a.1:{port}/")] {
            let p = get(&url, Some(&pin), 1000, 5, &slot, &|| false).unwrap();
            assert_eq!((p.status, p.body.as_slice()), (200, &b"ok"[..]), "{url}");
        }
        assert_eq!(seen.join().unwrap(), [format!("example.com:{port}"), format!("10.0.0.1:{port}")]);
        // A pin to a dead address fails rather than falling back to the name.
        let dead = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let r = get(&format!("http://127.0.0.1:{port}/"), Some(&format!("::127.0.0.1:{dead}")), 1000, 5, &slot, &|| false);
        assert!(r.as_ref().map_or(true, |p| p.status == 0), "{:?}", r.map(|p| p.status));
    }

    #[test]
    fn a_stop_already_asked_for_cuts_the_request_at_once() {
        // Nothing listens on port 9: without the stop, curl would wait to connect.
        let slot = ChildSlot::default();
        let t = std::time::Instant::now();
        let r = post_lines("http://10.255.255.1:9/", &[], b"{}", &slot, &|| true, |_| true);
        assert_eq!(r, Err(Failure::Transport("stopped".into())));
        assert!(t.elapsed() < std::time::Duration::from_secs(2));
        assert!(slot.lock().unwrap().is_none());
    }
}
