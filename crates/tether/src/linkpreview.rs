//! Link previews for texts: the title, site, description and picture of a web page, fetched by the
//! computer (never by the window, whose page can't reach the network). Pages are fetched with the
//! system's curl, like updates (exec.rs), so Tether still carries no HTTP or TLS stack of its own.
//!
//! A text's link is untrusted. What keeps a preview harmless:
//! - only http and https, no user names or passwords in the link;
//! - the name is looked up here and every address it has must be on the public internet (no
//!   loopback, private, link-local or other special ranges); curl is then pinned to that address
//!   with `--resolve`, so a second lookup can't point it somewhere else (DNS rebinding);
//! - redirects are followed here, at most `MAX_REDIRECTS`, each checked the same way;
//! - `-q` (no ~/.curlrc), no cookies, no proxy, a time limit, and a size cap: reading stops at the
//!   end of the page's head or at `HTML_CAP`; pictures stop at `IMAGE_CAP`;
//! - the picture is decoded here with size limits and saved again as a small JPEG, so the window
//!   only ever loads our own file.
//!
//! Each link is fetched once: the result (also "no preview") is kept in
//! `<data>/tether/link-previews` (folder 0700, files 0600), at most `CACHE_MAX` links.

use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{LazyLock, Mutex},
    time::{Duration, SystemTime},
};

use anyhow::{bail, Context, Result};
use futures_util::{
    future::{BoxFuture, Shared},
    FutureExt,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::{io::AsyncReadExt, process::Command, sync::Semaphore};
use url::Url;

const MAX_REDIRECTS: usize = 5;
/// The head of a page is all a preview needs; most end within the first 100 KB.
const HTML_CAP: usize = 1024 * 1024;
const IMAGE_CAP: usize = 4 * 1024 * 1024;
const MAX_URL: usize = 2048;
/// For the whole preview, picture included.
const TOTAL_TIME: Duration = Duration::from_secs(15);
const REQUEST_TIME: u64 = 8;
const CACHE_MAX: usize = 500;
const KEEP_OK: Duration = Duration::from_secs(14 * 24 * 3600);
/// A page that had no preview (or was down) is asked again after this.
const KEEP_NONE: Duration = Duration::from_secs(12 * 3600);
/// Fits a preview card twice over on a HiDPI screen.
const IMAGE_BOX: (u32, u32) = (640, 400);
const USER_AGENT: &str = "Mozilla/5.0 (compatible; Tether link preview)";

/// What the window shows under a text.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Preview {
    pub url: String,
    pub title: String,
    pub description: String,
    pub site: String,
    /// Our own JPEG copy of the page's picture.
    pub image: Option<PathBuf>,
    pub width: u32,
    pub height: u32,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    url: String,
    /// Milliseconds since 1970.
    fetched: u64,
    preview: Option<Preview>,
}

/// Which addresses a fetch may reach. Tests and the window tests' stand-in web server live on
/// 127.0.0.1, so they allow loopback; nothing else ever does.
#[derive(Debug, Clone, Copy, Default)]
pub struct Guard {
    pub allow_loopback: bool,
}

impl Guard {
    fn from_env() -> Self {
        Guard {
            allow_loopback: std::env::var_os("TETHER_PREVIEW_ALLOW_LOOPBACK").is_some(),
        }
    }

    fn allows(&self, ip: IpAddr) -> bool {
        is_public(ip) || (self.allow_loopback && ip.is_loopback())
    }
}

/// True for addresses on the public internet; false for everything a link must not reach from
/// this computer: loopback, private networks, link-local, carrier NAT, multicast, documentation
/// and benchmarking ranges, and IPv6 forms that carry such an IPv4 address.
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public_v4(v4);
            }
            let s = v6.segments();
            !(v6.is_unspecified()
                || v6.is_loopback()
                || v6.is_multicast()
                // IPv4-compatible (deprecated), ::/96
                || (s[..6] == [0; 6])
                // Unique local fc00::/7, link-local fe80::/10, site-local fec0::/10
                || (s[0] & 0xfe00) == 0xfc00
                || (s[0] & 0xffc0) == 0xfe80
                || (s[0] & 0xffc0) == 0xfec0
                // Discard 100::/64
                || (s[0] == 0x100 && s[1..4] == [0; 3])
                // NAT64 64:ff9b::/96 and 64:ff9b:1::/48 wrap IPv4 addresses
                || (s[0] == 0x64 && s[1] == 0xff9b)
                // Teredo 2001::/32, documentation 2001:db8::/32, ORCHID and benchmarking 2001:2::/48
                || (s[0] == 0x2001 && (s[1] == 0 || s[1] == 0xdb8 || s[1] == 2 || (s[1] & 0xfff0) == 0x10))
                // 6to4 2002::/16 wraps an IPv4 address
                || s[0] == 0x2002)
        }
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_broadcast()
        || ip.is_documentation()
        || a == 0
        // Carrier-grade NAT 100.64.0.0/10
        || (a == 100 && (b & 0xc0) == 64)
        // IETF protocol assignments 192.0.0.0/24
        || (a == 192 && b == 0 && c == 0)
        // Benchmarking 198.18.0.0/15
        || (a == 198 && (b & 0xfe) == 18)
        // Reserved 240.0.0.0/4
        || a >= 240)
}

/// A link a preview may be fetched for: http or https, a host, no user name or password.
pub fn check_url(raw: &str) -> Result<Url> {
    if raw.len() > MAX_URL {
        bail!("link too long");
    }
    let url = Url::parse(raw).context("not a link")?;
    if !matches!(url.scheme(), "http" | "https") {
        bail!("only web links");
    }
    if !url.username().is_empty() || url.password().is_some() {
        bail!("links with a user name are not fetched");
    }
    if url.host().is_none() {
        bail!("no host");
    }
    Ok(url)
}

/// Looks the host up and returns the address to pin curl to, refusing the link if any of its
/// addresses is not public: one private record among public ones is how rebinding tricks start.
async fn resolve(url: &Url, guard: Guard) -> Result<SocketAddr> {
    let port = url.port_or_known_default().context("no port")?;
    let addrs: Vec<SocketAddr> = match url.host() {
        Some(url::Host::Ipv4(ip)) => vec![SocketAddr::new(ip.into(), port)],
        Some(url::Host::Ipv6(ip)) => vec![SocketAddr::new(ip.into(), port)],
        Some(url::Host::Domain(name)) => {
            if (name.eq_ignore_ascii_case("localhost") || name.ends_with(".localhost"))
                && !guard.allow_loopback
            {
                bail!("refused: local address");
            }
            tokio::time::timeout(
                Duration::from_secs(4),
                tokio::net::lookup_host((name, port)),
            )
            .await
            .context("name lookup took too long")??
            .collect()
        }
        None => bail!("no host"),
    };
    if addrs.is_empty() {
        bail!("name not found");
    }
    if let Some(bad) = addrs.iter().find(|a| !guard.allows(a.ip())) {
        bail!("refused: {} is not a public address", bad.ip());
    }
    Ok(addrs[0])
}

struct Response {
    status: u16,
    content_type: String,
    location: Option<String>,
    body: Vec<u8>,
}

/// One request, no redirects followed. `stop` says when enough of the body has arrived.
async fn request(
    url: &Url,
    addr: SocketAddr,
    accept: &str,
    cap: usize,
    stop: fn(&[u8]) -> bool,
) -> Result<Response> {
    let curl = crate::exec::which("curl").context("curl is not installed")?;
    let host = url.host_str().context("no host")?;
    // curl wants IPv6 literals in brackets in --resolve, and the host as written in the link.
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let ip = match addr.ip() {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => format!("[{v6}]"),
    };
    let pin = format!("{host}:{}:{ip}", addr.port());
    let mut child = Command::new(curl)
        // -q first: ignore ~/.curlrc, which could turn on cookies, a proxy or redirects.
        // Braces and square brackets in a link are literal. Only fetch the URL we checked.
        .args([
            "-q",
            "--globoff",
            "-sS",
            "--proto",
            "=http,https",
            "--max-redirs",
            "0",
        ])
        .args([
            "--connect-timeout",
            "4",
            "--max-time",
            &REQUEST_TIME.to_string(),
        ])
        .args(["--noproxy", "*", "--resolve", &pin, "-A", USER_AGENT])
        .args(["-H", &format!("Accept: {accept}")])
        // Headers, then the body, both on stdout.
        .args(["-D", "-", "-o", "-", "--", url.as_str()])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .context("couldn't run curl")?;
    let mut out = child.stdout.take().context("no output")?;
    let mut buf = Vec::with_capacity(64 * 1024);
    let mut chunk = vec![0u8; 32 * 1024];
    let mut head_start = 0;
    let mut scan = 0;
    let mut final_head = None;
    // Where `stop` looks next: only new bytes (plus a few, for a marker split between reads).
    let mut checked = 0;
    loop {
        let n = out.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        // curl includes informational replies such as 103 Early Hints before the response.
        // Count all the headers towards the same limit and scan each byte only once.
        while final_head.is_none() {
            let Some(i) = find(&buf[scan..], b"\r\n\r\n") else {
                if buf.len() > 64 * 1024 {
                    bail!("headers too long");
                }
                scan = head_start.max(buf.len().saturating_sub(3));
                break;
            };
            let end = scan + i + 4;
            if end > 64 * 1024 {
                bail!("headers too long");
            }
            let status = String::from_utf8_lossy(&buf[head_start..end])
                .lines()
                .next()
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|s| s.parse::<u16>().ok())
                .context("no status")?;
            if (100..200).contains(&status) && status != 101 {
                head_start = end;
                scan = end;
            } else {
                final_head = Some((end, status));
            }
        }
        if let Some((h, _)) = final_head {
            let body = &buf[h..];
            if body.len() >= cap || stop(&body[checked..]) {
                buf.truncate(h + body.len().min(cap));
                break;
            }
            checked = body.len().saturating_sub(8);
        }
    }
    // Enough read (or the end): don't wait for the rest of a big page.
    let _ = child.start_kill();
    let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
    let (h, status) = final_head.context("no answer")?;
    let head = String::from_utf8_lossy(&buf[head_start..h]);
    let lines = head.lines().skip(1);
    let mut content_type = String::new();
    let mut location = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let v = v.trim();
            if k.eq_ignore_ascii_case("content-type") {
                content_type = v.to_ascii_lowercase();
            } else if k.eq_ignore_ascii_case("location") {
                location = Some(v.to_string());
            }
        }
    }
    Ok(Response {
        status,
        content_type,
        location,
        body: buf[h..].to_vec(),
    })
}

/// Follows redirects ourselves, checking every hop. Returns the final link and its answer.
async fn get(
    url: Url,
    guard: Guard,
    accept: &str,
    cap: usize,
    stop: fn(&[u8]) -> bool,
) -> Result<(Url, Response)> {
    let mut url = url;
    for _ in 0..=MAX_REDIRECTS {
        let addr = resolve(&url, guard).await?;
        let r = request(&url, addr, accept, cap, stop).await?;
        if (300..400).contains(&r.status) {
            let to = r.location.context("redirect without a target")?;
            url = check_url(url.join(&to).context("bad redirect")?.as_str())?;
            continue;
        }
        if r.status != 200 {
            bail!("the page answered {}", r.status);
        }
        return Ok((url, r));
    }
    bail!("too many redirects")
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// The preview's text is all in the head; stop reading there.
fn head_done(body: &[u8]) -> bool {
    body.windows(7).any(|w| w.eq_ignore_ascii_case(b"</head>"))
        || body.windows(5).any(|w| w.eq_ignore_ascii_case(b"<body"))
}

fn never(_: &[u8]) -> bool {
    false
}

// ---------- the page's head ----------

#[derive(Debug, Default, PartialEq)]
pub struct Meta {
    pub title: String,
    pub description: String,
    pub site: String,
    pub image: String,
}

/// Reads Open Graph, Twitter card and plain HTML tags from a page's head. A small scanner rather
/// than an HTML parser: only `<title>` and `<meta>` matter, and scripts, styles and comments are
/// skipped so text inside them can't pose as a tag.
pub fn parse_head(html: &str) -> Meta {
    let mut tags: HashMap<String, String> = HashMap::new();
    let mut title = String::new();
    let lower = html.to_ascii_lowercase();
    let mut i = 0;
    while let Some(off) = lower[i..].find('<') {
        let start = i + off;
        let rest = &lower[start..];
        if rest.starts_with("<!--") {
            i = lower[start..]
                .find("-->")
                .map_or(lower.len(), |e| start + e + 3);
            continue;
        }
        let name_end = rest[1..]
            .find(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/')
            .map_or(rest.len(), |e| e + 1);
        let name = &rest[1..name_end];
        let Some(tag_end) = tag_end(&lower, start) else {
            break;
        };
        match name {
            "script" | "style" | "noscript" | "template" => {
                let close = format!("</{name}");
                i = lower[tag_end..]
                    .find(&close)
                    .map_or(lower.len(), |e| tag_end + e);
                continue;
            }
            "title" if title.is_empty() => {
                let end = lower[tag_end..]
                    .find("</title")
                    .map_or(lower.len(), |e| tag_end + e);
                title = clean(&html[tag_end..end], 300);
                i = end;
                continue;
            }
            "meta" => {
                let attrs = attributes(&html[start + 1 + name.len()..tag_end - 1]);
                let key = attrs
                    .get("property")
                    .or_else(|| attrs.get("name"))
                    .or_else(|| attrs.get("itemprop"))
                    .map(|k| k.to_ascii_lowercase());
                if let (Some(k), Some(v)) = (key, attrs.get("content")) {
                    tags.entry(k).or_insert_with(|| v.clone());
                }
            }
            "body" => break,
            _ => {}
        }
        i = tag_end;
    }
    let pick = |keys: &[&str], max: usize| {
        keys.iter()
            .filter_map(|k| tags.get(*k))
            .map(|v| clean(v, max))
            .find(|v| !v.is_empty())
            .unwrap_or_default()
    };
    let og_title = pick(&["og:title", "twitter:title"], 300);
    Meta {
        title: if og_title.is_empty() { title } else { og_title },
        description: pick(
            &["og:description", "twitter:description", "description"],
            400,
        ),
        site: pick(&["og:site_name", "application-name"], 80),
        image: pick(
            &[
                "og:image:secure_url",
                "og:image",
                "og:image:url",
                "twitter:image",
                "twitter:image:src",
            ],
            MAX_URL,
        ),
    }
}

/// Where the tag that opens at `start` ends (just past its `>`), skipping `>` inside quotes.
fn tag_end(s: &str, start: usize) -> Option<usize> {
    let mut quote = None;
    for (i, c) in s[start..].char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (None, '"' | '\'') => quote = Some(c),
            (None, '>') => return Some(start + i + 1),
            _ => {}
        }
    }
    None
}

fn attributes(s: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b'/') {
            i += 1;
        }
        let k0 = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'=' && b[i] != b'/' {
            i += 1;
        }
        let key = s[k0..i].to_ascii_lowercase();
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if i < b.len() && b[i] == b'=' {
            i += 1;
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < b.len() && (b[i] == b'"' || b[i] == b'\'') {
                let q = b[i];
                let v0 = i + 1;
                i = v0;
                while i < b.len() && b[i] != q {
                    i += 1;
                }
                value = s[v0..i].to_string();
                i += 1;
            } else {
                let v0 = i;
                while i < b.len() && !b[i].is_ascii_whitespace() {
                    i += 1;
                }
                value = s[v0..i].to_string();
            }
        }
        if !key.is_empty() {
            out.entry(key).or_insert_with(|| decode_entities(&value));
        }
        if i == k0 {
            i += 1;
        }
    }
    out
}

/// The entities pages actually use in titles and descriptions.
pub fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        // Bound the search itself. Scanning the whole tail for every '&' is quadratic.
        let end = rest[1..]
            .bytes()
            .take(10)
            .position(|b| b == b';')
            .map(|i| i + 1);
        let decoded = end.and_then(|e| {
            let name = &rest[1..e];
            let c = if let Some(num) = name.strip_prefix('#') {
                let n = match num.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok(),
                    None => num.parse().ok(),
                };
                n.and_then(char::from_u32)
            } else {
                Some(match name {
                    "amp" => '&',
                    "lt" => '<',
                    "gt" => '>',
                    "quot" => '"',
                    "apos" => '\'',
                    "nbsp" => ' ',
                    "ndash" => '\u{2013}',
                    "mdash" => '\u{2014}',
                    "hellip" => '\u{2026}',
                    "rsquo" => '\u{2019}',
                    "lsquo" => '\u{2018}',
                    "rdquo" => '\u{201d}',
                    "ldquo" => '\u{201c}',
                    "middot" => '\u{b7}',
                    "copy" => '\u{a9}',
                    "reg" => '\u{ae}',
                    "trade" => '\u{2122}',
                    _ => return None,
                })
            };
            c.map(|c| (c, e + 1))
        });
        match decoded {
            Some((c, len)) => {
                out.push(c);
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

/// Entities decoded, control characters and runs of whitespace made single spaces, at most `max`
/// characters (cut at a word where one is near).
fn clean(s: &str, max: usize) -> String {
    let decoded = decode_entities(s);
    let mut out = String::new();
    let mut space = false;
    for c in decoded.chars() {
        if c.is_whitespace() || c.is_control() {
            space = !out.is_empty();
        } else {
            if space {
                out.push(' ');
                space = false;
            }
            out.push(c);
        }
    }
    if out.chars().count() > max {
        let cut: String = out.chars().take(max).collect();
        let at = cut
            .rfind(' ')
            .filter(|&i| i > cut.len() * 3 / 4)
            .unwrap_or(cut.len());
        out = format!(
            "{}\u{2026}",
            cut[..at].trim_end_matches([',', '.', ' ', ';', ':'])
        );
    }
    out
}

/// Pages that say they are Latin-1 (or Windows-1252, which browsers treat the same) are decoded
/// byte by byte; everything else as UTF-8.
fn decode_page(body: &[u8], content_type: &str) -> String {
    let sniff = String::from_utf8_lossy(&body[..body.len().min(4096)]).to_ascii_lowercase();
    let charset = content_type
        .to_ascii_lowercase()
        .split("charset=")
        .nth(1)
        .or_else(|| sniff.split("charset=").nth(1))
        .map(|c| {
            c.trim_start_matches(['"', '\''])
                .split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '-' || ch == '_'))
                .next()
                .unwrap_or("")
                .to_string()
        })
        .unwrap_or_default();
    if ["iso-8859-1", "latin1", "windows-1252", "cp1252", "us-ascii"].contains(&charset.as_str()) {
        body.iter().map(|&b| b as char).collect()
    } else {
        String::from_utf8_lossy(body).into_owned()
    }
}

fn site_name(url: &Url) -> String {
    let host = url.host_str().unwrap_or("");
    host.strip_prefix("www.").unwrap_or(host).to_string()
}

// ---------- fetching and the cache ----------

/// Fetches and builds the preview of `link`; None when the page has nothing to show.
pub async fn build(link: &str, guard: Guard, dir: &Path) -> Result<Option<Preview>> {
    let url = check_url(link)?;
    let (url, page) = get(
        url,
        guard,
        "text/html,application/xhtml+xml;q=0.9,image/*;q=0.8,*/*;q=0.1",
        HTML_CAP,
        head_done,
    )
    .await?;
    let key = cache_key(link);
    // A link straight to a picture: the picture is the preview.
    if page.content_type.starts_with("image/") {
        let saved = save_image(page.body, &dir.join(format!("{key}.jpg"))).await?;
        return Ok(saved.map(|(path, width, height)| Preview {
            site: site_name(&url),
            url: url.to_string(),
            image: Some(path),
            width,
            height,
            ..Default::default()
        }));
    }
    if !(page.content_type.starts_with("text/html")
        || page.content_type.starts_with("application/xhtml"))
    {
        return Ok(None);
    }
    let meta = parse_head(&decode_page(&page.body, &page.content_type));
    if meta.title.is_empty() && meta.description.is_empty() {
        return Ok(None);
    }
    let mut preview = Preview {
        site: if meta.site.is_empty() {
            site_name(&url)
        } else {
            meta.site
        },
        url: url.to_string(),
        title: meta.title,
        description: meta.description,
        ..Default::default()
    };
    // The picture is a bonus: a preview without one is still a preview.
    if let Some(img) = url
        .join(&meta.image)
        .ok()
        .filter(|_| !meta.image.is_empty())
        .and_then(|u| check_url(u.as_str()).ok())
    {
        if let Ok((_, r)) = get(img, guard, "image/*", IMAGE_CAP, never).await {
            if r.content_type.starts_with("image/") && r.body.len() < IMAGE_CAP {
                if let Ok(Some((path, w, h))) =
                    save_image(r.body, &dir.join(format!("{key}.jpg"))).await
                {
                    (preview.image, preview.width, preview.height) = (Some(path), w, h);
                }
            }
        }
    }
    Ok(Some(preview))
}

/// Decodes a picture with limits (a small file can claim a huge size), shrinks it into
/// `IMAGE_BOX` and saves it as JPEG. None for icons and tracking pixels.
async fn save_image(bytes: Vec<u8>, to: &Path) -> Result<Option<(PathBuf, u32, u32)>> {
    let to = to.to_path_buf();
    tokio::task::spawn_blocking(move || -> Result<Option<(PathBuf, u32, u32)>> {
        let mut reader =
            image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(8000);
        limits.max_image_height = Some(8000);
        limits.max_alloc = Some(96 * 1024 * 1024);
        reader.limits(limits);
        let img = reader.decode()?;
        if img.width() < 80 || img.height() < 60 {
            return Ok(None);
        }
        // Shrunk to fit, never enlarged.
        let small = if img.width() > IMAGE_BOX.0 || img.height() > IMAGE_BOX.1 {
            img.thumbnail(IMAGE_BOX.0, IMAGE_BOX.1)
        } else {
            img
        }
        .to_rgba8();
        // Transparent logos go on white, not on whatever colour their invisible pixels have.
        let mut rgb = image::RgbImage::new(small.width(), small.height());
        for (o, p) in rgb.pixels_mut().zip(small.pixels()) {
            let a = p[3] as u32;
            *o = image::Rgb([0, 1, 2].map(|i| ((p[i] as u32 * a + 255 * (255 - a)) / 255) as u8));
        }
        let mut out = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 82).encode_image(&rgb)?;
        write_private(&to, &out)?;
        Ok(Some((to, rgb.width(), rgb.height())))
    })
    .await?
}

fn write_private(path: &Path, data: &[u8]) -> Result<()> {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let tmp = path.with_extension("part");
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    f.write_all(data)?;
    drop(f);
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn cache_key(link: &str) -> String {
    hex::encode(&Sha256::digest(link.as_bytes())[..16])
}

fn cache_dir(data_dir: &Path) -> Result<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let dir = data_dir.join("link-previews");
    std::fs::create_dir_all(&dir)?;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    Ok(dir)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// A cached answer still fresh enough to use. Some(None) is a cached "no preview".
fn cached(dir: &Path, link: &str) -> Option<Option<Preview>> {
    let bytes = std::fs::read(dir.join(format!("{}.json", cache_key(link)))).ok()?;
    let e: Entry = serde_json::from_slice(&bytes).ok()?;
    if e.url != link {
        return None;
    }
    let keep = if e.preview.is_some() {
        KEEP_OK
    } else {
        KEEP_NONE
    };
    if now_ms().saturating_sub(e.fetched) > keep.as_millis() as u64 {
        return None;
    }
    // The picture may have been pruned on its own; the text is still worth showing.
    Some(e.preview.map(|mut p| {
        if p.image.as_ref().is_some_and(|i| !i.is_file()) {
            p.image = None;
        }
        p
    }))
}

fn store(dir: &Path, link: &str, preview: &Option<Preview>) {
    let e = Entry {
        url: link.to_string(),
        fetched: now_ms(),
        preview: preview.clone(),
    };
    if let Ok(bytes) = serde_json::to_vec(&e) {
        let _ = write_private(&dir.join(format!("{}.json", cache_key(link))), &bytes);
    }
    prune(dir, CACHE_MAX);
}

/// Keeps the newest `max` links (and their pictures).
fn prune(dir: &Path, max: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut list: Vec<(SystemTime, PathBuf)> = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    if list.len() <= max {
        return;
    }
    list.sort();
    for (_, path) in &list[..list.len() - max] {
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(path.with_extension("jpg"));
    }
}

/// At most three pages at once, however many texts are on screen.
static SLOTS: Semaphore = Semaphore::const_new(3);
type Pending = Shared<BoxFuture<'static, Value>>;
/// Two windows (or two texts) asking for the same link share one fetch.
static IN_FLIGHT: LazyLock<Mutex<HashMap<String, Pending>>> = LazyLock::new(Default::default);

/// The API's `link_preview`: the preview as JSON, or null when there is none to show.
pub async fn preview(data_dir: &Path, link: &str) -> Result<Value> {
    check_url(link)?;
    let dir = cache_dir(data_dir)?;
    if let Some(hit) = cached(&dir, link) {
        return Ok(json!(hit));
    }
    let fut = {
        let mut map = IN_FLIGHT.lock().unwrap_or_else(|e| e.into_inner());
        map.entry(link.to_string())
            .or_insert_with(|| {
                let (link, dir) = (link.to_string(), dir.clone());
                async move {
                    let result = match SLOTS.acquire().await {
                        Ok(_slot) => {
                            tokio::time::timeout(TOTAL_TIME, build(&link, Guard::from_env(), &dir))
                                .await
                                .unwrap_or_else(|_| Err(anyhow::anyhow!("took too long")))
                        }
                        Err(e) => Err(e.into()),
                    };
                    let preview = result.unwrap_or_else(|e| {
                        tracing::debug!("no link preview: {e:#}");
                        None
                    });
                    store(&dir, &link, &preview);
                    IN_FLIGHT
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&link);
                    json!(preview)
                }
                .boxed()
                .shared()
            })
            .clone()
    };
    Ok(fut.await)
}

/// The API's `open_url`: a link from a text, opened in the default browser (or mail app). Only
/// web and mail links: xdg-open also runs local files and other handlers.
pub fn open(link: &str) -> Result<()> {
    let url = Url::parse(link).context("That isn't a link.")?;
    let ok = match url.scheme() {
        "http" | "https" => url.host().is_some(),
        "mailto" => !url.path().is_empty(),
        _ => false,
    };
    if !ok || link.len() > MAX_URL {
        bail!("Tether only opens web and email links.");
    }
    crate::received::open(url.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    fn guard_for_tests() -> Guard {
        Guard {
            allow_loopback: true,
        }
    }

    #[test]
    fn public_and_private_addresses() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.20",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "255.255.255.255",
            "224.0.0.1",
            "198.18.0.1",
            "192.0.0.8",
            "240.0.0.1",
            "::1",
            "::",
            "fd00::1",
            "fe80::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "64:ff9b::a00:1",
            "2002:a00:1::1",
            "2001:db8::1",
            "2001::1",
            "::127.0.0.1",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip} must be refused");
        }
        for ip in [
            "93.184.215.14",
            "1.1.1.1",
            "2606:4700::6810:84e5",
            "::ffff:8.8.8.8",
        ] {
            assert!(is_public(ip.parse().unwrap()), "{ip} is public");
        }
    }

    #[test]
    fn only_plain_web_links() {
        assert!(check_url("https://example.com/a?b=c").is_ok());
        assert!(check_url("http://example.com").is_ok());
        for bad in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "ftp://example.com/x",
            "https://user:pw@example.com/",
            "data:text/html,hi",
            "gopher://x",
            "not a link",
        ] {
            assert!(check_url(bad).is_err(), "{bad}");
        }
        assert!(check_url(&format!("https://example.com/{}", "a".repeat(3000))).is_err());
    }

    #[tokio::test]
    async fn private_hosts_are_refused_before_any_request() {
        let strict = Guard::default();
        for link in [
            "http://127.0.0.1/",
            "http://localhost:8080/",
            "http://10.0.0.1/",
            "http://[::1]/",
            "http://169.254.169.254/latest/meta-data/",
            "http://0x7f.1/",
        ] {
            let url = check_url(link).unwrap();
            let err = resolve(&url, strict).await.unwrap_err();
            assert!(format!("{err:#}").contains("refused"), "{link}: {err:#}");
        }
        // Loopback is only for tests; other private ranges stay refused even then.
        let test = guard_for_tests();
        assert!(resolve(&check_url("http://127.0.0.1:9/").unwrap(), test)
            .await
            .is_ok());
        assert!(resolve(&check_url("http://10.0.0.1/").unwrap(), test)
            .await
            .is_err());
    }

    #[test]
    fn reads_open_graph_and_plain_tags() {
        let html = r#"<!doctype html><html><head>
            <!-- <meta property="og:title" content="Commented out"> -->
            <script>var x = '<meta property="og:title" content="In a script">';</script>
            <title>Plain &amp; simple</title>
            <meta property='og:title' content="Q3 review &#8211; slides">
            <meta name="description" content="Plain description">
            <meta property="og:description" content="The &quot;numbers&quot;,
                and   what they mean">
            <meta content="Example News" property="og:site_name">
            <meta property=og:image content=/img/cover.jpg>
            </head><body><meta property="og:title" content="In the body"></body>"#;
        let m = parse_head(html);
        assert_eq!(m.title, "Q3 review \u{2013} slides");
        assert_eq!(m.description, "The \"numbers\", and what they mean");
        assert_eq!(m.site, "Example News");
        assert_eq!(m.image, "/img/cover.jpg");
        let plain =
            parse_head("<head><title>\n  Just a title </title><meta name=description content='d'>");
        assert_eq!(plain.title, "Just a title");
        assert_eq!(plain.description, "d");
        assert_eq!(parse_head("<p>no head at all").title, "");
    }

    #[test]
    fn text_is_cleaned_and_cut() {
        assert_eq!(
            decode_entities("a &lt;b&gt; &#x41;&#66; &bogus; &"),
            "a <b> AB &bogus; &"
        );
        let long = "word ".repeat(200);
        let c = clean(&long, 50);
        assert!(c.chars().count() <= 51 && c.ends_with('\u{2026}'));
        assert_eq!(clean("a\u{0007}b\n\tc", 10), "a b c");
        assert_eq!(
            decode_page(b"caf\xe9", "text/html; charset=ISO-8859-1"),
            "café"
        );
    }

    /// A stand-in web server on 127.0.0.1: answers each connection with the next canned reply.
    fn serve(replies: Vec<Vec<u8>>) -> (u16, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        serve_with(|_| replies)
    }

    fn serve_with(
        replies: impl FnOnce(u16) -> Vec<Vec<u8>>,
    ) -> (u16, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let replies = replies(port);
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = hits.clone();
        std::thread::spawn(move || {
            for (reply, conn) in replies.into_iter().zip(listener.incoming()) {
                let Ok(mut conn) = conn else { return };
                counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let mut req = [0u8; 4096];
                let _ = conn.read(&mut req);
                let _ = conn.write_all(&reply);
            }
        });
        (port, hits)
    }

    fn reply(status: &str, headers: &str, body: &[u8]) -> Vec<u8> {
        let mut r = format!(
            "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .into_bytes();
        r.extend_from_slice(body);
        r
    }

    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbImage::from_pixel(w, h, image::Rgb([200, 40, 40]));
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn have_curl() -> bool {
        crate::exec::which("curl").is_some()
    }

    #[tokio::test]
    async fn builds_a_preview_with_its_picture_after_a_redirect() {
        if !have_curl() {
            return;
        }
        let dir = tempdir("full");
        let (port, _) = serve_with(|port| {
            let page = format!(
                "<html><head><title>T</title><meta property=\"og:title\" content=\"Trail guide\">\
                 <meta property=\"og:image\" content=\"http://127.0.0.1:{port}/cover.png\"></head><body>x</body></html>"
            );
            vec![
                reply("301 Moved", "Location: /page\r\n", b""),
                reply(
                    "200 OK",
                    "Content-Type: text/html; charset=utf-8\r\n",
                    page.as_bytes(),
                ),
                reply("200 OK", "Content-Type: image/png\r\n", &png(300, 200)),
            ]
        });
        let p = build(
            &format!("http://127.0.0.1:{port}/start"),
            guard_for_tests(),
            &dir,
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(p.title, "Trail guide");
        assert_eq!(p.site, "127.0.0.1");
        assert!(p.url.ends_with("/page"));
        let img = p.image.unwrap();
        assert!(img.is_file());
        assert_eq!((p.width, p.height), (300, 200));
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(img).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[tokio::test]
    async fn redirects_to_private_addresses_and_loops_are_refused() {
        if !have_curl() {
            return;
        }
        let dir = tempdir("redirects");
        // Even with loopback allowed for the stand-in, a hop into a private network is refused.
        let (port, _) = serve(vec![reply(
            "302 Found",
            "Location: http://192.168.1.1/admin\r\n",
            b"",
        )]);
        let err = build(
            &format!("http://127.0.0.1:{port}/"),
            guard_for_tests(),
            &dir,
        )
        .await
        .unwrap_err();
        assert!(format!("{err:#}").contains("refused"), "{err:#}");
        let (port, _) = serve(vec![reply(
            "302 Found",
            "Location: file:///etc/passwd\r\n",
            b"",
        )]);
        assert!(build(
            &format!("http://127.0.0.1:{port}/"),
            guard_for_tests(),
            &dir
        )
        .await
        .is_err());
        let loop_reply = || reply("302 Found", "Location: /again\r\n", b"");
        let (port, hits) = serve((0..10).map(|_| loop_reply()).collect());
        let err = build(
            &format!("http://127.0.0.1:{port}/"),
            guard_for_tests(),
            &dir,
        )
        .await
        .unwrap_err();
        assert!(format!("{err:#}").contains("too many redirects"), "{err:#}");
        assert_eq!(
            hits.load(std::sync::atomic::Ordering::SeqCst),
            MAX_REDIRECTS + 1
        );
    }

    #[tokio::test]
    async fn reading_stops_at_the_size_cap() {
        if !have_curl() {
            return;
        }
        // A page with no end to its head: reading stops at the cap, well before the 6 MB sent.
        let mut body = b"<html><head><title>Big</title>".to_vec();
        body.extend(std::iter::repeat_n(b'x', 6 * 1024 * 1024));
        let (port, _) = serve(vec![reply("200 OK", "Content-Type: text/html\r\n", &body)]);
        let url = check_url(&format!("http://127.0.0.1:{port}/")).unwrap();
        let addr = resolve(&url, guard_for_tests()).await.unwrap();
        let r = request(&url, addr, "text/html", HTML_CAP, head_done)
            .await
            .unwrap();
        assert_eq!(r.body.len(), HTML_CAP);
        // A picture over its cap is not used.
        let (port, _) = serve(vec![reply("200 OK", "Content-Type: image/png\r\n", &body)]);
        let url = check_url(&format!("http://127.0.0.1:{port}/x.png")).unwrap();
        let addr = resolve(&url, guard_for_tests()).await.unwrap();
        let r = request(&url, addr, "image/*", 1000, never).await.unwrap();
        assert_eq!(r.body.len(), 1000);
    }

    /// curl reads {a,b} and [1-9] in a link as a list of links, which would fetch names nobody
    /// checked and let one text make thousands of requests.
    #[tokio::test]
    async fn a_link_is_one_request_whatever_brackets_it_has() {
        if !have_curl() {
            return;
        }
        let page = || {
            reply(
                "200 OK",
                "Content-Type: text/html\r\n",
                b"<title>One</title>",
            )
        };
        let (port, hits) = serve((0..5).map(|_| page()).collect());
        let link = format!("http://127.0.0.1:{port}/?q={{a,b}}&r=[1-2]");
        let p = build(&link, guard_for_tests(), &tempdir("glob"))
            .await
            .unwrap();
        assert_eq!(p.unwrap().title, "One");
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn early_hints_are_not_the_answer() {
        if !have_curl() {
            return;
        }
        let mut answer = b"HTTP/1.1 103 Early Hints\r\nLink: </a.css>\r\n\r\n".to_vec();
        answer.extend(reply(
            "200 OK",
            "Content-Type: text/html\r\n",
            b"<title>Shop</title>",
        ));
        let (port, _) = serve(vec![answer]);
        let link = format!("http://127.0.0.1:{port}/");
        let p = build(&link, guard_for_tests(), &tempdir("hints"))
            .await
            .unwrap();
        assert_eq!(p.unwrap().title, "Shop");
    }

    #[test]
    fn a_page_full_of_ampersands_is_read_quickly() {
        let started = std::time::Instant::now();
        let page = format!("<title>{}</title>", "&".repeat(HTML_CAP));
        assert!(parse_head(&page).title.starts_with('&'));
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn cache_keeps_answers_and_stays_bounded() {
        let dir = tempdir("cache");
        let p = Preview {
            url: "https://example.com/".into(),
            title: "Example".into(),
            ..Default::default()
        };
        store(&dir, "https://example.com/", &Some(p.clone()));
        store(&dir, "https://example.com/none", &None);
        assert_eq!(cached(&dir, "https://example.com/"), Some(Some(p)));
        assert_eq!(cached(&dir, "https://example.com/none"), Some(None));
        assert_eq!(cached(&dir, "https://example.com/other"), None);
        use std::os::unix::fs::PermissionsExt;
        let f = dir.join(format!("{}.json", cache_key("https://example.com/")));
        assert_eq!(
            std::fs::metadata(f).unwrap().permissions().mode() & 0o777,
            0o600
        );
        for i in 0..12 {
            store(&dir, &format!("https://example.com/{i}"), &None);
        }
        prune(&dir, 5);
        let left = std::fs::read_dir(&dir).unwrap().count();
        assert_eq!(left, 5);
    }

    fn tempdir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tether-preview-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        cache_dir(&dir).unwrap()
    }
}
