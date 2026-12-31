use super::*;
use std::{
    io::Read,
    net::{TcpListener, TcpStream},
    sync::{Arc, RwLock},
};
#[cfg(test)]
mod end_to_end;
#[cfg(test)]
mod load;
pub(crate) const HOST: &str = "127.0.0.1:17861";
type Feed = Arc<RwLock<Publication>>;

// Share immutable bytes with every HTTP reader. Updating just the research
// panel doesn't require deserializing or serializing the full price history.
#[derive(Default)]
struct Publication {
    body: Arc<String>,
    tag: String,
    capture: Option<String>,
    prefix: usize,
}
impl Publication {
    fn new(data: &V) -> Self {
        let rows_count = data["bars"]
            .as_object()
            .into_iter()
            .flat_map(|m| m.values())
            .map(|group| rows(group).len())
            .sum::<usize>();
        let capacity = rows_count
            .saturating_mul(104)
            .saturating_add(32768)
            .min(4_194_304);
        let mut bytes = Vec::with_capacity(capacity);
        serde_json::to_writer(&mut bytes, data).expect("serializable JSON value");
        let body = String::from_utf8(bytes).expect("JSON is UTF-8");
        let capture = data["captured"]
            .as_str()
            .filter(|_| {
                data.get("agents").is_none() && !clean(&data["status"]).starts_with("采集失败")
            })
            .map(str::to_owned);
        let prefix = body.len().saturating_sub(1);
        let tag = Self::etag(&body);
        Self {
            body: Arc::new(body),
            tag,
            capture,
            prefix,
        }
    }
    fn etag(body: &str) -> String {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hash = DefaultHasher::new();
        body.hash(&mut hash);
        format!("\"{:x}\"", hash.finish())
    }
    fn merge(&mut self, board: &V) {
        let Some(capture) = &self.capture else {
            return;
        };
        if board["captured"].as_str() != Some(capture.as_str()) {
            return;
        }
        // A matched publication is always a nonempty JSON object, with no
        // agents key. Retain its contents up to the final closing brace.
        let body = Arc::make_mut(&mut self.body);
        body.truncate(self.prefix);
        body.push_str(",\"agents\":");
        body.push_str(&board.to_string());
        body.push('}');
        self.tag = Self::etag(body);
    }
}
// A speculative browser connection can remain idle while the TUI needs /feed.
// Bound the queue and worker count, and enforce a total read deadline.
fn clients(feed: &Feed) -> Result<std::sync::mpsc::SyncSender<TcpStream>> {
    let (tx, rx) = std::sync::mpsc::sync_channel(8);
    let inbox = Arc::new(std::sync::Mutex::new(rx));
    for i in 0..4 {
        let view = Arc::clone(feed);
        let queue = Arc::clone(&inbox);
        thread::Builder::new()
            .name(format!("fins-http-{i}"))
            .stack_size(512 * 1024)
            .spawn(move || {
                loop {
                    let socket = { queue.lock().unwrap().recv() };
                    let Ok(socket) = socket else { return };
                    let _ = serve(socket, &view);
                }
            })?;
    }
    Ok(tx)
}
fn serve(mut socket: TcpStream, feed: &Feed) -> Result<()> {
    socket.set_nonblocking(false)?;
    let limit = Some(std::time::Duration::from_secs(2));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    socket.set_write_timeout(limit)?;
    let mut buf = [0; 8192];
    let mut n = 0;
    while n < buf.len() {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            return Ok(());
        }
        socket.set_read_timeout(Some(remaining))?;
        let k = socket.read(&mut buf[n..])?;
        if k == 0 {
            return Ok(());
        }
        n += k;
        if buf[..n].windows(4).any(|v| v == b"\r\n\r\n") {
            break;
        }
    }
    let req = std::str::from_utf8(&buf[..n])?;
    let addr = socket.local_addr()?;
    let hosts = req
        .lines()
        .filter_map(|line| line.split_once(':'))
        .filter(|(key, _)| key.eq_ignore_ascii_case("host"))
        .map(|(_, value)| value.trim())
        .collect::<Vec<_>>();
    if !addr.ip().is_loopback()
        || !req.ends_with("\r\n\r\n")
        || hosts.len() != 1
        || hosts[0] != addr.to_string()
    {
        socket.write_all(
            b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        )?;
        return Ok(());
    }
    let (kind, body) = match req.lines().next() {
        Some("GET / HTTP/1.1") => (
            "html",
            include_str!("../web/desk.html").replacen("/*DATA*/", "null", 1),
        ),
        Some("GET /feed HTTP/1.1")
            if req.lines().any(|l| l.eq_ignore_ascii_case("X-Fins: desk")) =>
        {
            let (body, tag) = {
                let data = feed.read().unwrap();
                (Arc::clone(&data.body), data.tag.clone())
            };
            if req
                .lines()
                .any(|l| l.eq_ignore_ascii_case(&format!("If-None-Match: {tag}")))
            {
                socket.write_all(b"HTTP/1.1 304 Not Modified\r\nConnection: close\r\n\r\n")?;
                return Ok(());
            }
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: {tag}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )?;
            return Ok(());
        }
        _ => {
            socket.write_all(
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )?;
            return Ok(());
        }
    };
    write!(
        socket,
        "HTTP/1.1 200 OK\r\nContent-Type: text/{kind}; charset=utf-8\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    Ok(())
}
fn research_snapshot(mut data: V) -> V {
    // Only fields needed by the local study pipeline cross this boundary.
    if let Some(map) = data.as_object_mut() {
        map.retain(|field, _| {
            matches!(
                field.as_str(),
                "captured"
                    | "quotes"
                    | "alerts"
                    | "plan"
                    | "goal"
                    | "hot"
                    | "heatTime"
                    | "news"
                    | "notes"
                    | "breadth"
                    | "validation"
                    | "due"
            )
        });
    }
    data
}
fn research(c: &Config, d: &V) -> V {
    let mut out = json!({});
    for q in rows(&d["quotes"]["item"]) {
        let Some(s) = q["thscode"].as_str() else {
            continue;
        };
        let mut notes = vec![];
        if d["plan"]["quote_state"] == "awaiting_open" {
            out[s] = json!(["盘前尚无有效报价，等待开盘"]);
            continue;
        }
        if let (Some(p), Some(h), Some(l), Some(g)) = (
            q["last_price"].as_f64(),
            q["high_price"].as_f64(),
            q["low_price"].as_f64(),
            q["price_change_ratio_pct"].as_f64(),
        ) && h > l
            && p >= l
            && p <= h
        {
            let position = (p - l) / (h - l);
            notes.push(format!(
                "日内位置 {:.0}% · {}上四分位",
                position * 100.,
                if position >= 0.75 { "进入" } else { "未到" }
            ));
            notes.push(format!(
                "涨幅{}目标区间 {}% 至 {}%",
                if (c.min_gain..=c.max_gain).contains(&g) {
                    "符合"
                } else {
                    "偏离"
                },
                c.min_gain,
                c.max_gain
            ));
            let prior: Vec<_> = rows(&d["bars"][s])
                .iter()
                .rev()
                .filter(|b| {
                    b[0].as_f64()
                        .and_then(|ms| stamp(&json!(ms as i64)))
                        .is_some_and(|t| date(t).as_str() < d["plan"]["day"].as_str().unwrap_or(""))
                })
                .take(20)
                .filter_map(|b| b[2].as_f64())
                .collect();
            if prior.len() == 20 {
                let high = prior.into_iter().fold(0., f64::max);
                notes.push(format!(
                    "前20日高点 {high:.2} · 相距 {:+.2}%",
                    (p / high - 1.) * 100.
                ));
            }
        } else {
            notes.push("日内区间不足，暂停判断".into())
        }
        out[s] = json!(notes)
    }
    out
}
fn publish(feed: &Feed, c: &Config, status: &str, delay: u64) -> V {
    publish_alerts(feed, c, status, delay, None)
}
fn publish_alerts(
    feed: &Feed,
    c: &Config,
    status: &str,
    delay: u64,
    alerts: Option<&mut pulse::Pulse>,
) -> V {
    let mut data = desk::payload().unwrap_or_else(|_| json!({}));
    data["flows"] = flows::snapshot(c);
    data["build"] = json!(env!("FINS_BUILD"));
    data["goal"] = json!(c.goal);
    data["validation"] = chief::validation(c);
    data["notes"] = research(c, &data);
    data["study"] = replay::study(c, &data["bars"], now());
    if data["bars"].is_object() {
        desk::supplement(&mut data, c)
    }
    data["breadth"] = breadth::cached();
    let status = if status == "已同步" && data["plan"]["quote_state"] == "awaiting_open" {
        "盘前等待有效报价 · 保留资讯"
    } else {
        status
    };
    data["status"] = json!(status);
    data["due"] = json!(now().timestamp_millis() + delay as i64 * 1000);
    if status.starts_with("采集失败") {
        data["agents"] = json!({"error":"采集失败，待执行研究已撤销"})
    }
    if let Some(engine) = alerts {
        engine.configure();
        let events = engine.scan(&data, now());
        if !events.is_empty() {
            data["alerts"] = json!(events);
        }
    }
    let next = Publication::new(&data);
    *feed.write().unwrap() = next;
    research_snapshot(data)
}
fn merge_board(channel: &Feed, board: V) {
    channel.write().unwrap().merge(&board);
}
pub fn run(c: &mut Config) -> Result<()> {
    let listener = TcpListener::bind(HOST)?;
    let feed = Feed::default();
    publish(&feed, c, "启动中 · 正在核验缓存", 0);
    let channel = feed.clone();
    let jobs = agents::start(c.auto_review, move |board| merge_board(&channel, board))?;
    let workers = clients(&feed)?;
    thread::spawn(move || {
        for socket in listener.incoming().flatten() {
            let _ = workers.try_send(socket);
        }
    });
    outln!("Fins  http://{HOST}   Ctrl+C 停止");
    if env::var_os("FINS_HEADLESS").is_none() {
        let _ = Command::new("/usr/bin/open")
            .env_remove("FUYAO_API_KEY")
            .arg(format!("http://{HOST}"))
            .status();
    }
    let mut retry = session::Retry::default();
    let mut engine = pulse::Pulse::default();
    let mut last_scan = breadth::cached()["checked"].as_i64().unwrap_or_default();
    loop {
        let start = std::time::Instant::now();
        let before = records::REQUESTS.load(std::sync::atomic::Ordering::Relaxed);
        jobs.replace(None)?;
        let result = cycle(c);
        let success = result.is_ok();
        let mut degraded = false;
        let delay;
        match result {
            Err(e) => {
                delay = retry.failed(
                    now(),
                    c.interval_seconds,
                    market_api::daily_limit(e.as_ref()),
                );
                publish(&feed, c, &format!("采集失败 · {e} · 仅显示缓存"), delay);
            }
            Ok((_, timing)) => {
                retry.reset();
                let captured = std::time::Instant::now();
                let collection_s = start.elapsed().as_secs();
                let seconds = timing.delay(collection_s, 0);
                let snapshot = publish(&feed, c, "已同步", seconds);
                let t = now();
                let tag = format!("{}-{}-{}", date(t), t.hour() >= 15, c.symbols.join(","));
                let mut status = "已同步";
                let mut stop_requests = false;
                if fs::read_to_string("state/history.tag").ok() != Some(tag.clone())
                    || !std::path::Path::new("state/history.json").exists()
                {
                    pause(2);
                    match desk::history(c) {
                        Ok(()) => save("state/history.tag", &tag)?,
                        Err(e) => {
                            status = "日线更新失败 · 使用缓存";
                            stop_requests = e
                                .downcast_ref::<records::requests::Issue>()
                                .is_some_and(|x| x.stop_batch());
                        }
                    }
                }
                let phase = clean(&snapshot["plan"]["phase"]);
                if snapshot["plan"]["next"].is_null() {
                    status = "日历未确认 · 暂停价格推理";
                } else if rows(&snapshot["news"]).is_empty() || rows(&snapshot["hot"]).is_empty() {
                    status = "资讯或热榜缺失 · 数据不完整";
                }
                if !stop_requests
                    && snapshot["plan"]["open"] == true
                    && matches!(phase.as_str(), "上午盘" | "下午盘" | "午休" | "收盘核验")
                    && t.timestamp() - last_scan >= 3600
                    && timing.delay(0, 0) >= 180
                {
                    last_scan = t.timestamp();
                    pause(2);
                    if let Err(e) = breadth::scan() {
                        eprintln!("市场统计未更新 {e}");
                        status = "市场统计失败 · 保留缓存"
                    }
                }
                delay = timing.delay(collection_s, captured.elapsed().as_secs());
                drop(snapshot);
                let snapshot = publish_alerts(&feed, c, status, delay, Some(&mut engine));
                degraded = status != "已同步"
                    || snapshot["plan"]["quote_state"] == "awaiting_open"
                    || rows(&snapshot["news"]).is_empty()
                    || rows(&snapshot["hot"]).is_empty()
                    || snapshot["plan"]["next"].is_null();
                jobs.replace(Some(snapshot))?;
            }
        }
        if let Err(e) = records::sample(start, success, degraded, before, delay) {
            eprintln!("采样失败 {e}")
        }
        session::wait(delay, c);
    }
}
#[test]
fn feed_is_read_only_and_conditional() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let feed = Arc::new(RwLock::new(Publication::new(&json!({}))));
    let get = |path: &str, headers: &str| {
        let mut s = TcpStream::connect(addr).unwrap();
        write!(s, "GET {path} HTTP/1.1\r\nHost: {addr}\r\n{headers}\r\n").unwrap();
        serve(listener.accept().unwrap().0, &feed).unwrap();
        let mut text = String::new();
        s.read_to_string(&mut text).unwrap();
        text
    };
    assert!(get("/.env", "").contains("404"));
    assert!(get("/feed", "").contains("404"));
    let reply = get("/feed", "X-Fins: desk\r\n");
    let tag = reply
        .lines()
        .find_map(|l| l.strip_prefix("ETag: "))
        .unwrap();
    let headers = format!("X-Fins: desk\r\nIf-None-Match: {tag}\r\n");
    assert!(get("/feed", &headers).contains("304 Not Modified"));
    *feed.write().unwrap() = Publication::new(&json!([]));
    assert!(get("/feed", &headers).ends_with("[]"));
}

#[test]
fn immutable_feed_and_stale_board_isolation() {
    let raw = json!({"captured":"one","bars":{"A":[[1,2,3]]},"quotes":{},"flows":["private"],"status":"已同步"});
    let mut current = Publication::new(&raw);
    let in_use = Arc::clone(&current.body);
    let original = current.tag.clone();
    current.merge(&json!({"captured":"previous","answer":"no"}));
    assert_eq!(current.tag, original);
    let first = json!({"captured":"one","answer":r#"{}" / 中文"#});
    current.merge(&first);
    assert_ne!(current.tag, original);
    let old: V = serde_json::from_str(&in_use).unwrap();
    assert_eq!(old, raw);
    let a: V = serde_json::from_str(&current.body).unwrap();
    assert_eq!(a["agents"], first);
    current.merge(&json!({"captured":"one","running":0}));
    let b: V = serde_json::from_str(&current.body).unwrap();
    assert_eq!(b["agents"]["running"], 0);
    assert!(b["agents"]["answer"].is_null());
    assert_eq!(b["bars"], raw["bars"]);
    let task = research_snapshot(b);
    for key in ["bars", "flows", "agents"] {
        assert!(task.get(key).is_none());
    }
    assert!(task["quotes"].is_object());
    let mut failed = Publication::new(
        &json!({"captured":"one","status":"采集失败","agents":{"error":"failed"}}),
    );
    let saved = failed.tag.clone();
    failed.merge(&first);
    assert_eq!(failed.tag, saved);
}
