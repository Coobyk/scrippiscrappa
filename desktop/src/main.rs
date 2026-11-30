#![forbid(unsafe_code)]
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use rune::{
    Align, App, AppSpec, Color, ColorScheme, Cx, El, Family, FileDialogOptions, GrowthSpec,
    InputMode, ScrollSpec, TextEdit, TextStyle, Tx, col, el, row, text, text_input,
};
const JETBRAINS_MONO: &[u8] = include_bytes!("../assets/JetBrainsMono-Variable.ttf");
const APP_ICON: &[u8] = include_bytes!("../assets/icon.png");
static APP_FONTS: &[&[u8]] = &[JETBRAINS_MONO];
static LIGHT_MODE: AtomicBool = AtomicBool::new(false);
const DESKTOP_TOR_PROXY: &str = "socks5h://127.0.0.1:9050";

use scrippiscrappa::{
    CrawlConfig, CrawlEvent, CrawlItem, CrawlPhase, CrawlSummary, ItemOutcome, ProgressSnapshot,
    TransferProgress, UrlType, fmt_size, fmt_speed, run_crawl,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RunStatus {
    Idle,
    Running,
    Cancelling,
    Complete,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LogTone {
    Download,
    Skipped,
    Failed,
    Info,
}

struct StartedInfo {
    start_url: String,
    domain: String,
    subdomains_label: String,
    out_dir: PathBuf,
}

struct LogEntry {
    key: String,
    kind: UrlType,
    status: Option<u16>,
    arrow: &'static str,
    tone: LogTone,
    url: String,
    detail: String,
    recovered: bool,
}

struct State {
    handle: rune::AppHandle<State>,
    url: TextEdit,
    output: TextEdit,
    connections: TextEdit,
    depth: TextEdit,
    retries: TextEdit,
    subdomains: TextEdit,
    common: bool,
    ethical: bool,
    scrapemap: bool,
    no_limits: bool,
    archive_zip: bool,
    archive_7z: bool,
    light_mode: bool,
    rate_limit_404: bool,
    status: RunStatus,
    phase: Option<CrawlPhase>,
    progress: ProgressSnapshot,
    transfers: Vec<TransferProgress>,
    started: Option<StartedInfo>,
    cancel: Option<Arc<AtomicBool>>,
    summary: Option<CrawlSummary>,
    error: Option<String>,
    notice: Option<String>,
    log: Vec<LogEntry>,
    next_log_id: u64,
    log_version: u64,
    started_instant: Option<Instant>,
    elapsed_ui: f64,
}

impl State {
    fn new(handle: rune::AppHandle<State>) -> Self {
        Self {
            handle,
            url: TextEdit::new(""),
            output: TextEdit::new(""),
            connections: TextEdit::new("8"),
            depth: TextEdit::new("0"),
            retries: TextEdit::new("10"),
            subdomains: TextEdit::new(""),
            common: false,
            ethical: false,
            scrapemap: true,
            no_limits: false,
            archive_zip: false,
            archive_7z: false,
            light_mode: false,
            rate_limit_404: false,
            status: RunStatus::Idle,
            phase: None,
            progress: ProgressSnapshot::default(),
            transfers: Vec::new(),
            started: None,
            cancel: None,
            summary: None,
            error: None,
            notice: Some("ready — enter a URL and start the crawl".to_string()),
            log: Vec::new(),
            next_log_id: 0,
            log_version: 0,
            started_instant: None,
            elapsed_ui: 0.0,
        }
    }

    fn running(&self) -> bool {
        matches!(self.status, RunStatus::Running | RunStatus::Cancelling)
    }
}

enum UiEvent {
    Crawl(CrawlEvent),
    Finished(Result<CrawlSummary, String>),
}

fn srgb_decode(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn rgb(r: f32, g: f32, b: f32) -> Color {
    Color {
        r: srgb_decode(r),
        g: srgb_decode(g),
        b: srgb_decode(b),
        a: 1.0,
    }
}

fn light_mode() -> bool {
    LIGHT_MODE.load(Ordering::Relaxed)
}

fn bg() -> Color {
    if light_mode() {
        rgb(0.875, 0.902, 0.918)
    } else {
        rgb(0.016, 0.031, 0.047)
    }
}

fn panel() -> Color {
    if light_mode() {
        rgb(0.93, 0.945, 0.95)
    } else {
        rgb(0.031, 0.067, 0.09)
    }
}

fn panel_raised() -> Color {
    if light_mode() {
        rgb(1.0, 1.0, 1.0)
    } else {
        rgb(0.05, 0.094, 0.125)
    }
}

fn input_bg() -> Color {
    if light_mode() {
        rgb(0.976, 0.984, 0.988)
    } else {
        rgb(0.024, 0.05, 0.075)
    }
}

fn border() -> Color {
    if light_mode() {
        rgb(0.576, 0.643, 0.682)
    } else {
        rgb(0.17, 0.23, 0.275)
    }
}

fn border_soft() -> Color {
    if light_mode() {
        rgb(0.74, 0.788, 0.815)
    } else {
        rgb(0.09, 0.14, 0.18)
    }
}

fn fg() -> Color {
    if light_mode() {
        rgb(0.067, 0.102, 0.13)
    } else {
        rgb(0.885, 0.918, 0.933)
    }
}

fn dim() -> Color {
    if light_mode() {
        rgb(0.263, 0.33, 0.373)
    } else {
        rgb(0.647, 0.698, 0.73)
    }
}

fn faint() -> Color {
    if light_mode() {
        rgb(0.34, 0.412, 0.455)
    } else {
        rgb(0.46, 0.52, 0.56)
    }
}

fn cyan() -> Color {
    if light_mode() {
        rgb(0.0, 0.416, 0.443)
    } else {
        rgb(0.243, 0.839, 0.792)
    }
}

fn green() -> Color {
    if light_mode() {
        rgb(0.122, 0.463, 0.267)
    } else {
        rgb(0.37, 0.83, 0.55)
    }
}

fn red() -> Color {
    if light_mode() {
        rgb(0.682, 0.184, 0.24)
    } else {
        rgb(0.94, 0.416, 0.46)
    }
}

fn yellow() -> Color {
    if light_mode() {
        rgb(0.486, 0.416, 0.0)
    } else {
        rgb(0.9, 0.777, 0.31)
    }
}

fn orange() -> Color {
    if light_mode() {
        rgb(0.616, 0.298, 0.05)
    } else {
        rgb(0.92, 0.57, 0.31)
    }
}

fn purple() -> Color {
    if light_mode() {
        rgb(0.396, 0.31, 0.66)
    } else {
        rgb(0.72, 0.616, 0.92)
    }
}

fn blue() -> Color {
    if light_mode() {
        rgb(0.173, 0.365, 0.68)
    } else {
        rgb(0.455, 0.65, 0.918)
    }
}

fn mono(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(size, weight).family(Family::Mono)
}

fn type_color(kind: UrlType) -> Color {
    match kind {
        UrlType::Html => fg(),
        UrlType::Css => purple(),
        UrlType::Script => yellow(),
        UrlType::Image => orange(),
        UrlType::Audio => blue(),
        UrlType::Other => cyan(),
    }
}

fn status_color(status: Option<u16>) -> Color {
    match status {
        Some(200..=299) => green(),
        Some(400..=499) => orange(),
        Some(500..=599) => red(),
        Some(_) => yellow(),
        None => faint(),
    }
}

fn tone_color(tone: LogTone) -> Color {
    match tone {
        LogTone::Download => green(),
        LogTone::Skipped => orange(),
        LogTone::Failed => red(),
        LogTone::Info => cyan(),
    }
}

fn parse_positive(text: &str, name: &str) -> Result<usize, String> {
    let value = text
        .trim()
        .parse::<usize>()
        .map_err(|_| format!("{name} must be a positive integer"))?;
    if value == 0 && name != "depth" {
        return Err(format!("{name} must be at least 1"));
    }
    Ok(value)
}

fn default_output_dir() -> PathBuf {
    if let Some(dirs) = rune::dirs::AppDirs::new("com.scrippiscrappa.desktop") {
        if let Some(downloads) = dirs.downloads() {
            return downloads.join("scrippiscrappa");
        }
        if let Some(home) = dirs.home() {
            return home.join("scrippiscrappa");
        }
    }
    PathBuf::from(".")
}

fn build_config(s: &State) -> Result<CrawlConfig, String> {
    let url = s.url.text.trim().to_string();
    if url.is_empty() {
        return Err("enter a URL first".to_string());
    }
    let output = s.output.text.trim();
    let subdomains = s.subdomains.text.trim();
    Ok(CrawlConfig {
        url,
        connections: parse_positive(&s.connections.text, "connections")?.clamp(1, 256),
        depth: parse_positive(&s.depth.text, "depth")?,
        output: if output.is_empty() {
            default_output_dir()
        } else {
            PathBuf::from(output)
        },
        no_limits: s.no_limits,
        archive_7z: s.archive_7z,
        archive_zip: s.archive_zip,
        retries: parse_positive(&s.retries.text, "retries")?.clamp(1, 100),
        subdomains: (!subdomains.is_empty()).then(|| subdomains.to_string()),
        tor_proxy: DESKTOP_TOR_PROXY.to_string(),
        common: s.common,
        ethical: s.ethical,
        scrapemap: s.scrapemap,
        rate_limit_404: s.rate_limit_404,
    })
}

fn start_crawl(s: &mut State) {
    if s.running() {
        return;
    }
    let config = match build_config(s) {
        Ok(config) => config,
        Err(err) => {
            s.status = RunStatus::Error;
            s.error = Some(err.clone());
            s.notice = Some(err);
            return;
        }
    };

    s.status = RunStatus::Running;
    s.phase = None;
    s.progress = ProgressSnapshot::default();
    s.transfers.clear();
    s.started = None;
    s.summary = None;
    s.error = None;
    s.notice = Some("starting crawler…".to_string());
    s.log.clear();
    s.log_version = s.log_version.wrapping_add(1);
    s.started_instant = Some(Instant::now());
    s.elapsed_ui = 0.0;

    let cancel = Arc::new(AtomicBool::new(false));
    s.cancel = Some(cancel.clone());
    let (event_tx, event_rx) = mpsc::channel::<UiEvent>();
    spawn_event_forwarder(event_rx, s.handle.clone());

    thread::spawn(move || {
        let result = match tokio::runtime::Runtime::new() {
            Ok(runtime) => runtime
                .block_on(run_crawl(config, cancel, |event| {
                    let _ = event_tx.send(UiEvent::Crawl(event));
                }))
                .map_err(|err| format!("{err:#}")),
            Err(err) => Err(format!("could not start async runtime: {err}")),
        };
        let _ = event_tx.send(UiEvent::Finished(result));
    });
}

fn cancel_crawl(s: &mut State) {
    if let Some(cancel) = &s.cancel {
        cancel.store(true, Ordering::Relaxed);
        s.status = RunStatus::Cancelling;
        s.notice = Some("cancelling — waiting for workers to settle…".to_string());
    }
}

fn spawn_event_forwarder(rx: mpsc::Receiver<UiEvent>, handle: rune::AppHandle<State>) {
    thread::spawn(move || {
        while let Ok(first) = rx.recv() {
            let mut finished = matches!(&first, UiEvent::Finished(_));
            let mut batch = vec![first];
            let deadline = Instant::now() + Duration::from_millis(33);
            while !finished && batch.len() < 128 {
                let now = Instant::now();
                if now >= deadline {
                    break;
                }
                match rx.recv_timeout(deadline - now) {
                    Ok(event) => {
                        finished = matches!(&event, UiEvent::Finished(_));
                        batch.push(event);
                    }
                    Err(_) => break,
                }
            }
            handle.update(move |s, tx| apply_events(s, batch, tx));
            if finished {
                break;
            }
        }
    });
}

fn apply_events(s: &mut State, events: Vec<UiEvent>, tx: &mut Tx) {
    for event in events {
        match event {
            UiEvent::Crawl(CrawlEvent::Phase(phase)) => {
                if let CrawlPhase::Retrying(count) = phase {
                    push_system_log(
                        s,
                        format!("retrying {count} failed URL(s) at low concurrency"),
                        yellow(),
                    );
                }
                s.phase = Some(phase);
            }
            UiEvent::Crawl(CrawlEvent::Started {
                start_url,
                domain,
                subdomains_label,
                out_dir,
            }) => {
                s.started = Some(StartedInfo {
                    start_url: start_url.clone(),
                    domain: domain.clone(),
                    subdomains_label,
                    out_dir,
                });
                s.notice = Some(format!("crawling {domain}"));
                push_system_log(s, format!("target {start_url}"), cyan());
            }
            UiEvent::Crawl(CrawlEvent::Item(item)) => {
                s.transfers.retain(|t| t.url != item.url);
                push_item_log(s, item);
            }
            UiEvent::Crawl(CrawlEvent::Transfer(p)) => {
                if p.finished {
                    s.transfers.retain(|t| t.url != p.url);
                } else if let Some(existing) = s.transfers.iter_mut().find(|t| t.url == p.url) {
                    *existing = p;
                } else {
                    s.transfers.push(p);
                }
            }
            UiEvent::Crawl(CrawlEvent::Progress(progress)) => {
                s.progress = progress;
                s.elapsed_ui = progress.elapsed_secs;
            }
            UiEvent::Crawl(CrawlEvent::MapWritten {
                path: _,
                size,
                manifest_hash,
                tree_hash,
            }) => {
                s.notice = Some(format!("scrapemap written ({})", fmt_size(size)));
                push_system_log(
                    s,
                    format!(
                        "map scrapemap.json · manifest {} · tree {}",
                        short_hash(&manifest_hash),
                        short_hash(&tree_hash)
                    ),
                    purple(),
                );
            }
            UiEvent::Crawl(CrawlEvent::ArchiveFinished {
                kind,
                archive_name,
                result,
            }) => {
                let (message, color) = match result {
                    Ok(size) => (
                        format!(
                            "{kind} archive {archive_name} done ({})",
                            fmt_size(size as usize)
                        ),
                        green(),
                    ),
                    Err(err) => (
                        format!("{kind} archive {archive_name} failed: {err}"),
                        red(),
                    ),
                };
                push_system_log(s, message, color);
            }
            UiEvent::Finished(result) => {
                s.cancel = None;
                s.phase = None;
                s.started_instant = None;
                s.transfers.clear();
                match result {
                    Ok(summary) => {
                        s.status = RunStatus::Complete;
                        s.notice = Some(if summary.cancelled {
                            "cancelled — partial scrape preserved".to_string()
                        } else {
                            format!("done in {:.1}s", summary.elapsed_secs)
                        });
                        push_system_log(
                            s,
                            format!(
                                "{} · {} downloaded · {} failed · {}",
                                if summary.cancelled {
                                    "cancelled"
                                } else {
                                    "done"
                                },
                                summary.downloaded,
                                summary.failed,
                                fmt_size(summary.bytes as usize)
                            ),
                            if summary.cancelled { yellow() } else { green() },
                        );
                        s.summary = Some(summary);
                    }
                    Err(err) => {
                        s.status = RunStatus::Error;
                        s.error = Some(err.clone());
                        s.notice = Some(err.clone());
                        push_system_log(s, format!("crawl failed: {err}"), red());
                    }
                }
            }
        }
    }
    tx.instant();
}

fn push_system_log(s: &mut State, message: String, color: Color) {
    let detail = if color == red() {
        "error".to_string()
    } else {
        "engine".to_string()
    };
    push_log(
        s,
        "•",
        LogTone::Info,
        UrlType::Other,
        None,
        message,
        detail,
        false,
    );
}

fn push_item_log(s: &mut State, item: CrawlItem) {
    let final_url = item.final_url.clone();
    let shown_url = match &final_url {
        Some(final_url) if final_url != &item.url => format!("{} → {}", item.url, final_url),
        _ => item.url.clone(),
    };
    let (arrow, tone, detail) = match item.outcome {
        ItemOutcome::Downloaded => ("↓", LogTone::Download, fmt_size(item.size as usize)),
        ItemOutcome::Skipped(reason) => ("↷", LogTone::Skipped, reason),
        ItemOutcome::Failed(reason) => ("✗", LogTone::Failed, reason),
    };
    push_log(
        s,
        arrow,
        tone,
        item.url_type,
        item.status,
        shown_url,
        detail,
        item.is_retry_recovery,
    );
}

#[allow(clippy::too_many_arguments)]
fn push_log(
    s: &mut State,
    arrow: &'static str,
    tone: LogTone,
    kind: UrlType,
    status: Option<u16>,
    url: String,
    detail: String,
    recovered: bool,
) {
    let id = s.next_log_id;
    s.next_log_id = s.next_log_id.wrapping_add(1);
    s.log.push(LogEntry {
        key: format!("log-{id}"),
        kind,
        status,
        arrow,
        tone,
        url,
        detail,
        recovered,
    });
    if s.log.len() > 10_000 {
        let excess = s.log.len() - 8_000;
        s.log.drain(..excess);
        s.log_version = s.log_version.wrapping_add(1);
    }
}

fn display_path(path: &Path) -> String {
    let text = path.display().to_string();
    if let Some(rest) = text.strip_prefix("\\\\?\\UNC\\") {
        format!("\\\\{rest}")
    } else if let Some(rest) = text.strip_prefix("\\\\?\\") {
        rest.to_string()
    } else {
        text
    }
}

fn short_hash(hash: &str) -> &str {
    hash.get(..14).unwrap_or(hash)
}

fn elapsed_text(seconds: f64) -> String {
    if seconds < 60.0 {
        format!("{seconds:.1}s")
    } else {
        let minutes = (seconds / 60.0).floor() as u64;
        let rest = seconds - minutes as f64 * 60.0;
        format!("{minutes}m {rest:04.1}s")
    }
}

fn progress_ratio(s: &State) -> f32 {
    let p = &s.progress;
    let done = (p.downloaded + p.failed + p.skipped) as f32;
    let discovered = done + p.queued as f32 + p.active as f32;
    if discovered <= 0.0 {
        0.0
    } else {
        (done / discovered).clamp(0.0, 1.0)
    }
}

fn poll(s: &mut State, _: f64, tx: &mut Tx) -> bool {
    if !s.running() {
        return false;
    }
    tx.wake_after(Duration::from_millis(250));
    let Some(started) = s.started_instant.as_ref() else {
        return false;
    };
    let elapsed = started.elapsed().as_secs_f64();
    if (elapsed - s.elapsed_ui).abs() >= 0.2 {
        s.elapsed_ui = elapsed;
        true
    } else {
        false
    }
}

fn section_label(label: &'static str) -> El {
    text(label)
        .font(mono(9.5, 760.0).tracking(1.0))
        .color(faint())
}

fn input_field(
    key: &'static str,
    label: &'static str,
    edit: &TextEdit,
    placeholder: &'static str,
    access: fn(&mut State) -> &mut TextEdit,
    mode: InputMode,
    read_only: bool,
) -> El {
    col().w_full().gap(4.0).child(section_label(label)).child(
        text_input(edit, mono(12.5, 450.0))
            .key(key)
            .label(label)
            .single_line()
            .input_mode(mode)
            .placeholder(placeholder, faint())
            .color(fg())
            .w_full()
            .h(32.0)
            .px(10.0)
            .align_y(Align::Center)
            .radius(2.0)
            .fill(input_bg())
            .border(1.0, border_soft())
            .focus_border(cyan())
            .read_only(read_only)
            .on_edit(access)
            .on_submit(|s: &mut State, _| start_crawl(s)),
    )
}

fn url_access(s: &mut State) -> &mut TextEdit {
    &mut s.url
}
fn output_access(s: &mut State) -> &mut TextEdit {
    &mut s.output
}
fn connections_access(s: &mut State) -> &mut TextEdit {
    &mut s.connections
}
fn depth_access(s: &mut State) -> &mut TextEdit {
    &mut s.depth
}
fn retries_access(s: &mut State) -> &mut TextEdit {
    &mut s.retries
}
fn subdomains_access(s: &mut State) -> &mut TextEdit {
    &mut s.subdomains
}

fn common_access(s: &mut State) -> &mut bool {
    &mut s.common
}
fn ethical_access(s: &mut State) -> &mut bool {
    &mut s.ethical
}
fn scrapemap_access(s: &mut State) -> &mut bool {
    &mut s.scrapemap
}
fn no_limits_access(s: &mut State) -> &mut bool {
    &mut s.no_limits
}
fn rate_limit_404_access(s: &mut State) -> &mut bool {
    &mut s.rate_limit_404
}
fn zip_access(s: &mut State) -> &mut bool {
    &mut s.archive_zip
}
fn sevenz_access(s: &mut State) -> &mut bool {
    &mut s.archive_7z
}

fn light_mode_access(s: &mut State) -> &mut bool {
    &mut s.light_mode
}

fn sync_theme_chrome(s: &mut State) {
    s.handle.set_color_scheme(if s.light_mode {
        ColorScheme::Light
    } else {
        ColorScheme::Dark
    });
}

fn toggle_row(
    key: &'static str,
    title: &'static str,
    description: &'static str,
    value: bool,
    access: fn(&mut State) -> &mut bool,
    accent: Color,
) -> El {
    toggle_row_hook(key, title, description, value, access, accent, None)
}

fn toggle_row_hook(
    key: &'static str,
    title: &'static str,
    description: &'static str,
    value: bool,
    access: fn(&mut State) -> &mut bool,
    accent: Color,
    after_toggle: Option<fn(&mut State)>,
) -> El {
    row()
        .key(key)
        .role("switch")
        .label(title)
        .checked(value)
        .focusable(true)
        .hit()
        .w_full()
        .h(28.0)
        .px(4.0)
        .center_y()
        .gap(8.0)
        .radius(1.0)
        .fill(Color::TRANSPARENT)
        .border(1.0, Color::TRANSPARENT)
        .hover_fill(panel_raised().alpha(0.5))
        .press_fill(accent.alpha(0.08))
        .focus_border(accent)
        .on_press(move |s: &mut State| {
            let value = access(s);
            *value = !*value;
            if let Some(after_toggle) = after_toggle {
                after_toggle(s);
            }
        })
        .child(
            text(if value { "[x]" } else { "[ ]" })
                .font(mono(10.5, 800.0))
                .color(if value { accent } else { faint() })
                .w(24.0),
        )
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(
                    text(title)
                        .font(mono(10.5, 680.0))
                        .color(fg())
                        .single_line()
                        .truncate(),
                )
                .child(
                    text(description)
                        .font(mono(8.4, 430.0))
                        .color(faint())
                        .single_line()
                        .truncate(),
                ),
        )
}

fn action_button(
    key: &'static str,
    label: impl Into<String>,
    accent: Color,
    on_press: impl Fn(&mut State) + 'static,
) -> El {
    let label = label.into();
    row()
        .key(key)
        .role("button")
        .label(label.clone())
        .focusable(true)
        .hit()
        .h(42.0)
        .w_full()
        .center_y()
        .px(14.0)
        .radius(1.0)
        .fill(accent.alpha(0.055))
        .border(1.0, accent.alpha(0.48))
        .hover_fill(accent.alpha(0.11))
        .press_fill(accent.alpha(0.17))
        .focus_border(accent)
        .on_press(on_press)
        .child(
            text(label)
                .font(mono(12.0, 800.0).tracking(0.3))
                .color(accent),
        )
}

fn small_action(
    key: impl Into<String>,
    label: &'static str,
    accent: Color,
    on_press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .hit()
        .h(30.0)
        .px(10.0)
        .center()
        .radius(2.0)
        .fill(panel_raised())
        .border(1.0, accent.alpha(0.42))
        .hover_fill(panel())
        .press_fill(input_bg())
        .focus_border(accent)
        .on_press_tx(on_press)
        .child(
            text(label)
                .font(mono(9.5, 760.0).tracking(0.6))
                .color(accent),
        )
}

fn browse_output(s: &mut State, tx: &mut Tx) {
    let current = s.output.text.trim().to_string();
    let options = FileDialogOptions {
        title: "Choose scrape output folder".to_string(),
        directory: (!current.is_empty()).then_some(PathBuf::from(current)),
        ..FileDialogOptions::default()
    };
    tx.open_folder(options, |s: &mut State, result, _| {
        if let Ok(Some(path)) = result {
            s.output.replace_text(display_path(&path));
        }
    });
}

fn output_field(s: &State) -> El {
    let running = s.running();
    col()
        .w_full()
        .gap(6.0)
        .child(section_label("OUTPUT FOLDER"))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    text_input(&s.output, mono(12.5, 450.0))
                        .key("output")
                        .label("Output folder")
                        .single_line()
                        .placeholder(default_output_dir().display().to_string(), faint())
                        .color(fg())
                        .grow(1.0)
                        .min_w(0.0)
                        .h(32.0)
                        .px(10.0)
                        .align_y(Align::Center)
                        .radius(2.0)
                        .fill(input_bg())
                        .border(1.0, border_soft())
                        .focus_border(cyan())
                        .read_only(running)
                        .on_edit(output_access)
                        .on_submit(|s: &mut State, _| start_crawl(s)),
                )
                .child(
                    small_action("browse-output", "browse", cyan(), |s, tx| {
                        browse_output(s, tx)
                    })
                    .h(32.0),
                ),
        )
}

fn tor_disclosure(s: &State) -> El {
    let target = s.url.text.trim().to_lowercase();
    let without_scheme = target
        .split_once("://")
        .map_or(target.as_str(), |(_, rest)| rest);
    let authority = without_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default()
        .rsplit('@')
        .next()
        .unwrap_or_default();
    let host = authority.split(':').next().unwrap_or_default();
    if !host.ends_with(".onion") {
        return el().h(0.0);
    }
    row()
        .w_full()
        .center_y()
        .gap(6.0)
        .child(text("onion").font(mono(8.4, 760.0)).color(orange()).w(36.0))
        .child(
            text(format!("via {DESKTOP_TOR_PROXY}"))
                .font(mono(8.4, 500.0))
                .color(faint())
                .grow(1.0)
                .min_w(0.0)
                .single_line()
                .truncate(),
        )
}

fn legend_pair(symbol: &'static str, label: &'static str, color: Color, symbol_w: f32) -> El {
    row()
        .grow(1.0)
        .min_w(0.0)
        .center_y()
        .gap(5.0)
        .child(text(symbol).font(mono(9.0, 780.0)).color(color).w(symbol_w))
        .child(
            text(label)
                .font(mono(8.6, 500.0))
                .color(dim())
                .single_line()
                .truncate(),
        )
}

fn key_legend() -> El {
    col()
        .w_full()
        .gap(4.0)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .child(legend_pair("↓", "saved", green(), 14.0))
                .child(legend_pair("↷", "skipped", orange(), 14.0))
                .child(legend_pair("✗", "failed", red(), 14.0)),
        )
        .child(
            row()
                .w_full()
                .center_y()
                .gap(7.0)
                .child(text("html").font(mono(8.4, 650.0)).color(fg()))
                .child(text("css").font(mono(8.4, 650.0)).color(purple()))
                .child(text("script").font(mono(8.4, 650.0)).color(yellow()))
                .child(text("image").font(mono(8.4, 650.0)).color(orange()))
                .child(text("audio").font(mono(8.4, 650.0)).color(blue()))
                .child(text("other").font(mono(8.4, 650.0)).color(cyan())),
        )
}

fn config_panel(s: &State) -> El {
    let running = s.running();
    let start_label = match s.status {
        RunStatus::Running => "› stop crawl",
        RunStatus::Cancelling => "…  cancelling",
        _ => "› start crawl",
    };
    let start_color = if running { red() } else { cyan() };

    col()
        .key("config-rail")
        .w(292.0)
        .h_full()
        .padding(14.0)
        .gap(10.0)
        .fill(panel())
        .child(
            col()
                .w_full()
                .gap(8.0)
                .child(
                    row()
                        .center_y()
                        .gap(8.0)
                        .child(text("scrippiscrappa").font(mono(16.5, 820.0)).color(fg())),
                )
                .child(
                    text("native scraping instrument · gpu terminal ui")
                        .font(mono(9.5, 430.0))
                        .color(dim())
                        .single_line()
                        .truncate(),
                ),
        )
        .child(el().h(1.0).w_full().fill(border_soft()))
        .child(
            col()
                .key("config-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .gap(5.0)
                .pb(8.0)
                .scroll(ScrollSpec::default())
                .scroll_edge_fade(12.0)
                .child(input_field(
                    "url",
                    "TARGET URL",
                    &s.url,
                    "example.com",
                    url_access,
                    InputMode::Url,
                    running,
                ))
                .child(output_field(s))
                .child(
                    row()
                        .w_full()
                        .gap(10.0)
                        .child(
                            input_field(
                                "connections",
                                "CONN",
                                &s.connections,
                                "8",
                                connections_access,
                                InputMode::Numeric,
                                running,
                            )
                            .grow(1.0)
                            .min_w(0.0),
                        )
                        .child(
                            input_field(
                                "depth",
                                "DEPTH",
                                &s.depth,
                                "0",
                                depth_access,
                                InputMode::Numeric,
                                running,
                            )
                            .grow(1.0)
                            .min_w(0.0),
                        )
                        .child(
                            input_field(
                                "retries",
                                "RETRY",
                                &s.retries,
                                "10",
                                retries_access,
                                InputMode::Numeric,
                                running,
                            )
                            .grow(1.0)
                            .min_w(0.0),
                        ),
                )
                .child(input_field(
                    "subdomains",
                    "SUBDOMAINS",
                    &s.subdomains,
                    "* or www,blog,docs",
                    subdomains_access,
                    InputMode::Text,
                    running,
                ))
                .child(tor_disclosure(s))
                .child(section_label("CRAWL BEHAVIOR"))
                .child(toggle_row(
                    "toggle-common",
                    "common files",
                    "robots, sitemaps, llms.txt, 404",
                    s.common,
                    common_access,
                    purple(),
                ))
                .child(toggle_row(
                    "toggle-ethical",
                    "ethical mode",
                    "obey robots.txt rules",
                    s.ethical,
                    ethical_access,
                    green(),
                ))
                .child(toggle_row(
                    "toggle-scrapemap",
                    "scrapemap",
                    "machine-readable SHA-256 manifest",
                    s.scrapemap,
                    scrapemap_access,
                    cyan(),
                ))
                .child(toggle_row(
                    "toggle-no-limits",
                    "no limits",
                    "disable URL sanity guardrails",
                    s.no_limits,
                    no_limits_access,
                    orange(),
                ))
                .child(toggle_row(
                    "toggle-rate-limit-404",
                    "404 = rate limit",
                    "exponential backoff, 10 retries",
                    s.rate_limit_404,
                    rate_limit_404_access,
                    red(),
                ))
                .child(section_label("INTERFACE"))
                .child(toggle_row_hook(
                    "toggle-light-mode",
                    "light mode",
                    "bright terminal palette",
                    s.light_mode,
                    light_mode_access,
                    yellow(),
                    Some(sync_theme_chrome),
                ))
                .child(section_label("ARCHIVE"))
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .child(
                            toggle_row(
                                "toggle-zip",
                                "zip",
                                "portable archive",
                                s.archive_zip,
                                zip_access,
                                blue(),
                            )
                            .grow(1.0)
                            .min_w(0.0),
                        )
                        .child(
                            toggle_row(
                                "toggle-7z",
                                "7z",
                                "smaller, needs 7z",
                                s.archive_7z,
                                sevenz_access,
                                purple(),
                            )
                            .grow(1.0)
                            .min_w(0.0),
                        ),
                ),
        )
        .child(section_label("KEY"))
        .child(key_legend())
        .child(el().h(1.0).w_full().fill(border_soft()))
        .child(action_button(
            "start-stop",
            start_label,
            start_color,
            |s: &mut State| {
                if s.running() {
                    cancel_crawl(s)
                } else {
                    start_crawl(s)
                }
            },
        ))
        .child(
            text(
                s.error
                    .clone()
                    .or_else(|| s.notice.clone())
                    .unwrap_or_default(),
            )
            .key("config-status")
            .font(mono(10.5, 450.0))
            .color(if s.error.is_some() { red() } else { dim() })
            .w_full()
            .max_lines(2),
        )
}

fn status_label(s: &State) -> String {
    match s.status {
        RunStatus::Idle => "idle".to_string(),
        RunStatus::Complete => {
            if s.summary.as_ref().is_some_and(|sum| sum.cancelled) {
                "cancelled".to_string()
            } else {
                "complete".to_string()
            }
        }
        RunStatus::Error => "error".to_string(),
        RunStatus::Cancelling => "cancelling".to_string(),
        RunStatus::Running => match s.phase {
            Some(CrawlPhase::Canonicalizing) => "canonicalizing".to_string(),
            Some(CrawlPhase::Crawling) | None => "crawling".to_string(),
            Some(CrawlPhase::Retrying(n)) => format!("retrying {n}"),
            Some(CrawlPhase::WritingMap) => "writing map".to_string(),
            Some(CrawlPhase::Archiving) => "archiving".to_string(),
        },
    }
}

fn header(s: &State) -> El {
    let (color, label) = match s.status {
        RunStatus::Idle => (dim(), status_label(s)),
        RunStatus::Running => (cyan(), status_label(s)),
        RunStatus::Cancelling => (yellow(), status_label(s)),
        RunStatus::Complete => (
            if s.summary.as_ref().is_some_and(|sum| sum.cancelled) {
                yellow()
            } else {
                green()
            },
            status_label(s),
        ),
        RunStatus::Error => (red(), status_label(s)),
    };
    let target = s
        .started
        .as_ref()
        .map(|info| info.start_url.clone())
        .unwrap_or_else(|| {
            let typed = s.url.text.trim();
            if typed.is_empty() {
                "no target".to_string()
            } else {
                typed.to_string()
            }
        });
    let subdomains = s
        .started
        .as_ref()
        .map(|info| format!(" · subs {}", info.subdomains_label))
        .unwrap_or_default();
    let done = s.progress.downloaded + s.progress.failed + s.progress.skipped;
    let discovered = done + s.progress.queued as u64 + s.progress.active as u64;

    row()
        .w_full()
        .h(34.0)
        .px(10.0)
        .center_y()
        .gap(10.0)
        .radius(2.0)
        .fill(panel())
        .border(1.0, border_soft())
        .child(
            row()
                .w(116.0)
                .center_y()
                .gap(6.0)
                .child(text("●").font(mono(9.0, 700.0)).color(color))
                .child(
                    text(label)
                        .font(mono(10.0, 780.0).tracking(0.5))
                        .color(color)
                        .single_line()
                        .truncate(),
                ),
        )
        .child(el().w(1.0).h(18.0).fill(border_soft()))
        .child(
            text(target)
                .key("target-heading")
                .font(mono(12.0, 650.0))
                .color(fg())
                .grow(1.0)
                .min_w(0.0)
                .single_line()
                .truncate_middle(),
        )
        .child(el().w(1.0).h(18.0).fill(border_soft()))
        .child(
            text(format!("{done}/{discovered} discovered{subdomains}"))
                .font(mono(9.5, 520.0))
                .color(dim())
                .max_w(240.0)
                .single_line()
                .truncate(),
        )
}

fn telemetry_cell(label: &'static str, value: String, accent: Color, weight: f32) -> El {
    row()
        .key(format!("metric-{label}"))
        .grow(weight)
        .min_w(0.0)
        .h_full()
        .px(7.0)
        .center_y()
        .gap(5.0)
        .fill(panel())
        .child(
            text(label)
                .font(mono(8.2, 760.0).tracking(0.5))
                .color(faint())
                .single_line(),
        )
        .child(
            text(value)
                .font(mono(11.0, 780.0))
                .color(accent)
                .min_w(0.0)
                .single_line()
                .truncate(),
        )
}

fn compact_number_text(value: String) -> String {
    value.replace(' ', "")
}

fn telemetry(s: &State) -> El {
    let p = &s.progress;
    row()
        .w_full()
        .h(31.0)
        .gap(0.0)
        .radius(1.0)
        .fill(panel())
        .border(1.0, border_soft())
        .child(telemetry_cell(
            "saved",
            p.downloaded.to_string(),
            if p.downloaded > 0 { green() } else { faint() },
            0.85,
        ))
        .child(telemetry_cell(
            "queue",
            p.queued.to_string(),
            if p.queued > 0 { yellow() } else { faint() },
            0.85,
        ))
        .child(telemetry_cell(
            "work",
            p.active.to_string(),
            if p.active > 0 { cyan() } else { faint() },
            0.75,
        ))
        .child(telemetry_cell(
            "err",
            p.failed.to_string(),
            if p.failed > 0 { red() } else { faint() },
            0.7,
        ))
        .child(telemetry_cell(
            "skip",
            p.skipped.to_string(),
            if p.skipped > 0 { orange() } else { faint() },
            0.8,
        ))
        .child(telemetry_cell(
            "data",
            compact_number_text(fmt_size(p.bytes as usize)),
            if p.bytes > 0 { fg() } else { faint() },
            1.25,
        ))
        .child(telemetry_cell(
            "io",
            compact_number_text(fmt_speed(p.bytes_per_sec)),
            if p.bytes_per_sec > 0.0 { fg() } else { faint() },
            1.25,
        ))
        .child(telemetry_cell(
            "rate",
            format!("{:.1}/s", p.files_per_sec),
            if p.files_per_sec > 0.0 { fg() } else { faint() },
            1.1,
        ))
        .child(telemetry_cell(
            "time",
            elapsed_text(s.elapsed_ui),
            if s.elapsed_ui > 0.0 { fg() } else { faint() },
            1.15,
        ))
}

fn progress_bar(s: &State) -> El {
    let ratio = progress_ratio(s);
    let caption = s.started.as_ref().map_or_else(
        || "discovery / completion".to_string(),
        |info| {
            format!(
                "{} · discovery / completion → {}",
                info.domain,
                display_path(&info.out_dir)
            )
        },
    );
    col()
        .w_full()
        .gap(6.0)
        .child(
            row()
                .w_full()
                .center_y()
                .child(
                    text(caption)
                        .font(mono(9.2, 560.0))
                        .color(dim())
                        .grow(1.0)
                        .min_w(0.0)
                        .single_line()
                        .truncate_middle(),
                )
                .child(
                    text(format!("{:.0}%", ratio * 100.0))
                        .font(mono(9.2, 760.0))
                        .color(if ratio > 0.0 { cyan() } else { faint() })
                        .w(36.0)
                        .align(Align::End),
                ),
        )
        .child(
            row()
                .w_full()
                .h(4.0)
                .fill(border_soft())
                .child(el().w_frac(ratio).h_full().fill(cyan())),
        )
}

fn transfer_row(t: &TransferProgress) -> El {
    let received = compact_number_text(fmt_size(t.received as usize));
    let (frac, label) = match t.total {
        Some(total) if total > 0 => (
            (t.received as f32 / total as f32).clamp(0.0, 1.0),
            format!(
                "{received} / {}",
                compact_number_text(fmt_size(total as usize))
            ),
        ),
        _ => (0.0, received),
    };
    row()
        .w_full()
        .h(15.0)
        .center_y()
        .gap(8.0)
        .child(text("⇣").font(mono(10.0, 800.0)).color(cyan()).w(13.0))
        .child(
            row()
                .w(80.0)
                .h(3.0)
                .fill(border_soft())
                .child(el().w_frac(frac).h_full().fill(cyan())),
        )
        .child(
            text(label)
                .font(mono(8.8, 650.0))
                .color(dim())
                .w(118.0)
                .single_line(),
        )
        .child(
            text(&t.url)
                .font(mono(9.0, 500.0))
                .color(faint())
                .grow(1.0)
                .min_w(0.0)
                .single_line()
                .truncate_middle(),
        )
}

fn transfers_panel(s: &State) -> El {
    const MAX_ROWS: usize = 6;
    let overflow = s.transfers.len().saturating_sub(MAX_ROWS);
    let mut rows = col().key("transfers").w_full().gap(3.0);
    for t in s.transfers.iter().take(MAX_ROWS) {
        rows = rows.child(transfer_row(t));
    }
    if overflow > 0 {
        rows = rows.child(
            text(format!("+{overflow} more in flight"))
                .font(mono(8.8, 500.0))
                .color(faint()),
        );
    }
    rows
}

fn status_badge(status: Option<u16>) -> El {
    let color = status_color(status);
    let label = status.map_or_else(|| "".to_string(), |status| format!("[{status}]"));
    text(label)
        .font(mono(9.2, 760.0))
        .color(color)
        .w(45.0)
        .single_line()
}

fn log_row(entry: &LogEntry, alternate: bool) -> El {
    let kind_color = type_color(entry.kind);
    let tone = tone_color(entry.tone);
    row()
        .w_full()
        .h(24.0)
        .center_y()
        .gap(6.0)
        .px(6.0)
        .fill(if alternate {
            fg().alpha(0.024)
        } else {
            Color::TRANSPARENT
        })
        .child(
            text(entry.arrow)
                .font(mono(11.5, 760.0))
                .color(tone)
                .w(17.0),
        )
        .child(status_badge(entry.status))
        .child(
            text(entry.kind.as_str())
                .font(mono(9.2, 650.0))
                .color(dim())
                .w(48.0)
                .single_line(),
        )
        .child(
            text(&entry.url)
                .font(mono(10.8, 500.0).lh(14.0))
                .color(if entry.tone == LogTone::Info {
                    dim()
                } else {
                    kind_color
                })
                .grow(1.0)
                .min_w(0.0)
                .single_line()
                .truncate_middle(),
        )
        .child(
            text(if entry.recovered {
                format!("{} · recovered", entry.detail)
            } else {
                entry.detail.clone()
            })
            .font(mono(8.8, 500.0))
            .color(if entry.tone == LogTone::Failed {
                red().alpha(0.9)
            } else {
                dim()
            })
            .w(140.0)
            .single_line()
            .truncate_head()
            .align(Align::End),
        )
}

fn log_header() -> El {
    row()
        .w_full()
        .h(22.0)
        .px(14.0)
        .center_y()
        .gap(6.0)
        .child(text("op").font(mono(8.2, 760.0)).color(faint()).w(17.0))
        .child(text("code").font(mono(8.2, 760.0)).color(faint()).w(45.0))
        .child(text("type").font(mono(8.2, 760.0)).color(faint()).w(48.0))
        .child(text("url").font(mono(8.2, 760.0)).color(faint()))
        .child(el().grow(1.0))
        .child(
            text("result")
                .font(mono(8.2, 760.0))
                .color(faint())
                .w(140.0)
                .align(Align::End),
        )
}

fn empty_log() -> El {
    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .center()
        .gap(10.0)
        .child(text("↓").font(mono(30.0, 700.0)).color(cyan().alpha(0.6)))
        .child(
            text("waiting for the first byte")
                .font(mono(13.0, 650.0))
                .color(dim()),
        )
        .child(
            text("downloads, redirects, skips and failures will stream here")
                .font(mono(9.5, 430.0))
                .color(faint()),
        )
}

fn terminal_panel(s: &State) -> El {
    let log_len = s.log.len();
    let content = if log_len == 0 {
        empty_log()
    } else {
        col()
            .key("log-scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .px(8.0)
            .pb(8.0)
            .scroll(ScrollSpec::stick_bottom())
            .child(
                col()
                    .key("log-rows")
                    .w_full()
                    .growth(GrowthSpec::default())
                    .virtual_rows(
                        log_len,
                        24.0,
                        |s: &State, i| s.log[i].key.as_str().into(),
                        |s: &State, i| log_row(&s.log[i], i % 2 == 1),
                    )
                    .virtual_rows_version(s.log_version)
                    .virtual_rows_append_only(),
            )
    };

    col()
        .key("terminal-panel")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .radius(2.0)
        .fill(input_bg())
        .border(1.0, border())
        .child(
            row()
                .w_full()
                .h(34.0)
                .px(10.0)
                .center_y()
                .gap(8.0)
                .child(text("▸").font(mono(10.0, 800.0)).color(cyan()))
                .child(
                    text("live crawl log")
                        .font(mono(10.0, 760.0).tracking(0.5))
                        .color(dim()),
                )
                .child(el().grow(1.0))
                .child(
                    text(format!("{log_len} rows"))
                        .font(mono(8.8, 500.0))
                        .color(faint()),
                ),
        )
        .child(el().h(1.0).w_full().fill(border_soft()))
        .child(log_header())
        .child(el().h(1.0).w_full().fill(border_soft()))
        .child(content)
}

fn summary_line(label: &'static str, value: String, accent: Color) -> El {
    row()
        .w_full()
        .center_y()
        .gap(8.0)
        .child(
            text(label)
                .font(mono(8.8, 760.0).tracking(0.5))
                .color(faint())
                .w(72.0),
        )
        .child(
            text(value)
                .font(mono(10.5, 520.0))
                .color(accent)
                .grow(1.0)
                .min_w(0.0)
                .single_line()
                .truncate_middle(),
        )
}

fn summary_panel(summary: &CrawlSummary) -> El {
    let output = summary.output_dir.clone();
    let output_button_path = output.clone();
    let map_path = summary.scrapemap_path.clone();
    let status_counts = summary
        .status_counts
        .iter()
        .map(|(status, count)| format!("{status}×{count}"))
        .collect::<Vec<_>>()
        .join("  ");
    let manifest = summary
        .manifest_hash
        .clone()
        .unwrap_or_else(|| "—".to_string());
    let tree = summary.tree_hash.clone().unwrap_or_else(|| "—".to_string());
    let manifest_copy = manifest.clone();
    let tree_copy = tree.clone();

    col()
        .key("summary-panel")
        .w_full()
        .padding(12.0)
        .gap(7.0)
        .radius(2.0)
        .fill(panel_raised())
        .border(
            1.0,
            if summary.cancelled {
                yellow().alpha(0.35)
            } else {
                green().alpha(0.28)
            },
        )
        .child(
            row()
                .w_full()
                .center_y()
                .gap(8.0)
                .child(
                    text(if summary.cancelled {
                        "partial scrape preserved"
                    } else {
                        "scrape complete"
                    })
                    .font(mono(11.0, 800.0).tracking(0.4))
                    .color(if summary.cancelled { yellow() } else { green() }),
                )
                .child(el().grow(1.0))
                .child(
                    text(status_counts)
                        .font(mono(9.5, 500.0))
                        .color(dim())
                        .single_line()
                        .truncate(),
                ),
        )
        .child(
            row()
                .w_full()
                .gap(10.0)
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(5.0)
                        .child(summary_line("output", display_path(&output), cyan()))
                        .child(summary_line(
                            "scrapemap",
                            map_path
                                .as_ref()
                                .map_or_else(|| "disabled".to_string(), |p| display_path(p)),
                            purple(),
                        ))
                        .child(summary_line(
                            "manifest",
                            short_hash(&manifest).to_string(),
                            green(),
                        ))
                        .child(summary_line("tree", short_hash(&tree).to_string(), blue())),
                )
                .child(
                    col()
                        .gap(6.0)
                        .child(
                            row()
                                .gap(6.0)
                                .child(
                                    small_action(
                                        "reveal-output",
                                        "reveal",
                                        cyan(),
                                        move |_, tx| {
                                            let _ = tx.reveal_path(&output_button_path);
                                        },
                                    )
                                    .w(112.0),
                                )
                                .children(map_path.map(|path| {
                                    small_action("reveal-map", "map", dim(), move |_, tx| {
                                        let _ = tx.reveal_path(&path);
                                    })
                                    .w(112.0)
                                })),
                        )
                        .child(
                            row()
                                .gap(6.0)
                                .child(
                                    small_action(
                                        "copy-manifest",
                                        "copy manifest",
                                        dim(),
                                        move |s, tx| {
                                            if manifest_copy != "—" {
                                                tx.copy(manifest_copy.clone());
                                                s.notice = Some("manifest hash copied".to_string());
                                            }
                                        },
                                    )
                                    .w(112.0),
                                )
                                .child(
                                    small_action("copy-tree", "copy tree", dim(), move |s, tx| {
                                        if tree_copy != "—" {
                                            tx.copy(tree_copy.clone());
                                            s.notice = Some("tree hash copied".to_string());
                                        }
                                    })
                                    .w(112.0),
                                ),
                        ),
                ),
        )
}

fn main_panel(s: &State) -> El {
    col()
        .w_full()
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .padding(12.0)
        .gap(10.0)
        .child(header(s))
        .child(telemetry(s))
        .child(progress_bar(s))
        .children((!s.transfers.is_empty()).then(|| transfers_panel(s)))
        .child(terminal_panel(s))
        .children(s.summary.as_ref().map(summary_panel))
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    LIGHT_MODE.store(s.light_mode, Ordering::Relaxed);
    let [top, right, bottom, left] = cx.safe_area();
    el().key("root").w_full().h_full().fill(bg()).child(
        row()
            .w_full()
            .h_full()
            .pt(top)
            .pr(right)
            .pb(bottom)
            .pl(left)
            .child(config_panel(s))
            .child(el().w(1.0).h_full().fill(border()))
            .child(main_panel(s)),
    )
}

fn demo_item(
    s: &mut State,
    kind: UrlType,
    status: u16,
    url: impl Into<String>,
    detail: impl Into<String>,
    tone: LogTone,
) {
    let arrow = match tone {
        LogTone::Download => "↓",
        LogTone::Skipped => "↷",
        LogTone::Failed => "✗",
        LogTone::Info => "•",
    };
    push_log(
        s,
        arrow,
        tone,
        kind,
        Some(status),
        url.into(),
        detail.into(),
        false,
    );
}

fn seed_demo_log(s: &mut State) {
    demo_item(
        s,
        UrlType::Html,
        200,
        "https://example.com/",
        "18.2 KB",
        LogTone::Download,
    );
    demo_item(
        s,
        UrlType::Css,
        200,
        "https://example.com/assets/site.css?v=4",
        "42.8 KB",
        LogTone::Download,
    );
    demo_item(
        s,
        UrlType::Script,
        200,
        "https://example.com/assets/app.js",
        "91.4 KB",
        LogTone::Download,
    );
    demo_item(
        s,
        UrlType::Image,
        200,
        "https://example.com/images/hero%20banner.png",
        "318.6 KB",
        LogTone::Download,
    );
    demo_item(
        s,
        UrlType::Other,
        301,
        "https://example.com/old → https://example.com/new",
        "redirect",
        LogTone::Download,
    );
    demo_item(
        s,
        UrlType::Html,
        404,
        "https://example.com/404.html",
        "8.1 KB",
        LogTone::Download,
    );
    demo_item(
        s,
        UrlType::Audio,
        200,
        "https://example.com/media/theme.ogg",
        "1.8 MB",
        LogTone::Download,
    );
    demo_item(
        s,
        UrlType::Html,
        429,
        "https://example.com/archive/page-17",
        "rate limited",
        LogTone::Failed,
    );
    demo_item(
        s,
        UrlType::Other,
        200,
        "https://cdn.other-example.net/lib.js",
        "redirected out of scope",
        LogTone::Skipped,
    );
    demo_item(
        s,
        UrlType::Script,
        200,
        "https://example.com/assets/recovered.js",
        "24.3 KB",
        LogTone::Download,
    );
    if let Some(last) = s.log.last_mut() {
        last.recovered = true;
    }
    for (kind, status, url, detail, tone) in [
        (
            UrlType::Html,
            200,
            "https://example.com/docs/getting-started",
            "22.4 KB",
            LogTone::Download,
        ),
        (
            UrlType::Css,
            200,
            "https://example.com/assets/syntax.css",
            "12.9 KB",
            LogTone::Download,
        ),
        (
            UrlType::Script,
            200,
            "https://example.com/assets/search-index.js",
            "148.2 KB",
            LogTone::Download,
        ),
        (
            UrlType::Image,
            200,
            "https://example.com/images/diagram%20flow.svg",
            "36.7 KB",
            LogTone::Download,
        ),
        (
            UrlType::Html,
            200,
            "https://example.com/docs/configuration",
            "19.5 KB",
            LogTone::Download,
        ),
        (
            UrlType::Other,
            200,
            "https://example.com/fonts/terminal-mono.woff2",
            "88.4 KB",
            LogTone::Download,
        ),
        (
            UrlType::Image,
            200,
            "https://example.com/images/terminal%20capture.png",
            "214.8 KB",
            LogTone::Download,
        ),
        (
            UrlType::Html,
            301,
            "https://example.com/docs → https://example.com/docs/index.html",
            "redirect",
            LogTone::Download,
        ),
        (
            UrlType::Html,
            200,
            "https://example.com/docs/index.html",
            "27.3 KB",
            LogTone::Download,
        ),
        (
            UrlType::Audio,
            200,
            "https://example.com/media/activation.wav",
            "440.1 KB",
            LogTone::Download,
        ),
        (
            UrlType::Other,
            200,
            "https://example.com/scrapemap.json",
            "104.6 KB",
            LogTone::Download,
        ),
        (
            UrlType::Html,
            500,
            "https://example.com/archive/page-18",
            "server error",
            LogTone::Failed,
        ),
    ] {
        demo_item(s, kind, status, url, detail, tone);
    }
}

fn scene_idle(s: &mut State) {
    s.status = RunStatus::Idle;
    s.url.replace_text("example.com");
    s.output.replace_text("out/example.com");
    s.notice = Some("ready — enter a URL and start the crawl".to_string());
}

fn scene_running(s: &mut State) {
    scene_idle(s);
    s.status = RunStatus::Running;
    s.notice = Some("crawling example.com".to_string());
    s.phase = Some(CrawlPhase::Crawling);
    s.started = Some(StartedInfo {
        start_url: "https://example.com/".to_string(),
        domain: "example.com".to_string(),
        subdomains_label: "disabled".to_string(),
        out_dir: PathBuf::from("out/example.com"),
    });
    s.started_instant = None;
    s.progress = ProgressSnapshot {
        downloaded: 143,
        queued: 38,
        active: 8,
        failed: 3,
        skipped: 11,
        bytes: 48_700_000,
        elapsed_secs: 42.7,
        files_per_sec: 3.4,
        bytes_per_sec: 1_140_000.0,
    };
    s.elapsed_ui = 42.7;
    s.cancel = Some(Arc::new(AtomicBool::new(false)));
    s.transfers = vec![
        TransferProgress {
            url: "https://cdn.example.com/assets/video/hero-banner.mp4".to_string(),
            received: 9_437_184,
            total: Some(24_117_248),
            finished: false,
        },
        TransferProgress {
            url: "https://example.com/downloads/press-kit.zip".to_string(),
            received: 2_228_224,
            total: Some(8_126_464),
            finished: false,
        },
        TransferProgress {
            url: "https://cdn.example.com/fonts/display-variable.woff2".to_string(),
            received: 401_408,
            total: None,
            finished: false,
        },
    ];
    seed_demo_log(s);
}

fn scene_done(s: &mut State) {
    scene_running(s);
    s.status = RunStatus::Complete;
    s.phase = None;
    s.cancel = None;
    s.started_instant = None;
    s.transfers.clear();
    s.notice = Some("done in 1m 08.4s".to_string());
    s.summary = Some(CrawlSummary {
        start_url: "https://example.com/".to_string(),
        domain: "example.com".to_string(),
        output_dir: PathBuf::from("out/example.com"),
        elapsed_secs: 68.4,
        downloaded: 217,
        failed: 4,
        skipped: 19,
        bytes: 82_400_000,
        status_counts: BTreeMap::from([(200, 198_u64), (301, 9), (404, 6), (429, 4)]),
        failed_urls: vec!["https://example.com/archive/page-17".to_string()],
        scrapemap_path: Some(PathBuf::from("out/example.com/scrapemap.json")),
        manifest_hash: Some(
            "3b8f2ed613c93ddca05eb19d7f5876408e08c97aaed849d9297dc94437d54ef9".to_string(),
        ),
        tree_hash: Some(
            "a5f0c21b42de2de20eb3f6d8b08e1fd4c997f7e8d4be55d05ebf054f45c841c9".to_string(),
        ),
        cancelled: false,
    });
    s.progress = ProgressSnapshot {
        downloaded: 217,
        queued: 0,
        active: 0,
        failed: 4,
        skipped: 19,
        bytes: 82_400_000,
        elapsed_secs: 68.4,
        files_per_sec: 3.2,
        bytes_per_sec: 1_204_678.0,
    };
    s.elapsed_ui = 68.4;
}

fn scene_light(s: &mut State) {
    scene_running(s);
    s.light_mode = true;
    sync_theme_chrome(s);
}

fn main() {
    let mut spec = AppSpec::new("scrippiscrappa", (1280.0, 800.0), || unreachable!(), view);
    spec.min_size = Some((1060.0, 700.0));
    spec.fonts = APP_FONTS;
    spec.families = ("JetBrains Mono", "JetBrains Mono");
    spec.poll = Some(poll);
    spec.scenes = &[
        ("idle", scene_idle),
        ("running", scene_running),
        ("done", scene_done),
        ("light", scene_light),
    ];
    rune::set_app_icon(APP_ICON).expect("embedded application icon should decode");
    let app = App::new(spec);
    let handle = app.handle();
    handle.set_color_scheme(ColorScheme::Dark);
    app.init(move || State::new(handle)).run();
}
