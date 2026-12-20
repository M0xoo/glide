//! The two web tools every API session gets: `web_search` (DuckDuckGo's HTML results) and
//! `web_fetch` (a page as plain text). Nothing else: no shell, no files.

use super::curl::{self, ChildSlot};
use serde_json::{json, Value};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, ToSocketAddrs};

pub const SEARCH: &str = "web_search";
pub const FETCH: &str = "web_fetch";
const RESULTS: usize = 8;
const PAGE_BYTES: usize = 3_000_000;
const PAGE_CHARS: usize = 20_000;
/// Redirects a page may go through before Glide gives up on it.
const MAX_REDIRECTS: usize = 5;

pub fn tools() -> Vec<Value> {
    vec![
        super::chat::function_tool(
            SEARCH,
            "Search the web. Returns the top results: title, URL and a snippet each.",
            &json!({ "type": "object", "properties": { "query": { "type": "string", "description": "What to search for" } }, "required": ["query"] }),
        ),
        super::chat::function_tool(
            FETCH,
            "Read a web page (http or https) as plain text, up to 20,000 characters.",
            &json!({ "type": "object", "properties": { "url": { "type": "string", "description": "The page's full URL" } }, "required": ["url"] }),
        ),
    ]
}

/// Run one of the web tools; `None` if `name` isn't one. `should_stop`: see [`curl::get`].
pub fn run(name: &str, input: &Value, slot: &ChildSlot, should_stop: &dyn Fn() -> bool) -> Option<Result<String, String>> {
    match name {
        SEARCH => Some(search(input["query"].as_str().unwrap_or_default(), slot, should_stop)),
        FETCH => Some(fetch(input["url"].as_str().unwrap_or_default(), slot, should_stop)),
        _ => None,
    }
}

fn search(query: &str, slot: &ChildSlot, should_stop: &dyn Fn() -> bool) -> Result<String, String> {
    let query = query.trim();
    if query.is_empty() {
        return Err("Give a query.".into());
    }
    let url = format!("https://html.duckduckgo.com/html/?q={}", percent_encode(query));
    let page = curl::get(&url, None, 1_500_000, 15, slot, should_stop)?;
    let results = parse_results(&String::from_utf8_lossy(&page.body));
    if results.is_empty() {
        return Ok(format!("No results for \"{query}\". Try other words, or web_fetch a site you know."));
    }
    Ok(results
        .iter()
        .take(RESULTS)
        .enumerate()
        .map(|(i, (title, url, snippet))| format!("{}. {title}\n   {url}\n   {snippet}", i + 1))
        .collect::<Vec<_>>()
        .join("\n"))
}

/// (title, url, snippet) from DuckDuckGo's HTML results page.
pub fn parse_results(html: &str) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    for chunk in html.split("class=\"result__a\"").skip(1) {
        let Some(href) = attr(chunk, "href") else { continue };
        let url = result_url(&href);
        if url.contains("duckduckgo.com/y.js") || !url.starts_with("http") {
            continue; // Ads.
        }
        let title = chunk.split_once('>').and_then(|(_, rest)| rest.split_once("</a>")).map(|(t, _)| text_of(t)).unwrap_or_default();
        let snippet = chunk
            .split_once("class=\"result__snippet\"")
            .and_then(|(_, rest)| rest.split_once('>'))
            .and_then(|(_, rest)| rest.split_once("</a>"))
            .map(|(s, _)| text_of(s))
            .unwrap_or_default();
        out.push((title, url, snippet));
    }
    out
}

fn attr(tag: &str, name: &str) -> Option<String> {
    let start = tag.find(&format!("{name}=\""))? + name.len() + 2;
    let end = tag[start..].find('"')? + start;
    Some(decode_entities(&tag[start..end]))
}

/// DuckDuckGo sometimes links through a redirect: `//duckduckgo.com/l/?uddg=<target>&…`.
fn result_url(href: &str) -> String {
    if let Some(i) = href.find("uddg=") {
        let enc = href[i + 5..].split('&').next().unwrap_or_default();
        return percent_decode(enc);
    }
    if let Some(rest) = href.strip_prefix("//") {
        return format!("https://{rest}");
    }
    href.to_string()
}

fn fetch(url: &str, slot: &ChildSlot, should_stop: &dyn Fn() -> bool) -> Result<String, String> {
    let mut url = url.trim().to_string();
    let mut hops = 0;
    // Redirects are followed here, not by curl, so every hop gets the same checks.
    let page = loop {
        let target = Target::parse(&url)?;
        let pin = target.check()?;
        let page = curl::get(&url, Some(&pin), PAGE_BYTES, 20, slot, should_stop)?;
        if !(300..400).contains(&page.status) || page.redirect.is_empty() {
            break page;
        }
        hops += 1;
        if hops > MAX_REDIRECTS {
            return Err(format!("{url} redirects more than {MAX_REDIRECTS} times."));
        }
        url = page.redirect;
    };
    let (ctype, body) = (page.content_type, page.body);
    if page.status >= 400 {
        return Err(format!("{url} answered {}.", page.status));
    }
    let raw = String::from_utf8_lossy(&body);
    let html = ctype.contains("html") || (ctype.is_empty() && raw.trim_start().get(..200).unwrap_or(&raw).to_ascii_lowercase().contains("<html"));
    let text = if html { html_to_text(&raw) } else { raw.trim().to_string() };
    if text.is_empty() {
        return Ok(format!("{url} has no readable text ({}).", if ctype.is_empty() { "unknown type" } else { ctype.trim() }));
    }
    let total = text.chars().count();
    let mut out: String = text.chars().take(PAGE_CHARS).collect();
    if total > PAGE_CHARS {
        out.push_str(&format!("\n[… cut: {total} characters in all]"));
    }
    Ok(out)
}

/// Crude but quick: drop scripts, styles and tags, keep line breaks where blocks end.
pub fn html_to_text(html: &str) -> String {
    let mut s = html.to_string();
    for tag in ["script", "style", "noscript", "svg", "head", "template"] {
        s = strip_element(&s, tag);
    }
    let mut out = String::with_capacity(s.len() / 3);
    let mut rest = s.as_str();
    while let Some(lt) = rest.find('<') {
        out.push_str(&rest[..lt]);
        let Some(gt) = rest[lt..].find('>') else {
            rest = "";
            break;
        };
        let tag = rest[lt + 1..lt + gt].trim_start_matches('/').to_ascii_lowercase();
        let name: String = tag.chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
        if matches!(name.as_str(), "p" | "br" | "div" | "li" | "tr" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "section" | "article" | "header" | "footer" | "table" | "ul" | "ol" | "pre" | "blockquote") {
            out.push('\n');
        } else if matches!(name.as_str(), "td" | "th") {
            out.push(' ');
        }
        rest = &rest[lt + gt + 1..];
    }
    out.push_str(rest);
    let text = decode_entities(&out);
    let mut lines: Vec<String> = Vec::new();
    for l in text.lines() {
        let l = l.split_whitespace().collect::<Vec<_>>().join(" ");
        if !l.is_empty() {
            lines.push(l);
        }
    }
    lines.join("\n")
}

/// Where a fetch goes: only http(s), only to a public address.
#[derive(Debug, PartialEq)]
struct Target {
    host: String,
    port: u16,
}

impl Target {
    fn parse(url: &str) -> Result<Self, String> {
        let (scheme, rest) = url.split_once("://").ok_or("Only http and https pages can be read.")?;
        let default_port = match scheme.to_ascii_lowercase().as_str() {
            "http" => 80,
            "https" => 443,
            _ => return Err("Only http and https pages can be read.".into()),
        };
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        if authority.contains('@') {
            return Err("Pages with a user name or password in the address aren't read.".into());
        }
        let (host, port) = match authority.strip_prefix('[') {
            Some(v6) => {
                let (h, after) = v6.split_once(']').ok_or("That address isn't valid.")?;
                (h.to_string(), after.strip_prefix(':').map(str::to_string))
            }
            None => match authority.rsplit_once(':') {
                Some((h, p)) => (h.to_string(), Some(p.to_string())),
                None => (authority.to_string(), None),
            },
        };
        let port = match port.filter(|p| !p.is_empty()) {
            Some(p) => p.parse().map_err(|_| "That address isn't valid.")?,
            None => default_port,
        };
        // curl doesn't apply a `--resolve` pin for `name` to `name.`, so a trailing dot would let
        // curl look the name up again itself (DNS rebinding): refuse it rather than rewrite the URL.
        if host.ends_with('.') {
            return Err(format!("{host} ends with a dot: give the address without it."));
        }
        // curl percent-decodes host names; nothing public needs `%` in one (nor an IPv6 zone).
        if host.contains('%') {
            return Err("That address isn't valid.".into());
        }
        let host = host.to_ascii_lowercase();
        if host.is_empty() {
            return Err("That address isn't valid.".into());
        }
        // Numeric spellings other than a plain dotted quad (octal `0177.0.0.1`, hex `0x7f.1`,
        // short `127.1`, a bare `2130706433`) are read one way by the system resolver and
        // another by curl: refuse them outright. An IPv6 address was in brackets.
        let numeric = host.split('.').all(|l| l.chars().all(|c| c.is_ascii_digit()) || l.strip_prefix("0x").is_some_and(|h| h.chars().all(|c| c.is_ascii_hexdigit())));
        if numeric && !is_dotted_quad(&host) {
            return Err(format!("{host} isn't a plain address: write an IP as four numbers (like 93.184.215.14) or use the site's name."));
        }
        Ok(Self { host, port })
    }

    /// Refuse anything on this Mac or its network; the `--connect-to` entry (`::ip:port`) that
    /// pins curl to the address checked.
    fn check(&self) -> Result<String, String> {
        let refuse = || Err(format!("{} is on this Mac or a private network: web_fetch only reads public pages.", self.host));
        if self.host == "localhost" || [".localhost", ".local", ".internal", ".lan", ".home.arpa"].iter().any(|s| self.host.ends_with(s)) {
            return refuse();
        }
        if let Ok(ip) = self.host.parse::<IpAddr>() {
            return if is_public(ip) { Ok(self.pin(ip)) } else { refuse() };
        }
        let addrs: Vec<IpAddr> = (self.host.as_str(), self.port).to_socket_addrs().map_err(|e| format!("Can't find {}: {e}", self.host))?.map(|a| a.ip()).collect();
        let Some(first) = addrs.first() else { return Err(format!("Can't find {}.", self.host)) };
        // One private answer is enough to refuse: the name can't be trusted to stay public.
        if !addrs.iter().all(|ip| is_public(*ip)) {
            return refuse();
        }
        Ok(self.pin(*first))
    }

    fn pin(&self, ip: IpAddr) -> String {
        match ip {
            IpAddr::V6(v6) => format!("::[{v6}]:{}", self.port),
            IpAddr::V4(v4) => format!("::{v4}:{}", self.port),
        }
    }
}

/// Four decimal numbers 0–255 without leading zeros: the one IPv4 spelling everyone reads alike.
fn is_dotted_quad(host: &str) -> bool {
    let parts: Vec<&str> = host.split('.').collect();
    parts.len() == 4 && parts.iter().all(|p| !p.is_empty() && p.len() <= 3 && p.chars().all(|c| c.is_ascii_digit()) && (p.len() == 1 || !p.starts_with('0')) && p.parse::<u16>().is_ok_and(|n| n <= 255))
}

/// Reachable on the public internet: not loopback, private, link-local, shared (CGNAT),
/// unspecified, multicast, documentation or reserved space.
fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public_v4(v4);
            }
            let s = v6.segments();
            // NAT64 (64:ff9b::/96) and 6to4 (2002::/16) carry an IPv4 address: judge that.
            if s[0] == 0x64 && s[1] == 0xff9b && s[2..6] == [0, 0, 0, 0] {
                return is_public_v4(Ipv4Addr::new((s[6] >> 8) as u8, s[6] as u8, (s[7] >> 8) as u8, s[7] as u8));
            }
            if s[0] == 0x2002 {
                return is_public_v4(Ipv4Addr::new((s[1] >> 8) as u8, s[1] as u8, (s[2] >> 8) as u8, s[2] as u8));
            }
            // 0000::/8 is reserved: ::, ::1, IPv4-compatible ::/96 (`::127.0.0.1`), IPv4-translated
            // ::ffff:0:0:0/96. IPv4-mapped and NAT64, the ones with a public use, are judged above.
            if s[0] & 0xff00 == 0 {
                return false;
            }
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00 // unique local
                || (s[0] & 0xffc0) == 0xfe80 // link-local
                || (s[0] & 0xffc0) == 0xfec0 // site-local (old)
                || (s[0] == 0x2001 && s[1] == 0x0db8) // documentation
                || v6 == Ipv6Addr::new(0, 0, 0, 0, 0, 0xffff, 0, 0))
        }
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_documentation()
        || a == 0
        || (a == 100 && (64..128).contains(&b)) // shared address space (CGNAT)
        || (a == 192 && b == 0 && c == 0) // IETF protocol assignments
        || (a == 198 && (18..20).contains(&b)) // benchmarking
        || a >= 240) // reserved
}

fn strip_element(s: &str, tag: &str) -> String {
    let lower = s.to_ascii_lowercase();
    let (open, close) = (format!("<{tag}"), format!("</{tag}"));
    let mut out = String::with_capacity(s.len());
    let mut at = 0;
    while let Some(i) = lower[at..].find(&open).map(|i| i + at) {
        out.push_str(&s[at..i]);
        match lower[i..].find(&close).map(|j| j + i) {
            Some(j) => at = lower[j..].find('>').map_or(s.len(), |k| j + k + 1),
            None => {
                at = s.len();
                break;
            }
        }
    }
    out.push_str(&s[at.min(s.len())..]);
    out
}

fn text_of(fragment: &str) -> String {
    html_to_text(fragment).replace('\n', " ")
}

pub fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        // In bytes: `;` is ASCII, so where it is is a char boundary (a cut at 12 bytes may not be).
        let end = rest.bytes().take(12).position(|b| b == b';');
        let decoded = end.and_then(|e| {
            let ent = &rest[1..e];
            let ch = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" | "#39" => Some('\''),
                "nbsp" => Some(' '),
                "mdash" => Some('—'),
                "ndash" => Some('–'),
                "hellip" => Some('…'),
                "rsquo" => Some('’'),
                "lsquo" => Some('‘'),
                "ldquo" => Some('“'),
                "rdquo" => Some('”'),
                _ => ent
                    .strip_prefix("#x")
                    .or_else(|| ent.strip_prefix("#X"))
                    .and_then(|h| u32::from_str_radix(h, 16).ok())
                    .or_else(|| ent.strip_prefix('#').and_then(|d| d.parse().ok()))
                    .and_then(char::from_u32),
            }?;
            Some((ch, e + 1))
        });
        match decoded {
            Some((ch, len)) => {
                out.push(ch);
                rest = &rest[len..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

pub fn percent_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            b' ' => "+".into(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => {
                let hex = |c: u8| (c as char).to_digit(16);
                match (hex(b[i + 1]), hex(b[i + 2])) {
                    (Some(h), Some(l)) => {
                        out.push((h * 16 + l) as u8);
                        i += 3;
                        continue;
                    }
                    _ => out.push(b'%'),
                }
            }
            b'+' => out.push(b' '),
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_duckduckgo_results() {
        let html = r#"<div class="result"><h2><a rel="nofollow" class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fdocs.rs%2Fserde_json&amp;rut=x">serde_json &amp; <b>Rust</b></a></h2>
            <a class="result__snippet" href="x">A JSON <b>serialization</b> file format.</a></div>
            <div class="result"><a rel="nofollow" class="result__a" href="https://github.com/serde-rs/json">GitHub</a><a class="result__snippet" href="y">Strongly typed JSON</a></div>"#;
        let r = parse_results(html);
        assert_eq!(r[0], ("serde_json & Rust".into(), "https://docs.rs/serde_json".into(), "A JSON serialization file format.".into()));
        assert_eq!(r[1].1, "https://github.com/serde-rs/json");
    }

    #[test]
    fn turns_html_into_text() {
        let t = html_to_text("<html><head><title>x</title></head><body><script>var a=1<2;</script><h1>Hello&nbsp;there</h1><p>It&#39;s <b>here</b>.</p><style>p{}</style><ul><li>one</li><li>two</li></ul></body></html>");
        assert_eq!(t, "Hello there\nIt's here.\none\ntwo");
    }

    #[test]
    fn encodes_queries() {
        assert_eq!(percent_encode("a b&c/é"), "a+b%26c%2F%C3%A9");
        assert_eq!(percent_decode("a%20b%2Fc%C3%A9"), "a b/cé");
        assert_eq!(percent_decode("100%"), "100%");
    }

    #[test]
    fn refuses_anything_but_web_pages() {
        let slot = ChildSlot::default();
        assert!(fetch("file:///etc/passwd", &slot, &|| false).is_err());
        assert!(fetch("ftp://x", &slot, &|| false).is_err());
    }

    #[test]
    fn entities_next_to_wide_characters_dont_panic() {
        assert_eq!(decode_entities("&amp;中文字"), "&中文字");
        assert_eq!(decode_entities("a & 中文字中文字 ; b"), "a & 中文字中文字 ; b");
        assert_eq!(decode_entities("&中文字;"), "&中文字;");
        assert_eq!(html_to_text("<p>&amp;中文字</p>"), "&中文字");
    }

    #[test]
    fn web_fetch_refuses_this_mac_and_private_networks() {
        let slot = ChildSlot::default();
        for url in [
            "http://127.0.0.1:11434/api/tags",
            "http://localhost/",
            "http://LOCALHOST./x",
            "http://printer.local/",
            "http://10.0.0.1/",
            "http://172.16.5.4/",
            "http://192.168.1.1/",
            "http://169.254.169.254/latest/meta-data/",
            "http://100.64.0.1/",
            "http://0.0.0.0/",
            "http://[::1]/",
            "http://[fd00::1]/",
            "http://[fe80::1]/",
            "http://[::ffff:127.0.0.1]/",
            "http://[64:ff9b::a00:1]/",
            "http://[::]/",
            "http://user:pw@example.com/",
            "http://[::127.0.0.1]/",
            "http://[::a9fe:a9fe]/",
            "http://[::ffff:0:7f00:1]/",
            "http://[::ffff:a9fe:a9fe]/",
            "http://[64:ff9b::7f00:1]/",
        ] {
            let e = fetch(url, &slot, &|| false).unwrap_err();
            assert!(e.contains("public pages") || e.contains("user name") || e.contains("ends with a dot"), "{url}: {e}");
        }
    }

    /// curl doesn't apply `--resolve example.com:…` to `example.com.`: it would look the name up
    /// again itself and could land on this Mac. Such hosts never reach curl.
    #[test]
    fn web_fetch_refuses_hosts_curl_would_resolve_past_the_pin() {
        let slot = ChildSlot::default();
        for url in ["http://example.com./", "http://EXAMPLE.COM./x", "https://example.com.:443/", "http://example.com../", "http://1.1.1.1./"] {
            let e = fetch(url, &slot, &|| false).unwrap_err();
            assert!(e.contains("ends with a dot"), "{url}: {e}");
        }
        for url in ["http://example.com%2e/", "http://127.0.0.%31/", "http://[fe80::1%25en0]/"] {
            assert_eq!(Target::parse(url), Err("That address isn't valid.".to_string()), "{url}");
        }
    }

    #[test]
    fn public_addresses_pass_and_pin_the_address() {
        assert!(is_public("1.1.1.1".parse().unwrap()) && is_public("2606:4700::1111".parse().unwrap()));
        assert!(!is_public("100.100.1.1".parse().unwrap()) && !is_public("198.18.0.1".parse().unwrap()));
        assert!(!is_public("::127.0.0.1".parse().unwrap()) && !is_public("::8.8.8.8".parse().unwrap()) && !is_public("::ffff:0:808:808".parse().unwrap()));
        assert!(is_public("::ffff:8.8.8.8".parse().unwrap()) && is_public("64:ff9b::808:808".parse().unwrap()));
        assert_eq!(Target::parse("https://Example.com:8443/a?b").unwrap(), Target { host: "example.com".into(), port: 8443 });
        assert_eq!(Target::parse("http://[2606:4700::1111]/x").unwrap(), Target { host: "2606:4700::1111".into(), port: 80 });
        assert_eq!(Target { host: "1.1.1.1".into(), port: 443 }.check(), Ok("::1.1.1.1:443".to_string()));
        assert_eq!(Target { host: "2606:4700::1111".into(), port: 80 }.check(), Ok("::[2606:4700::1111]:80".to_string()));
        // Names made of hex letters are names, not numbers.
        assert_eq!(Target::parse("https://cafe.de/").unwrap().host, "cafe.de");
        assert_eq!(Target::parse("http://8.8.8.8/").unwrap().host, "8.8.8.8");
    }

    /// The system resolver reads `0177.0.0.1` as 177.0.0.1 (public) while curl reads it as octal
    /// 127.0.0.1: such spellings are refused before any lookup.
    #[test]
    fn web_fetch_refuses_numeric_hosts_that_arent_a_plain_dotted_quad() {
        let slot = ChildSlot::default();
        for url in ["http://0177.0.0.1:8080/", "http://0177.0.0.01/", "http://0x7f.1/", "http://0x7F000001/", "http://2130706433/", "http://127.1/", "http://1.1.1.1.1/", "http://256.1.1.1/", "http://08.8.8.8/"] {
            let e = fetch(url, &slot, &|| false).unwrap_err();
            assert!(e.contains("isn't a plain address"), "{url}: {e}");
        }
    }

    /// Network: a public page through a redirect (http → https).
    #[test]
    #[ignore]
    fn fetches_a_public_page_through_redirects() {
        // github.com sends http to https with a 301.
        let text = fetch("http://github.com/", &ChildSlot::default(), &|| false).unwrap();
        assert!(text.contains("GitHub"), "{}", text.chars().take(300).collect::<String>());
    }
}
