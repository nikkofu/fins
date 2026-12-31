//! Terminal client. Supplement missing watchlist rows separately from published batches.
use super::*;
use crossterm::{
    cursor::{Hide, MoveTo, Show},
    event::{self, Event, KeyCode as Key, KeyEventKind, KeyModifiers},
    execute, queue,
    style::{Color, Print, ResetColor, SetForegroundColor as Ink},
    terminal::{self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen},
};
use std::{
    io::{BufRead, BufReader, IsTerminal, Read, stdout},
    net::TcpStream,
    time::{Duration as Wait, Instant},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;
mod bridge;
mod chart;
mod chat;
mod composer;
mod fast;
mod history;
pub(crate) use history::active_window;
mod layout;
mod overview;
mod pages;
mod preferences;
mod profile;
mod radar;
mod sectors;
mod showcase;
mod sources;
mod tdx;
mod validation;
mod watch;
mod week;
const TABS: [&str; 9] = [
    "行情", "用量", "任务", "快讯", "资金", "策略", "运行", "档案", "模拟",
];
const TEAL: Color = Color::Rgb {
    r: 90,
    g: 222,
    b: 196,
};
const DIM: Color = Color::Rgb {
    r: 142,
    g: 161,
    b: 188,
};
const GOLD: Color = Color::Rgb {
    r: 255,
    g: 191,
    b: 92,
};
const RED: Color = Color::Rgb {
    r: 250,
    g: 117,
    b: 120,
};
const BASE: Color = Color::Rgb {
    r: 214,
    g: 227,
    b: 245,
};
const SERVER: &str = "127.0.0.1:17861";

struct Terminal;
impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = execute!(
            stdout(),
            event::DisableBracketedPaste,
            ResetColor,
            Show,
            LeaveAlternateScreen
        );
        let _ = terminal::disable_raw_mode();
    }
}
pub(crate) fn workspace_feed(
    tag: &mut String,
    cached: &V,
    server: std::net::SocketAddr,
) -> Result<Option<V>> {
    if !diagnostics::busy("state/writer.lock")? {
        return Err("本目录无服务".into());
    }
    let was_empty = tag.is_empty();
    let view = feed_at(tag, server)?;
    match &view {
        Some(data)
            if !tag.is_empty()
                && diagnostics::recognized(data)
                && diagnostics::matches_local(data) =>
        {
            Ok(view)
        }
        None if !was_empty && diagnostics::matches_local(cached) => Ok(None),
        _ => Err("服务与本目录的行情快照不匹配".into()),
    }
}
pub(crate) fn feed_at(tag: &mut String, server: std::net::SocketAddr) -> Result<Option<V>> {
    if !server.ip().is_loopback() {
        return Err("只允许本机服务".into());
    }

    let timeout = Wait::from_millis(600);
    let mut stream = TcpStream::connect_timeout(&server, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    let condition = if tag.is_empty() {
        String::new()
    } else {
        format!("If-None-Match: {tag}\r\n")
    };
    write!(
        stream,
        "GET /feed HTTP/1.1\r\nHost: {server}\r\nX-Fins: desk\r\n{condition}Connection: close\r\n\r\n"
    )?;
    read_response(tag, stream)
}

fn read_response(tag: &mut String, stream: impl Read) -> Result<Option<V>> {
    // Read just the bounded header for conditional responses. Use the exact
    // body size once for changed snapshots, including the largest watchlist.
    let mut reader = BufReader::new(stream);
    let mut header = Vec::with_capacity(512);
    while !header.ends_with(b"\r\n\r\n") {
        if reader
            .by_ref()
            .take((8192 - header.len()) as u64)
            .read_until(b'\n', &mut header)?
            == 0
        {
            return Err("响应头不完整或过大".into());
        }
    }
    let header = std::str::from_utf8(&header)?;
    if header.starts_with("HTTP/1.1 304 ") {
        return Ok(None);
    }
    if !header.starts_with("HTTP/1.1 200 ") {
        return Err("服务异常".into());
    }
    let mut size = None;
    let mut etag = None;
    for (name, value) in header.lines().filter_map(|line| line.split_once(':')) {
        if name.eq_ignore_ascii_case("Content-Length") {
            if size.is_some() {
                return Err("重复的响应长度".into());
            }
            size = Some(value.trim().parse::<usize>()?);
        } else if name.eq_ignore_ascii_case("ETag") {
            let token = value.trim();
            if etag.is_some() || token.len() > 128 || !token.bytes().all(|c| c.is_ascii_graphic()) {
                return Err("响应标签无效".into());
            }
            etag = Some(token.to_owned());
        }
    }
    let n = size
        .filter(|n| (1..=4194304).contains(n))
        .ok_or("缺少有效响应长度")?;
    let mut body = vec![0; n];
    reader.read_exact(&mut body)?;
    let data = serde_json::from_slice(&body)?;
    *tag = etag.unwrap_or_default();
    Ok(Some(data))
}

#[test]
fn bounded_responses_keep_last_valid_tag() {
    let mut tag = String::new();
    let response =
        |head: &str, body: &str| format!("HTTP/1.1 200 OK\r\nETag: sample\r\n{head}\r\n\r\n{body}");
    assert!(
        read_response(&mut tag, response("Content-Length: 2", "{}").as_bytes())
            .unwrap()
            .is_some()
    );
    assert_eq!(tag, "sample");
    for broken in [
        response("Content-Length: 4", "{}"),
        response("Content-Length: 4194305", ""),
        response("Content-Length: 2\r\nContent-Length: 2", "{}"),
        response("X: foo", "{}"),
        response("Content-Length: 2", "{]"),
        response(&"a".repeat(8192), "{}"),
    ] {
        assert!(read_response(&mut tag, broken.as_bytes()).is_err());
        assert_eq!(tag, "sample");
    }
    assert!(
        read_response(&mut tag, &b"HTTP/1.1 304 Not Modified\r\n\r\n"[..])
            .unwrap()
            .is_none()
    );
}
#[cfg(test)]
pub(crate) fn test_page(data: V, tab: usize) -> String {
    let app = App {
        data,
        tab,
        connected: true,
        window: 30,
        ..App::default()
    };
    let p = app.page(118, 0);
    p.head
        .into_iter()
        .chain(p.list)
        .map(|(_, v)| v)
        .chain(p.detail)
        .collect::<Vec<_>>()
        .join("\n")
}
// Keep the original response intact for local workspace matching and audit.
fn display_quote<'a>(data: &V, row: &'a V) -> std::borrow::Cow<'a, V> {
    if data["plan"]["quote_state"] == "awaiting_open"
        && row["bridge"].is_null()
        && row["fast_source"].is_null()
    {
        std::borrow::Cow::Owned(
            json!({"thscode":row["thscode"],"asof":row["asof"],"prev_price":row["prev_price"],"volume":row["volume"]}),
        )
    } else {
        std::borrow::Cow::Borrowed(row)
    }
}
fn val(v: &V) -> String {
    match v {
        V::Null => "—".into(),
        V::String(s) => s.to_owned(),
        V::Number(n) if n.is_f64() => format!("{:.2}", n.as_f64().unwrap_or_default()),
        _ => v.to_string(),
    }
}
fn wrap(s: &str, width: usize) -> Vec<String> {
    let mut lines = vec![];
    let mut line = String::new();
    let mut n = 0;
    for g in s.graphemes(true).take(4096) {
        if g.chars().any(|ch| {
            ch.is_control() || matches!(ch,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        }) {
            continue;
        }
        let size = g.width();
        if n + size > width && !line.is_empty() {
            lines.push(std::mem::take(&mut line));
            n = 0
        }
        if size <= width {
            line.push_str(g);
            n += size
        }
    }
    lines.push(line);
    lines
}
fn when(v: &V) -> String {
    stamp(v)
        .map(|x| x.format("%m-%d %H:%M").to_string())
        .unwrap_or_else(|| "—".into())
}
fn spark(data: &V, width: usize) -> String {
    let prices: Vec<_> = rows(data)
        .iter()
        .rev()
        .take(width.min(90))
        .rev()
        .filter_map(|v| v[4].as_f64())
        .collect();
    let low = prices.iter().copied().fold(f64::INFINITY, f64::min);
    let high = prices.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let levels = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    prices
        .iter()
        .map(|p| {
            levels[if low == high {
                3
            } else {
                (((p - low) * 7. / (high - low)).round() as usize).min(7)
            }]
        })
        .collect()
}
fn meter(used: u64, limit: Option<u64>) -> String {
    let Some(l) = limit.filter(|n| *n > 0) else {
        return format!("{used} / {}", if limit == Some(0) { "0" } else { "—" });
    };
    let n = (used.saturating_mul(14) / l).min(14) as usize;
    format!("{}{}  {used} / {l}", "━".repeat(n), "┄".repeat(14 - n))
}
type Line = Vec<(Color, String)>;
#[derive(Default)]
struct App {
    tab: usize,
    index: usize,
    scroll: usize,
    selected_day: Option<chrono::NaiveDate>,
    window: usize,
    paused: bool,
    offline: bool,
    demo_time: Option<Time>,
    expanded: bool,
    expansions: [bool; 9],
    weekly: bool,
    preference_error: bool,
    query: String,
    editing: bool,
    coverage: Vec<String>,
    history: Vec<V>,
    closing: V,
    show_brief: bool,
    forward: Option<V>,
    brief: V,
    account: V,
    experiment: V,
    train: bool,
    tdx: tdx::Detail,
    sectors: sectors::Sectors,
    radar: radar::Radar,
    fast: fast::Fast,
    profiles: profile::Profiles,
    bridge: bridge::Bridge,
    quick_add: watch::QuickAdd,
    depth: bool,
    sort_key: usize,
    ascending: bool,
    focused_symbol: Option<String>,
    configured_pool: Option<Vec<String>>,
    chart: Option<chart::Inspection>,
    minute: chart::minute::View,
    conversation: chat::Chat,
    indicators: bool,
    overlays: u8,
    oscillator: usize,
    sources: Option<String>,
    source_scroll: usize,
    previous: Vec<Line>,
    size: (u16, u16),
    help: bool,
    data: V,
    usage: V,
    week: Option<V>,
    health: V,
    day: String,
    connected: bool,
    err: String,
    checked: String,
}
#[derive(Default)]
struct Page {
    head: Vec<(Color, String)>,
    list: Vec<(Color, String)>,
    detail: Vec<String>,
}
impl App {
    fn reference_time(&self) -> Time {
        self.demo_time.unwrap_or_else(now)
    }
    fn refresh(&mut self, tag: &mut String) {
        if self.demo_time.is_some() {
            self.reload_day();
            return;
        }
        if !self.offline {
            self.radar.engine.configure();
        }
        self.fast.restore(&mut self.data);
        self.bridge.restore(&mut self.data);
        let live = if self.offline {
            Err("离线".into())
        } else {
            workspace_feed(
                tag,
                &self.data,
                SERVER.parse().expect("fixed loopback address"),
            )
        };
        match live {
            Ok(next) => {
                self.connected = true;
                if let Some(d) = next {
                    self.data = d
                }
            }
            Err(_) => {
                self.connected = false;
                tag.clear();
                if let Ok(mut d) = desk::payload() {
                    d["breadth"] = breadth::cached();
                    if let Ok(c) = config() {
                        desk::supplement(&mut d, &c);
                    }
                    self.data = d
                } else {
                    self.data = V::Null;
                }
            }
        }
        self.configured_pool = config().ok().map(|c| c.symbols);
        self.load_screen();
        if !self.offline && self.tab == 0 {
            self.bridge.sync(&mut self.data);
            self.profiles.apply(&mut self.data);
        }
        if self.sources.is_some() {
            self.reload_flows();
        }
        self.checked = now().format("%H:%M:%S").to_string();
        self.reload_day();
        self.reload_local()
    }
    fn load_screen(&mut self) {
        if !self.data["quotes"]["item"].is_array() {
            return;
        }
        if !self.connected
            && !self.data["plan"]["screens"].is_array()
            && let Ok(c) = config()
        {
            self.data["plan"]["screens"] = json!(screen::reasons(&c, &self.data["quotes"]));
            self.data["plan"]["recomputed"] = json!(true);
        }
        let Some(day) = self.data["plan"]["day"].as_str() else {
            return;
        };
        if day.len() == 8 && day.bytes().all(|b| b.is_ascii_digit()) {
            self.data["tracking"] = fs::read_to_string(format!("state/{day}-tracking.json"))
                .ok()
                .and_then(|s| serde_json::from_str::<V>(&s).ok())
                .map(|track| track["plans"].clone())
                .unwrap_or_default();
        }
    }
    fn reload_flows(&mut self) {
        if let Ok(c) = config() {
            if !self.data.is_object() {
                self.data = json!({});
            }
            self.data["flows"] = flows::snapshot(&c)
        }
    }
    fn reload_day(&mut self) {
        self.day = self
            .selected_day
            .unwrap_or_else(|| self.reference_time().date_naive())
            .format("%Y%m%d")
            .to_string();
        self.err.clear();
        if let Some(t) = self.demo_time {
            self.demo_records(t);
            return;
        }
        self.usage = audit::terminal(&self.day).unwrap_or_else(|e| {
            self.err = e.to_string();
            V::Null
        });
    }
}
impl App {
    fn jump(&mut self, tab: usize) {
        self.expansions[self.tab] = self.expanded;
        self.tab = tab;
        if tab == 0 {
            self.bridge.dirty = true;
        }
        self.week = None;
        self.forward = None;
        self.show_brief = false;
        self.chart = None;
        self.sources = None;

        self.query.clear();
        self.editing = false;
        self.expanded = self.expansions[tab];
        if tab == 1 && self.weekly {
            self.reload_week();
        }
        self.reload_local();
        self.index = 0;
        self.scroll = 0;
        self.help = false
    }
}
pub fn launch(mode: &str) -> Result<()> {
    let mut day = None;
    let mut demo_time = None;
    let mut json_mode = false;
    let mut weekly = false;
    let mut offline = false;
    let mut fast = false;
    let mut tdx = false;
    let mut explicit = mode == "usage";
    let mut initial = usize::from(mode == "usage");
    for opt in env::args().skip(2) {
        if opt == "--tdx" && mode == "tui" {
            tdx = true;
        } else if opt == "--fast" && mode == "tui" {
            fast = true;
        } else if opt == "--demo" && mode == "tui" {
            demo_time = Some(showcase::time());
        } else if opt == "--offline" {
            offline = true
        } else if opt == "--week" && mode == "usage" {
            weekly = true
        } else if opt == "--json" && mode == "usage" {
            json_mode = true
        } else if mode == "tui"
            && [
                "market", "usage", "agents", "news", "flows", "strategy", "health", "history",
                "paper",
            ]
            .contains(&opt.as_str())
        {
            explicit = true;
            initial = [
                "market", "usage", "agents", "news", "flows", "strategy", "health", "history",
                "paper",
            ]
            .iter()
            .position(|v| *v == opt)
            .unwrap()
        } else if (mode == "usage" || matches!(initial, 1 | 7))
            && opt.len() == 8
            && opt.bytes().all(|b| b.is_ascii_digit())
        {
            day = Some(opt)
        } else {
            return Err(
                "用法：usage [YYYYMMDD] [--week] [--json] 或 tui [页面] [--offline|--demo|--fast|--tdx]"
                    .into(),
            );
        }
    }
    let reference = demo_time.unwrap_or_else(now);
    let day = day.unwrap_or_else(|| date(reference));
    let tty = stdout().is_terminal() && std::io::stdin().is_terminal();
    let parsed = chrono::NaiveDate::parse_from_str(&day, "%Y%m%d")?;
    if parsed > reference.date_naive() {
        return Err("不能查询未来用量".into());
    }
    if mode == "usage" && (json_mode || !tty) {
        return if weekly {
            audit::week::run(parsed)
        } else {
            audit::run(&day)
        };
    }
    if !tty {
        return Err("tui 需要交互终端".into());
    }
    let mut app = App {
        tab: initial,
        offline,
        demo_time,
        selected_day: (parsed != reference.date_naive()).then_some(parsed),
        window: 30,
        ..Default::default()
    };
    app.restore_options(explicit);
    app.tdx.enabled = tdx && !offline && demo_time.is_none();
    app.fast.enabled = fast && !offline && demo_time.is_none();
    if let Some(t) = app.demo_time {
        app.install_demo(t)?;
    }
    if weekly || app.tab == 1 && app.weekly && app.selected_day.is_none() {
        app.weekly = true;
        app.reload_week();
    }
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        drop(Terminal);
        hook(info)
    }));
    terminal::enable_raw_mode()?;
    let _guard = Terminal;
    execute!(
        stdout(),
        EnterAlternateScreen,
        event::EnableBracketedPaste,
        Hide,
        Clear(ClearType::All)
    )?;
    let mut tag = String::new();
    let mut next = Instant::now();
    let mut before = None;
    loop {
        if !app.paused && Instant::now() >= next {
            app.refresh(&mut tag);
            next = Instant::now() + Wait::from_secs(3)
        }
        if !app.offline && app.demo_time.is_none() {
            if app.bridge.dirty {
                app.configured_pool = config().ok().map(|c| c.symbols);
            }
            if !app.paused || app.bridge.dirty {
                app.fast.restore(&mut app.data);
            }
            let streaming = tdx || (app.radar.engine.rules.stream && !app.radar.engine.invalid);
            let changed = app.bridge.dirty || app.bridge.busy();
            app.bridge.poll(
                &mut app.data,
                app.paused
                    || app.tab != 0
                    || ((app.fast.enabled || streaming)
                        && session::trading(now())
                        && now().hour() < 15),
                app.fast.enabled || app.tdx.enabled,
            );
            let updated =
                app.profiles
                    .poll(&mut app.data, app.tdx.enabled, !app.paused && app.tab == 0);
            if changed || updated {
                app.profiles.apply(&mut app.data);
            }

            if !app.paused && app.tab == 0 {
                app.fast.poll(&mut app.data, now(), streaming);
            }
        }
        if (app.connected || app.fast.available())
            && !app.paused
            && app.demo_time.is_none()
            && !app.offline
        {
            app.radar.engine.scan(&app.data, now());
        }
        app.tdx.poll(app.reference_time());
        if let Some(c) = &app.chart
            && !app.paused
            && !app.tdx.open
        {
            app.minute.poll(
                &c.symbol,
                app.reference_time(),
                app.demo_time.is_some(),
                app.offline,
                app.tdx.enabled,
            );
        }
        if app.chart.is_some()
            && app.tdx.enabled
            && !app.paused
            && !app.tdx.open
            && (app.connected || app.fast.available())
        {
            let t = now();
            if let Some((back, alert)) = app.minute.signal(&app.data, t) {
                app.radar.engine.record_opening(back, alert, t);
            }
        }
        app.conversation.poll();
        app.draw()?;
        if let Some(v) = before.take() {
            app.save_changes(v);
        }
        if !event::poll(
            if app.conversation.choosing()
                || app.conversation.busy()
                || app.tdx.busy()
                || app.sectors.open && app.sectors.busy()
                || app.chart.is_some() && app.minute.busy() && !app.paused
                || (app.profiles.busy() || app.bridge.busy() || app.fast.active())
                    && !app.paused
                    && app.tab == 0
            {
                Wait::from_millis(100)
            } else if app.paused {
                Wait::from_secs(60)
            } else {
                let remaining = next.saturating_duration_since(Instant::now());
                if app.tab == 0 && app.fast.enabled {
                    remaining.min(Wait::from_millis(500))
                } else {
                    remaining
                }
            },
        )? {
            continue;
        }
        let k = match event::read()? {
            Event::Key(k) => k,
            Event::Paste(text) if app.quick_add.active() => {
                app.quick_add.paste(&text);
                continue;
            }
            Event::Paste(text) if app.conversation.open() => {
                app.conversation.paste(&text);
                continue;
            }
            _ => continue,
        };
        if k.kind == KeyEventKind::Release {
            continue;
        }
        if !app.offline && app.demo_time.is_none() {
            before = Some(app.options());
        }
        let adding = app.quick_add.active();
        app.quick_add.key(k.code, k.modifiers);
        if adding {
            if let Some(code) = app.quick_add.added.take() {
                app.focused_symbol = Some(code);
                app.query.clear();
                app.scroll = 0;
                app.bridge.dirty = true;
            }
            continue;
        }
        if app.conversation.open() {
            let prior = app.conversation.active_symbol().map(str::to_owned);
            app.chat_key(k.code, k.modifiers);
            if let Some(sym) = app.conversation.active_symbol()
                && Some(sym) != prior.as_deref()
                && rows(&app.data["quotes"]["item"])
                    .iter()
                    .any(|q| q["thscode"] == sym)
            {
                app.focused_symbol = Some(sym.to_owned());
            }
            continue;
        }
        if app.conversation.busy()
            && (matches!(k.code, Key::Char('q') | Key::Esc)
                || k.code == Key::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL))
        {
            app.open_chat();
            continue;
        }
        if k.code == Key::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL) {
            break;
        }
        if app.editing {
            match k.code {
                Key::Enter => app.editing = false,
                Key::Esc => {
                    app.query.clear();
                    app.editing = false
                }
                Key::Backspace => {
                    app.query.pop();
                }
                Key::Char(ch) if !ch.is_control() && app.query.chars().count() < 48 => {
                    app.query.push(ch)
                }
                _ => continue,
            }
            app.index = 0;
            app.focused_symbol = None;
            app.scroll = 0;
            continue;
        }
        if app.tdx_key(k.code) {
            continue;
        }
        if app.tab == 0
            && !app.help
            && !app.radar.open
            && !app.sectors.open
            && app.chart.is_none()
            && app.sources.is_none()
            && (k.code == Key::Char('d') || app.depth && k.code == Key::Esc)
        {
            app.depth = !app.depth;
            app.scroll = 0;
            continue;
        }
        if app.sector_key(k.code) || app.radar_key(k.code) {
            continue;
        }
        if !app.help
            && app.tab == 0
            && matches!(k.code, Key::Char('g' | 'G'))
            && !app.offline
            && app.demo_time.is_none()
        {
            if k.code == Key::Char('G') {
                app.suggest_team();
            } else {
                app.suggest_analysis();
            }
            continue;
        }
        if !app.help && matches!(k.code, Key::Char('@') | Key::F(2)) {
            app.open_chat();
            continue;
        }
        if !app.help && (app.source_key(k.code) || app.chart_key(k.code)) {
            continue;
        }
        match k.code {
            Key::Char('f') if app.tab == 5 && !app.help => {
                app.scroll = 0;
                app.index = 0;
                app.query.clear();
                app.show_brief = false;
                if app.forward.take().is_none() {
                    app.load_forward();
                }
            }
            Key::Esc | Key::Enter if !app.help && app.forward.is_some() => {
                app.forward = None;
                app.scroll = 0;
                app.index = 0;
                app.reload_local();
            }
            Key::Char('r') if app.forward.is_some() && !app.help => app.load_forward(),
            Key::Char('v' | '/') if app.forward.is_some() => (),
            Key::Char('b') if matches!(app.tab, 5 | 7) && !app.help => {
                app.forward = None;
                app.show_brief = !app.show_brief;
                app.scroll = 0;
                app.index = 0;
                app.query.clear();
                app.expanded = false;
                app.reload_local();
            }
            Key::Enter | Key::Esc if app.show_brief && !app.help => {
                app.show_brief = false;
                app.scroll = 0;
                app.index = 0;
                app.reload_local();
            }
            Key::Char('/') if app.tab != 6 && !app.help && !app.show_brief => {
                app.editing = true;
                app.scroll = 0
            }
            Key::Esc if app.help => app.help = false,
            Key::Esc if !app.help && !app.query.is_empty() => {
                app.query.clear();
                app.index = 0;
                app.scroll = 0
            }
            Key::Char('q') => break,
            Key::Char('n' | 'A')
                if app.tab == 0 && !app.help && app.chart.is_none() && app.sources.is_none() =>
            {
                app.quick_add.open(app.offline || app.demo_time.is_some());
            }
            Key::Char('s' | 'S') if app.tab == 0 && !app.help => {
                if k.code == Key::Char('s') {
                    app.sort_key = (app.sort_key + 1) % watch::SORT.len();
                } else {
                    app.ascending = !app.ascending;
                    if app.sort_key == 0 {
                        app.sort_key = 1;
                    }
                }
                app.scroll = 0;
            }
            Key::Char('+' | '=') if app.tab == 0 => {
                app.window = match app.window {
                    90 => 60,
                    60 => 30,
                    _ => 10,
                }
            }
            Key::Char('-') if app.tab == 0 => {
                app.window = match app.window {
                    10 => 30,
                    30 => 60,
                    _ => 90,
                }
            }

            Key::Char('w') if app.tab == 1 && !app.help => app.switch_period(),
            Key::Esc if app.week.is_some() => app.switch_period(),
            Key::Esc if app.expanded => {
                app.expanded = false;
                app.index = 0;
                app.scroll = 0
            }
            Key::Esc => break,
            Key::Char('?') => app.help = !app.help,
            Key::Char('r') if app.week.is_some() => app.reload_week(),
            Key::Char('r') => app.refresh(&mut tag),
            Key::Char(' ') => {
                app.paused = !app.paused;
                next = Instant::now()
            }
            Key::Char(ch @ '1'..='9') => app.jump(ch as usize - '1' as usize),
            Key::Right | Key::Tab | Key::Char('l') => app.jump((app.tab + 1) % TABS.len()),
            Key::Left | Key::BackTab | Key::Char('h') => {
                app.jump((app.tab + TABS.len() - 1) % TABS.len())
            }
            Key::Down | Key::Char('j') => {
                app.index += 1;
                if app.tab == 0 {
                    app.focused_symbol = None;
                }
                app.scroll = 0
            }
            Key::Up | Key::Char('k') => {
                app.index = app.index.saturating_sub(1);
                if app.tab == 0 {
                    app.focused_symbol = None;
                }
                app.scroll = 0
            }
            Key::Home => {
                if app.tab == 0 {
                    app.focused_symbol = None;
                }
                app.index = 0;
                app.scroll = 0
            }
            Key::End => {
                app.index = usize::MAX;
                if app.tab == 0 {
                    app.focused_symbol = None;
                }
                app.scroll = 0
            }
            Key::PageDown => app.scroll = app.scroll.saturating_add(3),
            Key::PageUp => app.scroll = app.scroll.saturating_sub(3),
            Key::Char('v') if app.tab == 5 && app.expanded && !app.help => {
                app.train = !app.train;
                app.index = 0;
                app.scroll = 0;
                app.query.clear();
            }
            Key::Enter if app.week.is_some() => app.switch_period(),
            Key::Enter => {
                if matches!(app.tab, 1 | 5 | 8) && !app.help {
                    app.expanded = !app.expanded;
                    if matches!(app.tab, 5 | 8) {
                        app.reload_local();
                        app.index = 0;
                        app.query.clear()
                    }
                }
                app.scroll = 0
            }
            Key::Char(ch @ ('[' | ']' | 't')) if matches!(app.tab, 1 | 7) => {
                let today = app.reference_time().date_naive();
                let current = app.selected_day.unwrap_or(today);
                app.selected_day = match ch {
                    '[' => current.pred_opt(),
                    ']' => current.succ_opt().filter(|d| *d < today),
                    _ => None,
                };
                app.index = 0;
                app.scroll = 0;
                app.reload_day();
                if app.week.is_some() {
                    app.reload_week();
                }
                app.reload_local()
            }
            _ => (),
        }
    }
    Ok(())
}
#[test]
fn safe_terminal() {
    assert_eq!(wrap("日线abc", 4), ["日线", "abc"]);
    assert_eq!(wrap("\x1b[2J\r", 8), ["[2J"]);
    assert_eq!(spark(&json!([[0, 1, 2, 3, 5], [0, 1, 2, 3, 5]]), 5), "▄▄")
}
