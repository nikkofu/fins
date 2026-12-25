//! Read-only terminal client. The collector owns the only market-data connection.
use super::*;
use crossterm::{
    cursor::{Hide, MoveTo, Show},
    event::{self, Event, KeyCode as Key, KeyEventKind, KeyModifiers},
    execute, queue,
    style::{Color, Print, ResetColor, SetForegroundColor as Ink},
    terminal::{self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen},
};
use std::{
    io::{IsTerminal, Read, stdout},
    net::TcpStream,
    time::{Duration as Wait, Instant},
};
use unicode_width::UnicodeWidthChar;
const TABS: [&str; 7] = ["行情", "用量", "任务", "快讯", "资金", "策略", "运行"];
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
        let _ = execute!(stdout(), ResetColor, Show, LeaveAlternateScreen);
        let _ = terminal::disable_raw_mode();
    }
}
fn feed(tag: &mut String) -> Result<Option<V>> {
    let timeout = Wait::from_millis(600);
    let mut stream = TcpStream::connect_timeout(&SERVER.parse()?, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    let condition = if tag.is_empty() {
        String::new()
    } else {
        format!("If-None-Match: {tag}\r\n")
    };
    write!(
        stream,
        "GET /feed HTTP/1.1\r\nHost: {SERVER}\r\nX-Fins: desk\r\n{condition}Connection: close\r\n\r\n"
    )?;
    let mut raw = String::new();
    stream.take(4194304).read_to_string(&mut raw)?;
    let (header, body) = raw.split_once("\r\n\r\n").ok_or("无响应")?;
    if header.starts_with("HTTP/1.1 304 ") {
        return Ok(None);
    }
    if !header.starts_with("HTTP/1.1 200 ") {
        return Err("服务异常".into());
    }
    let data = serde_json::from_str(body)?;
    *tag = header
        .lines()
        .find_map(|l| l.strip_prefix("ETag: "))
        .unwrap_or("")
        .to_string();
    Ok(Some(data))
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
    for ch in s.chars().take(4096) {
        if ch.is_control() || matches!(ch,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}') {
            continue;
        }
        let size = ch.width().unwrap_or(0);
        if n + size > width && !line.is_empty() {
            lines.push(std::mem::take(&mut line));
            n = 0
        }
        if size <= width {
            line.push(ch);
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
#[derive(Default)]
struct App {
    tab: usize,
    index: usize,
    scroll: usize,
    selected_day: Option<chrono::NaiveDate>,
    window: usize,
    paused: bool,
    offline: bool,
    expanded: bool,
    help: bool,
    data: V,
    usage: V,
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
    fn refresh(&mut self, tag: &mut String) {
        let live = if self.offline {
            Err("离线".into())
        } else {
            feed(tag)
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
                if let Ok(d) = desk::payload() {
                    self.data = d
                }
            }
        }
        if self.tab == 4 {
            self.reload_flows()
        }
        self.checked = now().format("%H:%M:%S").to_string();
        self.reload_day();
        if self.tab == 6 {
            self.health = records::health().unwrap_or_default();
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
            .unwrap_or_else(|| now().date_naive())
            .format("%Y%m%d")
            .to_string();
        self.err.clear();
        self.usage = audit::terminal(&self.day).unwrap_or_else(|e| {
            self.err = e.to_string();
            V::Null
        });
    }
    fn page(&self, w: usize) -> Page {
        let mut p = Page::default();
        let d = &self.data;
        let a = &d["agents"];
        let u = &self.usage;
        if self.help {
            p.head.push((TEAL, "键盘帮助  /  ? 返回".into()));
            p.detail = vec![
                "1–7 或 Tab、← → 切换页面".into(),
                "↑ ↓ 或 j k 选择记录，Home / End 到首尾".into(),
                "PgUp / PgDn 滚动详情，用量页 Enter 展开逐次调用".into(),
                "用量页 [ 前一天  ] 后一天  t 今天".into(),
                "行情页 + / - 调整日线范围，概览最多显示 90 根".into(),
                "空格暂停或恢复本地刷新，r 立即刷新，q 退出".into(),
                "每 3 秒检查本机 feed。退出不会终止后台采集或发起模型调用。".into(),
            ];
            return p;
        }
        match self.tab {
            0 => {
                let b = &d["breadth"];
                p.head.push((
                    TEAL,
                    format!(
                        "{}   快照 {}   上涨 {}   下跌 {}   平盘 {}",
                        clean(&d["plan"]["phase"]),
                        when(&d["quotes"]["timestamp"]),
                        val(&b["up"]),
                        val(&b["down"]),
                        val(&b["flat"])
                    ),
                ));
                p.head.push((
                    DIM,
                    "代码             最新       涨跌幅       成交量（股）".into(),
                ));
                for q in rows(&d["quotes"]["item"]) {
                    let s = clean(&q["thscode"]);
                    let g = q["price_change_ratio_pct"].as_f64();
                    let change = g.map(|n| format!("{n:+.2}%")).unwrap_or_else(|| "—".into());
                    p.list.push((
                        match g {
                            Some(n) if n > 0. => RED,
                            Some(n) if n < 0. => TEAL,
                            _ => BASE,
                        },
                        format!(
                            "{s:<11} {:>10} {:>11} {:>16}",
                            val(&q["last_price"]),
                            change,
                            val(&q["volume"])
                        ),
                    ));
                    if p.list.len() - 1 == self.index {
                        p.detail.push(format!(
                            "{s}   开 {}   高 {}   低 {}   昨收 {}   逐股 {}",
                            val(&q["open_price"]),
                            val(&q["high_price"]),
                            val(&q["low_price"]),
                            val(&q["prev_price"]),
                            when(&q["asof"])
                        ));
                        p.detail.push(format!(
                            "日线 {}  {}",
                            self.window,
                            spark(&d["bars"][&s], self.window.min(w.saturating_sub(14)))
                        ));
                        let series = rows(&d["bars"][&s]);
                        if let Some(ts) = series.last().and_then(|b| b[0].as_f64()) {
                            let asof = stamp(&json!(ts as i64))
                                .map(|t| t.format("%Y-%m-%d").to_string())
                                .unwrap_or_default();
                            p.detail.push(format!(
                                "{} · 日线截至 {}  +/- 切换范围",
                                d["dailySources"][&s]["label"]
                                    .as_str()
                                    .unwrap_or("历史缓存"),
                                asof
                            ));
                        }
                        p.detail.extend(rows(&d["notes"][&s]).iter().map(val));
                    }
                }
            }
            1 => {
                let live = self.connected
                    && self.day == date(now())
                    && a["captured"]
                        .as_str()
                        .is_some_and(|s| s.starts_with(&now().format("%Y-%m-%d").to_string()));
                p.head
                    .push((TEAL, format!("AI 用量   {}   [ ] 换日   t 今天", self.day)));
                if !self.err.is_empty() {
                    p.head.push((GOLD, self.err.clone()));
                    return p;
                }
                let get = |key: &str| if live { a[key].as_u64() } else { None };
                p.head.push((
                    BASE,
                    format!(
                        "调用  {}   未知回执 {}   未归属 {}",
                        meter(u["calls"].as_u64().unwrap_or(0), get("budget")),
                        val(&u["unknown_receipts"]),
                        val(&u["unassigned_calls"])
                    ),
                ));
                let reserved = get("reserved").or(u["saved_reservation"].as_u64());
                p.head.push((
                    BASE,
                    format!(
                        "Token  {}   已知 {}  预留 {}",
                        meter(
                            u["recorded_tokens"]
                                .as_u64()
                                .unwrap_or(0)
                                .saturating_add(reserved.unwrap_or(0)),
                            get("tokenLimit")
                        ),
                        val(&u["recorded_tokens"]),
                        reserved
                            .map(|x| x.to_string())
                            .unwrap_or_else(|| "—".into())
                    ),
                ));
                if let Some(limit) = get("costLimit") {
                    p.head.push((
                        BASE,
                        format!("费用单位  {}", meter(get("cost").unwrap_or(0), Some(limit))),
                    ));
                }
                if u["token_totals_match"] != true {
                    p.head.push((RED, "回执合计与账本不一致".into()))
                }
                p.head.push((
                    DIM,
                    "角色          CLI          调用   回执   未知     已知 Token".into(),
                ));
                for x in rows(&u["groups"]) {
                    let g = &x["usage"];
                    p.list.push((
                        BASE,
                        format!(
                            "{:<12} {:<10} {:>5} {:>6} {:>6} {:>13}",
                            val(&x["role"]),
                            val(&x["provider"]),
                            val(&g["attempts"]),
                            val(&g["receipts"]),
                            val(&g["unknown"]),
                            val(&g["reported_total"])
                        ),
                    ));
                    if p.list.len() - 1 == self.index {
                        p.detail.push(format!(
                            "{}  /  {}  ·  {}",
                            val(&x["role"]),
                            val(&x["provider"]),
                            x["model"]
                                .as_str()
                                .filter(|s| !s.is_empty())
                                .unwrap_or("CLI 默认模型")
                        ));
                        if self.expanded {
                            p.detail.push("调用明细 · 新到旧    Enter 返回".into());
                            for item in rows(&u["events"]).iter().filter(|v| {
                                v["role"] == x["role"]
                                    && v["provider"] == x["provider"]
                                    && v["model"] == x["model"]
                            }) {
                                let time = item["time"]
                                    .as_i64()
                                    .and_then(|s| stamp(&json!(s.saturating_mul(1000))))
                                    .map(|t| t.format("%H:%M:%S").to_string())
                                    .unwrap_or_else(|| "--:--:--".into());
                                let kind = if item["pending"] == true {
                                    "未结算"
                                } else if item["ok"] == false {
                                    "失败"
                                } else if item["superseded"] == true {
                                    "已失效"
                                } else if item["ok"] == true {
                                    "完成"
                                } else {
                                    "未知"
                                };
                                p.detail.push(format!(
                                    "{}  {}  {} ms   Token {}   预留 {}",
                                    time,
                                    kind,
                                    val(&item["ms"]),
                                    val(&item["total"]),
                                    val(&item["reserve"])
                                ));
                                if item["ok"] == false {
                                    p.detail.push(format!(
                                        "  ↳ {}",
                                        item["failure"].as_str().unwrap_or("未记录具体原因")
                                    ));
                                }
                            }
                            continue;
                        }
                        p.detail.push(format!(
                            "输入 {}   缓存读取 {}   输出 {}   已报合计 {}",
                            val(&g["reported_input"]),
                            val(&g["reported_cached"]),
                            val(&g["reported_output"]),
                            val(&g["reported_total"])
                        ));
                        p.detail.push(format!(
                            "失败 {}   未结算 {}   已失效 {}   计费单位 {}",
                            val(&g["failed"]),
                            val(&g["unfinished"]),
                            val(&g["superseded"]),
                            val(&g["cost_units"])
                        ));
                        p.detail
                            .push("Enter 查看逐次调用。— 表示未知，缓存不重复计入。".into())
                    }
                }
            }
            2 => {
                let chief = &a["chief"];
                p.head.push((
                    TEAL,
                    format!(
                        "{}   运行 {}   并发上限 {}",
                        clean(&chief["event"]),
                        val(&a["running"]),
                        val(&a["limit"])
                    ),
                ));
                if !self.connected {
                    p.head.push((GOLD, "离线状态无法确认正在运行的任务".into()));
                }
                if let Some(e) = a["error"].as_str() {
                    p.head.push((RED, e.into()))
                }
                for x in rows(&a["items"]) {
                    p.list.push((
                        BASE,
                        format!(
                            "{:<13} {:<11} {}",
                            val(&x["name"]),
                            val(&x["provider"]),
                            val(&x["status"])
                        ),
                    ));
                    if p.list.len() - 1 == self.index {
                        p.detail.push(val(&x["note"]));
                        if x["provider"] != "rust" {
                            p.detail.push(format!(
                                "{}  ·  {}  ·  TTL {} s  ·  超时 {} s",
                                x["model"]
                                    .as_str()
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or("默认模型"),
                                x["thinking"]
                                    .as_str()
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or("默认推理"),
                                val(&x["ttl"]),
                                val(&x["timeout"])
                            ));
                        }
                        if let Some(answer) = x["last"]["answer"].as_str() {
                            if let Some(ts) = x["last"]["at"].as_i64() {
                                p.detail.push(format!(
                                    "回答时间 {}   本次证据可能已变化",
                                    when(&json!(ts.saturating_mul(1000)))
                                ))
                            }
                            p.detail.push(format!(
                                "上次复核 · {} ms   {}",
                                val(&x["last"]["ms"]),
                                answer
                            ))
                        }
                    }
                }
            }
            3 => {
                p.head.push((
                    TEAL,
                    format!(
                        "同花顺热榜　{}",
                        rows(&d["hot"])
                            .iter()
                            .take(5)
                            .map(val)
                            .collect::<Vec<_>>()
                            .join(" · ")
                    ),
                ));
                for n in rows(&d["news"]) {
                    p.list
                        .push((BASE, format!("{}   {}", when(&n[0]), val(&n[1]))));
                    if p.list.len() - 1 == self.index {
                        p.detail.push(val(&n[1]))
                    }
                }
            }
            4 => {
                p.head
                    .push((TEAL, "主力净额  /  元   ·   日期级数据不是实时行情".into()));
                for f in rows(&d["flows"]) {
                    if let Some(e) = f["error"].as_str() {
                        p.head.push((GOLD, e.into()));
                        continue;
                    }
                    let mut available: Vec<_> =
                        f["values"].as_object().into_iter().flatten().collect();
                    available
                        .sort_by_key(|(s, amount)| amount.is_null() && f["levels"][*s].is_null());
                    for (s, amount) in available {
                        p.list.push((
                            BASE,
                            format!(
                                "{s:<12} {:>16}   {}   {}",
                                val(amount),
                                val(&f["asof"]),
                                clean(&f["source"])
                            ),
                        ));
                        if p.list.len() - 1 == self.index {
                            p.detail.push(format!(
                                "{}  ·  {}   覆盖 {}/{}   {}",
                                clean(&f["kind"]),
                                clean(&f["source"]),
                                val(&f["covered"]),
                                val(&f["total"]),
                                f["age_seconds"]
                                    .as_u64()
                                    .map(|age| format!("数据时差 {age} 秒"))
                                    .unwrap_or_else(|| "日级，延迟未知".into())
                            ));
                            if f["levels"].is_object() {
                                let count = &f["coverage"];
                                p.detail.push(format!(
                                    "分档净额覆盖 {}/{}  ·  元，— 表示未知",
                                    val(&count["net"]),
                                    val(&count["expected"])
                                ));
                                p.detail.push(
                                    "档位             流入            流出            净额".into(),
                                );
                                for (tier, label) in flows::TIERS {
                                    let part = &f["levels"][s][tier];
                                    if w < 57 {
                                        p.detail.push(format!("{label}  净 {}", val(&part["net"])));
                                        p.detail.push(format!(
                                            "  入 {}  出 {}",
                                            val(&part["inflow"]),
                                            val(&part["outflow"])
                                        ))
                                    } else {
                                        p.detail.push(format!(
                                            "{label}{} {:>15} {:>15} {:>15}",
                                            if label == "超大单" { "" } else { "  " },
                                            val(&part["inflow"]),
                                            val(&part["outflow"]),
                                            val(&part["net"])
                                        ))
                                    }
                                }
                            }
                        }
                    }
                }
            }
            5 => {
                let plan = &d["plan"];
                let st = &d["study"];
                p.head.push((
                    TEAL,
                    format!(
                        "次日 {}   候选 {}  ·  仅研究",
                        val(&plan["next"]),
                        rows(&plan["plans"]).len()
                    ),
                ));
                for x in rows(&plan["plans"]) {
                    p.list.push((
                        BASE,
                        format!(
                            "{}   突破 {}   失效 {}",
                            val(&x["symbol"]),
                            val(&x["trigger"]),
                            val(&x["invalidate"])
                        ),
                    ))
                }
                p.detail.extend(rows(&plan["reasons"]).iter().map(val));
                p.detail.push(val(&a["chief"]["counter"]));
                p.detail.push(format!(
                    "历史信号 {}   仅突破 {}   仅失效 {}   双触及 {}   未触及 {}",
                    val(&st["signals"]),
                    val(&st["breakout"]),
                    val(&st["invalid"]),
                    val(&st["both"]),
                    val(&st["neither"])
                ));
            }
            _ => {
                let h = &self.health;
                p.head.push((TEAL, "运行监控  /  近 24 小时".into()));
                p.detail = vec![
                    format!("服务 {}   编译版本 {}", val(&d["status"]), val(&d["build"])),
                    format!("首个样本 {}   最近 {}", val(&h["first"]), val(&h["last"])),
                    format!(
                        "采集 {}  请求 {}  失败 {}",
                        val(&h["samples"]),
                        val(&h["requests"]),
                        val(&h["failures"])
                    ),
                    format!(
                        "父进程 RSS {} – {} KiB",
                        val(&h["min_rss_kib"]),
                        val(&h["max_rss_kib"])
                    ),
                    format!("预计下次采集 {}", when(&d["due"])),
                ];
            }
        }
        p
    }
}
impl App {
    fn jump(&mut self, tab: usize) {
        self.tab = tab;
        if tab == 4 {
            self.reload_flows()
        }
        self.expanded = false;
        if tab == 6 {
            self.health = records::health().unwrap_or_default()
        }
        self.index = 0;
        self.scroll = 0;
        self.help = false
    }
    fn draw(&mut self) -> Result<()> {
        let (cols, lines) = terminal::size()?;
        let w = usize::from(cols.saturating_sub(2)).max(1);
        let h = usize::from(lines);
        let mut frame = Vec::<(Color, String)>::new();
        let compact = w < 66 || h < 17;
        let mut page = self.page(w);
        if self.index >= page.list.len() && self.index > 0 {
            self.index = page.list.len().saturating_sub(1);
            page = self.page(w)
        }
        let connection = if self.paused {
            "已暂停"
        } else if !self.connected {
            "离线缓存"
        } else if self.data["due"]
            .as_i64()
            .is_some_and(|ms| now().timestamp_millis() > ms + 120000)
        {
            "采集超期"
        } else {
            self.data["status"].as_str().unwrap_or("已连接")
        };
        frame.push((
            if connection == "已同步" {
                TEAL
            } else {
                GOLD
            },
            format!(
                " F I N S   /   {}    {}   {}   上海时间",
                TABS[self.tab], connection, self.checked
            ),
        ));
        let tabs = TABS
            .iter()
            .enumerate()
            .map(|(i, t)| {
                if i == self.tab {
                    format!("[{} {t}]", i + 1)
                } else {
                    format!(" {} {t} ", i + 1)
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
        if compact {
            frame.push((
                TEAL,
                format!(" {}/{}   ← → 翻页   ? 帮助", self.tab + 1, TABS.len()),
            ));
            if self.tab == 1 && !self.help && self.err.is_empty() {
                let u = &self.usage;
                let a = &self.data["agents"];
                page.head = vec![
                    (TEAL, format!("AI 用量  {}  [ ] 换日", self.day)),
                    (
                        BASE,
                        format!(
                            "调用 {}   未知回执 {}",
                            val(&u["calls"]),
                            val(&u["unknown_receipts"])
                        ),
                    ),
                    (
                        BASE,
                        format!(
                            "已知 {}   预留 {}",
                            val(&u["recorded_tokens"]),
                            if self.connected && self.day == date(now()) {
                                val(&a["reserved"])
                            } else {
                                val(&u["saved_reservation"])
                            }
                        ),
                    ),
                    (DIM, "角色        CLI         调用   Token".into()),
                ];
                if u["token_totals_match"] != true {
                    page.head.insert(1, (RED, "回执合计与账本不一致".into()));
                }
                for (x, (_, label)) in rows(&u["groups"]).iter().zip(&mut page.list) {
                    *label = format!(
                        "{:<10} {:<9} {:>4} {:>8}",
                        val(&x["role"]),
                        val(&x["provider"]),
                        val(&x["usage"]["attempts"]),
                        val(&x["usage"]["reported_total"])
                    );
                }
            }
            if self.tab == 0 && !self.help {
                page.head.truncate(1);
                page.head
                    .push((DIM, "代码             最新       涨跌幅".into()));
            }
        } else {
            frame.extend(wrap(&tabs, w).into_iter().map(|x| (TEAL, x)));
        }
        frame.push((DIM, "─".repeat(w)));
        for (color, s) in page.head {
            frame.extend(wrap(&s, w).into_iter().map(|x| (color, x)))
        }
        let space = h.saturating_sub(frame.len() + 1);
        let window = (space / 2).max(1).min(page.list.len());
        let first = self
            .index
            .saturating_sub(window / 2)
            .min(page.list.len().saturating_sub(window));
        for (i, (color, line)) in page.list.iter().enumerate().skip(first).take(window) {
            let focus = i == self.index;
            frame.push((
                if focus { GOLD } else { *color },
                format!("{} {line}", if focus { "▸" } else { " " }),
            ))
        }
        if page.list.is_empty() && page.detail.is_empty() {
            frame.push((DIM, "暂无记录".into()))
        }
        if !page.detail.is_empty() {
            frame.push((DIM, "─".repeat(w)));
            let detail: Vec<_> = page.detail.iter().flat_map(|s| wrap(s, w)).collect();
            self.scroll = self.scroll.min(
                detail
                    .len()
                    .saturating_sub(h.saturating_sub(frame.len() + 1)),
            );
            let shown = h.saturating_sub(frame.len() + 1);
            if shown < detail.len() && shown > 0 {
                let pos = frame.len() - 1;
                frame[pos].1 = format!(
                    "──  详情 {}–{} / {}   PgUp PgDn",
                    self.scroll + 1,
                    (self.scroll + shown).min(detail.len()),
                    detail.len()
                )
            }
            frame.extend(detail.into_iter().skip(self.scroll).map(|s| (BASE, s)));
        }
        frame.truncate(h.saturating_sub(1));
        frame.resize(h.saturating_sub(1), (DIM, String::new()));
        frame.push((
            TEAL,
            if w >= 72 {
                "← → 切页   ↑ ↓ 选择   PgUp/Dn 详情   空格 暂停   r 刷新   ? 帮助   q 退出".into()
            } else {
                "Tab 切页  ↑↓ 选择  ? 帮助  q 退出".into()
            },
        ));
        if w < 34 || h < 11 {
            frame.clear();
            frame.push((GOLD, "窗口过小".into()));
            frame.push((BASE, "至少 36 × 11".into()));
            frame.push((TEAL, "q 退出".into()));
            frame.truncate(h)
        }
        let mut buf = Vec::new();
        for (i, (color, line)) in frame.iter().enumerate() {
            let text = wrap(line, w).into_iter().next().unwrap_or_default();
            queue!(
                buf,
                MoveTo(0, i as u16),
                Clear(ClearType::CurrentLine),
                Ink(*color),
                Print(text)
            )?
        }
        let mut out = stdout().lock();
        out.write_all(&buf)?;
        out.flush()?;
        Ok(())
    }
}
pub fn launch(mode: &str) -> Result<()> {
    let mut day = date(now());
    let mut json_mode = false;
    let mut offline = false;
    for opt in env::args().skip(2) {
        if opt == "--offline" {
            offline = true
        } else if opt == "--json" && mode == "usage" {
            json_mode = true
        } else if mode == "usage" && opt.len() == 8 && opt.bytes().all(|b| b.is_ascii_digit()) {
            day = opt
        } else {
            return Err("用法：usage [YYYYMMDD] [--json] 或 tui".into());
        }
    }
    let tty = stdout().is_terminal() && std::io::stdin().is_terminal();
    if mode == "usage" && (json_mode || !tty) {
        return audit::run(&day);
    }
    if !tty {
        return Err("tui 需要交互终端".into());
    }
    let parsed = chrono::NaiveDate::parse_from_str(&day, "%Y%m%d")?;
    if parsed > now().date_naive() {
        return Err("不能查询未来用量".into());
    }
    let mut app = App {
        tab: usize::from(mode == "usage"),
        offline,
        selected_day: (parsed != now().date_naive()).then_some(parsed),
        window: 30,
        ..Default::default()
    };
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        drop(Terminal);
        hook(info)
    }));
    terminal::enable_raw_mode()?;
    let _guard = Terminal;
    execute!(stdout(), EnterAlternateScreen, Hide, Clear(ClearType::All))?;
    let mut tag = String::new();
    let mut next = Instant::now();
    loop {
        if !app.paused && Instant::now() >= next {
            app.refresh(&mut tag);
            next = Instant::now() + Wait::from_secs(3)
        }
        app.draw()?;
        if !event::poll(if app.paused {
            Wait::from_secs(60)
        } else {
            next.saturating_duration_since(Instant::now())
        })? {
            continue;
        }
        let Event::Key(k) = event::read()? else {
            continue;
        };
        if k.kind == KeyEventKind::Release {
            continue;
        }
        match k.code {
            Key::Char('q') => break,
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
            Key::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => break,
            Key::Esc if app.help => app.help = false,
            Key::Esc if app.expanded => {
                app.expanded = false;
                app.scroll = 0
            }
            Key::Esc => break,
            Key::Char('?') => app.help = !app.help,
            Key::Char('r') => app.refresh(&mut tag),
            Key::Char(' ') => {
                app.paused = !app.paused;
                next = Instant::now()
            }
            Key::Char(ch @ '1'..='7') => app.jump(ch as usize - '1' as usize),
            Key::Right | Key::Tab | Key::Char('l') => app.jump((app.tab + 1) % TABS.len()),
            Key::Left | Key::BackTab | Key::Char('h') => {
                app.jump((app.tab + TABS.len() - 1) % TABS.len())
            }
            Key::Down | Key::Char('j') => {
                app.index += 1;
                app.scroll = 0
            }
            Key::Up | Key::Char('k') => {
                app.index = app.index.saturating_sub(1);
                app.scroll = 0
            }
            Key::Home => {
                app.index = 0;
                app.scroll = 0
            }
            Key::End => {
                app.index = usize::MAX;
                app.scroll = 0
            }
            Key::PageDown => app.scroll = app.scroll.saturating_add(3),
            Key::PageUp => app.scroll = app.scroll.saturating_sub(3),
            Key::Enter => {
                if app.tab == 1 && !app.help {
                    app.expanded = !app.expanded
                }
                app.scroll = 0
            }
            Key::Char(ch @ ('[' | ']' | 't')) if app.tab == 1 => {
                let current = app.selected_day.unwrap_or_else(|| now().date_naive());
                app.selected_day = match ch {
                    '[' => current.pred_opt(),
                    ']' => current.succ_opt().filter(|d| *d < now().date_naive()),
                    _ => None,
                };
                app.index = 0;
                app.scroll = 0;
                app.reload_day()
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
