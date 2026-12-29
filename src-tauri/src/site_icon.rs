//! Site metadata for cards: favicons and concise link previews.
//!
//! A login card shows its site's favicon before the template badge, and a
//! link note becomes a compact link page (site name, page title, one-line
//! description, favicon). The webview's CSP allows no remote images and the
//! app should not hit the network on every list render, so the backend fetches
//! once, keeps the result in a small local cache and returns a `data:` URL for
//! the icon.
//!
//! Fetch order for the icon: `/favicon.ico` first (the common case), then the
//! page's `<link rel="…icon…">` when the root file is missing or not an image.
//! Only bytes that sniff as a real image (PNG/ICO/GIF/JPEG/SVG) are accepted,
//! so an HTML error page or a login redirect can never end up as the icon.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Largest icon accepted, in bytes. Favicons are a few kilobytes.
const MAX_ICON_BYTES: usize = 128 * 1024;
/// Largest homepage HTML read while looking for a `<link rel="icon">`.
const MAX_PAGE_BYTES: usize = 256 * 1024;
/// Whole-request deadline: a slow site must not hold a card hostage.
const FETCH_TIMEOUT: Duration = Duration::from_secs(5);

static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
/// Origin key -> data URL (or `None` for a remembered miss).
static MEMORY: OnceLock<Mutex<HashMap<String, Option<String>>>> = OnceLock::new();
/// Normalized page URL -> link preview (or `None` for a remembered miss).
static PREVIEWS: OnceLock<Mutex<HashMap<String, Option<LinkPreview>>>> = OnceLock::new();

fn client() -> &'static reqwest::Client {
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(FETCH_TIMEOUT)
            .redirect(reqwest::redirect::Policy::limited(4))
            .user_agent("Mozilla/5.0 (compatible; Shijian)")
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

fn memory() -> &'static Mutex<HashMap<String, Option<String>>> {
    MEMORY.get_or_init(|| Mutex::new(HashMap::new()))
}

fn previews() -> &'static Mutex<HashMap<String, Option<LinkPreview>>> {
    PREVIEWS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// A concise preview of a web page: who it belongs to, what it is called and
/// what it is about. The icon is a `data:` URL like the login-card favicon.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkPreview {
    /// The final URL after redirects.
    pub url: String,
    /// `og:site_name`, else the host without `www.`.
    pub site_name: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub icon: Option<String>,
}

/// `scheme://host[:port]` for a user-typed site value, or `None` when it is
/// not an http(s) address. A bare `github.com` is read as `https://github.com`.
pub fn site_origin(site: &str) -> Option<String> {
    let trimmed = site.trim();
    if trimmed.is_empty() {
        return None;
    }
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    };
    let url = reqwest::Url::parse(&with_scheme).ok()?;
    match url.scheme() {
        "http" | "https" => {}
        _ => return None,
    }
    let host = url.host_str().filter(|host| !host.is_empty())?;
    let mut origin = format!("{}://{host}", url.scheme());
    if let Some(port) = url.port() {
        let default_port =
            (url.scheme() == "https" && port == 443) || (url.scheme() == "http" && port == 80);
        if !default_port {
            origin.push(':');
            origin.push_str(&port.to_string());
        }
    }
    Some(origin)
}

fn cache_key(origin: &str) -> String {
    let digest = Sha256::digest(origin.as_bytes());
    digest
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn cache_root() -> Option<PathBuf> {
    dirs::cache_dir()
        .or_else(dirs::config_dir)
        .map(|dir| dir.join("suishouji"))
}

fn cache_dir() -> Option<PathBuf> {
    cache_root().map(|dir| dir.join("site-icons"))
}

fn preview_dir() -> Option<PathBuf> {
    cache_root().map(|dir| dir.join("link-previews"))
}

fn read_disk(key: &str) -> Option<String> {
    let path = cache_dir()?.join(format!("{key}.txt"));
    let text = std::fs::read_to_string(path).ok()?;
    let text = text.trim().to_owned();
    text.starts_with("data:image/").then_some(text)
}

fn write_disk(key: &str, data_url: &str) {
    let Some(dir) = cache_dir() else { return };
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let _ = std::fs::write(dir.join(format!("{key}.txt")), data_url);
}

/// The icon bytes' MIME type, by magic number. `None` means "not an image".
fn sniff_image(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("image/png");
    }
    if bytes.starts_with(&[0, 0, 1, 0]) {
        return Some("image/x-icon");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("image/jpeg");
    }
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]);
    let head = head.trim_start_matches('\u{feff}').trim_start();
    let lower = head.to_ascii_lowercase();
    if lower.starts_with("<svg") || (lower.starts_with("<?xml") && lower.contains("<svg")) {
        return Some("image/svg+xml");
    }
    None
}

/// The `href` of the first `<link rel="…icon…">` in an HTML page.
fn icon_href_from_html(html: &str) -> Option<String> {
    let link = Regex::new(r"(?is)<link\b[^>]*>").ok()?;
    let rel = Regex::new(r#"(?is)\brel\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#).ok()?;
    let href = Regex::new(r#"(?is)\bhref\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#).ok()?;
    for tag in link.find_iter(html).map(|m| m.as_str()) {
        let Some(rel_value) = rel
            .captures(tag)
            .and_then(|caps| caps.get(1).or_else(|| caps.get(2)).or_else(|| caps.get(3)))
        else {
            continue;
        };
        if !rel_value.as_str().to_ascii_lowercase().contains("icon") {
            continue;
        }
        let Some(href_value) = href
            .captures(tag)
            .and_then(|caps| caps.get(1).or_else(|| caps.get(2)).or_else(|| caps.get(3)))
        else {
            continue;
        };
        let value = href_value.as_str().replace("&amp;", "&");
        let value = value.trim();
        if value.is_empty() || value.starts_with("data:") {
            continue;
        }
        return Some(value.to_owned());
    }
    None
}

async fn read_capped(mut response: reqwest::Response, cap: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if out.len() + chunk.len() > cap {
            return None;
        }
        out.extend_from_slice(&chunk);
    }
    Some(out)
}

async fn try_image(url: &str, cap: usize) -> Option<String> {
    let response = client().get(url).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let bytes = read_capped(response, cap).await?;
    let mime = sniff_image(&bytes)?;
    Some(format!("data:{mime};base64,{}", STANDARD.encode(&bytes)))
}

/// Sibling origins to try when `origin` itself has no icon. API endpoints
/// (`api.siliconflow.cn`, `api.deepseek.com`) serve no homepage or favicon;
/// their brand lives on the bare domain or the `www.` host.
fn fallback_origins(origin: &str) -> Vec<String> {
    let Ok(url) = reqwest::Url::parse(origin) else {
        return Vec::new();
    };
    let Some(host) = url.host_str() else {
        return Vec::new();
    };
    let scheme = url.scheme();
    let mut out: Vec<String> = Vec::new();
    let mut push = |host: String| {
        let candidate = format!("{scheme}://{host}");
        if candidate != origin && !out.contains(&candidate) {
            out.push(candidate);
        }
    };
    if let Some(rest) = host.strip_prefix("api.") {
        push(rest.to_string());
        push(format!("www.{rest}"));
    } else if let Some(rest) = host.strip_prefix("www.") {
        push(rest.to_string());
    } else {
        push(format!("www.{host}"));
    }
    out
}

async fn fetch_icon_at_origin(origin: &str) -> Option<String> {
    // The root favicon is the common case and costs one request.
    if let Some(data) = try_image(&format!("{origin}/favicon.ico"), MAX_ICON_BYTES).await {
        return Some(data);
    }
    // Otherwise read the homepage and follow its declared icon.
    let response = client().get(format!("{origin}/")).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let base = response.url().clone();
    let html = read_capped(response, MAX_PAGE_BYTES).await?;
    let html = String::from_utf8_lossy(&html);
    let href = icon_href_from_html(&html)?;
    let icon_url = base.join(&href).ok()?;
    if !matches!(icon_url.scheme(), "http" | "https") {
        return None;
    }
    try_image(icon_url.as_str(), MAX_ICON_BYTES).await
}

async fn fetch_from_network(origin: &str) -> Option<String> {
    let mut candidates = vec![origin.to_string()];
    candidates.extend(fallback_origins(origin));
    for candidate in candidates {
        if let Some(data) = fetch_icon_at_origin(&candidate).await {
            return Some(data);
        }
    }
    None
}

/// The site's icon as a `data:` URL, cached in memory and on disk.
///
/// `None` means the site has no usable icon or could not be reached; callers
/// simply draw no logo.
pub async fn fetch_site_icon(site: &str) -> Option<String> {
    let origin = site_origin(site)?;
    let key = cache_key(&origin);
    if let Some(hit) = memory().lock().ok().and_then(|map| map.get(&key).cloned()) {
        return hit;
    }
    if let Some(cached) = read_disk(&key) {
        if let Ok(mut map) = memory().lock() {
            map.insert(key, Some(cached.clone()));
        }
        return Some(cached);
    }
    let fetched = fetch_from_network(&origin).await;
    if let Ok(mut map) = memory().lock() {
        map.insert(key.clone(), fetched.clone());
    }
    if let Some(data) = &fetched {
        write_disk(&key, data);
    }
    fetched
}

fn preview_key(url: &str) -> String {
    cache_key(url)
}

fn read_preview_disk(key: &str) -> Option<LinkPreview> {
    let path = preview_dir()?.join(format!("{key}.json"));
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn write_preview_disk(key: &str, preview: &LinkPreview) {
    let Some(dir) = preview_dir() else { return };
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    if let Ok(json) = serde_json::to_string(preview) {
        let _ = std::fs::write(dir.join(format!("{key}.json")), json);
    }
}

/// Normalizes a user-typed or captured URL: a bare host gets `https://`, and
/// only http(s) addresses are accepted.
fn normalize_page_url(input: &str) -> Option<reqwest::Url> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    };
    let url = reqwest::Url::parse(&with_scheme).ok()?;
    match url.scheme() {
        "http" | "https" => {}
        _ => return None,
    }
    url.host_str().filter(|host| !host.is_empty())?;
    Some(url)
}

/// Decodes the handful of entities that show up in `<title>` and meta tags.
fn decode_entities(text: &str) -> String {
    let mut out = text
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ");
    if out.contains("&#") {
        let numeric = Regex::new(r"&#(x?[0-9a-fA-F]+);").ok();
        if let Some(numeric) = numeric {
            out = numeric
                .replace_all(&out, |caps: &regex::Captures| {
                    let raw = &caps[1];
                    let code = if let Some(hex) =
                        raw.strip_prefix('x').or_else(|| raw.strip_prefix('X'))
                    {
                        u32::from_str_radix(hex, 16).ok()
                    } else {
                        raw.parse::<u32>().ok()
                    };
                    code.and_then(char::from_u32)
                        .map(|ch| ch.to_string())
                        .unwrap_or_default()
                })
                .into_owned();
        }
    }
    out
}

/// Collapses whitespace and caps the text at `max` characters.
fn clean_text(text: &str, max: usize) -> Option<String> {
    let cleaned = decode_entities(text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned.chars().take(max).collect())
    }
}

fn attr_value(tag: &str, name: &str) -> Option<String> {
    let pattern = format!(r#"(?is)\b{name}\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#);
    let regex = Regex::new(&pattern).ok()?;
    let caps = regex.captures(tag)?;
    caps.get(1)
        .or_else(|| caps.get(2))
        .or_else(|| caps.get(3))
        .map(|value| value.as_str().to_owned())
}

/// The `content` of the first `<meta>` whose `property` or `name` is `key`.
fn meta_content(html: &str, key: &str) -> Option<String> {
    let meta = Regex::new(r"(?is)<meta\b[^>]*>").ok()?;
    for tag in meta.find_iter(html).map(|m| m.as_str()) {
        let matches_key = ["property", "name", "itemprop"].iter().any(|attr| {
            attr_value(tag, attr).is_some_and(|value| value.trim().eq_ignore_ascii_case(key))
        });
        if !matches_key {
            continue;
        }
        if let Some(content) = attr_value(tag, "content")
            && !content.trim().is_empty()
        {
            return Some(content);
        }
    }
    None
}

fn title_tag(html: &str) -> Option<String> {
    let regex = Regex::new(r"(?is)<title\b[^>]*>(.*?)</title>").ok()?;
    regex
        .captures(html)
        .and_then(|caps| caps.get(1))
        .map(|m| m.as_str().to_owned())
}

fn host_label(url: &reqwest::Url) -> String {
    url.host_str()
        .unwrap_or_default()
        .trim_start_matches("www.")
        .to_owned()
}

/// Parses the metadata a page declares for itself. Pure so it can be tested
/// without a network.
fn parse_preview(html: &str, base: &reqwest::Url) -> LinkPreview {
    let title = meta_content(html, "og:title")
        .or_else(|| meta_content(html, "twitter:title"))
        .or_else(|| title_tag(html))
        .and_then(|text| clean_text(&text, 160));
    let description = meta_content(html, "og:description")
        .or_else(|| meta_content(html, "description"))
        .or_else(|| meta_content(html, "twitter:description"))
        .and_then(|text| clean_text(&text, 240));
    let site_name = meta_content(html, "og:site_name")
        .and_then(|text| clean_text(&text, 60))
        .unwrap_or_else(|| host_label(base));
    LinkPreview {
        url: base.as_str().to_owned(),
        site_name,
        title,
        description,
        icon: None,
    }
}

/// The icon declared by a page (or its origin's `/favicon.ico`), as a data URL.
async fn icon_for_page(html: &str, base: &reqwest::Url) -> Option<String> {
    if let Some(href) = icon_href_from_html(html)
        && let Ok(icon_url) = base.join(&href)
        && matches!(icon_url.scheme(), "http" | "https")
        && let Some(data) = try_image(icon_url.as_str(), MAX_ICON_BYTES).await
    {
        return Some(data);
    }
    let origin = site_origin(base.as_str())?;
    try_image(&format!("{origin}/favicon.ico"), MAX_ICON_BYTES).await
}

/// Fetches and caches a concise preview of a web page.
///
/// `None` means the page could not be reached or is not an http(s) URL;
/// callers fall back to the raw URL text.
pub async fn fetch_link_preview(page_url: &str) -> Option<LinkPreview> {
    let url = normalize_page_url(page_url)?;
    let key = preview_key(url.as_str());
    if let Some(hit) = previews()
        .lock()
        .ok()
        .and_then(|map| map.get(&key).cloned())
    {
        return hit;
    }
    if let Some(cached) = read_preview_disk(&key) {
        if let Ok(mut map) = previews().lock() {
            map.insert(key, Some(cached.clone()));
        }
        return Some(cached);
    }
    let fetched = fetch_preview_from_network(url).await;
    if let Ok(mut map) = previews().lock() {
        map.insert(key.clone(), fetched.clone());
    }
    if let Some(preview) = &fetched {
        write_preview_disk(&key, preview);
    }
    fetched
}

async fn fetch_preview_from_network(url: reqwest::Url) -> Option<LinkPreview> {
    let response = client().get(url).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let base = response.url().clone();
    let bytes = read_capped(response, MAX_PAGE_BYTES).await?;
    let html = String::from_utf8_lossy(&bytes).into_owned();
    let mut preview = parse_preview(&html, &base);
    preview.icon = icon_for_page(&html, &base).await;
    Some(preview)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn site_origin_normalizes_bare_hosts_and_drops_paths() {
        assert_eq!(site_origin("github.com"), Some("https://github.com".into()));
        assert_eq!(
            site_origin("https://example.com/login?next=/x"),
            Some("https://example.com".into())
        );
        assert_eq!(
            site_origin("http://example.com:8080/x"),
            Some("http://example.com:8080".into())
        );
        assert_eq!(site_origin("ftp://example.com"), None);
        assert_eq!(site_origin("   "), None);
    }

    #[test]
    fn sniff_image_accepts_real_images_only() {
        assert_eq!(sniff_image(b"\x89PNG\r\n\x1a\nrest"), Some("image/png"));
        assert_eq!(sniff_image(&[0, 0, 1, 0, 1]), Some("image/x-icon"));
        assert_eq!(sniff_image(b"GIF89a..."), Some("image/gif"));
        assert_eq!(sniff_image(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("image/jpeg"));
        assert_eq!(
            sniff_image(b"  <svg xmlns=\"http://www.w3.org/2000/svg\"></svg>"),
            Some("image/svg+xml")
        );
        assert_eq!(sniff_image(b"<!doctype html><html></html>"), None);
    }

    #[test]
    fn icon_href_reads_link_tags_and_resolves_entities() {
        let html = r#"<html><head>
            <link rel="stylesheet" href="/app.css">
            <link rel="shortcut icon" href="/static/fav.ico?v=2&amp;x=1">
            <link rel="apple-touch-icon" href="/touch.png">
        </head></html>"#;
        assert_eq!(
            icon_href_from_html(html).as_deref(),
            Some("/static/fav.ico?v=2&x=1")
        );
        assert_eq!(icon_href_from_html("<html>no links</html>"), None);
    }

    #[test]
    fn parse_preview_reads_open_graph_and_falls_back_to_title_and_host() {
        let base = reqwest::Url::parse("https://www.example.com/a/b").unwrap();
        let html = r#"<html><head>
            <title>  Fallback &amp; title  </title>
            <meta property="og:title" content="OG title">
            <meta name="description" content="Plain description">
            <meta property="og:site_name" content="Example Site">
        </head></html>"#;
        let preview = parse_preview(html, &base);
        assert_eq!(preview.site_name, "Example Site");
        assert_eq!(preview.title.as_deref(), Some("OG title"));
        assert_eq!(preview.description.as_deref(), Some("Plain description"));

        let bare = parse_preview("<html><head><title>Only title</title></head></html>", &base);
        assert_eq!(bare.site_name, "example.com");
        assert_eq!(bare.title.as_deref(), Some("Only title"));
        assert_eq!(bare.description, None);
    }

    #[test]
    fn normalize_page_url_accepts_http_and_rejects_other_schemes() {
        assert_eq!(
            normalize_page_url("example.com/x").map(|url| url.to_string()),
            Some("https://example.com/x".into())
        );
        assert!(normalize_page_url("javascript:alert(1)").is_none());
        assert!(normalize_page_url("  ").is_none());
    }

    #[test]
    fn fallback_origins_try_the_brand_domain_for_api_hosts() {
        assert_eq!(
            fallback_origins("https://api.siliconflow.cn"),
            vec![
                "https://siliconflow.cn".to_string(),
                "https://www.siliconflow.cn".to_string()
            ]
        );
        assert_eq!(
            fallback_origins("https://example.com"),
            vec!["https://www.example.com".to_string()]
        );
        assert_eq!(
            fallback_origins("https://www.example.com"),
            vec!["https://example.com".to_string()]
        );
    }

    #[test]
    fn cache_key_is_stable_and_short() {
        let key = cache_key("https://example.com");
        assert_eq!(key, cache_key("https://example.com"));
        assert_eq!(key.len(), 32);
        assert_ne!(key, cache_key("https://example.org"));
    }
}
