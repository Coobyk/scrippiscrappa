use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use clap::Parser;
use scraper::{Html, Selector};
use serde::{Deserialize, Serialize};
use tokio::fs;
use tokio::sync::{mpsc, Mutex, OnceCell, Semaphore};

// ANSI escape codes for colored terminal output
const BOLD: &str = "\x1b[1m";
const GREEN: &str = "\x1b[32m";
const RED: &str = "\x1b[31m";
const YELLOW: &str = "\x1b[33m";
const CYAN: &str = "\x1b[36m";
const PURPLE: &str = "\x1b[35m";
const ORANGE: &str = "\x1b[38;5;208m";
const BLUE: &str = "\x1b[34m";
const WHITE: &str = "\x1b[37m";
const DIM: &str = "\x1b[2m";
const RESET: &str = "\x1b[0m";

// URL content type classification for colored output
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UrlType {
    Html,
    Css,
    Script,
    Image,
    Audio,
    Other,
}

// Apply colors to different types of URLs
impl UrlType {
    fn color(self) -> &'static str {
        match self {
            UrlType::Html => WHITE,
            UrlType::Css => PURPLE,
            UrlType::Script => YELLOW,
            UrlType::Image => ORANGE,
            UrlType::Audio => BLUE,
            UrlType::Other => CYAN,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            UrlType::Html => "html",
            UrlType::Css => "css",
            UrlType::Script => "script",
            UrlType::Image => "image",
            UrlType::Audio => "audio",
            UrlType::Other => "other",
        }
    }
}

// Classify URL based on content-type header and URL path extension
fn classify_url(content_type: &str, url: &str) -> UrlType {
    let ct = content_type.to_ascii_lowercase();
    if ct.contains("javascript")
        || ct.contains("typescript")
        || ct.contains("ecmascript")
        || ct.contains("wasm")
    {
        return UrlType::Script;
    }
    if ct.contains("text/html") {
        return UrlType::Html;
    }
    if ct.contains("text/css") || ct.contains("css") {
        return UrlType::Css;
    }
    if ct.contains("image/") {
        return UrlType::Image;
    }
    if ct.contains("audio/") {
        return UrlType::Audio;
    }

    let path = url.split('?').next().unwrap_or(url).to_ascii_lowercase();
    if path.ends_with(".js")
        || path.ends_with(".mjs")
        || path.ends_with(".ts")
        || path.ends_with(".wasm")
        || path.ends_with(".jsx")
        || path.ends_with(".tsx")
    {
        return UrlType::Script;
    }
    if path.ends_with(".html") || path.ends_with(".htm") {
        return UrlType::Html;
    }
    if path.ends_with(".css") {
        return UrlType::Css;
    }
    if path.ends_with(".png")
        || path.ends_with(".jpg")
        || path.ends_with(".jpeg")
        || path.ends_with(".gif")
        || path.ends_with(".svg")
        || path.ends_with(".webp")
        || path.ends_with(".ico")
        || path.ends_with(".avif")
        || path.ends_with(".heic")
    {
        return UrlType::Image;
    }
    if path.ends_with(".mp3")
        || path.ends_with(".wav")
        || path.ends_with(".ogg")
        || path.ends_with(".flac")
        || path.ends_with(".aac")
        || path.ends_with(".m4a")
        || path.ends_with(".opus")
    {
        return UrlType::Audio;
    }
    UrlType::Other
}

// Body and metadata for a successfully fetched HTTP response
struct Downloaded {
    body: Vec<u8>,
    content_type: String,
    status: reqwest::StatusCode,
    final_url: url::Url,
    retry_after: Option<Duration>,
}

// Result of HTTP fetching, including deterministic non-download outcomes
enum DownloadOutcome {
    Downloaded(Downloaded),
    OutOfScopeRedirect {
        status: reqwest::StatusCode,
        target: url::Url,
    },
    DisallowedByRobots {
        url: url::Url,
    },
    Fatal(String),
}

// Result of a URL download attempt (used for statistics display)
struct DownloadResult {
    url: String,
    final_url: Option<String>,
    size: u64,
    success: bool,
    error: Option<String>,
    status: Option<u16>,
    skipped: bool,
    url_type: UrlType,
    is_retry_recovery: bool,
}

#[derive(Clone, Debug)]
pub struct CrawlConfig {
    pub url: String,
    pub connections: usize,
    pub depth: usize,
    pub output: PathBuf,
    pub no_limits: bool,
    pub archive_7z: bool,
    pub archive_zip: bool,
    pub retries: usize,
    pub subdomains: Option<String>,
    pub tor_proxy: String,
    pub common: bool,
    pub ethical: bool,
    pub scrapemap: bool,
    pub rate_limit_404: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CrawlPhase {
    Canonicalizing,
    Crawling,
    Retrying(usize),
    WritingMap,
    Archiving,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ItemOutcome {
    Downloaded,
    Skipped(String),
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct CrawlItem {
    pub url: String,
    pub final_url: Option<String>,
    pub status: Option<u16>,
    pub size: u64,
    pub url_type: UrlType,
    pub outcome: ItemOutcome,
    pub is_retry_recovery: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ProgressSnapshot {
    pub downloaded: u64,
    pub queued: usize,
    pub active: usize,
    pub failed: u64,
    pub skipped: u64,
    pub bytes: u64,
    pub elapsed_secs: f64,
    pub files_per_sec: f64,
    pub bytes_per_sec: f64,
}

#[derive(Clone, Debug)]
pub struct TransferProgress {
    pub url: String,
    pub received: u64,
    pub total: Option<u64>,
    pub finished: bool,
}

#[derive(Clone, Debug)]
pub enum CrawlEvent {
    Phase(CrawlPhase),
    Transfer(TransferProgress),
    Started {
        start_url: String,
        domain: String,
        subdomains_label: String,
        out_dir: PathBuf,
    },
    Item(CrawlItem),
    Progress(ProgressSnapshot),
    MapWritten {
        path: PathBuf,
        size: usize,
        manifest_hash: String,
        tree_hash: String,
    },
    ArchiveFinished {
        kind: &'static str,
        archive_name: String,
        result: std::result::Result<u64, String>,
    },
}

#[derive(Clone, Debug)]
pub struct CrawlSummary {
    pub start_url: String,
    pub domain: String,
    pub output_dir: PathBuf,
    pub elapsed_secs: f64,
    pub downloaded: u64,
    pub failed: u64,
    pub skipped: u64,
    pub bytes: u64,
    pub status_counts: BTreeMap<u16, u64>,
    pub failed_urls: Vec<String>,
    pub scrapemap_path: Option<PathBuf>,
    pub manifest_hash: Option<String>,
    pub tree_hash: Option<String>,
    pub cancelled: bool,
}

#[derive(Parser, Debug)]
#[command(
    name = "scrippiscrappa",
    version,
    about = "A fast, concurrent website scraper."
)]
struct Args {
    url: String,
    #[arg(short = 'c', default_value_t = 8)]
    connections: usize,
    #[arg(short = 'd', default_value_t = 0)]
    depth: usize,
    #[arg(short = 'o', default_value = ".")]
    output: PathBuf,
    #[arg(long = "no-limits")]
    no_limits: bool,
    #[arg(short = 'z', long = "7z", help = "Create a .7z archive (requires 7z)")]
    archive_7z: bool,
    #[arg(long = "zip", help = "Create a .zip archive")]
    archive_zip: bool,
    #[arg(short = 'r', default_value_t = 10)]
    retries: usize,
    #[arg(
        short = 's',
        long = "subdomains",
        num_args = 0..=1,
        default_missing_value = "*",
        require_equals = true,
        help = "Also follow subdomains: bare -s for all, or -s=www,blog,docs / --subdomains=www,blog,docs for a comma-separated list"
    )]
    subdomains: Option<String>,
    #[arg(
        long = "tor-proxy",
        default_value = "socks5h://127.0.0.1:9050",
        help = "SOCKS5 proxy for .onion URLs (Tor daemon: 9050, Tor Browser: 9150)"
    )]
    tor_proxy: String,
    #[arg(
        long = "common",
        help = "Also fetch common site root files (robots.txt, sitemap.xml, llms.txt, 404.html, etc.)"
    )]
    common: bool,
    #[arg(
        long = "ethical",
        help = "Follow robots.txt rules (disabled by default)"
    )]
    ethical: bool,
    #[arg(
        long = "scrapemap",
        visible_alias = "map",
        help = "Write machine-readable scrapemap.json with SHA-256 hashes and directory tree"
    )]
    scrapemap: bool,
    #[arg(
        long = "rate-limit-404",
        help = "Treat 404 responses as rate limiting (some sites do this); back off exponentially up to 10 retries before failing"
    )]
    rate_limit_404: bool,
    #[arg(
        long = "json",
        help = "Emit machine-readable NDJSON events on stdout (for embedding in other apps); write 'cancel' + newline to stdin (or close stdin) to stop gracefully"
    )]
    json: bool,
}

// Host matching policy determining which URLs are followed and downloaded
#[derive(Clone)]
enum DomainMatch {
    // Only the exact start domain
    Exact(String),
    // The start domain plus any subdomain of it
    AnySub(String),
    // The start domain plus specific subdomains
    List(String, Vec<String>),
}

impl DomainMatch {
    fn new(domain: &str, arg: Option<&str>) -> Self {
        let domain = domain.to_ascii_lowercase();
        match arg.map(str::trim).filter(|s| !s.is_empty()) {
            None => DomainMatch::Exact(domain),
            Some("*") | Some("-") => DomainMatch::AnySub(domain),
            Some(list) => DomainMatch::List(
                domain,
                list.split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_ascii_lowercase())
                    .collect(),
            ),
        }
    }

    fn matches(&self, host: Option<&str>) -> bool {
        let Some(h) = host else { return false };
        let h = h.to_ascii_lowercase();
        match self {
            DomainMatch::Exact(d) => h == d.as_str(),
            DomainMatch::AnySub(d) => h == d.as_str() || h.ends_with(&format!(".{}", d)),
            DomainMatch::List(d, subs) => {
                h == d.as_str()
                    || subs.iter().any(|s| {
                        h == format!("{}.{}", s, d) || h.ends_with(&format!(".{}.{}", s, d))
                    })
            }
        }
    }
}

// Shared crawl state across all async tasks
struct CrawlState {
    visited: Mutex<HashSet<String>>,
    stats: Stats,
    active_tasks: AtomicUsize,
    queued: AtomicUsize,
    speed_log: StdMutex<VecDeque<(Instant, u64)>>,
    failed_urls: StdMutex<Vec<String>>,
    retry_candidates: StdMutex<Vec<(String, usize)>>,
    fs_lock: Mutex<()>,
    record_map: bool,
    map_files: StdMutex<Vec<ScrapeFileEntry>>,
    map_skipped: StdMutex<Vec<ScrapeSkippedEntry>>,
    map_failed: StdMutex<Vec<ScrapeFailedEntry>>,
}

struct HostThrottle {
    until: StdMutex<HashMap<String, Instant>>,
}

impl HostThrottle {
    fn new() -> Self {
        Self {
            until: StdMutex::new(HashMap::new()),
        }
    }

    async fn wait_if_needed(&self, host: Option<&str>) {
        let Some(host) = host else { return };
        let key = host.to_ascii_lowercase();
        let target = {
            let map = self.until.lock().unwrap();
            map.get(&key).copied()
        };
        if let Some(until) = target {
            let now = Instant::now();
            if until > now {
                tokio::time::sleep(until.duration_since(now)).await;
            }
        }
    }

    fn backoff(&self, host: Option<&str>, duration: Duration) {
        let Some(host) = host else { return };
        let key = host.to_ascii_lowercase();
        let next = Instant::now() + duration;
        let mut map = self.until.lock().unwrap();
        let entry = map.entry(key).or_insert(next);
        if next > *entry {
            *entry = next;
        }
    }
}

fn is_retryable_status(status: reqwest::StatusCode) -> bool {
    matches!(status.as_u16(), 408 | 425 | 429 | 500 | 502 | 503 | 504)
}

fn parse_retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let raw = headers
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim();
    let secs = raw.parse::<u64>().ok()?;
    Some(Duration::from_secs(secs.clamp(1, 30)))
}

// Number of times a 404-as-rate-limit response is retried before the URL fails.
const RATE_LIMIT_404_RETRIES: usize = 10;

fn retry_backoff(attempt: usize, retry_after: Option<Duration>, seed: &str) -> Duration {
    let exp_ms = 250u64.saturating_mul(1u64 << attempt.min(5)).min(8_000);
    let jitter_ms = fnv1a64(format!("{}:{}", seed, attempt).as_bytes()) % 200;
    let base = Duration::from_millis(exp_ms + jitter_ms);
    let wait = match retry_after {
        Some(ra) => ra.max(base).min(Duration::from_secs(30)),
        None => base,
    };
    // Unit tests exercise deep retry chains; keep their wall-clock time negligible.
    #[cfg(test)]
    return wait.min(Duration::from_millis(5));
    #[cfg(not(test))]
    wait
}

fn is_www_equivalent(a: &str, b: &str) -> bool {
    let strip = |h: &str| {
        let lower = h.to_ascii_lowercase();
        lower.strip_prefix("www.").unwrap_or(&lower).to_string()
    };
    let sa = strip(a);
    !sa.is_empty() && sa == strip(b)
}

async fn resolve_canonical_start_url(
    start_url: &url::Url,
    client: &reqwest::Client,
    onion_client: &reqwest::Client,
) -> url::Url {
    let Some(orig_host) = start_url.host_str() else {
        return start_url.clone();
    };
    let mut current = start_url.clone();
    for _ in 0..3 {
        let http = if is_onion_url(current.as_str()) {
            onion_client
        } else {
            client
        };
        let Ok(resp) = http
            .head(current.as_str())
            .header(
                "Accept",
                "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
            )
            .header("Accept-Language", "en-US,en;q=0.9")
            .send()
            .await
        else {
            break;
        };
        let is_redirect = matches!(
            resp.status(),
            reqwest::StatusCode::MOVED_PERMANENTLY
                | reqwest::StatusCode::FOUND
                | reqwest::StatusCode::SEE_OTHER
                | reqwest::StatusCode::TEMPORARY_REDIRECT
                | reqwest::StatusCode::PERMANENT_REDIRECT
        );
        if !is_redirect {
            break;
        }
        let Some(loc) = resp
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
        else {
            break;
        };
        let Ok(mut next) = current.join(loc) else {
            break;
        };
        next.set_fragment(None);
        if !matches!(next.scheme(), "http" | "https") {
            break;
        }
        let Some(next_host) = next.host_str() else {
            break;
        };
        if !is_www_equivalent(orig_host, next_host) {
            break;
        }
        current = next;
    }
    current
}

// Statistics counters (atomic for thread-safe updates)
struct Stats {
    downloaded: AtomicU64, // Successful downloads count
    failed: AtomicU64,     // Failed downloads count
    bytes: AtomicU64,      // Total bytes downloaded
    skipped: AtomicU64,    // Skipped URLs (sanity checks failed)
}

impl Stats {
    fn new() -> Self {
        Self {
            downloaded: AtomicU64::new(0),
            failed: AtomicU64::new(0),
            bytes: AtomicU64::new(0),
            skipped: AtomicU64::new(0),
        }
    }
}

// Format byte count as human-readable string (B, KB, MB, GB)
pub fn fmt_size(bytes: usize) -> String {
    let b = bytes as f64;
    if b < 1024.0 {
        format!("{} B", bytes)
    } else if b < 1048576.0 {
        format!("{:.1} KB", b / 1024.0)
    } else if b < 1073741824.0 {
        format!("{:.1} MB", b / 1048576.0)
    } else {
        format!("{:.2} GB", b / 1073741824.0)
    }
}

// Format download speed as human-readable string (B/s, KB/s, MB/s)
pub fn fmt_speed(bps: f64) -> String {
    if bps < 1024.0 {
        format!("{:.0} B/s", bps)
    } else if bps < 1048576.0 {
        format!("{:.0} KB/s", bps / 1024.0)
    } else {
        format!("{:.1} MB/s", bps / 1048576.0)
    }
}

// Normalize input URL: add scheme prefix if missing, then validate and return absolute URL
// Bare .onion hosts default to http:// since onion services rarely use TLS
fn normalize_url(input: &str) -> Result<String> {
    let s = if input.starts_with("http://") || input.starts_with("https://") {
        input.to_string()
    } else {
        let host = input.split('/').next().unwrap_or("");
        let host = host.rsplit('@').next().unwrap_or(host);
        let host = host.split(':').next().unwrap_or("");
        let scheme = if host.to_ascii_lowercase().ends_with(".onion") {
            "http"
        } else {
            "https"
        };
        format!("{}://{}", scheme, input)
    };
    let mut url = url::Url::parse(&s).context("Invalid URL")?;
    url.set_fragment(None);
    Ok(url.to_string())
}

// Check whether a URL points to a Tor hidden service
fn is_onion_url(url: &str) -> bool {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
        .is_some_and(|h| h.ends_with(".onion"))
}

// Resolve a relative href against a base URL, filtering out invalid/special URLs
// Returns None for empty links, fragment links, javascript:, data:, mailto:, tel:, about:
fn resolve_url(base: &url::Url, href: &str) -> Option<url::Url> {
    let h = href.trim();
    if h.is_empty()
        || h.starts_with('#')
        || h.starts_with("javascript:")
        || h.starts_with("data:")
        || h.starts_with("mailto:")
        || h.starts_with("tel:")
        || h.starts_with("about:")
    {
        return None;
    }
    let mut url = base.join(h).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    url.set_fragment(None);
    Some(url)
}

const MAX_PATH_COMPONENT_BYTES: usize = 100;
const MAX_QUERY_COMPONENT_BYTES: usize = 64;
const HASH_HEX_LEN: usize = 12;

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for b in bytes {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn short_hash(bytes: &[u8]) -> String {
    format!("{:016x}", fnv1a64(bytes))[..HASH_HEX_LEN].to_string()
}

fn hex_value(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_decode_lossy(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(high), Some(low)) = (hex_value(bytes[i + 1]), hex_value(bytes[i + 2])) {
                decoded.push((high << 4) | low);
                i += 3;
                continue;
            }
        }
        decoded.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

fn sanitize_filesystem_chars(input: &str) -> String {
    input
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect()
}

fn split_file_extension(name: &str) -> (&str, &str) {
    if let Some(pos) = name.rfind('.') {
        if pos > 0 && pos + 1 < name.len() {
            return (&name[..pos], &name[pos..]);
        }
    }
    (name, "")
}

fn truncate_utf8(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn cap_with_hash(text: &str, max_bytes: usize, hash_material: &[u8]) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let suffix = format!("_{}", short_hash(hash_material));
    let keep = max_bytes.saturating_sub(suffix.len());
    let mut capped = truncate_utf8(text, keep).to_string();
    capped.push_str(&suffix);
    capped
}

fn cap_path_component(component: &str, hash_material: &str, preserve_extension: bool) -> String {
    if component.len() <= MAX_PATH_COMPONENT_BYTES {
        return component.to_string();
    }
    let suffix = format!("_{}", short_hash(hash_material.as_bytes()));
    let (stem, extension) = if preserve_extension {
        split_file_extension(component)
    } else {
        (component, "")
    };
    if !extension.is_empty() && extension.len() + suffix.len() < MAX_PATH_COMPONENT_BYTES {
        let keep = MAX_PATH_COMPONENT_BYTES - extension.len() - suffix.len();
        let mut capped = truncate_utf8(stem, keep).to_string();
        capped.push_str(&suffix);
        capped.push_str(extension);
        capped
    } else {
        let keep = MAX_PATH_COMPONENT_BYTES - suffix.len();
        let mut capped = truncate_utf8(component, keep).to_string();
        capped.push_str(&suffix);
        capped
    }
}

fn is_windows_reserved_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name);
    matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

fn sanitize_path_component(decoded: &str, preserve_extension: bool) -> String {
    let sanitized = sanitize_filesystem_chars(decoded);
    let mut component = match sanitized.as_str() {
        "." => "_".to_string(),
        ".." => "__".to_string(),
        _ => sanitized,
    };
    component = component.trim_end_matches([' ', '.']).to_string();
    if component.is_empty() {
        component.push('_');
    }
    if is_windows_reserved_name(&component) {
        component.insert(0, '_');
    }
    cap_path_component(&component, decoded, preserve_extension)
}

fn sanitized_query(raw_query: &str) -> String {
    let decoded = percent_decode_lossy(raw_query);
    let sanitized = sanitize_filesystem_chars(&decoded);
    cap_with_hash(&sanitized, MAX_QUERY_COMPONENT_BYTES, raw_query.as_bytes())
}

fn has_file_extension(segment: &str) -> bool {
    !split_file_extension(segment).1.is_empty()
}

fn filename_with_query(filename: &str, raw_query: Option<&str>) -> String {
    let Some(raw_query) = raw_query.filter(|q| !q.is_empty()) else {
        return filename.to_string();
    };
    let query = sanitized_query(raw_query);
    let (stem, extension) = split_file_extension(filename);
    format!("{}_{}{}", stem, query, extension)
}

// Convert URL to filesystem path for saving
// Example: https://example.com/path/page -> example.com/path/page/index.html
fn url_to_filepath(url: &url::Url) -> PathBuf {
    let decoded_host = percent_decode_lossy(url.host_str().unwrap_or("unknown"));
    let mut path = PathBuf::from(sanitize_path_component(&decoded_host, false));
    let segments: Vec<String> = url
        .path_segments()
        .map(|segments| {
            segments
                .filter(|s| !s.is_empty())
                .map(percent_decode_lossy)
                .collect()
        })
        .unwrap_or_default();

    if segments.is_empty() {
        let filename = filename_with_query("index.html", url.query());
        path.push(sanitize_path_component(&filename, true));
        return path;
    }

    let final_segment_is_file = !url.path().ends_with('/')
        && segments
            .last()
            .is_some_and(|segment| has_file_extension(segment));
    let directory_len = if final_segment_is_file {
        segments.len() - 1
    } else {
        segments.len()
    };

    for segment in &segments[..directory_len] {
        path.push(sanitize_path_component(segment, false));
    }

    let filename = if final_segment_is_file {
        filename_with_query(segments.last().map_or("", String::as_str), url.query())
    } else {
        filename_with_query("index.html", url.query())
    };
    path.push(sanitize_path_component(&filename, true));
    path
}

// Extract all valid URLs from HTML document that belong to the same domain
// Scans: <a href>, <link href>, <script src>, <img src>, <img srcset>, <source src>,
//        <source srcset>, <video src/poster>, <audio src>, <embed src>, <object data>,
//        <iframe src>, <frame src>, <meta http-equiv='refresh'>
fn extract_links(html: &str, base: &url::Url, dm: &DomainMatch) -> Vec<String> {
    let doc = Html::parse_document(html);
    let mut urls = Vec::new();

    // Fields to scrape
    let sels: &[(&str, &str)] = &[
        ("a", "href"),
        ("link", "href"),
        ("script", "src"),
        ("img", "src"),
        ("img", "srcset"),
        ("source", "src"),
        ("source", "srcset"),
        ("video", "src"),
        ("video", "poster"),
        ("audio", "src"),
        ("embed", "src"),
        ("object", "data"),
        ("iframe", "src"),
        ("frame", "src"),
        ("meta[http-equiv][content]", "content"),
    ];
    for (tag, attr) in sels {
        let sel_str = if tag.contains('[') {
            tag.to_string()
        } else {
            format!("{}[{}]", tag, attr)
        };
        let sel = match Selector::parse(&sel_str) {
            Ok(s) => s,
            Err(_) => continue,
        };
        for el in doc.select(&sel) {
            let is_meta_refresh = *tag == "meta[http-equiv][content]";
            if is_meta_refresh
                && !el
                    .value()
                    .attr("http-equiv")
                    .is_some_and(|v| v.eq_ignore_ascii_case("refresh"))
            {
                continue;
            }
            if let Some(val) = el.value().attr(attr) {
                let matches = if *attr == "srcset" {
                    val.split(',')
                        .filter_map(|p| p.split_whitespace().next())
                        .filter_map(|u| resolve_url(base, u))
                        .filter(|r| dm.matches(r.host_str()))
                        .map(|r| r.to_string())
                        .collect::<Vec<_>>()
                } else if *attr == "content" && is_meta_refresh {
                    val.split(';')
                        .find_map(|part| {
                            let part = part.trim();
                            if part.len() < 4 || !part.as_bytes()[..4].eq_ignore_ascii_case(b"url=")
                            {
                                return None;
                            }
                            let href = part[4..].trim();
                            let href = if href.len() >= 2 {
                                let bytes = href.as_bytes();
                                let first = bytes[0];
                                let last = bytes[href.len() - 1];
                                if (first == b'\'' && last == b'\'')
                                    || (first == b'"' && last == b'"')
                                {
                                    &href[1..href.len() - 1]
                                } else {
                                    href
                                }
                            } else {
                                href
                            };
                            resolve_url(base, href).filter(|r| dm.matches(r.host_str()))
                        })
                        .map(|r| r.to_string())
                        .into_iter()
                        .collect()
                } else {
                    resolve_url(base, val)
                        .filter(|r| dm.matches(r.host_str()))
                        .map(|r| r.to_string())
                        .into_iter()
                        .collect()
                };
                urls.extend(matches);
            }
        }
    }
    urls
}

// Extract URLs from CSS @import and url() declarations
// Handles case-insensitive url(...) and @import forms, with quoted or unquoted values
fn extract_css_urls(css: &str) -> Vec<String> {
    let lower = css.to_ascii_lowercase();
    let mut candidates: Vec<(usize, String)> = Vec::new();

    // Extract every url(...) function case-insensitively. This also covers
    // @import url(...) because the url(...) part is a normal CSS function.
    let mut search = 0;
    while let Some(rel) = lower[search..].find("url(") {
        let start = search + rel;
        let bytes = css.as_bytes();
        let mut i = start + 4;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }

        let content_start;
        let content_end;
        let scan_end;
        if i < bytes.len() && (bytes[i] == b'\'' || bytes[i] == b'"') {
            let quote = bytes[i];
            i += 1;
            content_start = i;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i = (i + 2).min(bytes.len());
                } else if bytes[i] == quote {
                    break;
                } else {
                    i += 1;
                }
            }
            content_end = i;
            while i < bytes.len() && bytes[i] != b')' {
                i += 1;
            }
            scan_end = i;
        } else {
            content_start = i;
            while i < bytes.len() && bytes[i] != b')' {
                i += 1;
            }
            content_end = i;
            scan_end = i;
        }

        if content_start <= content_end && content_end <= css.len() {
            let inner = css[content_start..content_end].trim();
            if !inner.is_empty() {
                candidates.push((start, inner.to_string()));
            }
        }
        search = (scan_end.max(start + 4) + 1).min(css.len());
    }

    // Extract string-form @import rules. url()-form imports are already found
    // above and are deduplicated below.
    let mut search = 0;
    while let Some(rel) = lower[search..].find("@import") {
        let start = search + rel;
        let bytes = css.as_bytes();
        let mut i = start + "@import".len();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < bytes.len() && (bytes[i] == b'\'' || bytes[i] == b'"') {
            let quote = bytes[i];
            i += 1;
            let content_start = i;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i = (i + 2).min(bytes.len());
                } else if bytes[i] == quote {
                    break;
                } else {
                    i += 1;
                }
            }
            if content_start <= i && i <= css.len() {
                let inner = css[content_start..i].trim();
                if !inner.is_empty() {
                    candidates.push((start, inner.to_string()));
                }
            }
        }
        search = start + "@import".len();
    }

    candidates.sort_by_key(|(pos, _)| *pos);
    let mut seen = HashSet::new();
    let mut urls = Vec::new();
    for (_, url) in candidates {
        if seen.insert(url.clone()) {
            urls.push(url);
        }
    }
    urls
}

type ProgressTx = mpsc::UnboundedSender<TransferProgress>;

// Minimum body size before transfer progress events are emitted, and the byte
// interval between throttled progress updates.
const TRANSFER_PROGRESS_MIN_BYTES: u64 = 256 * 1024;
const TRANSFER_PROGRESS_INTERVAL: u64 = 128 * 1024;

// Download a URL and return the response body, content-type, status, and final URL
// Redirects are followed manually so every hop can be checked against the crawl scope.
// .onion URLs are fetched through the Tor proxy client, everything else directly.

async fn download_url(
    client: &reqwest::Client,
    onion_client: &reqwest::Client,
    url: &str,
    dm: &DomainMatch,
    robots: Option<&RobotsCache>,
    throttle: Option<&HostThrottle>,
    progress: Option<&ProgressTx>,
) -> Result<DownloadOutcome> {
    const MAX_REDIRECTS: usize = 10;

    let mut current_url = match url::Url::parse(url) {
        Ok(u) => u,
        Err(e) => {
            return Ok(DownloadOutcome::Fatal(format!(
                "invalid URL {}: {}",
                url, e
            )))
        }
    };
    let mut redirect_count = 0;

    loop {
        if let Some(robots_cache) = robots {
            if !robots_cache
                .is_allowed(&current_url, client, onion_client)
                .await
            {
                return Ok(DownloadOutcome::DisallowedByRobots { url: current_url });
            }
        }
        if let Some(t) = throttle {
            t.wait_if_needed(current_url.host_str()).await;
        }
        let client = if is_onion_url(current_url.as_str()) {
            onion_client
        } else {
            client
        };
        let resp = client
            .get(current_url.as_str())
            .header(
                "Accept",
                "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
            )
            .header("Accept-Language", "en-US,en;q=0.9")
            .send()
            .await
            .with_context(|| format!("GET {}", current_url))?;
        let status = resp.status();
        let is_redirect = matches!(
            status,
            reqwest::StatusCode::MOVED_PERMANENTLY
                | reqwest::StatusCode::FOUND
                | reqwest::StatusCode::SEE_OTHER
                | reqwest::StatusCode::TEMPORARY_REDIRECT
                | reqwest::StatusCode::PERMANENT_REDIRECT
        );

        if is_redirect {
            if let Some(location) = resp.headers().get(reqwest::header::LOCATION) {
                if redirect_count >= MAX_REDIRECTS {
                    return Ok(DownloadOutcome::Fatal(format!(
                        "too many redirects (> {}) while fetching {}",
                        MAX_REDIRECTS, url
                    )));
                }
                let location = match location.to_str() {
                    Ok(l) => l,
                    Err(e) => {
                        return Ok(DownloadOutcome::Fatal(format!(
                            "invalid redirect location from {}: {}",
                            current_url, e
                        )))
                    }
                };
                let mut next_url = match current_url.join(location) {
                    Ok(u) => u,
                    Err(e) => {
                        return Ok(DownloadOutcome::Fatal(format!(
                            "invalid redirect target {:?} from {}: {}",
                            location, current_url, e
                        )))
                    }
                };
                if !matches!(next_url.scheme(), "http" | "https") {
                    return Ok(DownloadOutcome::OutOfScopeRedirect {
                        status,
                        target: next_url,
                    });
                }
                next_url.set_fragment(None);
                if !dm.matches(next_url.host_str()) {
                    return Ok(DownloadOutcome::OutOfScopeRedirect {
                        status,
                        target: next_url,
                    });
                }
                redirect_count += 1;
                current_url = next_url;
                continue;
            }
        }

        let retry_after = parse_retry_after(resp.headers());
        let ct = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let total = resp.content_length();
        let mut resp = resp;
        let mut body = Vec::new();
        let mut emitted = false;
        let mut since_emit = 0u64;
        if let (Some(tx), Some(total)) = (progress, total) {
            if total >= TRANSFER_PROGRESS_MIN_BYTES {
                let _ = tx.send(TransferProgress {
                    url: url.to_string(),
                    received: 0,
                    total: Some(total),
                    finished: false,
                });
                emitted = true;
            }
        }
        let mut stream_error = None;
        loop {
            match resp.chunk().await {
                Ok(Some(chunk)) => {
                    body.extend_from_slice(&chunk);
                    since_emit += chunk.len() as u64;
                    let received = body.len() as u64;
                    let large = emitted
                        || received >= TRANSFER_PROGRESS_MIN_BYTES
                        || total.is_some_and(|t| t >= TRANSFER_PROGRESS_MIN_BYTES);
                    if large && since_emit >= TRANSFER_PROGRESS_INTERVAL {
                        if let Some(tx) = progress {
                            let _ = tx.send(TransferProgress {
                                url: url.to_string(),
                                received,
                                total,
                                finished: false,
                            });
                            emitted = true;
                        }
                        since_emit = 0;
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    stream_error = Some(e);
                    break;
                }
            }
        }
        if emitted {
            if let Some(tx) = progress {
                let _ = tx.send(TransferProgress {
                    url: url.to_string(),
                    received: body.len() as u64,
                    total,
                    finished: true,
                });
            }
        }
        if let Some(e) = stream_error {
            return Err(e).with_context(|| format!("body of {}", current_url));
        }
        return Ok(DownloadOutcome::Downloaded(Downloaded {
            body,
            content_type: ct,
            status,
            final_url: current_url,
            retry_after,
        }));
    }
}

fn to_os_fs_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let s = path.to_string_lossy();
        if s.len() >= 240 && !s.starts_with(r"\\?\") && path.is_absolute() {
            let normalized = s.replace('/', "\\");
            if let Some(unc) = normalized.strip_prefix(r"\\") {
                return PathBuf::from(format!(r"\\?\UNC\{}", unc));
            }
            return PathBuf::from(format!(r"\\?\{}", normalized));
        }
    }
    path.to_path_buf()
}

// Asynchronously save file data to disk, creating parent directories as needed
async fn save_file(path: &Path, data: &[u8]) -> Result<()> {
    let os_path = to_os_fs_path(path);
    if let Some(p) = os_path.parent() {
        fs::create_dir_all(p).await?;
    }
    fs::write(&os_path, data).await?;
    Ok(())
}

// Save file while safely resolving file-vs-directory collisions and transient OS I/O locks.
// Returns the actual relative path saved under `base_dir`.
async fn save_file_resolved(
    base_dir: &Path,
    rel_path: &Path,
    data: &[u8],
    state: &CrawlState,
) -> Result<PathBuf> {
    let mut last_err = None;
    for attempt in 0..3 {
        let mut effective_rel = rel_path.to_path_buf();
        let full = to_os_fs_path(&base_dir.join(&effective_rel));
        if fs::metadata(&full).await.is_ok_and(|m| m.is_dir()) {
            effective_rel = effective_rel.join("index.html");
        }

        let target = to_os_fs_path(&base_dir.join(&effective_rel));
        let quick = async {
            if let Some(p) = target.parent() {
                fs::create_dir_all(p).await?;
            }
            fs::write(&target, data).await
        }
        .await;

        if quick.is_ok() {
            return Ok(effective_rel);
        }

        // Serialized collision recovery for file-vs-directory conflicts
        let _guard = state.fs_lock.lock().await;
        let mut cur_rel = PathBuf::new();
        let components: Vec<_> = effective_rel.components().collect();
        for comp in components.iter().take(components.len().saturating_sub(1)) {
            cur_rel.push(comp);
            let ancestor = to_os_fs_path(&base_dir.join(&cur_rel));
            if fs::metadata(&ancestor).await.is_ok_and(|m| m.is_file()) {
                let tmp = to_os_fs_path(
                    &base_dir.join(format!("{}.__scrippi_promote", cur_rel.to_string_lossy())),
                );
                fs::rename(&ancestor, &tmp).await?;
                fs::create_dir_all(&ancestor).await?;
                let moved_rel = cur_rel.join("index.html");
                let moved_dst = to_os_fs_path(&base_dir.join(&moved_rel));
                fs::rename(&tmp, &moved_dst).await?;
                if state.record_map {
                    let old_key = cur_rel.to_string_lossy().replace('\\', "/");
                    let new_key = moved_rel.to_string_lossy().replace('\\', "/");
                    let mut map_files = state.map_files.lock().unwrap();
                    for entry in map_files.iter_mut() {
                        if entry.path == old_key {
                            entry.path = new_key.clone();
                        }
                    }
                }
            }
        }

        let full_checked = to_os_fs_path(&base_dir.join(&effective_rel));
        if fs::metadata(&full_checked).await.is_ok_and(|m| m.is_dir()) {
            effective_rel = effective_rel.join("index.html");
        }
        let final_target = to_os_fs_path(&base_dir.join(&effective_rel));
        let write_res = async {
            if let Some(p) = final_target.parent() {
                fs::create_dir_all(p).await?;
            }
            fs::write(&final_target, data).await
        }
        .await;

        match write_res {
            Ok(()) => return Ok(effective_rel),
            Err(e) => {
                last_err = Some(e);
                drop(_guard);
                if attempt < 2 {
                    tokio::time::sleep(Duration::from_millis(50 * (attempt + 1) as u64)).await;
                }
            }
        }
    }

    Err(last_err
        .map(anyhow::Error::from)
        .unwrap_or_else(|| anyhow::anyhow!("failed to save {}", rel_path.display())))
}

fn progress_snapshot(state: &CrawlState, start: Instant) -> ProgressSnapshot {
    let dl = state.stats.downloaded.load(Ordering::Relaxed);
    let q = state.queued.load(Ordering::Relaxed);
    let a = state.active_tasks.load(Ordering::Relaxed);
    let f = state.stats.failed.load(Ordering::Relaxed);
    let sk = state.stats.skipped.load(Ordering::Relaxed);
    let b = state.stats.bytes.load(Ordering::Relaxed);
    let e = start.elapsed().as_secs_f64();
    let sp = if e > 0.0 { dl as f64 / e } else { 0.0 };

    let dl_speed = {
        let mut log = state.speed_log.lock().unwrap();
        let now = Instant::now();
        while log
            .front()
            .is_some_and(|(t, _)| now.duration_since(*t).as_secs_f64() > 10.0)
        {
            log.pop_front();
        }
        if log.len() >= 2 {
            let total: u64 = log.iter().map(|(_, b)| b).sum();
            let span = now.duration_since(log.front().unwrap().0).as_secs_f64();
            if span > 0.0 {
                total as f64 / span
            } else {
                0.0
            }
        } else {
            0.0
        }
    };

    ProgressSnapshot {
        downloaded: dl,
        queued: q,
        active: a,
        failed: f,
        skipped: sk,
        bytes: b,
        elapsed_secs: e,
        files_per_sec: sp,
        bytes_per_sec: dl_speed,
    }
}

// Print progress bar showing download statistics (written to stderr)
fn print_progress_snapshot(p: ProgressSnapshot) {
    let mb = p.bytes as f64 / 1048576.0;
    eprint!("\r\x1b[K  ");
    eprint!("{}dl: {}{}{} | ", GREEN, BOLD, p.downloaded, RESET);
    eprint!("{}q: {}{}{} | ", CYAN, BOLD, p.queued, RESET);
    if p.active > 0 {
        eprint!("{}a: {}{}{} | ", YELLOW, BOLD, p.active, RESET);
    } else {
        eprint!("a: 0 | ");
    }
    if p.failed > 0 {
        eprint!("{}f: {}{}{} | ", RED, BOLD, p.failed, RESET);
    } else {
        eprint!("f: 0 | ");
    }
    if p.skipped > 0 {
        eprint!("{}s: {}{}{} | ", DIM, BOLD, p.skipped, RESET);
    }
    eprint!("{:.1} MB | ", mb);
    eprint!("{}{:.0} f/s{} | ", DIM, p.files_per_sec, RESET);
    eprint!("{} | ", fmt_speed(p.bytes_per_sec));
    eprint!("{:.0}s", p.elapsed_secs);
}

// Format a prominently colored HTTP status badge for non-2xx responses
fn status_badge(status: Option<u16>) -> Option<String> {
    let code = status?;
    if (200..300).contains(&code) {
        return None;
    }
    let color = if (400..500).contains(&code) {
        ORANGE
    } else if (500..600).contains(&code) {
        RED
    } else {
        YELLOW
    };
    Some(format!("{}{}[{}]{}", color, BOLD, code, RESET))
}

// Print a completed URL with its result status and update progress bar
fn print_item_with_stats(item: &CrawlItem, progress: ProgressSnapshot) {
    let c = item.url_type.color();
    let badge = status_badge(item.status)
        .map(|b| format!("{} ", b))
        .unwrap_or_default();
    print!("\x1b[A\r\x1b[K");
    match &item.outcome {
        ItemOutcome::Downloaded => {
            let arrow_color = match item.status {
                Some(code) if (400..500).contains(&code) => ORANGE,
                Some(code) if (500..600).contains(&code) => RED,
                Some(code) if !(200..300).contains(&code) => YELLOW,
                _ => GREEN,
            };
            println!(
                "  {}↓{} {}{}{}{}",
                arrow_color, RESET, badge, c, item.url, RESET
            );
        }
        ItemOutcome::Skipped(err) => {
            eprintln!(
                "  {}↷{} {}{}{}{}  {}{}{}",
                YELLOW, RESET, badge, c, item.url, RESET, YELLOW, err, RESET
            );
        }
        ItemOutcome::Failed(err) => {
            eprintln!(
                "  {}✗{} {}{}{}  {}{}{}",
                RED, RESET, c, item.url, RESET, RED, err, RESET
            );
        }
    }
    print_progress_snapshot(progress);
    println!("\r")
}

// Check if URL passes sanity checks: length limit, path segment depth, no repeating segments
// When no_limits is true, all URLs are considered valid
fn is_sane_url(url: &str, no_limits: bool) -> bool {
    if no_limits {
        return true;
    }
    if url.len() > 2048 {
        return false;
    }
    if let Ok(parsed) = url::Url::parse(url) {
        let segments: Vec<&str> = parsed
            .path_segments()
            .map(|s| s.filter(|s| !s.is_empty()).collect())
            .unwrap_or_default();
        if segments.len() > 32 {
            return false;
        }
        for i in 1..segments.len() {
            if segments[i] == segments[i - 1] {
                return false;
            }
        }
    }
    true
}

// Add URL to download queue if it passes sanity checks and depth limit
// Updates visited set, queued counter, and sends to channel
fn enqueue(
    url: String,
    depth: usize,
    max: usize,
    state: &CrawlState,
    tx: &mpsc::UnboundedSender<(String, usize)>,
    no_limits: bool,
) {
    if !is_sane_url(&url, no_limits) {
        state.stats.skipped.fetch_add(1, Ordering::Relaxed);
        if state.record_map {
            state.map_skipped.lock().unwrap().push(ScrapeSkippedEntry {
                url,
                reason: "insane_url".to_string(),
                status: None,
                target: None,
            });
        }
        return;
    }
    if max == 0 || depth <= max {
        state.queued.fetch_add(1, Ordering::Relaxed);
        let _ = tx.send((url, depth));
    }
}

// Create a ZIP archive from domain directories
fn create_zip(dirs: &[PathBuf], base: &Path, out: &Path) -> Result<()> {
    let file = std::fs::File::create(out)?;
    let mut zip = zip::ZipWriter::new(file);
    let opts: zip::write::FileOptions<()> =
        zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let mut buf = Vec::new();
    let mut stack = Vec::new();
    for dir in dirs {
        stack.clear();
        stack.push(dir.clone());
        while let Some(d) = stack.pop() {
            for entry in std::fs::read_dir(&d)? {
                let entry = entry?;
                let path = entry.path();
                let rel = path.strip_prefix(base)?;
                if path.is_dir() {
                    stack.push(path);
                } else {
                    buf.clear();
                    let mut f = std::fs::File::open(&path)?;
                    std::io::Read::read_to_end(&mut f, &mut buf)?;
                    zip.start_file(rel.to_string_lossy().replace('\\', "/"), opts)?;
                    zip.write_all(&buf)?;
                }
            }
        }
    }
    zip.finish()?;
    Ok(())
}

const COMMON_PATHS: &[&str] = &[
    "/robots.txt",
    "/sitemap.xml",
    "/sitemap_index.xml",
    "/llms.txt",
    "/llms-full.txt",
    "/404.html",
    "/favicon.ico",
    "/humans.txt",
    "/security.txt",
    "/.well-known/security.txt",
    "/ads.txt",
    "/manifest.json",
    "/site.webmanifest",
    "/rss.xml",
    "/feed.xml",
    "/atom.xml",
];

#[derive(Clone, Debug)]
struct RobotsRule {
    allow: bool,
    pattern: String,
}

#[derive(Clone, Debug, Default)]
struct RobotsRules {
    rules: Vec<RobotsRule>,
}

fn robots_pattern_matches(pattern: &str, path: &str) -> bool {
    let (pat, anchored) = match pattern.strip_suffix('$') {
        Some(stripped) => (stripped.as_bytes(), true),
        None => (pattern.as_bytes(), false),
    };
    let text = path.as_bytes();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0usize;

    while pi < pat.len() || (anchored && ti < text.len()) {
        if pi < pat.len() && pat[pi] == b'*' {
            star_pi = Some(pi);
            pi += 1;
            star_ti = ti;
        } else if pi < pat.len() && ti < text.len() && pat[pi] == text[ti] {
            pi += 1;
            ti += 1;
        } else if let Some(sp) = star_pi {
            if star_ti < text.len() {
                star_ti += 1;
                ti = star_ti;
                pi = sp + 1;
            } else {
                return false;
            }
        } else {
            return false;
        }
    }

    !anchored || ti == text.len()
}

impl RobotsRules {
    fn allow_all() -> Self {
        Self { rules: Vec::new() }
    }

    fn parse(text: &str, user_agent: &str) -> Self {
        let ua = user_agent.to_ascii_lowercase();
        let mut specific_rules = Vec::new();
        let mut wildcard_rules = Vec::new();
        let mut has_specific_group = false;

        let mut in_rules = false;
        let mut group_matches_specific = false;
        let mut group_matches_wildcard = false;

        for raw_line in text.lines() {
            let line = raw_line
                .trim_start_matches('\u{feff}')
                .split('#')
                .next()
                .unwrap_or("")
                .trim();
            if line.is_empty() {
                continue;
            }
            let Some((field, value)) = line.split_once(':') else {
                continue;
            };
            let field = field.trim();
            let value = value.trim();

            if field.eq_ignore_ascii_case("user-agent") {
                if in_rules {
                    group_matches_specific = false;
                    group_matches_wildcard = false;
                    in_rules = false;
                }
                let agent = value.to_ascii_lowercase();
                if agent == "*" {
                    group_matches_wildcard = true;
                } else if !agent.is_empty() && (ua == agent || ua.starts_with(&agent)) {
                    group_matches_specific = true;
                    has_specific_group = true;
                }
            } else if field.eq_ignore_ascii_case("allow") || field.eq_ignore_ascii_case("disallow")
            {
                in_rules = true;
                let allow = field.eq_ignore_ascii_case("allow");
                if value.is_empty() {
                    continue;
                }
                let rule = RobotsRule {
                    allow,
                    pattern: value.to_string(),
                };
                if group_matches_specific {
                    specific_rules.push(rule.clone());
                }
                if group_matches_wildcard {
                    wildcard_rules.push(rule);
                }
            }
        }

        Self {
            rules: if has_specific_group {
                specific_rules
            } else {
                wildcard_rules
            },
        }
    }

    fn is_allowed(&self, url: &url::Url) -> bool {
        if url.path().eq_ignore_ascii_case("/robots.txt") {
            return true;
        }
        let target = match url.query() {
            Some(q) => format!("{}?{}", url.path(), q),
            None => url.path().to_string(),
        };
        let mut best: Option<(usize, bool)> = None;
        for rule in &self.rules {
            if robots_pattern_matches(&rule.pattern, &target) {
                let len = rule.pattern.len();
                match best {
                    None => best = Some((len, rule.allow)),
                    Some((best_len, best_allow))
                        if len > best_len || (len == best_len && rule.allow && !best_allow) =>
                    {
                        best = Some((len, rule.allow));
                    }
                    _ => {}
                }
            }
        }
        best.is_none_or(|(_, allow)| allow)
    }
}

struct RobotsCache {
    origins: Mutex<HashMap<String, Arc<OnceCell<Arc<RobotsRules>>>>>,
}

impl RobotsCache {
    fn new() -> Self {
        Self {
            origins: Mutex::new(HashMap::new()),
        }
    }

    fn origin_key(url: &url::Url) -> String {
        let host = url.host_str().unwrap_or("").to_ascii_lowercase();
        match url.port() {
            Some(port) => format!("{}://{}:{}", url.scheme(), host, port),
            None => format!("{}://{}", url.scheme(), host),
        }
    }

    async fn fetch_rules(
        origin: &str,
        client: &reqwest::Client,
        onion_client: &reqwest::Client,
    ) -> Arc<RobotsRules> {
        let Ok(mut current_url) = url::Url::parse(&format!("{}/robots.txt", origin)) else {
            return Arc::new(RobotsRules::allow_all());
        };
        for _ in 0..5 {
            let http = if is_onion_url(current_url.as_str()) {
                onion_client
            } else {
                client
            };
            let Ok(resp) = http
                .get(current_url.as_str())
                .header("Accept", "text/plain,*/*")
                .send()
                .await
            else {
                return Arc::new(RobotsRules::allow_all());
            };
            let status = resp.status();
            if matches!(
                status,
                reqwest::StatusCode::MOVED_PERMANENTLY
                    | reqwest::StatusCode::FOUND
                    | reqwest::StatusCode::SEE_OTHER
                    | reqwest::StatusCode::TEMPORARY_REDIRECT
                    | reqwest::StatusCode::PERMANENT_REDIRECT
            ) {
                if let Some(loc) = resp
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                {
                    if let Ok(next) = current_url.join(loc) {
                        current_url = next;
                        continue;
                    }
                }
                return Arc::new(RobotsRules::allow_all());
            }
            if status.is_success() {
                if let Ok(text) = resp.text().await {
                    return Arc::new(RobotsRules::parse(&text, "scrippiscrappa"));
                }
            }
            return Arc::new(RobotsRules::allow_all());
        }
        Arc::new(RobotsRules::allow_all())
    }

    async fn is_allowed(
        &self,
        url: &url::Url,
        client: &reqwest::Client,
        onion_client: &reqwest::Client,
    ) -> bool {
        if url.path().eq_ignore_ascii_case("/robots.txt") {
            return true;
        }
        let origin = Self::origin_key(url);
        let cell = {
            let mut map = self.origins.lock().await;
            map.entry(origin.clone())
                .or_insert_with(|| Arc::new(OnceCell::new()))
                .clone()
        };
        let rules = cell
            .get_or_init(|| Self::fetch_rules(&origin, client, onion_client))
            .await;
        rules.is_allowed(url)
    }
}

fn sha256_hex(data: &[u8]) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, data);
    let mut hex = String::with_capacity(digest.as_ref().len() * 2);
    for byte in digest.as_ref() {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{:02x}", byte);
    }
    hex
}

fn format_utc_iso8601(time: SystemTime) -> String {
    let duration = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let total_secs = duration.as_secs() as i64;
    let millis = duration.subsec_millis();
    let days = total_secs.div_euclid(86_400);
    let secs_of_day = total_secs.rem_euclid(86_400);
    let hour = secs_of_day / 3600;
    let minute = (secs_of_day % 3600) / 60;
    let second = secs_of_day % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if month <= 2 { 1 } else { 0 };

    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        year, month, day, hour, minute, second, millis
    )
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ScrapeMap {
    schema_version: u32,
    tool: ScrapeMapTool,
    scrape: ScrapeMeta,
    summary: ScrapeSummary,
    integrity: ScrapeIntegrity,
    files: Vec<ScrapeFileEntry>,
    skipped: Vec<ScrapeSkippedEntry>,
    failed: Vec<ScrapeFailedEntry>,
    tree: TreeNode,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ScrapeMapTool {
    name: String,
    version: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ScrapeMeta {
    start_url: String,
    domain: String,
    started_at: String,
    finished_at: String,
    duration_ms: u64,
    options: ScrapeOptions,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ScrapeOptions {
    connections: usize,
    depth: usize,
    subdomains: String,
    no_limits: bool,
    common: bool,
    ethical: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ScrapeSummary {
    downloaded: u64,
    failed: u64,
    skipped: u64,
    total_bytes: u64,
    status_counts: BTreeMap<String, u64>,
    domains: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ScrapeIntegrity {
    algorithm: String,
    file_count: usize,
    total_bytes: u64,
    manifest_hash: String,
    tree_hash: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ScrapeFileEntry {
    url: String,
    final_url: String,
    path: String,
    status: u16,
    content_type: String,
    kind: String,
    size: u64,
    sha256: String,
    depth: usize,
    redirected: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ScrapeSkippedEntry {
    url: String,
    reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    target: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ScrapeFailedEntry {
    url: String,
    error: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<u16>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct TreeNode {
    name: String,
    path: String,
    #[serde(rename = "type")]
    node_type: String,
    size: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    file_count: Option<usize>,
    sha256: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    children: Option<Vec<TreeNode>>,
}

#[derive(Default)]
struct DirBuilder {
    dirs: BTreeMap<String, DirBuilder>,
    files: BTreeMap<String, (String, u64, String)>,
}

impl DirBuilder {
    fn insert(&mut self, rel_path: &str, size: u64, sha256: &str) {
        let parts: Vec<&str> = rel_path.split('/').filter(|s| !s.is_empty()).collect();
        if parts.is_empty() {
            return;
        }
        let mut current = self;
        for dir in &parts[..parts.len() - 1] {
            current = current.dirs.entry((*dir).to_string()).or_default();
        }
        let filename = parts[parts.len() - 1].to_string();
        current
            .files
            .insert(filename, (rel_path.to_string(), size, sha256.to_string()));
    }

    fn build(self, name: &str, path: &str) -> TreeNode {
        let mut children = Vec::new();
        let mut total_size = 0u64;
        let mut file_count = 0usize;
        let mut hash_input = String::new();

        for (dir_name, sub) in self.dirs {
            let child_path = if path.is_empty() {
                dir_name.clone()
            } else {
                format!("{}/{}", path, dir_name)
            };
            let node = sub.build(&dir_name, &child_path);
            total_size += node.size;
            file_count += node.file_count.unwrap_or(0);
            hash_input.push_str(&format!("dir:{}\0{}\n", node.name, node.sha256));
            children.push(node);
        }

        for (file_name, (rel_path, size, sha256)) in self.files {
            total_size += size;
            file_count += 1;
            hash_input.push_str(&format!("file:{}\0{}\0{}\n", file_name, size, sha256));
            children.push(TreeNode {
                name: file_name,
                path: rel_path,
                node_type: "file".to_string(),
                size,
                file_count: None,
                sha256,
                children: None,
            });
        }

        let dir_hash = sha256_hex(hash_input.as_bytes());
        TreeNode {
            name: name.to_string(),
            path: path.to_string(),
            node_type: "dir".to_string(),
            size: total_size,
            file_count: Some(file_count),
            sha256: dir_hash,
            children: Some(children),
        }
    }
}

fn build_integrity_and_tree(
    domain: &str,
    files: &[ScrapeFileEntry],
) -> (ScrapeIntegrity, TreeNode) {
    let mut final_disk_files: BTreeMap<String, (u64, String)> = BTreeMap::new();
    for entry in files {
        final_disk_files.insert(entry.path.clone(), (entry.size, entry.sha256.clone()));
    }

    let mut manifest_input = String::new();
    let mut builder = DirBuilder::default();
    let mut total_bytes = 0u64;
    for (path, (size, hash)) in &final_disk_files {
        total_bytes += *size;
        manifest_input.push_str(&format!("{}\0{}\0{}\n", path, size, hash));
        builder.insert(path, *size, hash);
    }

    let tree = builder.build(domain, "");
    let integrity = ScrapeIntegrity {
        algorithm: "sha256".to_string(),
        file_count: final_disk_files.len(),
        total_bytes,
        manifest_hash: sha256_hex(manifest_input.as_bytes()),
        tree_hash: tree.sha256.clone(),
    };
    (integrity, tree)
}

fn common_file_urls(base: &url::Url) -> Vec<String> {
    COMMON_PATHS
        .iter()
        .filter_map(|path| resolve_url(base, path).map(|u| u.to_string()))
        .collect()
}

fn extract_robots_urls(text: &str, base: &url::Url, dm: &DomainMatch) -> Vec<String> {
    text.lines()
        .filter_map(|line| {
            let line = line.split('#').next().unwrap_or("").trim();
            if line.len() < 8 || !line.as_bytes()[..8].eq_ignore_ascii_case(b"sitemap:") {
                return None;
            }
            resolve_url(base, line[8..].trim())
                .filter(|r| dm.matches(r.host_str()))
                .map(|r| r.to_string())
        })
        .collect()
}

fn extract_sitemap_urls(xml: &str, base: &url::Url, dm: &DomainMatch) -> Vec<String> {
    let lower = xml.to_ascii_lowercase();
    let mut urls = Vec::new();
    let mut search = 0;
    while let Some(rel) = lower[search..].find("<loc") {
        let tag_start = search + rel;
        let Some(gt_rel) = lower[tag_start..].find('>') else {
            break;
        };
        let content_start = tag_start + gt_rel + 1;
        let Some(end_rel) = lower[content_start..].find("</loc>") else {
            break;
        };
        let content_end = content_start + end_rel;
        let raw = xml[content_start..content_end].trim();
        let raw = raw
            .strip_prefix("<![CDATA[")
            .and_then(|s| s.strip_suffix("]]>"))
            .unwrap_or(raw)
            .trim();
        let unescaped = raw.replace("&amp;", "&");
        if let Some(r) = resolve_url(base, &unescaped).filter(|r| dm.matches(r.host_str())) {
            urls.push(r.to_string());
        }
        search = content_end + "</loc>".len();
    }
    urls
}

enum FetchResult {
    Downloaded(Downloaded),
    OutOfScopeRedirect {
        status: reqwest::StatusCode,
        target: url::Url,
    },
    DisallowedByRobots {
        url: url::Url,
    },
    Failed {
        error: String,
        retryable: bool,
    },
}

async fn wait_for_cancel(cancel: &AtomicBool) {
    while !cancel.load(Ordering::Relaxed) {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[allow(clippy::too_many_arguments)]
async fn fetch_with_retries(
    client: &reqwest::Client,
    onion_client: &reqwest::Client,
    url: &str,
    dm: &DomainMatch,
    robots: Option<&RobotsCache>,
    throttle: &HostThrottle,
    retries: usize,
    rate_limit_404: bool,
    progress: Option<&ProgressTx>,
) -> FetchResult {
    let general_attempts = retries.max(1);
    let max_attempts = if rate_limit_404 {
        general_attempts.max(RATE_LIMIT_404_RETRIES + 1)
    } else {
        general_attempts
    };
    let mut rate_limit_404_retries = 0usize;
    let mut last_error: Option<String> = None;
    let mut last_downloaded: Option<Downloaded> = None;

    for attempt in 0..max_attempts {
        match download_url(
            client,
            onion_client,
            url,
            dm,
            robots,
            Some(throttle),
            progress,
        )
        .await
        {
            Ok(DownloadOutcome::Downloaded(d)) => {
                let is_404_rate_limit =
                    rate_limit_404 && d.status == reqwest::StatusCode::NOT_FOUND;
                if is_404_rate_limit {
                    if rate_limit_404_retries >= RATE_LIMIT_404_RETRIES {
                        return FetchResult::Failed {
                            error: format!(
                                "rate-limited (404) still after {RATE_LIMIT_404_RETRIES} retries"
                            ),
                            retryable: false,
                        };
                    }
                    rate_limit_404_retries += 1;
                    let wait = retry_backoff(rate_limit_404_retries, d.retry_after, url);
                    throttle.backoff(d.final_url.host_str(), wait);
                    last_downloaded = Some(d);
                    tokio::time::sleep(wait).await;
                    continue;
                }
                if is_retryable_status(d.status) && attempt + 1 < general_attempts {
                    let wait = retry_backoff(attempt, d.retry_after, url);
                    if matches!(
                        d.status,
                        reqwest::StatusCode::TOO_MANY_REQUESTS
                            | reqwest::StatusCode::SERVICE_UNAVAILABLE
                    ) {
                        throttle.backoff(d.final_url.host_str(), wait);
                    }
                    last_downloaded = Some(d);
                    tokio::time::sleep(wait).await;
                    continue;
                }
                return FetchResult::Downloaded(d);
            }
            Ok(DownloadOutcome::OutOfScopeRedirect { status, target }) => {
                return FetchResult::OutOfScopeRedirect { status, target };
            }
            Ok(DownloadOutcome::DisallowedByRobots { url }) => {
                return FetchResult::DisallowedByRobots { url };
            }
            Ok(DownloadOutcome::Fatal(error)) => {
                return FetchResult::Failed {
                    error,
                    retryable: false,
                };
            }
            Err(e) => {
                last_error = Some(format!("{:#}", e));
                if attempt + 1 < max_attempts {
                    let wait = retry_backoff(attempt, None, url);
                    tokio::time::sleep(wait).await;
                }
            }
        }
    }

    if let Some(d) = last_downloaded {
        if rate_limit_404 && d.status == reqwest::StatusCode::NOT_FOUND {
            return FetchResult::Failed {
                error: format!("rate-limited (404) still after {RATE_LIMIT_404_RETRIES} retries"),
                retryable: false,
            };
        }
        return FetchResult::Downloaded(d);
    }

    FetchResult::Failed {
        error: last_error.unwrap_or_else(|| "max retries".to_string()),
        retryable: true,
    }
}

impl DownloadResult {
    fn into_crawl_item(self) -> CrawlItem {
        let outcome = if self.success {
            ItemOutcome::Downloaded
        } else if self.skipped {
            ItemOutcome::Skipped(self.error.unwrap_or_else(|| "skipped".to_string()))
        } else {
            ItemOutcome::Failed(self.error.unwrap_or_else(|| "unknown".to_string()))
        };
        CrawlItem {
            url: self.url,
            final_url: self.final_url,
            status: self.status,
            size: self.size,
            url_type: self.url_type,
            outcome,
            is_retry_recovery: self.is_retry_recovery,
        }
    }
}

pub async fn run_crawl<F>(
    config: CrawlConfig,
    cancel: Arc<AtomicBool>,
    mut on_event: F,
) -> Result<CrawlSummary>
where
    F: FnMut(CrawlEvent),
{
    let initial_url = normalize_url(&config.url)?;
    let initial_parsed = url::Url::parse(&initial_url)?;

    let out_dir = config
        .output
        .canonicalize()
        .unwrap_or_else(|_| config.output.clone());
    // Initialize HTTP client with connection pooling, compression, and timeouts
    let client = reqwest::Client::builder()
        .user_agent("scrippiscrappa/0.1.0")
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .gzip(true)
        .brotli(true)
        .deflate(true)
        .build()?;

    // Separate client routing .onion requests through the Tor SOCKS proxy.
    // Tor circuits are slow, so this client gets a longer timeout.
    let onion_client = reqwest::Client::builder()
        .user_agent("scrippiscrappa/0.1.0")
        .proxy(reqwest::Proxy::all(&config.tor_proxy).context("invalid --tor-proxy")?)
        .connect_timeout(Duration::from_secs(30))
        .timeout(Duration::from_secs(120))
        .redirect(reqwest::redirect::Policy::none())
        .gzip(true)
        .brotli(true)
        .deflate(true)
        .build()?;

    on_event(CrawlEvent::Phase(CrawlPhase::Canonicalizing));
    let parsed = tokio::select! {
        parsed = resolve_canonical_start_url(&initial_parsed, &client, &onion_client) => parsed,
        _ = wait_for_cancel(&cancel) => initial_parsed.clone(),
    };
    let start_url = parsed.to_string();
    let domain = parsed.host_str().context("no host")?.to_string();
    let domain_match = DomainMatch::new(&domain, config.subdomains.as_deref());

    let subdomains_label = match &domain_match {
        DomainMatch::Exact(_) => "disabled".to_string(),
        DomainMatch::AnySub(_) => "all".to_string(),
        DomainMatch::List(_, subs) if subs.is_empty() => "none".to_string(),
        DomainMatch::List(_, subs) => subs.join(","),
    };

    on_event(CrawlEvent::Started {
        start_url: start_url.clone(),
        domain: domain.clone(),
        subdomains_label: subdomains_label.clone(),
        out_dir: out_dir.clone(),
    });
    on_event(CrawlEvent::Phase(CrawlPhase::Crawling));

    let started_at = SystemTime::now();
    let robots_cache = config.ethical.then(|| Arc::new(RobotsCache::new()));
    let throttle = Arc::new(HostThrottle::new());

    // Initialize shared crawl state (visited URLs, statistics, concurrency control)
    let state = Arc::new(CrawlState {
        visited: Mutex::new(HashSet::new()),
        stats: Stats::new(),
        active_tasks: AtomicUsize::new(0),
        queued: AtomicUsize::new(0),
        speed_log: StdMutex::new(VecDeque::new()),
        failed_urls: StdMutex::new(Vec::new()),
        retry_candidates: StdMutex::new(Vec::new()),
        fs_lock: Mutex::new(()),
        record_map: config.scrapemap,
        map_files: StdMutex::new(Vec::new()),
        map_skipped: StdMutex::new(Vec::new()),
        map_failed: StdMutex::new(Vec::new()),
    });
    let status_totals: Arc<StdMutex<BTreeMap<u16, u64>>> = Arc::new(StdMutex::new(BTreeMap::new()));
    // Track which domains were successfully downloaded (for archiving)
    let successful_domains: Arc<Mutex<HashSet<String>>> = Arc::new(Mutex::new(HashSet::new()));

    // Concurrency limiter (semaphore) and channels for URL queue and results
    let sem = Arc::new(Semaphore::new(config.connections.max(1)));
    let (tx, mut rx) = mpsc::unbounded_channel::<(String, usize)>(); // URL + depth
    let (rtx, mut rrx) = mpsc::unbounded_channel::<DownloadResult>();
    let (ptx, mut prx) = mpsc::unbounded_channel::<TransferProgress>();

    // Add starting URL to queue
    {
        state.visited.lock().await.insert(start_url.clone());
    }
    state.queued.fetch_add(1, Ordering::Relaxed);
    tx.send((start_url.clone(), 0))?;

    if config.common {
        for common_url in common_file_urls(&parsed) {
            let mut v = state.visited.lock().await;
            if v.insert(common_url.clone()) {
                drop(v);
                enqueue(common_url, 0, config.depth, &state, &tx, config.no_limits);
            }
        }
    }

    let t0 = Instant::now();
    let mut last_progress_print = Instant::now();
    let mut workers = tokio::task::JoinSet::new();

    // Main event loop: process URL downloads concurrently with tokio::select!
    loop {
        while workers.try_join_next().is_some() {}
        if cancel.load(Ordering::Relaxed) {
            while workers.join_next().await.is_some() {}
            break;
        }
        tokio::select! {
            Some(p) = prx.recv() => {
                on_event(CrawlEvent::Transfer(p));
            }

            Some(r) = rrx.recv() => {
                on_event(CrawlEvent::Item(r.into_crawl_item()));
                on_event(CrawlEvent::Progress(progress_snapshot(&state, t0)));
            }

            url = rx.recv() => {
                match url {
                    Some((url, depth)) => {
                        if cancel.load(Ordering::Relaxed) {
                            state.queued.fetch_sub(1, Ordering::Relaxed);
                            break;
                        }
                        // Acquire semaphore permit to limit concurrent downloads
                        let permit = sem.clone().acquire_owned().await?;
                        state.active_tasks.fetch_add(1, Ordering::Relaxed);

                        // Clone all required data for the spawned task
                        let (
                            c,
                            oc,
                            o,
                            dm,
                            robots,
                            th,
                            s,
                            tx,
                            rtx,
                            ptx,
                            md,
                            nl,
                            successful_domains,
                            status_totals,
                            retries,
                            rate_limit_404,
                            cancel_flag,
                        ) = (
                            client.clone(),
                            onion_client.clone(),
                            out_dir.join(&domain),
                            domain_match.clone(),
                            robots_cache.clone(),
                            throttle.clone(),
                            state.clone(),
                            tx.clone(),
                            rtx.clone(),
                            ptx.clone(),
                            config.depth,
                            config.no_limits,
                            successful_domains.clone(),
                            status_totals.clone(),
                            config.retries,
                            config.rate_limit_404,
                            cancel.clone(),
                        );

                        // Spawn async worker to download URL and process results
                        workers.spawn(async move {
                            let _permit = permit; // Release permit when task completes

                            if cancel_flag.load(Ordering::Relaxed) {
                                s.queued.fetch_sub(1, Ordering::Relaxed);
                                s.active_tasks.fetch_sub(1, Ordering::Relaxed);
                                return;
                            }

                            let fetch_result = tokio::select! {
                                result = fetch_with_retries(
                                    &c,
                                    &oc,
                                    &url,
                                    &dm,
                                    robots.as_deref(),
                                    &th,
                                    retries,
                                    rate_limit_404,
                                    Some(&ptx),
                                ) => Some(result),
                                _ = wait_for_cancel(&cancel_flag) => None,
                            };
                            let Some(fetch_result) = fetch_result else {
                                s.queued.fetch_sub(1, Ordering::Relaxed);
                                s.active_tasks.fetch_sub(1, Ordering::Relaxed);
                                return;
                            };

                            match fetch_result {
                                FetchResult::OutOfScopeRedirect { status, target } => {
                                    let target_str = target.to_string();
                                    let _ = rtx.send(DownloadResult {
                                        url: url.clone(),
                                        final_url: Some(target_str.clone()),
                                        size: 0,
                                        success: false,
                                        error: Some(format!(
                                            "redirected out of scope → {}",
                                            target_str
                                        )),
                                        status: Some(status.as_u16()),
                                        skipped: true,
                                        url_type: classify_url("", &url),
                                        is_retry_recovery: false,
                                    });
                                    s.stats.skipped.fetch_add(1, Ordering::Relaxed);
                                    if s.record_map {
                                        s.map_skipped.lock().unwrap().push(ScrapeSkippedEntry {
                                            url: url.clone(),
                                            reason: "out_of_scope_redirect".to_string(),
                                            status: Some(status.as_u16()),
                                            target: Some(target_str),
                                        });
                                    }
                                }
                                FetchResult::DisallowedByRobots { url: blocked } => {
                                    let blocked_str = blocked.to_string();
                                    let _ = rtx.send(DownloadResult {
                                        url: url.clone(),
                                        final_url: None,
                                        size: 0,
                                        success: false,
                                        error: Some("disallowed by robots.txt".to_string()),
                                        status: None,
                                        skipped: true,
                                        url_type: classify_url("", &url),
                                        is_retry_recovery: false,
                                    });
                                    s.stats.skipped.fetch_add(1, Ordering::Relaxed);
                                    if s.record_map {
                                        s.map_skipped.lock().unwrap().push(ScrapeSkippedEntry {
                                            url: url.clone(),
                                            reason: "robots_txt".to_string(),
                                            status: None,
                                            target: (blocked_str != url).then_some(blocked_str),
                                        });
                                    }
                                }
                                FetchResult::Downloaded(d) => {
                                    let Downloaded {
                                        body,
                                        content_type: ct,
                                        status,
                                        final_url,
                                        ..
                                    } = d;
                                    let sz = body.len();
                                    let final_url_string = final_url.to_string();
                                    {
                                        let mut v = s.visited.lock().await;
                                        v.insert(final_url_string.clone());
                                    }
                                    let same = dm.matches(final_url.host_str());
                                    let fp = url_to_filepath(&final_url);
                                    let ut = classify_url(&ct, final_url.as_str());

                                    match save_file_resolved(&o, &fp, &body, &s).await {
                                        Err(e) => {
                                            let err_str = format!("{}", e);
                                            let _ = rtx.send(DownloadResult {
                                                url: url.clone(),
                                                final_url: Some(final_url_string),
                                                size: 0,
                                                success: false,
                                                error: Some(err_str.clone()),
                                                status: Some(status.as_u16()),
                                                skipped: false,
                                                url_type: ut,
                                                is_retry_recovery: false,
                                            });
                                            s.stats.failed.fetch_add(1, Ordering::Relaxed);
                                            {
                                                let mut failed = s.failed_urls.lock().unwrap();
                                                failed.push(url.clone());
                                            }
                                            if s.record_map {
                                                s.map_failed.lock().unwrap().push(
                                                    ScrapeFailedEntry {
                                                        url: url.clone(),
                                                        error: err_str,
                                                        status: Some(status.as_u16()),
                                                    },
                                                );
                                            }
                                        }
                                        Ok(saved_rel) => {
                                            if let Some(host) = final_url.host_str() {
                                                successful_domains
                                                    .lock()
                                                    .await
                                                    .insert(host.to_string());
                                            }
                                            {
                                                let mut log = s.speed_log.lock().unwrap();
                                                log.push_back((Instant::now(), sz as u64));
                                            }
                                            {
                                                let mut sc = status_totals.lock().unwrap();
                                                *sc.entry(status.as_u16()).or_insert(0) += 1;
                                            }
                                            if s.record_map {
                                                let rel_path =
                                                    saved_rel.to_string_lossy().replace('\\', "/");
                                                s.map_files.lock().unwrap().push(ScrapeFileEntry {
                                                    url: url.clone(),
                                                    final_url: final_url_string.clone(),
                                                    path: rel_path,
                                                    status: status.as_u16(),
                                                    content_type: ct.clone(),
                                                    kind: ut.as_str().to_string(),
                                                    size: sz as u64,
                                                    sha256: sha256_hex(&body),
                                                    depth,
                                                    redirected: final_url_string != url,
                                                });
                                            }
                                            let _ = rtx.send(DownloadResult {
                                                url: url.clone(),
                                                final_url: Some(final_url_string),
                                                size: sz as u64,
                                                success: true,
                                                error: None,
                                                status: Some(status.as_u16()),
                                                skipped: false,
                                                url_type: ut,
                                                is_retry_recovery: false,
                                            });
                                            s.stats.downloaded.fetch_add(1, Ordering::Relaxed);
                                            s.stats.bytes.fetch_add(sz as u64, Ordering::Relaxed);
                                        }
                                    }

                                    let extractable =
                                        same && status.is_success() && !cancel_flag.load(Ordering::Relaxed);
                                    let ct_lower = ct.to_ascii_lowercase();
                                    if extractable && ct_lower.contains("text/html") {
                                        if let Ok(h) = std::str::from_utf8(&body) {
                                            for link in extract_links(h, &final_url, &dm) {
                                                if !is_sane_url(&link, nl) {
                                                    continue;
                                                }
                                                let mut v = s.visited.lock().await;
                                                if v.insert(link.clone()) {
                                                    drop(v);
                                                    enqueue(link, depth + 1, md, &s, &tx, nl);
                                                }
                                            }
                                        }
                                    }

                                    if extractable && ct_lower.contains("text/css") {
                                        if let Ok(css) = std::str::from_utf8(&body) {
                                            for href in extract_css_urls(css) {
                                                if let Some(r) = resolve_url(&final_url, &href) {
                                                    if dm.matches(r.host_str()) {
                                                        let rs = r.to_string();
                                                        if !is_sane_url(&rs, nl) {
                                                            continue;
                                                        }
                                                        let mut v = s.visited.lock().await;
                                                        if v.insert(rs.clone()) {
                                                            drop(v);
                                                            enqueue(rs, depth + 1, md, &s, &tx, nl);
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }

                                    if extractable
                                        && final_url.path().eq_ignore_ascii_case("/robots.txt")
                                    {
                                        if let Ok(robots) = std::str::from_utf8(&body) {
                                            for link in extract_robots_urls(robots, &final_url, &dm)
                                            {
                                                if !is_sane_url(&link, nl) {
                                                    continue;
                                                }
                                                let mut v = s.visited.lock().await;
                                                if v.insert(link.clone()) {
                                                    drop(v);
                                                    enqueue(link, depth + 1, md, &s, &tx, nl);
                                                }
                                            }
                                        }
                                    }

                                    if extractable
                                        && (ct_lower.contains("xml")
                                            || final_url
                                                .path()
                                                .to_ascii_lowercase()
                                                .ends_with(".xml"))
                                    {
                                        if let Ok(xml) = std::str::from_utf8(&body) {
                                            for link in extract_sitemap_urls(xml, &final_url, &dm) {
                                                if !is_sane_url(&link, nl) {
                                                    continue;
                                                }
                                                let mut v = s.visited.lock().await;
                                                if v.insert(link.clone()) {
                                                    drop(v);
                                                    enqueue(link, depth + 1, md, &s, &tx, nl);
                                                }
                                            }
                                        }
                                    }
                                }
                                FetchResult::Failed { error, retryable } => {
                                    let _ = rtx.send(DownloadResult {
                                        url: url.clone(),
                                        final_url: None,
                                        size: 0,
                                        success: false,
                                        error: Some(error.clone()),
                                        status: None,
                                        skipped: false,
                                        url_type: classify_url("", &url),
                                        is_retry_recovery: false,
                                    });
                                    s.stats.failed.fetch_add(1, Ordering::Relaxed);
                                    {
                                        let mut failed = s.failed_urls.lock().unwrap();
                                        failed.push(url.clone());
                                    }
                                    if retryable {
                                        s.retry_candidates
                                            .lock()
                                            .unwrap()
                                            .push((url.clone(), depth));
                                    }
                                    if s.record_map {
                                        s.map_failed.lock().unwrap().push(ScrapeFailedEntry {
                                            url: url.clone(),
                                            error,
                                            status: None,
                                        });
                                    }
                                }
                            }
                            s.queued.fetch_sub(1, Ordering::Relaxed);
                            s.active_tasks.fetch_sub(1, Ordering::Relaxed);
                        });
                    }
                    None => {
                        while let Ok(r) = rrx.try_recv() {
                            on_event(CrawlEvent::Item(r.into_crawl_item()));
                            on_event(CrawlEvent::Progress(progress_snapshot(&state, t0)));
                        }
                        if state.queued.load(Ordering::Relaxed) == 0
                            && state.active_tasks.load(Ordering::Relaxed) == 0
                        {
                            break;
                        }
                    }
                }
            }

            _ = tokio::time::sleep(Duration::from_millis(100)) => {
                while let Ok(r) = rrx.try_recv() {
                    on_event(CrawlEvent::Item(r.into_crawl_item()));
                    on_event(CrawlEvent::Progress(progress_snapshot(&state, t0)));
                }
                if last_progress_print.elapsed().as_millis() >= 250 {
                    on_event(CrawlEvent::Progress(progress_snapshot(&state, t0)));
                    last_progress_print = Instant::now();
                }
                if state.queued.load(Ordering::Relaxed) == 0
                    && state.active_tasks.load(Ordering::Relaxed) == 0
                {
                    break;
                }
            }
        }
    }

    while let Ok(r) = rrx.try_recv() {
        on_event(CrawlEvent::Item(r.into_crawl_item()));
        on_event(CrawlEvent::Progress(progress_snapshot(&state, t0)));
    }

    // Low-concurrency second-pass retry wave for transient transport failures
    let retry_wave: Vec<(String, usize)> = {
        let mut guard = state.retry_candidates.lock().unwrap();
        std::mem::take(&mut *guard)
    };
    if !cancel.load(Ordering::Relaxed) && !retry_wave.is_empty() && config.retries > 1 {
        on_event(CrawlEvent::Phase(CrawlPhase::Retrying(retry_wave.len())));
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(1)) => {}
            _ = wait_for_cancel(&cancel) => {}
        }
        let retry_sem = Arc::new(Semaphore::new(config.connections.clamp(1, 2)));
        let mut handles = Vec::with_capacity(retry_wave.len());
        let site_out = out_dir.join(&domain);
        for (url, depth) in retry_wave {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let permit = retry_sem.clone().acquire_owned().await?;
            let (
                c,
                oc,
                o,
                dm,
                robots,
                th,
                s,
                rtx,
                ptx,
                successful_domains,
                status_totals,
                rate_limit_404,
                cancel_flag,
            ) = (
                client.clone(),
                onion_client.clone(),
                site_out.clone(),
                domain_match.clone(),
                robots_cache.clone(),
                throttle.clone(),
                state.clone(),
                rtx.clone(),
                ptx.clone(),
                successful_domains.clone(),
                status_totals.clone(),
                config.rate_limit_404,
                cancel.clone(),
            );
            handles.push(tokio::spawn(async move {
                let _permit = permit;
                let fetch_result = tokio::select! {
                    result = fetch_with_retries(&c, &oc, &url, &dm, robots.as_deref(), &th, 2, rate_limit_404, Some(&ptx)) => Some(result),
                    _ = wait_for_cancel(&cancel_flag) => None,
                };
                if let Some(FetchResult::Downloaded(d)) = fetch_result {
                    let Downloaded {
                        body,
                        content_type: ct,
                        status,
                        final_url,
                        ..
                    } = d;
                    let sz = body.len();
                    let final_url_string = final_url.to_string();
                    let fp = url_to_filepath(&final_url);
                    let ut = classify_url(&ct, final_url.as_str());
                    if let Ok(saved_rel) = save_file_resolved(&o, &fp, &body, &s).await {
                        if let Some(host) = final_url.host_str() {
                            successful_domains.lock().await.insert(host.to_string());
                        }
                        {
                            let mut sc = status_totals.lock().unwrap();
                            *sc.entry(status.as_u16()).or_insert(0) += 1;
                        }
                        s.stats.failed.fetch_sub(1, Ordering::Relaxed);
                        s.stats.downloaded.fetch_add(1, Ordering::Relaxed);
                        s.stats.bytes.fetch_add(sz as u64, Ordering::Relaxed);
                        {
                            let mut failed = s.failed_urls.lock().unwrap();
                            if let Some(pos) = failed.iter().position(|u| u == &url) {
                                failed.remove(pos);
                            }
                        }
                        if s.record_map {
                            {
                                let mut mf = s.map_failed.lock().unwrap();
                                if let Some(pos) = mf.iter().position(|e| e.url == url) {
                                    mf.remove(pos);
                                }
                            }
                            let rel_path = saved_rel.to_string_lossy().replace('\\', "/");
                            s.map_files.lock().unwrap().push(ScrapeFileEntry {
                                url: url.clone(),
                                final_url: final_url_string.clone(),
                                path: rel_path,
                                status: status.as_u16(),
                                content_type: ct,
                                kind: ut.as_str().to_string(),
                                size: sz as u64,
                                sha256: sha256_hex(&body),
                                depth,
                                redirected: final_url_string != url,
                            });
                        }
                        let _ = rtx.send(DownloadResult {
                            url,
                            final_url: Some(final_url_string),
                            size: sz as u64,
                            success: true,
                            error: None,
                            status: Some(status.as_u16()),
                            skipped: false,
                            url_type: ut,
                            is_retry_recovery: true,
                        });
                    }
                }
            }));
        }
        for h in handles {
            let _ = h.await;
        }
        while let Ok(r) = rrx.try_recv() {
            on_event(CrawlEvent::Item(r.into_crawl_item()));
            on_event(CrawlEvent::Progress(progress_snapshot(&state, t0)));
        }
    }

    on_event(CrawlEvent::Progress(progress_snapshot(&state, t0)));

    let el = t0.elapsed();
    let dl = state.stats.downloaded.load(Ordering::Relaxed);
    let fl = state.stats.failed.load(Ordering::Relaxed);
    let bt = state.stats.bytes.load(Ordering::Relaxed);
    let sk = state.stats.skipped.load(Ordering::Relaxed);
    let failed_urls = {
        let mut f = state.failed_urls.lock().unwrap();
        std::mem::take(&mut *f)
    };
    let final_status_counts = status_totals.lock().unwrap().clone();

    let mut scrapemap_path = None;
    let mut manifest_hash = None;
    let mut tree_hash = None;

    if config.scrapemap {
        on_event(CrawlEvent::Phase(CrawlPhase::WritingMap));
        let finished_at = SystemTime::now();
        let mut files = {
            let mut guard = state.map_files.lock().unwrap();
            std::mem::take(&mut *guard)
        };
        files.sort_by(|a, b| a.path.cmp(&b.path).then_with(|| a.url.cmp(&b.url)));

        let mut skipped = {
            let mut guard = state.map_skipped.lock().unwrap();
            std::mem::take(&mut *guard)
        };
        skipped.sort_by(|a, b| a.url.cmp(&b.url).then_with(|| a.reason.cmp(&b.reason)));

        let mut failed_entries = {
            let mut guard = state.map_failed.lock().unwrap();
            std::mem::take(&mut *guard)
        };
        failed_entries.sort_by(|a, b| a.url.cmp(&b.url).then_with(|| a.error.cmp(&b.error)));

        let mut status_counts: BTreeMap<String, u64> = BTreeMap::new();
        for f in &files {
            *status_counts.entry(f.status.to_string()).or_insert(0) += 1;
        }

        let mut crawled_domains: Vec<String> =
            successful_domains.lock().await.iter().cloned().collect();
        crawled_domains.sort();

        let (integrity, tree) = build_integrity_and_tree(&domain, &files);
        manifest_hash = Some(integrity.manifest_hash.clone());
        tree_hash = Some(integrity.tree_hash.clone());

        let scrapemap = ScrapeMap {
            schema_version: 1,
            tool: ScrapeMapTool {
                name: env!("CARGO_PKG_NAME").to_string(),
                version: env!("CARGO_PKG_VERSION").to_string(),
            },
            scrape: ScrapeMeta {
                start_url: start_url.clone(),
                domain: domain.clone(),
                started_at: format_utc_iso8601(started_at),
                finished_at: format_utc_iso8601(finished_at),
                duration_ms: el.as_millis() as u64,
                options: ScrapeOptions {
                    connections: config.connections,
                    depth: config.depth,
                    subdomains: subdomains_label,
                    no_limits: config.no_limits,
                    common: config.common,
                    ethical: config.ethical,
                },
            },
            summary: ScrapeSummary {
                downloaded: dl,
                failed: fl,
                skipped: sk,
                total_bytes: bt,
                status_counts,
                domains: crawled_domains,
            },
            integrity,
            files,
            skipped,
            failed: failed_entries,
            tree,
        };

        let map_path = out_dir.join(&domain).join("scrapemap.json");
        let json = serde_json::to_vec_pretty(&scrapemap)?;
        save_file(&map_path, &json).await?;
        on_event(CrawlEvent::MapWritten {
            path: map_path.clone(),
            size: json.len(),
            manifest_hash: manifest_hash.clone().unwrap_or_default(),
            tree_hash: tree_hash.clone().unwrap_or_default(),
        });
        scrapemap_path = Some(map_path);
    }

    if !cancel.load(Ordering::Relaxed) && (config.archive_7z || config.archive_zip) {
        on_event(CrawlEvent::Phase(CrawlPhase::Archiving));
        let mut domains: Vec<PathBuf> = {
            let successful_domains = successful_domains.lock().await;
            if successful_domains.is_empty() {
                Vec::new()
            } else {
                vec![out_dir.join(&domain)]
            }
        };
        domains.sort();
        if !domains.is_empty() {
            if config.archive_7z {
                let archive_name = format!("{}.7z", domain);
                let archive_path = out_dir.join(&archive_name);
                let mut cmd = std::process::Command::new("7z");
                cmd.args(["a", "-y"]).arg(&archive_path);
                for d in &domains {
                    cmd.arg(d);
                }
                cmd.stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null());
                #[cfg(windows)]
                {
                    // CREATE_NO_WINDOW: the desktop app is a GUI-subsystem binary,
                    // so without this Windows spawns a visible console for 7z.exe
                    use std::os::windows::process::CommandExt;
                    cmd.creation_flags(0x08000000);
                }
                let res = match cmd.status() {
                    Ok(s) if s.success() => Ok(std::fs::metadata(&archive_path)
                        .map(|m| m.len())
                        .unwrap_or(0)),
                    Ok(s) => Err(format!("exit code {}", s)),
                    Err(e) => Err(e.to_string()),
                };
                on_event(CrawlEvent::ArchiveFinished {
                    kind: "7z",
                    archive_name,
                    result: res,
                });
            }

            if config.archive_zip {
                let archive_name = format!("{}.zip", domain);
                let archive_path = out_dir.join(&archive_name);
                let res = match create_zip(&domains, &out_dir, &archive_path) {
                    Ok(()) => Ok(std::fs::metadata(&archive_path)
                        .map(|m| m.len())
                        .unwrap_or(0)),
                    Err(e) => Err(e.to_string()),
                };
                on_event(CrawlEvent::ArchiveFinished {
                    kind: "zip",
                    archive_name,
                    result: res,
                });
            }
        }
    }

    Ok(CrawlSummary {
        start_url,
        domain: domain.clone(),
        output_dir: out_dir.join(&domain),
        elapsed_secs: el.as_secs_f64(),
        downloaded: dl,
        failed: fl,
        skipped: sk,
        bytes: bt,
        status_counts: final_status_counts,
        failed_urls,
        scrapemap_path,
        manifest_hash,
        tree_hash,
        cancelled: cancel.load(Ordering::Relaxed),
    })
}

// Serialize a crawl event as one NDJSON object for `--json` machine mode.
fn crawl_event_json(event: &CrawlEvent) -> serde_json::Value {
    use serde_json::json;
    match event {
        CrawlEvent::Phase(phase) => {
            let (name, retry_count) = match phase {
                CrawlPhase::Canonicalizing => ("canonicalizing", None),
                CrawlPhase::Crawling => ("crawling", None),
                CrawlPhase::Retrying(n) => ("retrying", Some(*n)),
                CrawlPhase::WritingMap => ("writing_map", None),
                CrawlPhase::Archiving => ("archiving", None),
            };
            json!({"type": "phase", "phase": name, "retry_count": retry_count})
        }
        CrawlEvent::Transfer(t) => json!({
            "type": "transfer",
            "url": t.url,
            "received": t.received,
            "total": t.total,
            "finished": t.finished,
        }),
        CrawlEvent::Started {
            start_url,
            domain,
            subdomains_label,
            out_dir,
        } => json!({
            "type": "started",
            "start_url": start_url,
            "domain": domain,
            "subdomains_label": subdomains_label,
            "out_dir": out_dir,
        }),
        CrawlEvent::Item(item) => {
            let (outcome, reason) = match &item.outcome {
                ItemOutcome::Downloaded => ("downloaded", None),
                ItemOutcome::Skipped(r) => ("skipped", Some(r.clone())),
                ItemOutcome::Failed(r) => ("failed", Some(r.clone())),
            };
            json!({
                "type": "item",
                "url": item.url,
                "final_url": item.final_url,
                "status": item.status,
                "size": item.size,
                "url_type": item.url_type.as_str(),
                "outcome": outcome,
                "reason": reason,
                "is_retry_recovery": item.is_retry_recovery,
            })
        }
        CrawlEvent::Progress(p) => json!({
            "type": "progress",
            "downloaded": p.downloaded,
            "queued": p.queued,
            "active": p.active,
            "failed": p.failed,
            "skipped": p.skipped,
            "bytes": p.bytes,
            "elapsed_secs": p.elapsed_secs,
            "files_per_sec": p.files_per_sec,
            "bytes_per_sec": p.bytes_per_sec,
        }),
        CrawlEvent::MapWritten {
            path,
            size,
            manifest_hash,
            tree_hash,
        } => json!({
            "type": "map_written",
            "path": path,
            "size": size,
            "manifest_hash": manifest_hash,
            "tree_hash": tree_hash,
        }),
        CrawlEvent::ArchiveFinished {
            kind,
            archive_name,
            result,
        } => match result {
            Ok(size) => json!({
                "type": "archive",
                "kind": kind,
                "archive_name": archive_name,
                "ok": true,
                "size": size,
            }),
            Err(e) => json!({
                "type": "archive",
                "kind": kind,
                "archive_name": archive_name,
                "ok": false,
                "error": e,
            }),
        },
    }
}

fn summary_json(summary: &CrawlSummary) -> serde_json::Value {
    serde_json::json!({
        "type": "finished",
        "start_url": summary.start_url,
        "domain": summary.domain,
        "output_dir": summary.output_dir,
        "elapsed_secs": summary.elapsed_secs,
        "downloaded": summary.downloaded,
        "failed": summary.failed,
        "skipped": summary.skipped,
        "bytes": summary.bytes,
        "status_counts": summary.status_counts,
        "failed_urls": summary.failed_urls,
        "scrapemap_path": summary.scrapemap_path,
        "manifest_hash": summary.manifest_hash,
        "tree_hash": summary.tree_hash,
        "cancelled": summary.cancelled,
    })
}

// Machine-readable mode (`--json`): NDJSON events on stdout, nothing on stderr
// except fatal errors. Any stdin line or stdin EOF triggers graceful cancel,
// which doubles as a dead man's switch if the host process exits.
async fn run_cli_json(config: CrawlConfig) -> Result<()> {
    use std::io::{BufRead, Write};

    let cancel = Arc::new(AtomicBool::new(false));
    let stdin_cancel = cancel.clone();
    std::thread::spawn(move || {
        let stdin = std::io::stdin();
        let mut lines = stdin.lock().lines();
        // Any input line cancels; EOF (None) means the host went away — cancel too.
        let _ = lines.next();
        stdin_cancel.store(true, Ordering::Relaxed);
    });

    let stdout = std::io::stdout();
    let emit = |value: serde_json::Value| {
        let mut out = stdout.lock();
        let _ = writeln!(out, "{value}");
        let _ = out.flush();
    };

    let summary = run_crawl(config, cancel, |event| emit(crawl_event_json(&event))).await?;
    emit(summary_json(&summary));
    Ok(())
}

pub async fn run_cli() -> Result<()> {
    let args = Args::parse();
    if args.json {
        let config = CrawlConfig {
            url: args.url,
            connections: args.connections,
            depth: args.depth,
            output: args.output.clone(),
            no_limits: args.no_limits,
            archive_7z: args.archive_7z,
            archive_zip: args.archive_zip,
            retries: args.retries,
            subdomains: args.subdomains,
            tor_proxy: args.tor_proxy.clone(),
            common: args.common,
            ethical: args.ethical,
            scrapemap: args.scrapemap,
            rate_limit_404: args.rate_limit_404,
        };
        return run_cli_json(config).await;
    }
    let config = CrawlConfig {
        url: args.url,
        connections: args.connections,
        depth: args.depth,
        output: args.output.clone(),
        no_limits: args.no_limits,
        archive_7z: args.archive_7z,
        archive_zip: args.archive_zip,
        retries: args.retries,
        subdomains: args.subdomains,
        tor_proxy: args.tor_proxy.clone(),
        common: args.common,
        ethical: args.ethical,
        scrapemap: args.scrapemap,
        rate_limit_404: args.rate_limit_404,
    };

    let mut latest_progress = ProgressSnapshot::default();
    let mut pending_item: Option<CrawlItem> = None;
    let cancel = Arc::new(AtomicBool::new(false));
    let summary = run_crawl(config.clone(), cancel, |event| match event {
        CrawlEvent::Started {
            start_url,
            domain,
            subdomains_label,
            ..
        } => {
            eprintln!("{}{}scrippiscrappa{}", BOLD, CYAN, RESET);
            eprintln!("  {}url:{}    {}", DIM, RESET, start_url);
            eprintln!("  {}host:{}   {}", DIM, RESET, domain);
            eprintln!("  {}subs:{}   {}", DIM, RESET, subdomains_label);
            eprintln!("  {}conn:{}   {}", DIM, RESET, config.connections);
            eprintln!(
                "  {}depth:{}  {}",
                DIM,
                RESET,
                if config.depth == 0 {
                    "unlimited".into()
                } else {
                    config.depth.to_string()
                }
            );
            eprintln!("  {}out:{}    {}", DIM, RESET, config.output.display());
            eprintln!("  {}tor:{}    {} (.onion)", DIM, RESET, config.tor_proxy);
            if config.common {
                eprintln!("  {}common:{} enabled", DIM, RESET);
            }
            if config.ethical {
                eprintln!("  {}ethical:{} enabled (robots.txt)", DIM, RESET);
            }
            if config.scrapemap {
                eprintln!("  {}map:{}    scrapemap.json", DIM, RESET);
            }
            if config.rate_limit_404 {
                eprintln!("  {}404s:{}  treated as rate limits", DIM, RESET);
            }
            eprintln!();
        }
        CrawlEvent::Transfer(_) => {}
        CrawlEvent::Phase(CrawlPhase::Retrying(n)) => {
            eprintln!(
                "\n  {}retrying{} {} failed URL(s) at low concurrency...",
                YELLOW, RESET, n
            );
        }
        CrawlEvent::Phase(_) => {}
        CrawlEvent::Item(item) => {
            pending_item = Some(item);
        }
        CrawlEvent::Progress(p) => {
            latest_progress = p;
            if let Some(item) = pending_item.take() {
                print_item_with_stats(&item, p);
            } else {
                print_progress_snapshot(p);
            }
        }
        CrawlEvent::MapWritten { path, size, .. } => {
            eprintln!(
                "  {}map{} → {}{}{} ({})",
                BOLD,
                RESET,
                DIM,
                path.display(),
                RESET,
                fmt_size(size)
            );
        }
        CrawlEvent::ArchiveFinished {
            kind,
            archive_name,
            result,
        } => {
            eprint!(
                "  {}{}{} → {}{}{} ... ",
                BOLD, kind, RESET, DIM, archive_name, RESET
            );
            match result {
                Ok(size) => eprintln!("{}done{} ({})", GREEN, RESET, fmt_size(size as usize)),
                Err(e) => eprintln!("{}failed{} ({})", RED, RESET, e),
            }
        }
    })
    .await?;

    print_progress_snapshot(latest_progress);
    eprintln!();
    eprintln!();
    eprintln!(
        "{}done{} in {}{:.1}s{}",
        BOLD, RESET, DIM, summary.elapsed_secs, RESET
    );
    eprintln!("  {}{}{} downloaded", GREEN, summary.downloaded, RESET);
    if summary.failed > 0 {
        eprintln!("  {}{}{} failed", RED, summary.failed, RESET);
    }
    if summary.skipped > 0 {
        eprintln!(
            "  {}{}{} skipped (loop/bad url)",
            DIM, summary.skipped, RESET
        );
    }
    eprintln!(
        "  {}{:.2} MB{} total",
        BOLD,
        summary.bytes as f64 / 1048576.0,
        RESET
    );

    if !summary.failed_urls.is_empty() {
        eprintln!();
        eprintln!(
            "{}{}Failed URLs ({}):{}",
            RED,
            BOLD,
            summary.failed_urls.len(),
            RESET
        );
        for url in &summary.failed_urls {
            eprintln!("  {}", url);
        }
    }

    Ok(())
}

#[cfg(test)]
mod cli_hygiene_tests {
    use super::*;
    use clap::Parser;

    fn parse(argv: &[&str]) -> Args {
        Args::try_parse_from(argv).expect("arguments should parse")
    }

    #[test]
    fn parses_cli_without_subdomains() {
        let args = parse(&["scrippiscrappa", "example.com"]);

        assert_eq!(args.url, "example.com");
        assert_eq!(args.subdomains, None);
    }

    #[test]
    fn bare_subdomains_flag_does_not_consume_url() {
        let cases: &[&[&str]] = &[
            &["scrippiscrappa", "example.com", "-s"],
            &["scrippiscrappa", "-s", "example.com"],
            &["scrippiscrappa", "--subdomains", "example.com"],
        ];

        for argv in cases {
            let args = parse(argv);
            assert_eq!(args.url, "example.com");
            assert_eq!(args.subdomains.as_deref(), Some("*"));
        }
    }

    #[test]
    fn subdomain_lists_require_equals() {
        let cases: &[(&[&str], &str)] = &[
            (
                &["scrippiscrappa", "-s=www,blog", "example.com"],
                "www,blog",
            ),
            (
                &["scrippiscrappa", "--subdomains=www,blog", "example.com"],
                "www,blog",
            ),
            (&["scrippiscrappa", "-s=*", "example.com"], "*"),
        ];

        for (argv, expected) in cases {
            let args = parse(argv);
            assert_eq!(args.url, "example.com");
            assert_eq!(args.subdomains.as_deref(), Some(*expected));
        }
    }

    #[test]
    fn exact_domain_match_is_case_insensitive_and_strict() {
        let dm = DomainMatch::new("ExAmPlE.CoM", None);

        assert!(dm.matches(Some("example.com")));
        assert!(dm.matches(Some("EXAMPLE.COM")));
        assert!(!dm.matches(Some("www.example.com")));
        assert!(!dm.matches(Some("notexample.com")));
        assert!(!dm.matches(Some("")));
        assert!(!dm.matches(None));
    }

    #[test]
    fn any_subdomain_match_is_case_insensitive_and_strict() {
        let dm = DomainMatch::new("ExAmPlE.CoM", Some("*"));

        assert!(dm.matches(Some("example.com")));
        assert!(dm.matches(Some("www.example.com")));
        assert!(dm.matches(Some("Deep.WWW.Example.COM")));
        assert!(!dm.matches(Some("notexample.com")));
        assert!(!dm.matches(Some("example.com.evil.test")));
        assert!(!dm.matches(None));
    }

    #[test]
    fn subdomain_list_match_is_case_insensitive_and_ignores_empty_entries() {
        let dm = DomainMatch::new("ExAmPlE.CoM", Some("WWW, blog,,docs"));

        assert!(dm.matches(Some("example.com")));
        assert!(dm.matches(Some("www.example.com")));
        assert!(dm.matches(Some("BLOG.EXAMPLE.COM")));
        assert!(dm.matches(Some("docs.example.com")));
        assert!(!dm.matches(Some("api.example.com")));
        assert!(!dm.matches(Some("wwwexample.com")));
        assert!(!dm.matches(Some("notexample.com")));

        let empty = DomainMatch::new("example.com", Some(""));
        assert!(empty.matches(Some("EXAMPLE.COM")));
        assert!(!empty.matches(Some("www.example.com")));
    }

    #[test]
    fn parses_common_flag_and_builds_common_urls() {
        let args = parse(&["scrippiscrappa", "--common", "example.com/blog/post"]);
        assert!(args.common);
        let base = url::Url::parse("https://example.com/blog/post").unwrap();
        let urls = common_file_urls(&base);
        assert!(urls.iter().any(|u| u == "https://example.com/robots.txt"));
        assert!(urls.iter().any(|u| u == "https://example.com/sitemap.xml"));
        assert!(urls.iter().any(|u| u == "https://example.com/404.html"));
        assert!(urls
            .iter()
            .any(|u| u == "https://example.com/.well-known/security.txt"));
    }

    #[test]
    fn extracts_robots_and_sitemap_urls_in_scope() {
        let base = url::Url::parse("https://example.com/robots.txt").unwrap();
        let dm = DomainMatch::new("example.com", None);
        let robots = "User-agent: *\nSitemap: https://example.com/sitemap.xml # main\nSitemap: https://other.com/s.xml\n";
        assert_eq!(
            extract_robots_urls(robots, &base, &dm),
            vec!["https://example.com/sitemap.xml"]
        );

        let xml = r#"
<urlset>
  <url><loc>https://example.com/a?x=1&amp;y=2</loc></url>
  <url><loc><![CDATA[https://example.com/b#frag]]></loc></url>
  <url><loc>https://other.com/skip</loc></url>
</urlset>
"#;
        assert_eq!(
            extract_sitemap_urls(xml, &base, &dm),
            vec!["https://example.com/a?x=1&y=2", "https://example.com/b"]
        );
    }
}

#[cfg(test)]
mod url_path_tests {
    use super::*;

    fn filepath(url: &str) -> PathBuf {
        url_to_filepath(&url::Url::parse(url).unwrap())
    }

    fn filepath_string(url: &str) -> String {
        filepath(url).to_string_lossy().replace('\\', "/")
    }

    fn file_name_string(path: &Path) -> String {
        path.file_name().unwrap().to_string_lossy().into_owned()
    }

    #[test]
    fn fragments_are_stripped_from_normalized_and_resolved_urls() {
        assert_eq!(
            normalize_url("example.com/page#a").unwrap(),
            "https://example.com/page"
        );
        assert_eq!(
            normalize_url("https://example.com/#top").unwrap(),
            "https://example.com/"
        );

        let base = url::Url::parse("https://example.com/dir/page").unwrap();
        assert_eq!(
            resolve_url(&base, "child#section").unwrap().as_str(),
            "https://example.com/dir/child"
        );
        assert!(resolve_url(&base, "#section").is_none());
    }

    #[test]
    fn distinct_query_strings_produce_distinct_paths() {
        let same_a = filepath_string("https://example.com/same?a=1");
        let same_b = filepath_string("https://example.com/same?a=2");
        assert_eq!(same_a, "example.com/same/index_a=1.html");
        assert_eq!(same_b, "example.com/same/index_a=2.html");
        assert_ne!(same_a, same_b);

        let app_v1 = filepath_string("https://example.com/app.js?v=1");
        let app_v2 = filepath_string("https://example.com/app.js?v=2");
        assert_eq!(app_v1, "example.com/app_v=1.js");
        assert_eq!(app_v2, "example.com/app_v=2.js");
        assert_ne!(app_v1, app_v2);

        let root_p1 = filepath_string("https://example.com/?p=1");
        let root_p2 = filepath_string("https://example.com/?p=2");
        assert_eq!(root_p1, "example.com/index_p=1.html");
        assert_eq!(root_p2, "example.com/index_p=2.html");
        assert_ne!(root_p1, root_p2);
    }

    #[test]
    fn percent_encoded_names_are_decoded() {
        assert_eq!(
            filepath_string("https://example.com/My%20Folder/file%20name%20%281%29.pdf"),
            "example.com/My Folder/file name (1).pdf"
        );
        assert_eq!(
            filepath_string("https://example.com/caf%C3%A9/%C3%A9tro.pdf"),
            "example.com/café/étro.pdf"
        );
        assert_eq!(
            filepath_string("https://example.com/search?q=hello%20world"),
            "example.com/search/index_q=hello world.html"
        );
        assert!(
            filepath_string("https://example.com/file%FFname.txt").contains("file\u{fffd}name.txt")
        );
    }

    #[test]
    fn long_file_segments_are_capped_with_hashes_and_keep_extensions() {
        let stem_a = format!("{}a", "x".repeat(150));
        let stem_b = format!("{}b", "x".repeat(150));
        let url_a = format!("https://example.com/assets/{}.css", stem_a);
        let url_b = format!("https://example.com/assets/{}.css", stem_b);

        let name_a = file_name_string(&filepath(&url_a));
        let name_b = file_name_string(&filepath(&url_b));
        assert!(name_a.len() <= MAX_PATH_COMPONENT_BYTES);
        assert!(name_b.len() <= MAX_PATH_COMPONENT_BYTES);
        assert!(name_a.ends_with(".css"));
        assert!(name_b.ends_with(".css"));
        assert_ne!(name_a, name_b);
        assert_eq!(name_a, file_name_string(&filepath(&url_a)));
    }

    #[test]
    fn long_percent_encoded_directory_segments_are_decoded_capped_and_distinct() {
        let encoded_a = format!("{}a", "x%20".repeat(40));
        let encoded_b = format!("{}b", "x%20".repeat(40));
        let path_a = filepath(&format!("https://example.com/{}/", encoded_a));
        let path_b = filepath(&format!("https://example.com/{}/", encoded_b));
        let component_a = path_a
            .components()
            .nth(1)
            .unwrap()
            .as_os_str()
            .to_string_lossy()
            .into_owned();
        let component_b = path_b
            .components()
            .nth(1)
            .unwrap()
            .as_os_str()
            .to_string_lossy()
            .into_owned();

        assert!(component_a.len() <= MAX_PATH_COMPONENT_BYTES);
        assert!(!component_a.contains("%20"));
        assert_ne!(component_a, component_b);
    }

    #[test]
    fn long_queries_are_capped_on_utf8_boundaries_with_distinct_hashes() {
        let query_a = format!("q={}a", "x".repeat(100));
        let query_b = format!("q={}b", "x".repeat(100));
        let url_a = format!("https://example.com/?{}", query_a);
        let url_b = format!("https://example.com/?{}", query_b);
        let name_a = file_name_string(&filepath(&url_a));
        let name_b = file_name_string(&filepath(&url_b));

        assert!(name_a.len() <= MAX_PATH_COMPONENT_BYTES);
        assert!(name_a.starts_with("index_q="));
        assert!(name_a.ends_with(".html"));
        assert_ne!(name_a, name_b);
        assert_eq!(name_a, file_name_string(&filepath(&url_a)));

        let unicode_query = "é".repeat(40);
        let unicode_name = file_name_string(&filepath(&format!(
            "https://example.com/?q={}",
            unicode_query
        )));
        assert!(unicode_name.len() <= MAX_PATH_COMPONENT_BYTES);
        assert!(unicode_name.ends_with(".html"));
    }

    #[test]
    fn windows_illegal_trailing_dot_space_and_reserved_names_are_safe() {
        assert_eq!(
            sanitize_path_component("a:b?c*d<e>f|g\"h\u{1}\u{7f}", false),
            "a_b_c_d_e_f_g_h__"
        );
        assert_eq!(sanitize_path_component("folder  ...", false), "folder");
        assert_eq!(sanitize_path_component(".", false), "_");
        assert_eq!(sanitize_path_component("..", false), "__");
        assert_eq!(
            filepath_string("https://example.com/folder%20./file.pdf%20"),
            "example.com/folder/file.pdf"
        );
        assert_eq!(
            filepath_string("https://example.com/a%3Ab/i%5Cj.txt"),
            "example.com/a_b/i_j.txt"
        );
        assert_eq!(
            filepath_string("https://example.com/CON/nul.html"),
            "example.com/_CON/_nul.html"
        );
    }

    #[test]
    fn host_remains_first_path_component() {
        let path = filepath("https://sub.example.com/some/page");
        assert_eq!(
            path.components()
                .next()
                .unwrap()
                .as_os_str()
                .to_string_lossy(),
            "sub.example.com"
        );
        assert_eq!(
            filepath_string("https://example.com"),
            "example.com/index.html"
        );
    }
}

#[cfg(test)]
mod http_css_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
    use std::sync::Arc as StdArc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn test_clients() -> (reqwest::Client, reqwest::Client) {
        let build = || {
            reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap()
        };
        (build(), build())
    }

    fn local_domain_match() -> DomainMatch {
        DomainMatch::Exact("127.0.0.1".to_string())
    }

    fn expect_downloaded(outcome: DownloadOutcome) -> Downloaded {
        match outcome {
            DownloadOutcome::Downloaded(d) => d,
            _ => panic!("expected downloaded outcome"),
        }
    }

    async fn start_test_server() -> (String, StdArc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = StdArc::new(AtomicUsize::new(0));
        let hits_in_server = hits.clone();

        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                hits_in_server.fetch_add(1, AtomicOrdering::SeqCst);
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 1024];
                    loop {
                        let n = match socket.read(&mut chunk).await {
                            Ok(0) => return,
                            Ok(n) => n,
                            Err(_) => return,
                        };
                        buf.extend_from_slice(&chunk[..n]);
                        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                        if buf.len() > 16384 {
                            return;
                        }
                    }

                    let request = String::from_utf8_lossy(&buf);
                    let path = request.split_whitespace().nth(1).unwrap_or("/");
                    let (status, reason, content_type, body, location): (
                        u16,
                        &str,
                        &str,
                        &str,
                        Option<&str>,
                    ) = match path {
                        "/ok" => (200, "OK", "text/html", "ok-body", None),
                        "/missing" => (404, "Not Found", "text/html", "missing-body", None),
                        "/error" => (
                            500,
                            "Internal Server Error",
                            "text/html",
                            "error-body",
                            None,
                        ),
                        "/redirect301" => (
                            301,
                            "Moved Permanently",
                            "text/plain",
                            "",
                            Some("/redirect302"),
                        ),
                        "/redirect302" => (302, "Found", "text/plain", "", Some("/final")),
                        "/final" => (200, "OK", "text/html", "final-body", None),
                        "/external" => (
                            302,
                            "Found",
                            "text/plain",
                            "",
                            Some("https://other.example.com/secret"),
                        ),
                        _ => (404, "Not Found", "text/plain", "unknown", None),
                    };

                    let mut response = format!(
                        "HTTP/1.1 {} {}\r\ncontent-length: {}\r\nconnection: close\r\ncontent-type: {}\r\n",
                        status,
                        reason,
                        body.len(),
                        content_type
                    );
                    if let Some(location) = location {
                        response.push_str(&format!("location: {}\r\n", location));
                    }
                    response.push_str("\r\n");
                    response.push_str(body);
                    let _ = socket.write_all(response.as_bytes()).await;
                });
            }
        });

        (format!("http://{}", addr), hits)
    }

    async fn download(base: &str, path: &str) -> DownloadOutcome {
        let (client, onion_client) = test_clients();
        let url = format!("{}{}", base, path);
        download_url(
            &client,
            &onion_client,
            &url,
            &local_domain_match(),
            None,
            None,
            None,
        )
        .await
        .unwrap()
    }

    #[test]
    fn css_urls_are_extracted_case_insensitively() {
        let css = r#"
@import "import-double.css";
@import 'import-single.css';
@import url("import-url-double.css");
@IMPORT url('import-url-single.css');
@import url(import-url-bare.css);
.a { background-image: url(image.png); }
.b { background-image: URL('upper.png'); }
.c { background-image: Url( "mixed.png" ); }
"#;
        let urls = extract_css_urls(css);
        for expected in [
            "import-double.css",
            "import-single.css",
            "import-url-double.css",
            "import-url-single.css",
            "import-url-bare.css",
            "image.png",
            "upper.png",
            "mixed.png",
        ] {
            assert!(
                urls.iter().any(|u| u == expected),
                "missing {} in {:?}",
                expected,
                urls
            );
        }
        assert_eq!(
            urls.iter()
                .filter(|u| u.as_str() == "import-url-double.css")
                .count(),
            1
        );
    }

    #[test]
    fn meta_refresh_is_case_insensitive() {
        let base = url::Url::parse("https://example.com/start").unwrap();
        let dm = DomainMatch::Exact("example.com".to_string());
        let html = r#"
<meta http-equiv="REFRESH" content="0; URL=/next">
<meta http-equiv="Refresh" content="0; url='/quoted'">
<meta http-equiv="refresh" content="0; Url=&quot;/double&quot;">
"#;
        let links = extract_links(html, &base, &dm);
        for expected in [
            "https://example.com/next",
            "https://example.com/quoted",
            "https://example.com/double",
        ] {
            assert!(
                links.iter().any(|u| u == expected),
                "missing {} in {:?}",
                expected,
                links
            );
        }
    }

    #[tokio::test]
    async fn http_200_returns_status_and_final_url() {
        let (base, _) = start_test_server().await;
        let d = expect_downloaded(download(&base, "/ok").await);
        assert_eq!(d.status, reqwest::StatusCode::OK);
        assert_eq!(d.final_url.as_str(), format!("{}/ok", base));
        assert_eq!(d.body.as_slice(), b"ok-body");
    }

    #[tokio::test]
    async fn http_404_and_500_are_download_outcomes() {
        let (base, _) = start_test_server().await;
        for (path, status, body) in [
            ("/missing", reqwest::StatusCode::NOT_FOUND, "missing-body"),
            (
                "/error",
                reqwest::StatusCode::INTERNAL_SERVER_ERROR,
                "error-body",
            ),
        ] {
            let d = expect_downloaded(download(&base, path).await);
            assert_eq!(d.status, status);
            assert_eq!(d.body.as_slice(), body.as_bytes());
        }
    }

    #[tokio::test]
    async fn in_scope_redirects_return_final_url() {
        let (base, hits) = start_test_server().await;
        let d = expect_downloaded(download(&base, "/redirect301").await);
        assert_eq!(d.status, reqwest::StatusCode::OK);
        assert_eq!(d.final_url.as_str(), format!("{}/final", base));
        assert_eq!(d.body.as_slice(), b"final-body");
        assert_eq!(hits.load(AtomicOrdering::SeqCst), 3);
    }

    #[tokio::test]
    async fn out_of_scope_redirect_is_not_followed() {
        let (base, hits) = start_test_server().await;
        match download(&base, "/external").await {
            DownloadOutcome::OutOfScopeRedirect { status, target } => {
                assert_eq!(status, reqwest::StatusCode::FOUND);
                assert_eq!(target.as_str(), "https://other.example.com/secret");
            }
            _ => panic!("expected out-of-scope redirect"),
        }
        assert_eq!(hits.load(AtomicOrdering::SeqCst), 1);
    }
}

#[cfg(test)]
mod ethical_scrapemap_tests {
    use super::*;
    use clap::Parser;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn cli_defaults_ethical_off_and_accepts_scrapemap_and_map_alias() {
        let default_args = Args::try_parse_from(["scrippiscrappa", "example.com"]).unwrap();
        assert!(!default_args.ethical);
        assert!(!default_args.scrapemap);
        assert!(!default_args.common);

        let flagged = Args::try_parse_from([
            "scrippiscrappa",
            "--ethical",
            "--scrapemap",
            "--common",
            "example.com",
        ])
        .unwrap();
        assert!(flagged.ethical);
        assert!(flagged.scrapemap);
        assert!(flagged.common);

        let aliased = Args::try_parse_from(["scrippiscrappa", "--map", "example.com"]).unwrap();
        assert!(aliased.scrapemap);
    }

    #[test]
    fn common_paths_include_llms_files() {
        let base = url::Url::parse("https://example.com/docs/intro").unwrap();
        let urls = common_file_urls(&base);
        assert!(urls.iter().any(|u| u == "https://example.com/llms.txt"));
        assert!(urls
            .iter()
            .any(|u| u == "https://example.com/llms-full.txt"));
    }

    #[test]
    fn robots_rules_respect_precedence_wildcards_anchors_and_specific_agent() {
        let txt = r#"
User-agent: *
Disallow: /private/
Allow: /private/public.html
Disallow: /*.secret$
Disallow: /tie
Allow: /tie
"#;
        let rules = RobotsRules::parse(txt, "scrippiscrappa");
        let check = |path: &str| {
            rules.is_allowed(&url::Url::parse(&format!("https://example.com{}", path)).unwrap())
        };

        assert!(check("/"));
        assert!(check("/robots.txt"));
        assert!(!check("/private/data.json"));
        assert!(check("/private/public.html"));
        assert!(!check("/docs/file.secret"));
        assert!(check("/docs/file.secret?v=1"));
        assert!(check("/tie"));

        let specific_txt = r#"
User-agent: *
Disallow: /

User-agent: scrippiscrappa
Disallow: /blocked/
"#;
        let specific = RobotsRules::parse(specific_txt, "scrippiscrappa");
        assert!(specific.is_allowed(&url::Url::parse("https://example.com/ok").unwrap()));
        assert!(!specific.is_allowed(&url::Url::parse("https://example.com/blocked/x").unwrap()));
    }

    #[tokio::test]
    async fn ethical_mode_enforces_robots_txt_including_redirects_while_default_ignores_it() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let robots_hits = Arc::new(AtomicUsize::new(0));
        let robots_hits_srv = robots_hits.clone();

        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let robots_hits_srv = robots_hits_srv.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 1024];
                    loop {
                        let Ok(n) = socket.read(&mut chunk).await else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }
                    let req = String::from_utf8_lossy(&buf);
                    let path = req.split_whitespace().nth(1).unwrap_or("/");
                    let (status, reason, body, loc): (u16, &str, &str, Option<&str>) = match path {
                        "/robots.txt" => {
                            robots_hits_srv.fetch_add(1, Ordering::SeqCst);
                            (200, "OK", "User-agent: *\nDisallow: /secret/\n", None)
                        }
                        "/secret/page" => (200, "OK", "secret-body", None),
                        "/go-secret" => (302, "Found", "", Some("/secret/page")),
                        "/public" => (200, "OK", "public-body", None),
                        _ => (404, "Not Found", "missing", None),
                    };
                    let mut resp = format!(
                        "HTTP/1.1 {} {}\r\ncontent-length: {}\r\nconnection: close\r\ncontent-type: text/plain\r\n",
                        status,
                        reason,
                        body.len()
                    );
                    if let Some(loc) = loc {
                        resp.push_str(&format!("location: {}\r\n", loc));
                    }
                    resp.push_str("\r\n");
                    resp.push_str(body);
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });

        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        let dm = DomainMatch::Exact("127.0.0.1".to_string());
        let base = format!("http://{}", addr);

        // Default (robots = None) ignores robots.txt and downloads /secret/page
        let default_res = download_url(
            &client,
            &client,
            &format!("{}/secret/page", base),
            &dm,
            None,
            None,
            None,
        )
        .await
        .unwrap();
        assert!(matches!(default_res, DownloadOutcome::Downloaded(_)));
        assert_eq!(robots_hits.load(Ordering::SeqCst), 0);

        // --ethical enforces robots.txt, caching it across requests and redirect hops
        let cache = RobotsCache::new();
        let blocked = download_url(
            &client,
            &client,
            &format!("{}/secret/page", base),
            &dm,
            Some(&cache),
            None,
            None,
        )
        .await
        .unwrap();
        assert!(matches!(
            blocked,
            DownloadOutcome::DisallowedByRobots { .. }
        ));

        let blocked_redir = download_url(
            &client,
            &client,
            &format!("{}/go-secret", base),
            &dm,
            Some(&cache),
            None,
            None,
        )
        .await
        .unwrap();
        assert!(matches!(
            blocked_redir,
            DownloadOutcome::DisallowedByRobots { .. }
        ));

        let allowed = download_url(
            &client,
            &client,
            &format!("{}/public", base),
            &dm,
            Some(&cache),
            None,
            None,
        )
        .await
        .unwrap();
        assert!(matches!(allowed, DownloadOutcome::Downloaded(_)));
        assert_eq!(robots_hits.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn scrapemap_hashes_and_merkle_tree_detect_tampering() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(format_utc_iso8601(UNIX_EPOCH), "1970-01-01T00:00:00.000Z");

        let files = vec![
            ScrapeFileEntry {
                url: "https://example.com/".to_string(),
                final_url: "https://example.com/".to_string(),
                path: "example.com/index.html".to_string(),
                status: 200,
                content_type: "text/html".to_string(),
                kind: "html".to_string(),
                size: 5,
                sha256: sha256_hex(b"hello"),
                depth: 0,
                redirected: false,
            },
            ScrapeFileEntry {
                url: "https://example.com/assets/app.js".to_string(),
                final_url: "https://example.com/assets/app.js".to_string(),
                path: "example.com/assets/app.js".to_string(),
                status: 200,
                content_type: "application/javascript".to_string(),
                kind: "script".to_string(),
                size: 3,
                sha256: sha256_hex(b"abc"),
                depth: 1,
                redirected: false,
            },
        ];

        let (integrity_a, tree_a) = build_integrity_and_tree("example.com", &files);
        let (integrity_b, tree_b) = build_integrity_and_tree("example.com", &files);
        assert_eq!(integrity_a.file_count, 2);
        assert_eq!(integrity_a.total_bytes, 8);
        assert_eq!(integrity_a.manifest_hash, integrity_b.manifest_hash);
        assert_eq!(integrity_a.tree_hash, integrity_b.tree_hash);
        assert_eq!(integrity_a.tree_hash, tree_a.sha256);
        assert_eq!(tree_a.file_count, Some(2));
        assert_eq!(tree_a.size, 8);
        assert_eq!(tree_a.sha256, tree_b.sha256);

        let mut tampered = files.clone();
        tampered[1].sha256 = sha256_hex(b"abd");
        let (integrity_tampered, tree_tampered) =
            build_integrity_and_tree("example.com", &tampered);
        assert_ne!(integrity_a.manifest_hash, integrity_tampered.manifest_hash);
        assert_ne!(integrity_a.tree_hash, integrity_tampered.tree_hash);
        assert_ne!(tree_a.sha256, tree_tampered.sha256);
    }

    #[test]
    fn retry_helpers_www_equivalence_and_scheme_filtering() {
        assert!(is_retryable_status(reqwest::StatusCode::TOO_MANY_REQUESTS));
        assert!(is_retryable_status(
            reqwest::StatusCode::SERVICE_UNAVAILABLE
        ));
        assert!(is_retryable_status(
            reqwest::StatusCode::INTERNAL_SERVER_ERROR
        ));
        assert!(is_retryable_status(reqwest::StatusCode::BAD_GATEWAY));
        assert!(is_retryable_status(reqwest::StatusCode::GATEWAY_TIMEOUT));
        assert!(!is_retryable_status(reqwest::StatusCode::NOT_FOUND));
        assert!(!is_retryable_status(reqwest::StatusCode::FORBIDDEN));
        assert!(!is_retryable_status(reqwest::StatusCode::OK));

        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(reqwest::header::RETRY_AFTER, "2".parse().unwrap());
        assert_eq!(parse_retry_after(&headers), Some(Duration::from_secs(2)));
        headers.insert(reqwest::header::RETRY_AFTER, "9999".parse().unwrap());
        assert_eq!(parse_retry_after(&headers), Some(Duration::from_secs(30)));

        assert!(is_www_equivalent("rust-lang.org", "www.rust-lang.org"));
        assert!(is_www_equivalent("WWW.DEBIAN.ORG", "debian.org"));
        assert!(!is_www_equivalent("docs.rust-lang.org", "rust-lang.org"));

        let base = url::Url::parse("https://example.com/").unwrap();
        assert!(resolve_url(&base, "ftp://example.com/file").is_none());
        assert!(resolve_url(&base, "blob:https://example.com/123").is_none());
        assert!(resolve_url(&base, "ws://example.com/sock").is_none());
        assert!(resolve_url(&base, "https://example.com/ok").is_some());
    }

    #[tokio::test]
    async fn fetch_with_retries_recovers_from_transient_429_and_503_and_keeps_persistent_404() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let flaky_hits = Arc::new(AtomicUsize::new(0));
        let flaky_hits_srv = flaky_hits.clone();
        let not_found_hits = Arc::new(AtomicUsize::new(0));
        let not_found_hits_srv = not_found_hits.clone();

        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let flaky_hits_srv = flaky_hits_srv.clone();
                let not_found_hits_srv = not_found_hits_srv.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 1024];
                    loop {
                        let Ok(n) = socket.read(&mut chunk).await else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }
                    let req = String::from_utf8_lossy(&buf);
                    let path = req.split_whitespace().nth(1).unwrap_or("/");
                    let (status, reason, body) = match path {
                        "/flaky" => {
                            let n = flaky_hits_srv.fetch_add(1, Ordering::SeqCst);
                            if n == 0 {
                                (503, "Service Unavailable", "busy")
                            } else if n == 1 {
                                (429, "Too Many Requests", "slow down")
                            } else {
                                (200, "OK", "recovered")
                            }
                        }
                        "/missing" => {
                            not_found_hits_srv.fetch_add(1, Ordering::SeqCst);
                            (404, "Not Found", "gone")
                        }
                        _ => (200, "OK", "ok"),
                    };
                    let resp = format!(
                        "HTTP/1.1 {} {}\r\ncontent-length: {}\r\nconnection: close\r\ncontent-type: text/plain\r\n\r\n{}",
                        status,
                        reason,
                        body.len(),
                        body
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });

        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        let dm = DomainMatch::Exact("127.0.0.1".to_string());
        let throttle = HostThrottle::new();
        let base = format!("http://{}", addr);

        match fetch_with_retries(
            &client,
            &client,
            &format!("{}/flaky", base),
            &dm,
            None,
            &throttle,
            4,
            false,
            None,
        )
        .await
        {
            FetchResult::Downloaded(d) => {
                assert_eq!(d.status, reqwest::StatusCode::OK);
                assert_eq!(d.body, b"recovered");
            }
            _ => panic!("expected flaky URL to recover on retry"),
        }
        assert_eq!(flaky_hits.load(Ordering::SeqCst), 3);

        // 404 must NOT waste retries
        match fetch_with_retries(
            &client,
            &client,
            &format!("{}/missing", base),
            &dm,
            None,
            &throttle,
            4,
            false,
            None,
        )
        .await
        {
            FetchResult::Downloaded(d) => assert_eq!(d.status, reqwest::StatusCode::NOT_FOUND),
            _ => panic!("expected 404 download outcome"),
        }
        assert_eq!(not_found_hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn rate_limit_404_recovers_then_fails_only_after_ten_retries() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let flaky_hits = Arc::new(AtomicUsize::new(0));
        let flaky_hits_srv = flaky_hits.clone();
        let limited_hits = Arc::new(AtomicUsize::new(0));
        let limited_hits_srv = limited_hits.clone();

        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let flaky_hits_srv = flaky_hits_srv.clone();
                let limited_hits_srv = limited_hits_srv.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 1024];
                    loop {
                        let Ok(n) = socket.read(&mut chunk).await else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }
                    let req = String::from_utf8_lossy(&buf);
                    let path = req.split_whitespace().nth(1).unwrap_or("/");
                    let (status, reason, body) = match path {
                        "/flaky404" => {
                            let n = flaky_hits_srv.fetch_add(1, Ordering::SeqCst);
                            if n < 2 {
                                (404, "Not Found", "limited")
                            } else {
                                (200, "OK", "recovered")
                            }
                        }
                        "/limited" => {
                            limited_hits_srv.fetch_add(1, Ordering::SeqCst);
                            (404, "Not Found", "limited")
                        }
                        _ => (200, "OK", "ok"),
                    };
                    let resp = format!(
                        "HTTP/1.1 {} {}\r\ncontent-length: {}\r\nconnection: close\r\ncontent-type: text/plain\r\n\r\n{}",
                        status,
                        reason,
                        body.len(),
                        body
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });

        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        let dm = DomainMatch::Exact("127.0.0.1".to_string());
        let throttle = HostThrottle::new();
        let base = format!("http://{}", addr);

        // Transient 404 rate limiting recovers once the site lets us through again.
        match fetch_with_retries(
            &client,
            &client,
            &format!("{}/flaky404", base),
            &dm,
            None,
            &throttle,
            2,
            true,
            None,
        )
        .await
        {
            FetchResult::Downloaded(d) => {
                assert_eq!(d.status, reqwest::StatusCode::OK);
                assert_eq!(d.body, b"recovered");
            }
            other => panic!(
                "expected flaky 404 to recover, got {}",
                variant_name(&other)
            ),
        }
        assert_eq!(flaky_hits.load(Ordering::SeqCst), 3);

        // A persistent 404 rate limit fails only after exactly 10 retries.
        match fetch_with_retries(
            &client,
            &client,
            &format!("{}/limited", base),
            &dm,
            None,
            &throttle,
            2,
            true,
            None,
        )
        .await
        {
            FetchResult::Failed { error, retryable } => {
                assert!(error.contains("rate-limited"), "unexpected error: {error}");
                assert!(
                    !retryable,
                    "exhausted 404 rate limits must not re-enter the retry wave"
                );
            }
            other => panic!(
                "expected persistent 404 rate limit to fail, got {}",
                variant_name(&other)
            ),
        }
        assert_eq!(limited_hits.load(Ordering::SeqCst), 11);
    }

    fn variant_name(result: &FetchResult) -> &'static str {
        match result {
            FetchResult::Downloaded(_) => "downloaded",
            FetchResult::OutOfScopeRedirect { .. } => "out-of-scope redirect",
            FetchResult::DisallowedByRobots { .. } => "disallowed by robots",
            FetchResult::Failed { .. } => "failed",
        }
    }

    #[tokio::test]
    async fn large_downloads_report_progress_and_finish() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let body_len = 512 * 1024usize;

        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 1024];
                    loop {
                        let Ok(n) = socket.read(&mut chunk).await else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }
                    let head = format!(
                        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\ncontent-type: application/octet-stream\r\n\r\n",
                        body_len
                    );
                    if socket.write_all(head.as_bytes()).await.is_err() {
                        return;
                    }
                    let piece = vec![b'x'; 16 * 1024];
                    let mut sent = 0usize;
                    while sent < body_len {
                        let n = (body_len - sent).min(piece.len());
                        if socket.write_all(&piece[..n]).await.is_err() {
                            return;
                        }
                        sent += n;
                        tokio::time::sleep(Duration::from_millis(1)).await;
                    }
                });
            }
        });

        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        let dm = DomainMatch::Exact("127.0.0.1".to_string());
        let base = format!("http://{}", addr);
        let (ptx, mut prx) = mpsc::unbounded_channel::<TransferProgress>();

        let outcome = download_url(
            &client,
            &client,
            &format!("{}/big.bin", base),
            &dm,
            None,
            None,
            Some(&ptx),
        )
        .await
        .unwrap();
        let downloaded = match outcome {
            DownloadOutcome::Downloaded(d) => d,
            _ => panic!("expected downloaded outcome"),
        };
        assert_eq!(downloaded.body.len(), body_len);
        drop(ptx);

        let mut events = Vec::new();
        while let Ok(p) = prx.try_recv() {
            events.push(p);
        }
        assert!(
            events.len() >= 2,
            "expected progress events, got {events:?}"
        );
        assert!(!events.first().unwrap().finished);
        assert_eq!(events.first().unwrap().received, 0);
        assert!(events.last().unwrap().finished);
        assert_eq!(events.last().unwrap().received, body_len as u64);
        assert_eq!(events.last().unwrap().total, Some(body_len as u64));
        for pair in events.windows(2) {
            assert!(pair[1].received >= pair[0].received);
        }
    }

    #[tokio::test]
    async fn cancellation_stops_active_fetch_promptly_and_returns_partial_summary() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 1024];
                    while buf.windows(4).all(|w| w != b"\r\n\r\n") && buf.len() < 16384 {
                        let Ok(n) = socket.read(&mut chunk).await else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                    }
                    let request = String::from_utf8_lossy(&buf);
                    if request.starts_with("HEAD") {
                        let _ = socket
                            .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
                            .await;
                        return;
                    }
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    let _ = socket
                        .write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: 4\r\nconnection: close\r\n\r\nslow")
                        .await;
                });
            }
        });

        let tmp_base = std::env::temp_dir().join(format!(
            "scrippiscrappa_cancel_test_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_in_task = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            cancel_in_task.store(true, Ordering::Relaxed);
        });

        let config = CrawlConfig {
            url: format!("http://{addr}/slow"),
            connections: 2,
            depth: 0,
            output: tmp_base.clone(),
            no_limits: false,
            archive_7z: false,
            archive_zip: false,
            retries: 1,
            subdomains: None,
            tor_proxy: "socks5h://127.0.0.1:9050".to_string(),
            common: false,
            ethical: false,
            scrapemap: true,
            rate_limit_404: false,
        };
        let started = Instant::now();
        let summary = run_crawl(config, cancel, |_| {}).await.unwrap();
        assert!(summary.cancelled);
        assert_eq!(summary.downloaded, 0);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "cancellation took {:?}",
            started.elapsed()
        );
        let _ = std::fs::remove_dir_all(tmp_base);
    }

    #[tokio::test]
    async fn save_file_resolved_handles_file_and_directory_collisions_both_orders() {
        let tmp_base = std::env::temp_dir().join(format!(
            "scrippiscrappa_collision_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_base);
        std::fs::create_dir_all(&tmp_base).unwrap();

        let state = CrawlState {
            visited: Mutex::new(HashSet::new()),
            stats: Stats::new(),
            active_tasks: AtomicUsize::new(0),
            queued: AtomicUsize::new(0),
            speed_log: StdMutex::new(VecDeque::new()),
            failed_urls: StdMutex::new(Vec::new()),
            retry_candidates: StdMutex::new(Vec::new()),
            fs_lock: Mutex::new(()),
            record_map: true,
            map_files: StdMutex::new(Vec::new()),
            map_skipped: StdMutex::new(Vec::new()),
            map_failed: StdMutex::new(Vec::new()),
        };

        // Order 1: file first (example.com/v1.0), then child under it (example.com/v1.0/docs/index.html)
        let saved_first =
            save_file_resolved(&tmp_base, Path::new("example.com/v1.0"), b"root-v1", &state)
                .await
                .unwrap();
        state.map_files.lock().unwrap().push(ScrapeFileEntry {
            url: "https://example.com/v1.0".to_string(),
            final_url: "https://example.com/v1.0".to_string(),
            path: saved_first.to_string_lossy().replace('\\', "/"),
            status: 200,
            content_type: "text/html".to_string(),
            kind: "html".to_string(),
            size: 7,
            sha256: sha256_hex(b"root-v1"),
            depth: 0,
            redirected: false,
        });

        let saved_child = save_file_resolved(
            &tmp_base,
            Path::new("example.com/v1.0/docs/index.html"),
            b"child-doc",
            &state,
        )
        .await
        .unwrap();
        assert_eq!(
            saved_child.to_string_lossy().replace('\\', "/"),
            "example.com/v1.0/docs/index.html"
        );
        assert_eq!(
            std::fs::read(tmp_base.join("example.com/v1.0/index.html")).unwrap(),
            b"root-v1"
        );
        assert_eq!(
            std::fs::read(tmp_base.join("example.com/v1.0/docs/index.html")).unwrap(),
            b"child-doc"
        );
        // Existing scrapemap entry was promoted to v1.0/index.html
        assert_eq!(
            state.map_files.lock().unwrap()[0].path,
            "example.com/v1.0/index.html"
        );

        // Order 2: directory already exists (example.com/v2.0/sub/index.html), then file (example.com/v2.0)
        save_file_resolved(
            &tmp_base,
            Path::new("example.com/v2.0/sub/index.html"),
            b"sub",
            &state,
        )
        .await
        .unwrap();
        let saved_v2 =
            save_file_resolved(&tmp_base, Path::new("example.com/v2.0"), b"root-v2", &state)
                .await
                .unwrap();
        assert_eq!(
            saved_v2.to_string_lossy().replace('\\', "/"),
            "example.com/v2.0/index.html"
        );
        assert_eq!(
            std::fs::read(tmp_base.join("example.com/v2.0/index.html")).unwrap(),
            b"root-v2"
        );

        let _ = std::fs::remove_dir_all(&tmp_base);
    }
}
