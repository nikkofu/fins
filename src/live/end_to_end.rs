//! Offline end-to-end check, run in a new process so no user data is read or written.
use super::*;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};

const TEST: &str = "live::end_to_end::isolated_stack";

#[test]
fn isolated_stack() {
    if env::var_os("FINS_STACK_CHILD").is_some() {
        // Refuse to use the real project even when the test marker leaks into the environment.
        let cwd = env::current_dir().unwrap();
        assert!(
            cwd.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("fins-stack-")
        );
        assert!(cwd.read_dir().unwrap().next().is_none());
        fs::create_dir("state").unwrap();
        exercise().unwrap();
        return;
    }
    let dir = env::temp_dir().join(format!(
        "fins-stack-{}-{}",
        std::process::id(),
        now().timestamp_millis()
    ));
    fs::create_dir(&dir).unwrap();
    let mut cmd = Command::new(env::current_exe().unwrap());
    cmd.current_dir(&dir)
        .args(["--exact", TEST, "--nocapture"])
        .env_remove("FUYAO_API_KEY")
        .env("FINS_STACK_CHILD", "1")
        .stdin(Stdio::null());
    let result = cmd.output();
    fs::remove_dir_all(&dir).unwrap();
    let output = result.unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "child failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn exercise() -> Result<()> {
    let c: Config = toml::from_str(include_str!("../../fins.example.toml"))?;
    let t: Time = "2026-12-25T15:10:00+08:00".parse()?;
    let next: Time = "2026-12-28T10:00:00+08:00".parse()?;
    let secret = "local-SAMPLE-do-not-share";
    fs::write(".env", format!("FUYAO_API_KEY={secret}"))?;
    fs::write(
        "state/local-flows.csv",
        format!(
            "source,thscode,asof,main_net_yuan\nlocal-e2e,{},2026-12-24,555123.19\n",
            c.symbols[0]
        ),
    )?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;
    let feed = Feed::default();
    let workers = clients(&feed)?;
    let running = Arc::new(AtomicBool::new(true));
    let work = running.clone();
    listener.set_nonblocking(true)?;
    let server = thread::spawn(move || {
        while work.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((s, _)) => {
                    let _ = workers.try_send(s);
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(std::time::Duration::from_millis(3))
                }
                Err(_) => break,
            }
        }
    });
    let get = |path: &str, host: String| -> Result<String> {
        let mut sock = TcpStream::connect(addr)?;
        sock.set_read_timeout(Some(std::time::Duration::from_secs(3)))?;
        write!(
            sock,
            "GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"
        )?;
        let mut raw = String::new();
        sock.read_to_string(&mut raw)?;
        Ok(raw)
    };
    let mut tag = String::new();
    // Zero pre-open turnover must not discard today's news or present a trade.
    let pre = t.with_hour(9).unwrap().with_minute(19).unwrap();
    let mut waiting = demo(&c, pre);
    for row in waiting["quotes"]["item"].as_array_mut().unwrap() {
        row["volume"] = json!(0);
        row["last_price"] = json!(0);
    }
    waiting["hot"]["timestamp"] = json!(pre.timestamp_millis());
    waiting["news"]["items"][0]["create_time_ms"] = json!(pre.timestamp_millis());
    process_snapshot(&c, waiting, pre)?;
    let restricted = publish(&feed, &c, "已同步", 600);
    let pre_feed = tui::feed_at(&mut tag, addr)?.unwrap();
    assert_eq!(pre_feed["status"], "盘前等待有效报价 · 保留资讯");
    assert_eq!(pre_feed["plan"]["quote_state"], "awaiting_open");
    assert!(pre_feed["plan"]["breadth"].is_null());
    assert!(!rows(&pre_feed["news"]).is_empty() && !rows(&pre_feed["hot"]).is_empty());
    assert_eq!(chief::plan(&restricted, pre, &V::Null)["priority"], 0);
    let evidence = agents::evidence_for(&restricted, pre);
    for (name, note, active) in evidence {
        assert_eq!(active, matches!(name, "news" | "heat"), "{name}");
        assert!(!note.contains("0/0") && !note.contains("+0.00%"));
    }
    let mut outdated = restricted.clone();
    outdated["news"][0][0] = V::Null;
    outdated["heatTime"] = json!((pre - Duration::hours(25)).timestamp_millis());
    assert!(
        agents::evidence_for(&outdated, pre)
            .iter()
            .all(|(_, _, ready)| !*ready)
    );
    let screen = tui::test_page(pre_feed, 0);
    assert!(
        !screen.contains("最新 0")
            && screen.contains("盘前快照无有效报价")
            && screen.contains("最新 —")
    );
    assert!(!std::path::Path::new("state/20261225-close.json").exists());
    // Pre-close, valid close, network failure, resumed next session and close.
    for time in [t - Duration::hours(1), t] {
        let mut sample = demo(&c, time);
        sample["news"]["items"][0]["title"] = json!("Fixture: </script><script>bad()</script>");
        process_snapshot(&c, sample, time)?;
        let restricted = publish(&feed, &c, "已同步", 300);
        let current = tui::feed_at(&mut tag, addr)?.unwrap();
        assert_eq!(current["plan"]["confirmed"], time == t);
        assert!(tui::feed_at(&mut tag, addr)?.is_none());
        assert!(!current.to_string().contains(secret));
        assert!(restricted.get("bars").is_none());
        assert!(restricted.get("flows").is_none() && !restricted.to_string().contains("local-e2e"));
        assert_eq!(current["flows"][0]["covered"], 1);
        assert_eq!(current["plan"]["screens"].as_array().unwrap().len(), 3);
    }
    let mut workspace_tag = String::new();
    assert!(tui::workspace_feed(&mut workspace_tag, &V::Null, addr).is_err());
    let writer = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open("state/writer.lock")?;
    writer.try_lock()?;
    let saved = tui::workspace_feed(&mut workspace_tag, &V::Null, addr)?.unwrap();
    assert!(tui::workspace_feed(&mut workspace_tag, &saved, addr)?.is_none());
    let local = "state/20261225.json";
    let raw = fs::read_to_string(local)?;
    let mut other: V = serde_json::from_str(&raw)?;
    other["inputs"]["quotes"]["item"][0]["volume"] = json!(123);
    save(local, &other.to_string())?;
    assert!(tui::workspace_feed(&mut workspace_tag, &saved, addr).is_err());
    assert!(tui::workspace_feed(&mut String::new(), &V::Null, addr).is_err());
    save(local, &raw)?;
    drop(writer);
    assert!(tui::workspace_feed(&mut workspace_tag, &saved, addr).is_err());
    // A pre-connected browser socket may not yet have sent its request.
    let idle = [
        TcpStream::connect(addr)?,
        TcpStream::connect(addr)?,
        TcpStream::connect(addr)?,
    ];
    assert!(tui::feed_at(&mut tag, addr)?.is_none());
    drop(idle);
    assert!(get("/.env", addr.to_string())?.contains("404 Not Found"));
    assert!(get("/feed", addr.to_string())?.contains("404 Not Found"));
    assert!(get("/feed", "127.0.0.1:1".into())?.contains("400 Bad Request"));
    assert!(get("/", format!("{addr}\r\nHost: {addr}"))?.contains("400 Bad Request"));
    let page = get("/", addr.to_string())?;
    assert!(
        page.starts_with("HTTP/1.1 200") && !page.contains("local-e2e") && !page.contains(secret)
    );
    let close: V = serde_json::from_str(&feed.read().unwrap().body)?;
    let report = tui::test_page(close.clone(), 5);
    assert!(report.contains("候选 2") && report.contains("20261228"));
    assert_eq!(rows(&close["plan"]["plans"]).len(), 2);
    desk::render()?;
    let exported = fs::read_to_string("state/desk.html")?;
    assert!(
        !exported.contains("local-e2e")
            && !exported.contains(secret)
            && !exported.contains("<script>bad()")
    );
    if env::var("FINS_CHECK_BROWSER").as_deref() == Ok("1") {
        let profile = env::current_dir()?.join("chrome");
        let browser = env::var("CHROME").unwrap_or_else(|_| {
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome".into()
        });
        let result = Command::new(browser)
            .args([
                "--headless",
                "--disable-background-networking",
                "--no-first-run",
                "--disable-gpu",
                "--virtual-time-budget=2500",
                "--dump-dom",
            ])
            .arg(format!("--user-data-dir={}", profile.display()))
            .arg(format!("http://{addr}/"))
            .output()?;
        let dom = String::from_utf8(result.stdout)?;
        assert!(
            result.status.success()
                && dom.contains("候选 2 只")
                && dom.contains("local-e2e")
                && dom.contains("20261228")
                && !dom.contains(secret)
        );
    }
    publish(&feed, &c, "采集失败 · 仅显示缓存", 300);
    let failed = tui::feed_at(&mut tag, addr)?.unwrap();
    assert_eq!(failed["plan"], close["plan"]);
    assert!(failed["agents"]["error"].is_string());
    let confirmed = records::close(Some("20261225"))?;
    assert_eq!(confirmed["plan"]["plans"], close["plan"]["plans"]);
    let mut degraded = demo(&c, t + Duration::hours(1));
    degraded["calendar"] = V::Null;
    process_snapshot(&c, degraded, t + Duration::hours(1))?;
    assert_eq!(records::close(Some("20261225"))?, confirmed);
    assert_eq!(desk::payload()?["plan"]["open"], false);
    assert!(records::close(Some("../.env")).is_err());
    let mut live = demo(&c, next);
    live["quotes"]["item"][0]["high_price"] = json!(12.);
    live["quotes"]["item"][0]["last_price"] = json!(11.5);
    process_snapshot(&c, live, next)?;
    publish(&feed, &c, "已同步", 300);
    let recovered = tui::feed_at(&mut tag, addr)?.unwrap();
    assert_eq!(recovered["tracking"][0]["status"], "突破");
    assert!(recovered["agents"]["error"].is_null());
    assert!(tui::test_page(recovered, 5).contains("跟踪"));
    let due = followup::due(next)?;
    assert_eq!(due["source_day"], "20261225");
    assert_eq!(due["target_day"], "20261228");
    assert_eq!(due["outcomes"][0]["observed"], "观察到突破");
    assert!(followup::due(next - Duration::days(1))?.is_null());
    let end = next + Duration::hours(6);
    process_snapshot(&c, demo(&c, end), end)?;
    let mut request = publish(&feed, &c, "已同步", 300);
    let final_day = tui::feed_at(&mut tag, addr)?.unwrap();
    assert_eq!(final_day["tracking"][0]["status"], "突破");
    assert_eq!(final_day["tracking"][1]["status"], "到期未观察到越界");
    assert_eq!(records::REQUESTS.load(Ordering::Relaxed), 0);
    // The collector uses today's clock for dispatch, so exercise its actual runtime path
    // with a new fixture after the fixed-date next-session assertions.
    let live_time = now();
    request["captured"] = json!(live_time.to_rfc3339());
    request["plan"]["day"] = json!(date(live_time));
    let (send, recv) = std::sync::mpsc::channel();
    let scheduler = agents::start(false, move |board| {
        let _ = send.send(board);
    })?;
    scheduler.replace(Some(request))?;
    let board = recv.recv_timeout(std::time::Duration::from_secs(3))?;
    assert_eq!(board["calls"], 0);
    assert_eq!(rows(&board["items"]).len(), 11);
    assert!(!board.to_string().contains("local-e2e"));
    let audit = audit::read(&date(live_time))?;
    assert_eq!(audit["calls"], 0);
    assert_eq!(audit["token_totals_match"], true);
    assert_eq!(records::REQUESTS.load(Ordering::Relaxed), 0);
    running.store(false, Ordering::Relaxed);
    server.join().unwrap();
    assert!(tui::feed_at(&mut tag, addr).is_err());
    Ok(())
}
