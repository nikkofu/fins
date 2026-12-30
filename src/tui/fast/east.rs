use super::*;
#[derive(Default)]
pub(super) struct East {
    pool: BTreeMap<String, V>,
    held: Option<V>,
    pending: Option<mpsc::Receiver<Batch>>,
    cursor: usize,
    requested: String,
    due: Option<Instant>,
    blocked: bool,
    pub status: &'static str,
}
fn fetch(code: &str) -> Batch {
    let market = if code.ends_with(".SH") { 1 } else { 0 };
    let url = format!(
        "https://push2.eastmoney.com/api/qt/stock/get?secid={market}.{}&fields=f43,f44,f45,f46,f47,f48,f50,f51,f52,f57,f58,f60,f86,f116,f117,f162,f167,f168,f170,f171&fltt=2",
        &code[..6]
    );
    let raw = request(&url)?;
    let response = serde_json::from_slice::<V>(&raw).map_err(|_| "返回格式异常")?;
    fields::east(code, &response["data"])
        .map(|q| vec![q])
        .ok_or("没有可用报价")
}
impl East {
    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }
    pub fn reset(&mut self) {
        self.pending = None;
        self.pool.clear();
        self.held = None;
        self.status = "";
    }
    pub fn poll(
        &mut self,
        codes: &[String],
        primary: &BTreeMap<String, V>,
        t: Time,
        health: &mut BTreeMap<String, health::Health>,
    ) {
        let fresh = |q: &V| {
            stamp(&q["asof"]).is_some_and(|at| {
                session::fresh(t, at) && (0..30000).contains(&(t - at).num_milliseconds())
            })
        };
        self.pool.retain(|s, q| codes.contains(s) && fresh(q));
        if let Some(q) = self.held.take() {
            let code = clean(&q["thscode"]);
            if fresh(&q) && codes.contains(&code) {
                self.pool.insert(code, q);
                self.status = "已查询";
            } else if q["asof"].as_i64() > Some(t.timestamp_millis()) {
                self.held = Some(q);
            }
        }
        if let Some(rx) = &self.pending {
            let result = match rx.try_recv() {
                Ok(r) => r,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => Err("请求中断"),
            };
            self.pending = None;
            if codes.contains(&self.requested) {
                health.entry(self.requested.clone()).or_default().record(
                    true,
                    &self.requested,
                    &result,
                    t,
                );
            }
            match result {
                Ok(items) => {
                    for q in items {
                        let code = clean(&q["thscode"]);
                        if fresh(&q) && codes.contains(&code) {
                            self.pool.insert(code, q);
                            self.status = "已查询";
                        } else if stamp(&q["asof"])
                            .is_some_and(|at| at > t && session::fresh(t, at))
                            && codes.contains(&code)
                        {
                            self.held = Some(q);
                            self.status = "等待报价时间";
                        } else {
                            self.status = "报价过期";
                        }
                    }
                }
                Err(e) => {
                    self.status = e;
                    self.blocked = e == "无权限，已停止";
                    self.due = Some(
                        Instant::now()
                            + Wait::from_secs(if e == "请求过多，稍后重试" {
                                120
                            } else {
                                60
                            }),
                    );
                }
            }
        }
        if self.blocked || self.due.is_some_and(|d| Instant::now() < d) || codes.is_empty() {
            return;
        }
        let choices = (0..codes.len())
            .map(|i| (i + self.cursor) % codes.len())
            .filter(|&i| !codes[i].ends_with(".BJ"));
        let missing = choices.clone().find(|&i| {
            !primary.get(&codes[i]).is_some_and(fresh) && !self.pool.contains_key(&codes[i])
        });
        let Some(i) = missing.or_else(|| choices.into_iter().next()) else {
            return;
        };
        self.cursor = (i + 1) % codes.len();
        let code = codes[i].clone();
        self.requested = code.clone();
        self.due = Some(Instant::now() + Wait::from_secs(if missing.is_some() { 5 } else { 30 }));
        let (tx, rx) = mpsc::sync_channel(1);
        self.pending = Some(rx);
        self.status = "核对中";
        thread::spawn(move || {
            let _ = tx.send(fetch(&code));
        });
    }
    pub fn select(&self, s: &str, primary: Option<&V>) -> Option<V> {
        let Some(backup) = self.pool.get(s) else {
            return primary.cloned();
        };
        let Some(q) = primary else {
            return Some(backup.clone());
        };
        if q["push"] == true {
            return Some(q.clone());
        }
        if q["asof"] != backup["asof"] {
            let mut item = q.clone();
            item["check"] = json!("两边报价时间不同，暂不比较");
            return Some(item);
        }
        if q["last_price"].as_f64() != backup["last_price"].as_f64()
            || q["prev_price"].as_f64() != backup["prev_price"].as_f64()
        {
            return Some(
                json!({"thscode":s,"asof":q["asof"],"fast_source":"腾讯 / 东财","conflict":true,"check":"同一秒报价不一致，暂停该股提醒"}),
            );
        }
        let mut item = q.clone();
        item["check"] = json!("腾讯和东财同秒价格一致");
        Some(item)
    }
    pub fn empty(&self) -> bool {
        self.pool.is_empty()
    }
}

/// Deliberately withhold the primary, then restore its real quote from the same run.
/// The only inputs are two public examples. No account or local watchlist required.
#[test]
#[ignore = "intraday public HTTP check; run explicitly with --ignored"]
fn live_eastmoney_takeover() {
    assert!(session::trading(now()) && now().hour() < 15);
    let codes = ["600000.SH".to_string(), "000001.SZ".to_string()];
    for code in codes {
        let mut e = East::default();
        let mut quality = BTreeMap::new();
        let missing = BTreeMap::new();
        let pool = std::slice::from_ref(&code);
        let start = Instant::now();
        e.poll(pool, &missing, now(), &mut quality);
        let primary = fetch_batch(vec![code.clone()])
            .expect("腾讯公开样本不可用")
            .remove(0);
        loop {
            e.poll(pool, &missing, now(), &mut quality);
            if !e.busy() && e.held.is_none() {
                break;
            }
            assert!(
                start.elapsed() < Wait::from_secs(15),
                "未能在时限内取得报价"
            );
            thread::sleep(Wait::from_millis(100));
        }
        let backup = e
            .select(&code, None)
            .unwrap_or_else(|| panic!("{}: {}", code, e.status));
        assert_eq!(backup["fast_source"], "东财");
        assert!(backup["bids"].is_null() && backup["asks"].is_null());
        assert_eq!(backup["thscode"], code);
        let at = stamp(&primary["asof"]).unwrap();
        assert!(session::fresh(now(), at));
        while at > now() {
            thread::sleep(Wait::from_millis(100))
        }
        let restored = e.select(&code, Some(&primary)).unwrap();
        assert_eq!(restored["fast_source"], "腾讯");
        assert_eq!(restored["last_price"], primary["last_price"]);
        eprintln!(
            "{} 备用报价和主源恢复通过 · {}",
            code,
            clean(&restored["check"])
        );
        if code.ends_with(".SH") {
            thread::sleep(Wait::from_secs(5));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn empty_response_backs_off_then_recovers_without_erasing_primary() {
        let t: Time = "2026-12-30T10:05:00+08:00".parse().unwrap();
        let code = "600000.SH".to_owned();
        let codes = vec![code.clone()];
        let mut e = East {
            requested: code.clone(),
            ..Default::default()
        };
        let mut quality = BTreeMap::new();
        let row =
            json!({"thscode":code,"asof":t.timestamp_millis(),"last_price":11.,"prev_price":10.});
        let primary = BTreeMap::from([(code.clone(), row.clone())]);
        let (tx, rx) = mpsc::sync_channel(1);
        tx.send(Err("服务器未返回数据")).unwrap();
        e.pending = Some(rx);
        e.poll(&codes, &primary, t, &mut quality);
        assert!(e.due.unwrap() > Instant::now() + Wait::from_secs(55));
        assert_eq!(e.select(&code, primary.get(&code)), Some(row.clone()));
        let (tx, rx) = mpsc::sync_channel(1);
        tx.send(Ok(vec![row.clone()])).unwrap();
        e.pending = Some(rx);
        e.poll(&codes, &BTreeMap::new(), t, &mut quality);
        assert_eq!(e.select(&code, None), Some(row));
        assert!(quality[&code].lines()[0].contains("1/2"));
    }
    #[test]
    fn individual_backup_fills_one_gap_and_expires() {
        let t: Time = "2026-12-30T10:05:00+08:00".parse().unwrap();
        let mut e = East {
            due: Some(Instant::now() + Wait::from_secs(300)),
            ..Default::default()
        };
        let (send, rx) = mpsc::sync_channel(1);
        let secondary = json!({"thscode":"000001.SZ","asof":t.timestamp_millis(),"last_price":10.0,"fast_source":"东财"});
        send.send(Ok(vec![secondary.clone()])).unwrap();
        e.pending = Some(rx);
        let codes = ["000001.SZ".into(), "600000.SH".into()];
        e.poll(&codes, &BTreeMap::new(), t, &mut BTreeMap::new());
        assert_eq!(e.select(&codes[0], None), Some(secondary));
        assert!(e.select(&codes[1], None).is_none());
        e.poll(
            &codes,
            &BTreeMap::new(),
            t + Duration::seconds(30),
            &mut BTreeMap::new(),
        );
        assert!(e.empty());
    }
    #[test]
    fn fallback_never_mixes_order_books() {
        let mut b = East::default();
        let x = json!({"asof":10,"last_price":10.,"prev_price":10.,"bids":[[9.9,1]]});
        b.pool.insert(
            "x".into(),
            json!({"asof":10,"last_price":10.,"prev_price":10.}),
        );
        assert!(b.select("x", None).unwrap()["bids"].is_null());
        assert!(clean(&b.select("x", Some(&x)).unwrap()["check"]).contains("一致"));
        b.pool.get_mut("x").unwrap()["last_price"] = json!(11.);
        let conflict = b.select("x", Some(&x)).unwrap();
        assert!(conflict["last_price"].is_null() && conflict["conflict"] == true);
        b.pool.get_mut("x").unwrap()["asof"] = json!(11);
        assert_eq!(b.select("x", Some(&x)).unwrap()["last_price"], 10.);
    }
}
