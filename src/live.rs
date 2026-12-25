use super::*;
use std::{
    io::Read,
    net::{TcpListener, TcpStream},
    sync::{Arc, RwLock},
};
const HOST: &str = "127.0.0.1:17861";
type Feed = Arc<RwLock<String>>;
fn serve(mut socket: TcpStream, feed: &Feed) -> Result<()> {
    let limit = Some(std::time::Duration::from_secs(2));
    socket.set_read_timeout(limit)?;
    socket.set_write_timeout(limit)?;
    let mut buf = [0; 8192];
    let mut n = 0;
    while n < buf.len() {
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
    if !req.ends_with("\r\n\r\n")
        || !req
            .lines()
            .any(|l| l.eq_ignore_ascii_case(&format!("Host: {HOST}")))
    {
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
            let body = feed.read().unwrap().clone();
            use std::hash::{DefaultHasher, Hash, Hasher};
            let mut hash = DefaultHasher::new();
            body.hash(&mut hash);
            let tag = format!("\"{:x}\"", hash.finish());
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
fn research(c: &Config, d: &V) -> V {
    let mut out = json!({});
    for q in rows(&d["quotes"]["item"]) {
        let Some(s) = q["thscode"].as_str() else {
            continue;
        };
        let mut notes = vec![];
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
fn review(plan: &V) -> Result<String> {
    let dir = env::temp_dir().join(format!(
        "fins-review-{}-{}",
        std::process::id(),
        now().timestamp_millis()
    ));
    fs::create_dir(&dir)?;
    let result = (|| -> Result<String> {
        let output = dir.join("answer.txt");
        let mut child = Command::new("codex")
            .current_dir(&dir)
            .env_remove("FUYAO_API_KEY")
            .args([
                "exec",
                "--ignore-user-config",
                "--ephemeral",
                "--sandbox",
                "read-only",
                "--skip-git-repo-check",
                "-o",
            ])
            .arg(&output)
            .arg("-")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        writeln!(
            child.stdin.take().unwrap(),
            "仅依据以下收盘观察计划，列出最重要的反例和下一交易日需要核验的证据，中文150字内。不调用工具，不执行操作，不推断未提供的市场事实。{plan}"
        )?;
        for _ in 0..90 {
            if let Some(status) = child.try_wait()? {
                if !status.success() {
                    return Err("Codex 复核失败".into());
                }
                return Ok(fs::read_to_string(output)?.chars().take(600).collect());
            }
            pause(1)
        }
        let _ = child.kill();
        let _ = child.wait();
        Err("复核超时".into())
    })();
    let _ = fs::remove_dir_all(dir);
    result
}
fn publish(feed: &Feed, c: &Config, status: &str, delay: u64) {
    let mut data = desk::payload().unwrap_or_else(|_| json!({}));
    data["notes"] = research(c, &data);
    data["status"] = json!(status);
    data["due"] = json!(now().timestamp_millis() + delay as i64 * 1000);
    data["ai"] = json!(if !c.auto_review {
        "未开启自动复核".into()
    } else {
        fs::read_to_string(format!("state/{}-review.txt", date(now())))
            .unwrap_or_else(|_| "等待收盘候选".into())
    });
    *feed.write().unwrap() = data.to_string();
}
pub fn run(c: &Config) -> Result<()> {
    let listener = TcpListener::bind(HOST)?;
    let feed = Feed::default();
    publish(&feed, c, "启动中 · 正在核验缓存", 0);
    let view = feed.clone();
    thread::spawn(move || {
        for socket in listener.incoming().flatten() {
            let _ = serve(socket, &view);
        }
    });
    println!("Fins  http://{HOST}   Ctrl+C 停止");
    let _ = Command::new("/usr/bin/open")
        .env_remove("FUYAO_API_KEY")
        .arg(format!("http://{HOST}"))
        .status();
    let mut delay = c.interval_seconds;
    loop {
        match cycle(c) {
            Err(e) => {
                delay = (delay * 2).min(3600).max(c.interval_seconds);
                publish(&feed, c, &format!("采集失败 · {e} · 仅显示缓存"), delay)
            }
            Ok((_, seconds)) => {
                delay = seconds;
                publish(&feed, c, "已同步", delay);
                let t = now();
                let tag = format!("{}-{}-{}", date(t), t.hour() >= 15, c.symbols.join(","));
                let mut status = "已同步";
                if fs::read_to_string("state/history.tag").ok() != Some(tag.clone())
                    || !std::path::Path::new("state/history.json").exists()
                {
                    pause(2);
                    if desk::history(c).is_ok() {
                        save("state/history.tag", &tag)?
                    } else {
                        status = "日线更新失败 · 使用缓存"
                    }
                }
                publish(&feed, c, status, delay);
                let file = format!("state/{}-review.txt", date(t));
                if c.auto_review
                    && !std::path::Path::new(&file).exists()
                    && let Ok(data) = desk::payload()
                    && data["plan"]["confirmed"] == true
                    && !rows(&data["plan"]["plans"]).is_empty()
                {
                    let plan = data["plan"].clone();
                    let channel = feed.clone();
                    save(&file, "正在复核")?;
                    publish(&feed, c, status, delay);
                    thread::spawn(move || {
                        let answer = review(&plan).unwrap_or_else(|e| e.to_string());
                        let _ = save(&file, &answer);
                        let mut lock = channel.write().unwrap();
                        if let Ok(mut current) = serde_json::from_str::<V>(&lock)
                            && current["plan"]["day"] == plan["day"]
                        {
                            current["ai"] = json!(answer);
                            *lock = current.to_string()
                        }
                    });
                }
            }
        }
        pause(delay)
    }
}
#[test]
fn feed_is_read_only_and_conditional() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let feed = Arc::new(RwLock::new("{}".to_owned()));
    let get = |path: &str, headers: &str| {
        let mut s = TcpStream::connect(addr).unwrap();
        write!(s, "GET {path} HTTP/1.1\r\nHost: {HOST}\r\n{headers}\r\n").unwrap();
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
    *feed.write().unwrap() = "[]".into();
    assert!(get("/feed", &headers).ends_with("[]"));
}
