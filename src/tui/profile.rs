//! Supplemental research is never merged into the collector's archived inputs.
use super::*;
use std::{collections::BTreeMap, path::Path, sync::mpsc};

#[derive(Default)]
pub(super) struct Profiles {
    pending: Option<(String, mpsc::Receiver<V>)>,
    retry: BTreeMap<String, Instant>,
    loaded: BTreeMap<String, (String, V)>,
    requested: Option<String>,
}

fn from_disk(code: &str, t: Time) -> Option<V> {
    if !valid_symbol(code) || Path::new("state/watch").is_symlink() {
        return None;
    }
    let file = format!("state/watch/{code}.json");
    let mut doc: V =
        serde_json::from_str(&provider::read_limited(Path::new(&file), 1048576).ok()?).ok()?;
    if doc["symbol"] != code || doc["schema"] != 1 {
        return None;
    }
    let mut small = json!({"symbol":code,"source":"通达信","updated":doc["updated"]});
    for key in [
        "day", "groups", "minute", "ticks", "dated", "study", "flows",
    ] {
        let count = rows(&doc[key]).len();
        small["coverage"][key] = json!(count);
    }
    small["groups"] = doc["groups"].take();
    let minutes = rows(&doc["minute"]);
    if let Some(last) = minutes.last()
        && let Some(at) = stamp(&last[0])
        && (date(at) == date(t) || t.hour() * 100 + t.minute() < 930 && t - at < Duration::days(14))
        && at <= t
        && minutes.len() <= 240
    {
        small["minute_summary"] = json!({"historical":date(at)!=date(t),"source":"通达信","asof":at.to_rfc3339(),"count":minutes.len(),"last_close":last[4],"recent_ohlcv":&minutes[minutes.len().saturating_sub(5)..]});
    }
    let mut bars = doc["day"].take();
    if t.hour() < 15
        && let Some(a) = bars.as_array_mut()
    {
        a.retain(|row| stamp(&row[0]).is_some_and(|v| v.date_naive() < t.date_naive()));
    }
    if !rows(&bars).is_empty() && rows(&bars).len() <= 300 && chart::valid_daily(&bars, t) {
        small["day"] = bars;
    }
    Some(small)
}
fn saved_at(doc: &V) -> Option<Time> {
    doc["updated"]["day"].as_str()?.parse().ok()
}
fn day_quote(sym: &str, doc: &V, t: Time) -> Option<V> {
    let series = rows(&doc["day"]);
    let last = series.last()?;
    let day = stamp(&last[0])?;
    let at = saved_at(doc)?;
    if day.date_naive() > at.date_naive()
        || at > t
        || day.date_naive() == at.date_naive() && at.hour() < 15
    {
        return None;
    }
    let prev = series.get(series.len().checked_sub(2)?)?[4].as_f64()?;
    let p = last[4].as_f64()?;
    Some(
        json!({"thscode":sym,"open_price":last[1],"high_price":last[2],"low_price":last[3],"last_price":p,"prev_price":prev,"volume":last[5],"price_change_ratio_pct":(p/prev-1.)*100.,"asof":day.timestamp_millis(),"bridge":"日线回看","fast_source":clean(&doc["source"]),"daily_only":true}),
    )
}

fn backfill(code: &str, tdx: bool) -> V {
    if !config().is_ok_and(|c| c.symbols.iter().any(|s| s == code)) {
        return V::Null;
    }
    if tdx && Path::new("state/tdx/tdxaidata-1.3.9-py3-none-any.whl").is_file() {
        let refreshed = tdx::query(code, "profile")
            .ok()
            .is_some_and(|v| v["day"].as_u64().is_some_and(|n| n > 0));
        if refreshed
            && let Some(doc) = from_disk(code, now())
            && doc["day"].is_array()
        {
            return doc;
        }
    }
    if let Ok(raw) = market_api::watch_history(code) {
        let t = now();
        let mut bars = desk::compact(&raw);
        bars.retain(|row| {
            stamp(&json!(row[0] as i64)).is_some_and(|at| {
                at.date_naive() < t.date_naive()
                    || at.date_naive() == t.date_naive() && t.hour() >= 15
            })
        });
        let day = json!(bars);
        if chart::valid_daily(&day, now()) {
            return json!({"symbol":code,"source":"扶摇","coverage":{"day":rows(&day).len()},"day":day,"updated":{"day":now().to_rfc3339()}});
        }
    }
    V::Null
}

impl Profiles {
    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }
    pub fn request(&mut self, code: String) {
        if self.pending.as_ref().is_some_and(|(s, _)| s == &code) {
            return;
        }
        self.retry.remove(&code);
        self.requested = Some(code);
    }
    pub fn poll(&mut self, app_data: &mut V, tdx: bool, allow: bool) -> bool {
        if !allow {
            return false;
        }
        let t = now();
        let day = date(t);
        let pool: Vec<_> = rows(&app_data["quotes"]["item"])
            .iter()
            .map(|q| clean(&q["thscode"]))
            .filter(|s| valid_symbol(s))
            .collect();
        self.loaded.retain(|s, _| pool.contains(s));
        self.retry.retain(|s, _| pool.contains(s));
        let mut changed = false;
        if let Some((code, rx)) = &self.pending {
            match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => (),
                result => {
                    if pool.contains(code) {
                        let doc = result.unwrap_or_default();
                        let ok = doc["day"].is_array();
                        if ok {
                            self.loaded.insert(code.clone(), (day.clone(), doc));
                        }
                        self.retry.insert(
                            code.clone(),
                            Instant::now() + Wait::from_secs(if ok { 900 } else { 180 }),
                        );
                        app_data["loading"][code] = json!(if ok {
                            "已更新"
                        } else {
                            "部分资料暂缺，稍后重试"
                        });
                        changed = true;
                    }
                    self.pending = None;
                }
            }
        }
        let mut queue = None;
        for code in &pool {
            if self.loaded.get(code).is_none_or(|(d, _)| d != &day) {
                let doc = from_disk(code, t).unwrap_or_default();
                self.loaded.insert(code.clone(), (day.clone(), doc));
                changed = true;
            }
            let doc = &self.loaded[code].1;
            let missing = rows(&app_data["bars"][code]).is_empty()
                || app_data["dailySources"][code]["watch"] == true;
            let incomplete = tdx
                && doc["day"].is_array()
                && (doc["coverage"]["groups"] == 0
                    || doc["coverage"]["study"] == 0
                    || doc["coverage"]["minute"] == 0);
            let opening_refresh = tdx
                && t.hour() * 100 + t.minute() >= 931
                && saved_at(doc)
                    .is_some_and(|at| date(at) == day && at.hour() * 100 + at.minute() < 930);
            let needs = missing
                && (opening_refresh
                    || incomplete
                    || doc["day"].is_null()
                    || saved_at(doc)
                        .is_none_or(|at| date(at) != day || t.hour() >= 15 && at.hour() < 15));
            if self.pending.is_none()
                && self
                    .retry
                    .get(code)
                    .is_none_or(|due| Instant::now() >= *due)
                && (self.requested.as_ref() == Some(code) || needs && queue.is_none())
            {
                queue = Some(code.clone());
            }
        }
        if let Some((sym, _)) = &self.pending {
            app_data["loading"][sym] = json!("正在补齐资料");
        }
        if let Some(code) = queue {
            if self.requested.as_ref() == Some(&code) {
                self.requested = None
            }
            let (tx, rx) = mpsc::sync_channel(1);
            app_data["loading"][&code] = json!("正在补齐资料");
            self.pending = Some((code.clone(), rx));
            thread::spawn(move || {
                let _ = tx.send(backfill(&code, tdx));
            });
        }
        changed
    }
    pub fn apply(&self, d: &mut V) {
        let t = now();
        for (sym, (_, doc)) in &self.loaded {
            if doc.is_null()
                || !rows(&d["quotes"]["item"])
                    .iter()
                    .any(|q| q["thscode"] == *sym)
            {
                continue;
            }
            let bars = &doc["day"];
            let last = |v: &V| {
                rows(v)
                    .last()
                    .and_then(|r| r[0].as_f64())
                    .map(|ms| ms as i64)
            };
            if last(bars).is_some()
                && (last(bars) > last(&d["bars"][sym])
                    || last(bars) == last(&d["bars"][sym])
                        && rows(bars).len() > rows(&d["bars"][sym]).len())
            {
                d["bars"][sym] = bars.clone();
                d["dailySources"][sym] =
                    json!({"label":doc["source"].as_str().unwrap_or("通达信"),"watch":true});
            }
            let minute_summary = &doc["minute_summary"];
            let historical = minute_summary["historical"] == true
                || minute_summary["asof"]
                    .as_str()
                    .and_then(|s| s.parse::<Time>().ok())
                    .is_some_and(|at| date(at) != date(t));
            let minute = if historical && t.hour() * 100 + t.minute() >= 930 {
                &V::Null
            } else {
                minute_summary
            };
            d["profiles"][sym] = json!({"coverage":doc["coverage"],"groups":doc["groups"],"updated":doc["updated"],"minute_summary":minute});
            if let Some(row) = d["quotes"]["item"]
                .as_array_mut()
                .and_then(|v| v.iter_mut().find(|q| q["thscode"] == *sym))
                && row["bridge"].is_string()
                && row["last_price"].is_null()
                && let Some(mut q) = day_quote(sym, doc, t)
            {
                if q["fast_source"] == "" {
                    q["fast_source"] = json!("通达信")
                }
                *row = q;
            }
        }
    }
}
pub(super) fn summary(d: &V, s: &str) -> String {
    let p = &d["profiles"][s];
    let mut lines = vec![format!(
        "{}  日线 {} 根   {}",
        s,
        rows(&d["bars"][s]).len(),
        clean(&d["loading"][s])
    )];
    if let Some(q) = rows(&d["quotes"]["item"])
        .iter()
        .find(|q| q["thscode"] == s && q["last_price"].is_number())
    {
        let at = if q["daily_only"] == true {
            stamp(&q["asof"]).map(date).unwrap_or_default()
        } else {
            when(&q["asof"])
        };
        lines.push(format!(
            "{}  {} 元 · {}",
            clean(&q["name"]),
            val(&q["last_price"]),
            at
        ));
    }
    if p.is_object() {
        let c = &p["coverage"];
        lines.push(format!(
            "分钟 {} 根  分笔 {} 条  日资金 {} 日",
            val(&c["minute"]),
            val(&c["ticks"]),
            val(&c["dated"])
        ));
        if let Some(at) = p["minute_summary"]["asof"]
            .as_str()
            .and_then(|s| s.parse::<Time>().ok())
        {
            lines.push(format!("分钟数据截至 {}", at.format("%Y-%m-%d %H:%M")));
        }
        if let Some(at) = p["updated"]["day"]
            .as_str()
            .and_then(|s| s.parse::<Time>().ok())
        {
            lines.push(format!(
                "日线更新于 {} · 回测 {} 个交易日",
                at.format("%m-%d %H:%M"),
                c["study"].as_u64().unwrap_or_default().saturating_sub(1)
            ));
        }
        for k in ["行业", "概念"] {
            let labels = rows(&p["groups"])
                .iter()
                .filter(|r| r[0] == k)
                .take(4)
                .map(|r| clean(&r[1]))
                .collect::<Vec<_>>();
            if !labels.is_empty() {
                lines.push(format!("{k}  {}", labels.join(" · ")))
            }
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fill_missing_stock_without_rewriting_plan_or_other_prices() {
        let t: Time = "2026-12-29T16:00:00+08:00".parse().unwrap();
        let sym = "300188.SZ";
        let mut data = json!({"plan":{"confirmed":true,"rules":{"symbols":["600519.SH"]}},"quotes":{"item":[{"thscode":"600519.SH","last_price":2000},{"thscode":sym,"bridge":"待取价"}]}});
        let original = data.clone();
        let mut p = Profiles::default();
        let doc = json!({"symbol":sym,"source":"通达信","updated":{"day":t.to_rfc3339()},"day":[[t.timestamp_millis()-86400000,10,10,9,10,100],[t.timestamp_millis(),10,12,10,11,200]],"coverage":{"day":2}});
        assert_eq!(day_quote(sym, &doc, t).unwrap()["last_price"], 11.);
        let mut morning = doc.clone();
        morning["updated"]["day"] = json!("2026-12-29T10:00:00+08:00");
        assert!(day_quote(sym, &morning, t).is_none());
        p.loaded.insert(sym.into(), (date(t), doc));
        p.apply(&mut data);
        assert_eq!(data["plan"], original["plan"]);
        assert_eq!(data["quotes"]["item"][0], original["quotes"]["item"][0]);
        assert_eq!(rows(&data["bars"][sym]).len(), 2);
        data["quotes"]["item"][1] = json!({"thscode":sym,"last_price":12,"bridge":"独立报价"});
        p.apply(&mut data);
        assert_eq!(data["quotes"]["item"][1]["last_price"], 12);
    }
}
