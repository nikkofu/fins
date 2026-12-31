//! One sequential market-data batch. No raw HTTP text or keys leave the adapter.
use super::*;
use records::requests::Issue;
use std::sync::atomic::{AtomicI64, Ordering};

type Response = std::result::Result<V, Issue>;
// Block this process too if the persistent marker cannot be saved.
static QUOTA_DAY: AtomicI64 = AtomicI64::new(-1);

pub(super) fn daily_limit(error: &(dyn std::error::Error + 'static)) -> bool {
    error.downcast_ref::<Issue>() == Some(&Issue::Quota)
}

pub(super) fn api_key(t: Time) -> Result<String> {
    let key = env::var("FUYAO_API_KEY").map_err(|_| "请设置 FUYAO_API_KEY")?;
    if key.is_empty() || !key.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("密钥格式错误".into());
    }
    let day = date(t);
    if QUOTA_DAY.load(Ordering::Relaxed) == day.parse::<i64>()?
        || fs::read_to_string("state/quota").ok().as_deref() == Some(day.as_str())
    {
        return Err(Issue::Quota.into());
    }
    Ok(key)
}

fn decode(raw: &[u8], exit: Option<i32>) -> Response {
    // curl appends its response status on a separate last line, including
    // for error pages that do not have the provider's normal JSON envelope.
    let (body, status) = raw
        .iter()
        .rposition(|b| *b == b'\n')
        .map(|n| raw.split_at(n))
        .map(|(body, tail)| {
            (
                body,
                std::str::from_utf8(&tail[1..])
                    .ok()
                    .and_then(|s| s.parse::<u16>().ok()),
            )
        })
        .unwrap_or((raw, None));
    let data = serde_json::from_slice::<V>(body).ok();
    let code = data.as_ref().and_then(|v| v["code"].as_i64());
    if code == Some(4001)
        && data
            .as_ref()
            .and_then(|v| v["message"].as_str())
            .is_some_and(|s| s.contains("daily_limited"))
    {
        return Err(Issue::Quota);
    }
    if code == Some(4001) || status == Some(429) {
        return Err(Issue::Rate);
    }
    if code == Some(2001) || status == Some(401) {
        return Err(Issue::Auth);
    }
    if code == Some(2003) || status == Some(403) {
        return Err(Issue::Permission);
    }
    if status.is_some_and(|s| s != 0 && !(200..300).contains(&s)) {
        return Err(Issue::Provider);
    }
    if exit != Some(0) {
        return Err(Issue::curl(exit));
    }
    let mut data = data.ok_or(Issue::Payload)?;
    if !matches!(status, Some(200..=299)) {
        return Err(Issue::Payload);
    }
    match code {
        Some(0) if !data["data"].is_null() => Ok(data["data"].take()),
        Some(3002) => Err(Issue::NotReady),
        Some(0) | None => Err(Issue::Payload),
        _ => Err(Issue::Provider),
    }
}

fn transport(url: &str, key: &str, timeout: &str) -> Response {
    let mut command = Command::new("/usr/bin/curl");
    #[cfg(test)]
    if url.starts_with("http://127.0.0.1:") {
        command.env("NO_PROXY", "*").env("no_proxy", "*");
    }
    let mut child = command
        .env_remove("FUYAO_API_KEY")
        .env_remove("TDX_API_KEY")
        .args([
            "-q",
            "-sS",
            "--max-time",
            timeout,
            "--max-filesize",
            "4194304",
            "--write-out",
            "\n%{http_code}",
            "-H",
            "@-",
            url,
        ])
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|_| Issue::Client)?;
    if writeln!(child.stdin.take().unwrap(), "X-api-key: {key}").is_err() {
        let _ = child.kill();
        let _ = child.wait();
        return Err(Issue::Client);
    }
    let out = child.wait_with_output().map_err(|_| Issue::Client)?;
    decode(&out.stdout, out.status.code())
}

// The interactive client has no exported key. Never pass it on argv or to a model.
pub(super) fn watch_snapshot(symbol: &str) -> Response {
    if !valid_symbol(symbol) || !config().is_ok_and(|c| c.symbols.iter().any(|s| s == symbol)) {
        return Err(Issue::Permission);
    }
    interactive_request(&format!("a-share/prices/snapshot?thscodes={symbol}"))
}
pub(super) fn watch_history(symbol: &str) -> Response {
    if !valid_symbol(symbol) || !config().is_ok_and(|c| c.symbols.iter().any(|s| s == symbol)) {
        return Err(Issue::Permission);
    }
    let t = now();
    let end = t.timestamp_millis();
    let start = (t - Duration::days(400)).timestamp_millis();
    interactive_request(&format!(
        "a-share/prices/historical?thscode={symbol}&interval=1d&start={start}&end={end}&adjust=none"
    ))
}
pub(super) fn sector_map(codes: &[String]) -> Response {
    if codes.is_empty() || !config().is_ok_and(|c| c.symbols == codes) {
        return Err(Issue::Permission);
    }
    interactive_request(&format!(
        "a-share-index/constituents/ths-index-list-by-stock?thscode={}",
        codes.join(",")
    ))
}
fn interactive_request(path: &str) -> Response {
    let day = date(now());
    if QUOTA_DAY.load(Ordering::Relaxed) == day.parse::<i64>().unwrap_or_default()
        || fs::read_to_string("state/quota").is_ok_and(|v| v.trim() == day)
    {
        return Err(Issue::Quota);
    }
    let env =
        provider::read_limited(std::path::Path::new(".env"), 65536).map_err(|_| Issue::Auth)?;
    let key = env
        .lines()
        .find_map(|s| s.strip_prefix("FUYAO_API_KEY="))
        .filter(|k| !k.is_empty() && k.bytes().all(|b| b.is_ascii_graphic()))
        .ok_or(Issue::Auth)?;
    request(path, key)
}
fn request(path: &str, key: &str) -> Response {
    let timeout = if path.contains("snapshot?limit=") {
        "45"
    } else {
        "15"
    };
    let response = transport(
        &format!("https://fuyao.aicubes.cn/api/{path}"),
        key,
        timeout,
    );
    if matches!(response, Err(Issue::Quota)) {
        let day = date(now());
        QUOTA_DAY.store(day.parse().unwrap_or_default(), Ordering::Relaxed);
        if save("state/quota", &day).is_err() {
            eprintln!("日额度标记无法保存，本进程当日暂停请求")
        }
    }
    response
}

pub(super) fn fetch(path: &str, key: &str) -> Response {
    records::REQUESTS.fetch_add(1, Ordering::Relaxed);
    let result = request(path, key);
    records::requests::record(path, result.as_ref().err().copied());
    result
}

fn batch(
    c: &Config,
    t: Time,
    mut send: impl FnMut(&str) -> Response,
    mut wait: impl FnMut(u64) -> Time,
) -> Result<V> {
    let day = date(t);
    let mut data = json!({});
    let mut retry = c.retry_transient;
    let mut initial = true;
    let mut attempt = |path: &str, critical: bool| -> Response {
        if !initial {
            wait(2);
        }
        initial = false;
        let first = send(path);
        if !critical || !retry || !first.as_ref().is_err_and(|issue| issue.transient()) {
            return first;
        }
        retry = false;
        let after = wait(3);
        if date(after) != day
            || session::schedule(t, true, false, c.interval_seconds).0
                != session::schedule(after, true, false, c.interval_seconds).0
        {
            return first;
        }
        let second = send(path);
        records::requests::retry(path, second.is_ok());
        second
    };
    for (name, path) in [
        (
            "calendar",
            format!(
                "a-share/calendar/trading-days?start_date={day}&end_date={}",
                date(t + Duration::days(21))
            ),
        ),
        (
            "hot",
            "a-share/special-data/hot-stock-list?period=day".into(),
        ),
        ("news", "news/flash/list?tag_id=21103&seq=0".into()),
    ] {
        data[name] = match attempt(&path, name == "calendar") {
            Ok(v) => v,
            Err(e) if e.stop_batch() => return Err(e.into()),
            Err(e) => json!({"error":e.message()}),
        }
    }
    let mut items = vec![];
    let mut timestamps = vec![];
    for symbol in &c.symbols {
        let snap = attempt(&format!("a-share/prices/snapshot?thscodes={symbol}"), true)?;
        let mut x = rows(&snap["item"])
            .iter()
            .find(|q| q["thscode"] == *symbol)
            .cloned()
            .unwrap_or_else(|| json!({"thscode":symbol}));
        x["asof"] = snap["timestamp"].clone();
        if let Some(ts) = snap["timestamp"].as_i64() {
            timestamps.push(ts)
        }
        items.push(x);
    }
    data["quotes"] = json!({"timestamp":timestamps.iter().min(),"item":items});
    Ok(data)
}

pub(super) fn collect(c: &Config, t: Time) -> Result<V> {
    let key = api_key(t)?;
    batch(
        c,
        t,
        |path| fetch(path, &key),
        |s| {
            pause(s);
            now()
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scenario(
        enabled: bool,
        errors: &[(usize, Issue)],
        after: Time,
    ) -> (Result<V>, Vec<String>, Vec<u64>) {
        let mut c: Config = toml::from_str(include_str!("../fins.example.toml")).unwrap();
        assert!(!c.retry_transient);
        c.retry_transient = enabled;
        let t: Time = "2026-12-28T14:59:45+08:00".parse().unwrap();
        let mut paths = vec![];
        let mut waits = vec![];
        let result = batch(
            &c,
            t,
            |path| {
                paths.push(path.to_string());
                if let Some((_, e)) = errors.iter().find(|(n, _)| *n == paths.len()) {
                    return Err(*e);
                }
                let symbol = path.split('=').next_back().unwrap();
                Ok(
                    json!({"timestamp":t.timestamp_millis(),"item":[{"thscode":symbol,"volume":10}]}),
                )
            },
            |delay| {
                waits.push(delay);
                after
            },
        );
        (result, paths, waits)
    }
    #[test]
    fn one_shared_retry_counts_every_request_and_respects_boundaries() {
        let same: Time = "2026-12-28T14:59:50+08:00".parse().unwrap();
        for issue in [Issue::Connect, Issue::Timeout, Issue::Dns, Issue::Transport] {
            let (r, paths, waits) = scenario(true, &[(4, issue)], same);
            assert_eq!(paths.len(), 7);
            assert_eq!(paths[3], paths[4]);
            assert_eq!(waits, [2, 2, 2, 3, 2, 2]);
            assert_eq!(rows(&r.unwrap()["quotes"]["item"]).len(), 3);
        }
        let (r, paths, waits) = scenario(true, &[(1, Issue::Connect), (5, Issue::Timeout)], same);
        assert!(r.is_err());
        assert_eq!(paths.len(), 5);
        assert_eq!(paths[0], paths[1]);
        assert_eq!(waits, [3, 2, 2, 2]);
        let (r, paths, _) = scenario(false, &[(4, Issue::Timeout)], same);
        assert!(r.is_err());
        assert_eq!(paths.len(), 4);
        let (r, paths, _) = scenario(true, &[(2, Issue::Dns), (3, Issue::Timeout)], same);
        assert_eq!(paths.len(), 6);
        assert!(r.unwrap()["news"]["error"].is_string());
        for at in [same + Duration::days(1), same + Duration::seconds(10)] {
            let (r, paths, _) = scenario(true, &[(4, Issue::Timeout)], at);
            assert!(r.is_err());
            assert_eq!(paths.len(), 4);
        }
    }

    #[test]
    fn rejected_responses_do_not_use_transport_retries() {
        let at: Time = "2026-12-28T14:59:50+08:00".parse().unwrap();
        for e in [Issue::Auth, Issue::Quota, Issue::Rate] {
            let (r, paths, waits) = scenario(true, &[(1, e)], at);
            let error = r.unwrap_err();
            assert_eq!(daily_limit(error.as_ref()), e == Issue::Quota);
            assert_eq!(paths.len(), 1);
            assert!(waits.is_empty());
        }
        for e in [
            Issue::Tls,
            Issue::TlsHandshake,
            Issue::Certificate,
            Issue::Permission,
            Issue::Payload,
            Issue::NotReady,
            Issue::Provider,
            Issue::Size,
        ] {
            let (r, paths, waits) = scenario(true, &[(4, e)], at);
            assert!(r.is_err());
            assert_eq!(paths.len(), 4);
            assert!(!waits.contains(&3));
        }
    }

    #[test]
    fn local_curl_preserves_http_status_and_never_returns_diagnostics() {
        use std::io::{BufRead, BufReader};
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/fixture", listener.local_addr().unwrap());
        let fixture = thread::spawn(move || {
            for (status, body) in [
                ("200 OK", r#"{"code":0,"data":{"ok":true}}"#),
                ("429 Too Many Requests", "<html>PRIVATE</html>"),
                (
                    "429 Too Many Requests",
                    r#"{"code":4001,"message":"daily_limited"}"#,
                ),
            ] {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(std::time::Duration::from_secs(3)))
                    .unwrap();
                let headers = BufReader::new(&socket)
                    .lines()
                    .map_while(|line| line.ok())
                    .take_while(|line| !line.is_empty())
                    .collect::<Vec<_>>();
                assert!(headers.iter().any(|line| line == "X-api-key: synthetic"));
                write!(
                    socket,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        assert_eq!(transport(&url, "synthetic", "3").unwrap()["ok"], true);
        assert_eq!(transport(&url, "synthetic", "3"), Err(Issue::Rate));
        assert_eq!(transport(&url, "synthetic", "3"), Err(Issue::Quota));
        fixture.join().unwrap();
    }

    #[test]
    fn classify_http_errors_even_without_a_json_body() {
        let cases = [
            ("<html>PRIVATE</html>\n429", 0, Issue::Rate),
            ("PRIVATE\n429", 28, Issue::Rate),
            ("{}\n401", 0, Issue::Auth),
            ("{}\n403", 0, Issue::Permission),
            ("{\"code\":2003}\n200", 0, Issue::Permission),
            ("{\"code\":2001}\n200", 0, Issue::Auth),
            ("{\"code\":3002}\n200", 0, Issue::NotReady),
            (
                "{\"code\":4001,\"message\":\"daily_limited\"}\n429",
                0,
                Issue::Quota,
            ),
            (
                "{\"code\":4001,\"message\":\"rate_limited\"}\n200",
                0,
                Issue::Rate,
            ),
            ("{\"code\":0,\"data\":{}}\n500", 0, Issue::Provider),
            ("{\"code\":0}\n200", 0, Issue::Payload),
            ("{bad\n200", 0, Issue::Payload),
            ("\n000", 28, Issue::Timeout),
        ];
        for (raw, exit, issue) in cases {
            let error = decode(raw.as_bytes(), Some(exit)).unwrap_err();
            assert_eq!(error, issue);
            assert!(!error.message().contains("PRIVATE"));
        }
        assert_eq!(
            decode(b"{\"code\": 0,\n\"data\":{\"ok\":true}}\n\n200", Some(0)).unwrap(),
            json!({"ok":true})
        );
    }
}
