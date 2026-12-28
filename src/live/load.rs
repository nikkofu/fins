//! Synthetic release-mode resource check. The launcher supplies an empty directory.
//! The HTTP client and the local scheduler share one process for this measurement.
use super::*;
use std::sync::atomic::Ordering;
use std::time::Instant;

fn memory() -> Result<u64> {
    let result = Command::new("/bin/ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()?;
    if !result.status.success() {
        return Err("RSS measurement failed".into());
    }
    Ok(std::str::from_utf8(&result.stdout)?.trim().parse()?)
}

fn history(symbols: &[String]) -> Result<()> {
    let mut bars = json!({});
    for (i, symbol) in symbols.iter().enumerate() {
        let mut series = Vec::new();
        for n in 0..300 {
            let ts = (now() - Duration::days(300 - n)).timestamp_millis();
            let close = (10. + (n as f64 * 0.13 + i as f64).sin()) * (i + 1) as f64;
            series.push(json!([
                ts,
                close - 0.25,
                close + 0.5,
                close - 0.5,
                close,
                100000 + n * 7
            ]));
        }
        bars[symbol] = json!(series);
    }
    save("state/history.json", &bars.to_string())
}

fn config_fixture(n: usize) -> Result<Config> {
    let symbols = (0..n)
        .map(|i| format!("{:06}.SH", 600000 + i))
        .collect::<Vec<_>>();
    let text = format!(
        "symbols={}\ngoal=\"合成压力测试\"\nmin_gain=0.5\nmax_gain=4.0\nmin_breadth=0.5\ninterval_seconds=300\n",
        json!(symbols)
    );
    fs::write("fins.toml", text)?;
    fs::write(
        "agents.toml",
        "max_parallel=2\ndaily_calls=0\nmax_input_chars=1000\n[limits]\n[agents]\n",
    )?;
    config()
}

#[test]
#[ignore = "dedicated test process via python3 scripts/load_check.py"]
fn local_refresh() -> Result<()> {
    let dir = env::current_dir()?;
    if dir.as_os_str() != env::var_os("FINS_LOAD_DIR").ok_or("missing isolated directory")?
        || !dir
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("fins-load-"))
        || dir.read_dir()?.next().is_some()
    {
        return Err("requires an empty temporary workspace".into());
    }
    let rounds = env::var("FINS_LOAD_ROUNDS")?.parse::<usize>()?;
    let symbols = env::var("FINS_LOAD_SYMBOLS")?.parse::<usize>()?;
    assert!((20..=2000).contains(&rounds) && (1..=20).contains(&symbols));
    fs::create_dir("state")?;
    let writer = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open("state/writer.lock")?;
    writer.try_lock()?;
    let c = config_fixture(symbols)?;
    history(&c.symbols)?;
    let feed = Feed::default();
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    let target = feed.clone();
    let scheduler = agents::start(false, move |board| {
        assert_eq!(board["calls"], 0);
        assert_eq!(rows(&board["items"]).len(), 11);
        merge_board(&target, board);
        sender.send(()).unwrap();
    })?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;
    let workers = clients(&feed)?;
    let runner = thread::spawn(move || {
        for connection in listener.incoming().take(2 * rounds) {
            workers.send(connection.unwrap()).unwrap();
        }
    });
    let mut tag = String::new();
    let mut payload = 0usize;
    let mut times = Vec::new();
    let mut measurements = vec![];
    let stride = (rounds / 10).max(1);
    for index in 1..=rounds {
        let start = Instant::now();
        scheduler.replace(None)?;
        let t = now();
        let mut sample = demo(&c, t);
        sample["quotes"]["item"][0]["volume"] = json!(10000 + index);
        process_snapshot(&c, sample, t)?;
        let request = publish(&feed, &c, "已同步", 300);
        scheduler.replace(Some(request))?;
        receiver.recv_timeout(std::time::Duration::from_secs(10))?;
        payload = payload.max(feed.read().unwrap().body.len());
        {
            let next = tui::workspace_feed(&mut tag, &V::Null, addr)?.ok_or("unexpected 304")?;
            assert_eq!(rows(&next["quotes"]["item"]).len(), symbols);
            assert_eq!(next["quotes"]["item"][0]["volume"], 10000 + index);
            assert_eq!(rows(&next["bars"][&c.symbols[0]]).len(), 300);
            assert_eq!(next["agents"]["running"], 0);
            assert!(tui::workspace_feed(&mut tag, &next, addr)?.is_none());
        }
        times.push(start.elapsed().as_micros() as u64);
        if index == 1 || index == rounds || index % stride == 0 {
            measurements.push(json!({"round":index,"rss_kib":memory()?}));
        }
    }
    runner.join().unwrap();
    times.sort_unstable();
    assert_eq!(records::REQUESTS.load(Ordering::Relaxed), 0);
    let peak = measurements
        .iter()
        .filter_map(|row| row["rss_kib"].as_u64())
        .max();
    println!(
        "FINS_LOAD {}",
        json!({"build":env!("FINS_BUILD"),"rounds":rounds,"symbols":symbols,
        "bars_per_symbol":300,"model_calls":0,"provider_requests":0,"http_responses":rounds*2,
        "cache_hits":rounds,"rss_samples":measurements,"sampled_peak_kib":peak,"max_feed_bytes":payload,
        "p50_us":times[(rounds-1)/2],"p95_us":times[(rounds*95).div_ceil(100)-1]})
    );
    Ok(())
}
