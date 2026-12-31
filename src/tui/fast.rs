//! Opt-in watchlist snapshots and local authorized push. Neither can write the collector's evidence.
mod east;
mod fields;
mod health;
use super::*;
use std::{collections::BTreeMap, os::unix::net::UnixStream, sync::mpsc};
type Batch = std::result::Result<Vec<V>, &'static str>;
pub(super) fn ticker(code: &str) -> Option<String> {
    if !valid_symbol(code) {
        return None;
    }
    Some(format!("{}{}", code[7..].to_ascii_lowercase(), &code[..6]))
}
fn parse_line(raw: &str, codes: &[String]) -> Option<V> {
    let (name, body) = raw.trim().strip_prefix("v_")?.split_once("=\"")?;
    let sym = codes.iter().find(|s| ticker(s).as_deref() == Some(name))?;
    let parts: Vec<_> = body.strip_suffix("\";")?.split('~').collect();
    if parts.len() < 35 || parts[2] != &sym[..6] {
        return None;
    }
    let n = |i: usize| parts[i].parse::<f64>().ok().filter(|v| v.is_finite());
    let t = chrono::NaiveDateTime::parse_from_str(parts[30], "%Y%m%d%H%M%S")
        .ok()?
        .and_local_timezone(*now().offset())
        .single()?;
    let prev = n(4)?;
    let last = n(3)?;
    let pct = n(32)?;
    if prev <= 0. || ((last / prev - 1.) * 100. - pct).abs() > 0.06 {
        return None;
    }
    let v = parts[6].parse::<u64>().ok()?.checked_mul(100)?;
    let mut row = json!({"thscode":sym,"last_price":last,"prev_price":prev,"open_price":n(5)?,"high_price":n(33)?,"low_price":n(34)?,"volume":v,"price_change_ratio_pct":pct,"asof":t.timestamp_millis(),"fast_source":"腾讯"});
    let (_, _, high, low, _) = screen::valid_bar(&row)?;
    if !(low..=high).contains(&row["open_price"].as_f64()?) {
        return None;
    }
    fields::extend(&mut row, &parts);
    Some(row)
}
pub(super) fn fetch_batch(codes: Vec<String>) -> Batch {
    let ids = codes.iter().filter_map(|s| ticker(s)).collect::<Vec<_>>();
    if ids.is_empty() || ids.len() > 20 {
        return Err("自选代码无效");
    }
    let url = format!("https://qt.gtimg.cn/q={}", ids.join(","));
    let bytes = request(&url)?;
    let (body, _, _) = encoding_rs::GBK.decode(&bytes);
    let quotes = body
        .lines()
        .filter_map(|line| parse_line(line, &codes))
        .collect::<Vec<_>>();
    if quotes.is_empty() {
        Err("未收到有效报价")
    } else {
        Ok(quotes)
    }
}
pub(super) fn request(url: &str) -> std::result::Result<Vec<u8>, &'static str> {
    let raw = Command::new("/usr/bin/curl")
        .env_clear()
        .args([
            "-q",
            "-sS",
            "--max-time",
            "4",
            "--max-filesize",
            "131072",
            "-w",
            "\n%{http_code}",
            url,
        ])
        .output()
        .map_err(|_| "连接失败")?;
    let n = raw
        .stdout
        .iter()
        .rposition(|c| *c == b'\n')
        .ok_or("请求失败")?;
    let status = std::str::from_utf8(&raw.stdout[n + 1..]).map_err(|_| "请求失败")?;
    match status {
        "000" if raw.status.code() == Some(52) => return Err("服务器未返回数据"),
        "401" | "403" => return Err("无权限，已停止"),
        "429" => return Err("请求过多，稍后重试"),
        "200" if raw.status.success() => (),
        _ => return Err("行情暂不可用"),
    }
    Ok(raw.stdout[..n].to_vec())
}
fn pushed(row: &V) -> Option<V> {
    let code = row["thscode"].as_str()?;
    if !valid_symbol(code) || row["volume"].as_u64()? == 0 {
        return None;
    }
    let (last, pct, high, low, vol) = screen::valid_bar(row)?;
    let prev = row["prev_price"].as_f64()?;
    let open = row["open_price"].as_f64()?;
    if prev <= 0. || !(low..=high).contains(&open) || ((last / prev - 1.) * 100. - pct).abs() > 0.06
    {
        return None;
    }
    let mut quote = json!({"thscode":code,"last_price":last,"prev_price":prev,"open_price":open,"high_price":high,"low_price":low,"volume":vol,"price_change_ratio_pct":pct,"asof":row["asof"].as_i64()?,"push":true,"fast_source":"本地推送"});
    if row["provider"] == "tdx" {
        quote["fast_source"] = json!("通达信");
        for side in ["bids", "asks"] {
            let mut levels = Vec::new();
            let mut last = None;
            for level in rows(&row[side]).iter().take(5) {
                let Some(p) = level[0].as_f64().filter(|v| *v > 0.) else {
                    break;
                };
                let Some(n) = level[1].as_u64().filter(|v| *v > 0) else {
                    break;
                };
                if last.is_some_and(|prev| if side == "bids" { p >= prev } else { p <= prev }) {
                    break;
                }
                levels.push(json!([p, n]));
                last = Some(p);
            }
            quote[side] = json!(levels);
        }
        if let (Some(b), Some(a)) = (quote["bids"][0][0].as_f64(), quote["asks"][0][0].as_f64())
            && b >= a
        {
            quote["bids"] = V::Null;
            quote["asks"] = V::Null;
        }
        for k in ["limit_up", "limit_down"] {
            if let Some(n) = row[k].as_f64().filter(|v| *v > 0.) {
                quote[k] = json!(n)
            }
        }
    }
    Some(quote)
}
fn subscribe(codes: Vec<String>, tx: mpsc::SyncSender<Batch>) {
    let run = || -> Result<()> {
        let socket = UnixStream::connect("state/quotes.sock")?;
        receive(socket, codes, tx)
    };
    let _ = run();
}
fn receive(mut socket: UnixStream, codes: Vec<String>, tx: mpsc::SyncSender<Batch>) -> Result<()> {
    socket.set_read_timeout(Some(Wait::from_secs(15)))?;
    socket.set_write_timeout(Some(Wait::from_secs(2)))?;
    writeln!(socket, "{}", json!({"subscribe":codes}))?;
    let mut reader = BufReader::new(socket);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        reader.by_ref().take(65537).read_until(b'\n', &mut buf)?;
        if buf.len() > 65536 || buf.last() != Some(&b'\n') {
            break;
        }
        let batch: V = serde_json::from_slice(&buf)?;
        let list = rows(&batch["item"]);
        if list.len() > 20 {
            break;
        }
        let values = list
            .iter()
            .filter_map(pushed)
            .filter(|q| codes.iter().any(|s| q["thscode"] == *s))
            .collect::<Vec<_>>();
        if !values.is_empty() {
            tx.send(Ok(values))?;
        }
    }
    Ok(())
}
#[derive(Default)]
pub(super) struct Fast {
    pub enabled: bool,
    east: east::East,
    health: BTreeMap<String, health::Health>,
    requested: Vec<String>,
    base: Option<V>,
    codes: Vec<String>,
    quotes: BTreeMap<String, V>,
    held: BTreeMap<(i64, String), V>,
    http: Option<mpsc::Receiver<Batch>>,
    stream: Option<mpsc::Receiver<Batch>>,
    next: Option<Instant>,
    retry: Option<Instant>,
    blocked: bool,
    failures: u32,
    status: &'static str,
    stream_status: &'static str,
    pub latency: Option<i64>,
    pub elapsed: Option<u128>,
    started: Option<Instant>,
}
impl Fast {
    pub fn restore(&mut self, d: &mut V) {
        if let Some(items) = self.base.take() {
            d["quotes"]["item"] = items
        }
    }
    pub fn available(&self) -> bool {
        self.base.is_some()
    }
    pub fn active(&self) -> bool {
        self.http.is_some() || self.stream.is_some() || self.east.busy()
    }
    pub fn quality(&self, s: &str) -> Vec<String> {
        self.health
            .get(s)
            .map(health::Health::lines)
            .unwrap_or_default()
    }
    pub fn label(&self) -> String {
        let mut parts = vec![];
        if self.enabled {
            parts.push(format!("腾讯 · {}", self.status));
        }
        if !self.east.status.is_empty() {
            parts.push(format!("东财 · {}", self.east.status));
        }
        if !self.stream_status.is_empty() {
            parts.push(self.stream_status.to_owned());
        }
        if !self.held.is_empty() {
            parts.push("报价时间略超前，等待本机时钟".into());
        }
        if let Some(ms) = self.elapsed {
            parts.push(format!("请求 {ms} ms"))
        }
        if let Some(ms) = self.latency {
            parts.push(format!("最近报价显示时相差 {ms} ms"))
        }
        parts.join("   ")
    }
    fn accept(&mut self, batch: Vec<V>, t: Time) -> usize {
        let mut changed = 0;
        for q in batch {
            let Some(code) = q["thscode"].as_str() else {
                continue;
            };
            let Some(at) = stamp(&q["asof"]) else {
                continue;
            };
            if !self.codes.iter().any(|s| s == code)
                || !session::fresh(t, at)
                || (t - at).num_milliseconds() >= 30000
                || self
                    .quotes
                    .get(code)
                    .is_some_and(|old| old["asof"].as_i64() >= q["asof"].as_i64())
            {
                continue;
            }
            if at > t {
                if self.held.len() < 240 {
                    self.held
                        .insert((at.timestamp_millis(), code.to_owned()), q);
                }
                continue;
            }
            self.latency = Some((t - at).num_milliseconds());
            self.quotes.insert(code.to_owned(), q);
            changed += 1
        }
        changed
    }
    pub fn poll(&mut self, d: &mut V, t: Time, stream: bool) {
        if !self.enabled && !stream {
            self.stream = None;
            self.stream_status = "";
            return;
        }
        if !session::trading(t)
            || t.hour() >= 15
            || d["plan"]["day"] != date(t)
            || d["plan"]["open"] != true
        {
            self.status = "等待交易时段";
            self.latency = None;
            self.elapsed = None;
            self.stream_status = if stream { "推送等待开盘" } else { "" };
            self.stream = None;
            self.http = None;
            self.held.clear();
            self.quotes.clear();
            self.east.reset();
            return;
        }
        let codes: Vec<String> = rows(&d["quotes"]["item"])
            .iter()
            .map(|q| clean(&q["thscode"]))
            .filter(|s| valid_symbol(s))
            .take(20)
            .collect();
        if self.codes != codes {
            if !config().is_ok_and(|c| c.symbols == codes) {
                self.status = "请核对自选配置";
                return;
            }
            self.stream = None;
            self.retry = None;
            self.codes = codes;
            self.health.retain(|s, _| self.codes.contains(s));
            self.quotes.retain(|s, _| self.codes.contains(s));
            self.held.retain(|(_, s), _| self.codes.contains(s));
        }
        if self.codes.is_empty() {
            return;
        }
        if !stream {
            self.stream = None;
            self.stream_status = "";
            self.quotes.retain(|_, q| q["push"] != true);
            self.held.retain(|_, q| q["push"] != true);
        }
        if stream && self.stream.is_none() && self.retry.is_none_or(|due| Instant::now() >= due) {
            let (tx, rx) = mpsc::sync_channel(8);
            let pool = self.codes.clone();
            self.stream = Some(rx);
            self.stream_status = "正在连接推送";
            thread::spawn(move || subscribe(pool, tx));
        }
        for _ in 0..8 {
            match self.stream.as_ref().map(|rx| rx.try_recv()) {
                Some(Ok(Ok(items))) => {
                    for row in &items {
                        if row["fast_source"] == "通达信"
                            && let Some(code) = row["thscode"].as_str()
                        {
                            self.health
                                .entry(code.to_owned())
                                .or_default()
                                .push(code, row, t);
                            self.stream_status = "通达信推送已连接";
                        }
                    }
                    if self.accept(items, t) > 0 {
                        if self.stream_status != "通达信推送已连接" {
                            self.stream_status = "本地推送已连接";
                        }
                        break;
                    }
                }
                Some(Err(mpsc::TryRecvError::Disconnected)) => {
                    self.stream = None;
                    self.stream_status = "推送断开，等待重连";
                    self.retry = Some(Instant::now() + Wait::from_secs(5));
                    break;
                }
                _ => break,
            }
        }
        if let Some(rx) = &self.http {
            let result = match rx.try_recv() {
                Ok(v) => Some(v),
                Err(mpsc::TryRecvError::Disconnected) => Some(Err("请求中断")),
                Err(_) => None,
            };
            if let Some(batch) = result {
                self.http = None;
                for s in &self.requested {
                    if self.codes.contains(s) {
                        self.health
                            .entry(s.clone())
                            .or_default()
                            .record(false, s, &batch, t);
                    }
                }
                self.elapsed = self.started.take().map(|t| t.elapsed().as_millis());
                let delay = match batch {
                    Ok(items) => {
                        let count = items.len();
                        let n = self.accept(items, t);
                        self.failures = 0;
                        self.status = if n == 0 {
                            "暂无更新"
                        } else if count < self.codes.len() {
                            "部分更新"
                        } else {
                            "已更新"
                        };
                        5
                    }
                    Err(e) => {
                        self.status = e;
                        self.blocked = e == "无权限，已停止";
                        self.failures = (self.failures + 1).min(5);
                        if e == "请求过多，稍后重试" {
                            120
                        } else {
                            5 << self.failures
                        }
                    }
                };
                self.next = Some(Instant::now() + Wait::from_secs(delay));
            }
        }
        if self.enabled
            && !self.blocked
            && self.http.is_none()
            && self.next.is_none_or(|due| Instant::now() >= due)
        {
            let (tx, rx) = mpsc::sync_channel(1);
            self.http = Some(rx);
            self.started = Some(Instant::now());
            let pool = self.codes.clone();
            self.requested = pool.clone();
            self.status = "查询中";
            thread::spawn(move || {
                let _ = tx.send(fetch_batch(pool));
            });
        }
        if self.enabled {
            self.east
                .poll(&self.codes, &self.quotes, t, &mut self.health);
        }
        self.apply(d, t);
    }
    fn apply(&mut self, d: &mut V, t: Time) {
        if !self.held.is_empty() {
            let due = self
                .held
                .extract_if(.., |_, q| q["asof"].as_i64() <= Some(t.timestamp_millis()))
                .map(|(_, v)| v)
                .collect();
            if self.accept(due, t) > 0 && self.status == "暂无更新" {
                self.status = "已更新";
            }
        }
        self.quotes.retain(|_, q| {
            stamp(&q["asof"]).is_some_and(|at| (0..30_000).contains(&(t - at).num_milliseconds()))
        });
        if self.quotes.is_empty() && self.east.empty() {
            self.latency = None;
            return;
        }
        self.base = Some(d["quotes"]["item"].clone());
        if let Some(items) = d["quotes"]["item"].as_array_mut() {
            for row in items {
                let code = clean(&row["thscode"]);
                if let Some(q) = self.east.select(&code, self.quotes.get(&code))
                    && (q["asof"].as_i64() > row["asof"].as_i64()
                        || q["asof"] == row["asof"]
                            && q["push"] != true
                            && (q["conflict"] == true
                                || q["last_price"].as_f64() == row["last_price"].as_f64()))
                {
                    *row = q;
                }
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_push_subscribes_filters_and_recovers() {
        let (mut a, b) = UnixStream::pair().unwrap();
        let (tx, rx) = mpsc::sync_channel(8);
        let worker = thread::spawn(move || receive(b, vec!["600000.SH".into()], tx).is_ok());
        let mut sub = String::new();
        BufReader::new(&a).read_line(&mut sub).unwrap();
        assert_eq!(
            serde_json::from_str::<V>(&sub).unwrap(),
            json!({"subscribe":["600000.SH"]})
        );
        let t: Time = "2026-12-30T10:01:30+08:00".parse().unwrap();
        let q = |s: &str| json!({"thscode":s,"last_price":10,"prev_price":10,"open_price":10,"high_price":11,"low_price":9,"volume":100,"price_change_ratio_pct":0,"asof":t.timestamp_millis()});
        writeln!(a, "{}", json!({"item":[q("600000.SH"),q("000001.SZ")]})).unwrap();
        drop(a);
        let items = rx.recv_timeout(Wait::from_secs(2)).unwrap().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["push"], true);
        assert!(worker.join().unwrap());
        let mut f = Fast {
            codes: vec!["600000.SH".into()],
            stream: Some(rx),
            ..Default::default()
        };
        let mut d = json!({"quotes":{"item":[q("600000.SH")]},"plan":{"day":date(t),"open":true}});
        f.poll(&mut d, t, true);
        assert!(f.stream.is_none() && f.retry.is_some());
        assert_eq!(f.accept(items.clone(), t + Duration::seconds(31)), 0);
        assert_eq!(f.accept(items, t), 1);
    }
    #[test]
    fn hold_slight_clock_skew_without_early_signal() {
        let t: Time = "2026-12-30T10:00:00+08:00".parse().unwrap();
        let mut f = Fast {
            codes: vec!["X".into()],
            ..Default::default()
        };
        let mut d = json!({"quotes":{"item":[{"thscode":"X"}]}});
        let q = |offset| json!({"thscode":"X","asof":t.timestamp_millis()+offset,"last_price":10});
        assert_eq!(f.accept(vec![q(2000_i64), q(15000_i64)], t), 0);
        f.apply(&mut d, t);
        assert!(d["quotes"]["item"][0]["last_price"].is_null());
        f.apply(&mut d, t + Duration::seconds(2));
        assert_eq!(d["quotes"]["item"][0]["last_price"], 10);
        assert!(f.held.is_empty());
    }
    #[test]
    fn tdx_books_keep_lots_and_reject_crossed_auction() {
        let mut q = json!({"provider":"tdx","thscode":"600000.SH","last_price":10,"prev_price":10,"open_price":10,"high_price":11,"low_price":9,"volume":100,"price_change_ratio_pct":0,"asof":1,"bids":[[9.99,100],[9.98,12]],"asks":[[10.01,45]],"limit_up":11});
        let row = pushed(&q).unwrap();
        assert_eq!(row["fast_source"], "通达信");
        assert_eq!(row["bids"][1][1], 12);
        assert_eq!(row["asks"][0][1], 45);
        q["asks"][0][0] = json!(9.99);
        let row = pushed(&q).unwrap();
        assert_eq!(row["last_price"], 10.);
        assert!(row["bids"].is_null() && row["asks"].is_null());
    }
    #[test]
    fn http_fields_and_identity() {
        let mut fields = vec![""; 35];
        for (i, x) in [
            (2, "600000"),
            (3, "10.1"),
            (4, "10"),
            (5, "10"),
            (6, "123"),
            (30, "20261230100130"),
            (32, "1"),
            (33, "11"),
            (34, "9"),
        ] {
            fields[i] = x;
        }
        let raw = format!("v_sh600000=\"{}\";", fields.join("~"));
        let q = parse_line(&raw, &["600000.SH".into()]).unwrap();
        assert_eq!(q["volume"], 12300);
        assert!(parse_line(&raw, &["600000.SZ".into()]).is_none());
        let t = stamp(&q["asof"]).unwrap();
        let mut f = Fast {
            codes: vec!["600000.SH".into()],
            ..Default::default()
        };
        assert_eq!(f.accept(vec![q.clone()], t), 1);
        assert_eq!(f.accept(vec![q.clone()], t), 0);
        let mut d = json!({"quotes":{"item":[{"thscode":"600000.SH"}]}});
        let raw = d.clone();
        f.apply(&mut d, t);
        assert_eq!(d["quotes"]["item"][0], q);
        f.restore(&mut d);
        assert_eq!(d, raw);
        f.apply(&mut d, t + Duration::seconds(31));
        assert_eq!(d, raw);
        assert!(pushed(&q).is_some());
        let mut wrong = q;
        wrong["prev_price"] = json!(30);
        assert!(pushed(&wrong).is_none());
    }
}
