//! Intraday observations only. No order or strategy state is mutated here.
use super::*;
use std::collections::{BTreeMap, VecDeque};

#[derive(serde::Deserialize, Default, Clone)]
#[serde(deny_unknown_fields)]
pub struct Levels {
    pub above: Option<f64>,
    pub below: Option<f64>,
}
#[derive(serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Rules {
    move_pct: f64,
    volume_ratio: f64,
    drawdown_pct: f64,
    cooldown_seconds: i64,
    pub levels: BTreeMap<String, Levels>,
    pub stream: bool,
}
impl Default for Rules {
    fn default() -> Self {
        Self {
            move_pct: 1.,
            volume_ratio: 2.,
            drawdown_pct: 2.,
            cooldown_seconds: 300,
            levels: BTreeMap::new(),
            stream: false,
        }
    }
}
impl Rules {
    pub fn load() -> Result<Self> {
        let p = std::path::Path::new("alerts.toml");
        if !p.try_exists()? {
            return Ok(Self::default());
        }
        let s: Self = toml::from_str(&provider::read_limited(p, 32768)?)?;
        s.checked()
    }
    fn checked(self) -> Result<Self> {
        if !(0.01..=100.).contains(&self.move_pct)
            || !(0.01..=100.).contains(&self.drawdown_pct)
            || !(1.01..=100.).contains(&self.volume_ratio)
            || !(1..=86400).contains(&self.cooldown_seconds)
            || self.levels.len() > 100
            || self.levels.iter().any(|(s, l)| {
                !valid_symbol(s)
                    || [l.above, l.below]
                        .into_iter()
                        .flatten()
                        .any(|p| !p.is_finite() || p <= 0.)
                    || matches!((l.above,l.below),(Some(a),Some(b)) if a<=b)
            })
        {
            return Err("提醒条件无效，请检查 alerts.toml".into());
        }
        Ok(self)
    }
}
#[derive(Clone, Copy)]
struct Tick {
    at: Time,
    p: f64,
    h: f64,
    l: f64,
    v: f64,
    source: u8,
}
impl Tick {
    fn read(q: &V, t: Time) -> Option<Self> {
        let at = stamp(&q["asof"])?;
        let (p, _, h, l, v) = screen::valid_bar(q)?;
        (session::fresh(t, at) && t.hour() < 15 && at <= t).then_some(Self {
            at,
            p,
            h,
            l,
            v,
            source: if q["fast_source"] == "东财" {
                4
            } else if q["fast_source"] == "腾讯" {
                3
            } else if q["push"] == true {
                2
            } else if q["bridge"].is_string() {
                1
            } else {
                0
            },
        })
    }
}
#[derive(Default)]
struct Track {
    last: Option<Tick>,
    anchor: Option<Tick>,
    rate: Option<f64>,
    sent: BTreeMap<&'static str, i64>,
}
#[derive(Clone, serde::Serialize)]
pub struct Alert {
    pub symbol: String,
    pub at: i64,
    pub price: f64,
    pub reason: String,
    pub risk: bool,
    pub lag_ms: i64,
}
impl Alert {
    pub fn interpretation(&self) -> &'static str {
        if self.risk {
            "先看能否收复跌破的价位，回落加深时重新评估原计划"
        } else {
            "观察价格能否站稳、成交能否跟上。仅凭这次异动无法确认原因"
        }
    }
    pub fn line(&self) -> String {
        let time = DateTime::from_timestamp_millis(self.at)
            .unwrap()
            .with_timezone(now().offset());
        format!(
            "{}  {}  {:.2}  {}",
            time.format("%H:%M:%S"),
            self.symbol,
            self.price,
            self.reason
        )
    }
}
#[derive(Default)]
pub struct Pulse {
    tracks: BTreeMap<String, Track>,
    pub recent: VecDeque<Alert>,
    opening_seen: BTreeMap<String, u8>,
    pub rules: Rules,
    pub invalid: bool,
    day: String,
}
impl Pulse {
    pub fn configure(&mut self) {
        match Rules::load() {
            Ok(r) => {
                self.rules = r;
                self.invalid = false
            }
            Err(_) => self.invalid = true,
        }
    }
    pub fn latest(&self, symbol: Option<&str>, t: Time) -> Option<&Alert> {
        if self.invalid || !session::trading(t) || t.hour() >= 15 {
            return None;
        }
        self.recent.iter().find(|a| {
            symbol.is_none_or(|s| a.symbol == s)
                && (0..60_000).contains(&(t.timestamp_millis() - a.at))
        })
    }
    pub fn record_opening(&mut self, returned: bool, a: Alert, t: Time) {
        if self.day != date(t)
            || self.invalid
            || !self.tracks.contains_key(&a.symbol)
            || !(0..60000).contains(&(t.timestamp_millis() - a.at))
        {
            return;
        }
        let flags = self.opening_seen.entry(a.symbol.clone()).or_default();
        let bit = if returned { 2 } else { 1 };
        if *flags & bit != 0 {
            return;
        }
        *flags |= bit;
        self.recent.push_front(a);
        self.recent.truncate(64);
    }
    pub fn scan(&mut self, d: &V, t: Time) -> Vec<Alert> {
        if self.day != date(t) {
            self.tracks.clear();
            self.opening_seen.clear();
            self.recent.clear();
            self.day = date(t);
        }
        let qs = rows(&d["quotes"]["item"]);
        self.recent
            .retain(|a| qs.iter().any(|q| q["thscode"] == a.symbol));
        self.tracks
            .retain(|s, _| qs.iter().any(|q| q["thscode"] == *s));
        if self.invalid
            || d["plan"]["day"] != self.day
            || d["plan"]["open"] != true
            || !session::trading(t)
        {
            return vec![];
        }
        let mut fresh = vec![];
        for q in qs.iter().take(20) {
            let Some(s) = q["thscode"].as_str().filter(|s| valid_symbol(s)) else {
                continue;
            };
            if q["fast_source"].is_null()
                && q["bridge"].is_null()
                && (d["status"] != "已同步"
                    || d["plan"]["quote_state"] == "awaiting_open"
                    || stamp(&d["due"]).is_none_or(|due| due <= t))
            {
                continue;
            }
            let Some(x) = Tick::read(q, t) else { continue };
            let track = self.tracks.entry(s.to_owned()).or_default();
            if track.last.is_some_and(|prev| prev.at >= x.at) {
                continue;
            }
            let prev = track.last.replace(x);
            let mut reasons = vec![];
            let mut risk = false;
            let mut notify = |key: &'static str, why: String, down: bool| {
                let tick = x.at.timestamp();
                if track
                    .sent
                    .get(key)
                    .is_none_or(|old| tick - old >= self.rules.cooldown_seconds)
                {
                    track.sent.insert(key, tick);
                    reasons.push(why);
                    risk |= down;
                }
            };
            if let Some(item) = rows(&d["tracking"]).iter().find(|item| item["symbol"] == s)
                && item["last_asof"] == q["asof"]
                && item["price"].as_f64() == Some(x.p)
            {
                match item["status"].as_str() {
                    Some("取消") => {
                        notify("cancel", "跌破计划下限，原观察条件已失效".into(), true)
                    }
                    Some("突破") => notify("trigger", "越过计划观察价，留意回落".into(), false),
                    _ => (),
                }
            }
            if let Some(old) = prev.filter(|p| {
                p.source == x.source
                    && x.v >= p.v
                    && (x.at - p.at).num_seconds() <= 600
                    && (x.at.hour() < 12) == (p.at.hour() < 12)
            }) {
                if let Some(level) = self.rules.levels.get(s) {
                    if let Some(a) = level.above
                        && old.p < a
                        && x.p >= a
                    {
                        notify("above", format!("向上触及设定价 {a:.2}"), false)
                    }
                    if let Some(b) = level.below
                        && old.p > b
                        && x.p <= b
                    {
                        notify("below", format!("向下触及设定价 {b:.2}"), true)
                    }
                }
                if x.p > old.h {
                    notify("high", format!("突破此前日高 {:.2}", old.h), false)
                }
                if x.p < old.l {
                    notify("low", format!("跌破此前日低 {:.2}", old.l), true)
                }
                let drop = (1. - x.p / x.h) * 100.;
                if drop >= self.rules.drawdown_pct
                    && (1. - old.p / old.h) * 100. < self.rules.drawdown_pct
                {
                    notify("drop", format!("从日高回落 {drop:.2}%"), true);
                }
                let anchor = track.anchor.unwrap_or(old);
                let ms = (x.at - anchor.at).num_milliseconds();
                if ms >= 30_000 {
                    let delta = (x.p / anchor.p - 1.) * 100.;
                    if delta.abs() >= self.rules.move_pct {
                        notify(
                            "move",
                            format!("{} 秒内 {delta:+.2}%", ms / 1000),
                            delta < 0.,
                        );
                    }
                    let speed = (x.v - anchor.v) / ms as f64;
                    if let Some(rate) = track.rate.filter(|v| *v > 0.)
                        && speed / rate >= self.rules.volume_ratio
                    {
                        notify(
                            "volume",
                            format!("成交速度为上一时段的 {:.1} 倍", speed / rate),
                            delta < 0.,
                        );
                    }
                    track.rate = Some(speed);
                    track.anchor = Some(x);
                }
            } else {
                track.anchor = Some(x);
                track.rate = None;
            }
            if !reasons.is_empty() {
                let a = Alert {
                    symbol: s.to_string(),
                    at: x.at.timestamp_millis(),
                    price: x.p,
                    reason: reasons.join(" · "),
                    risk,
                    lag_ms: (t - x.at).num_milliseconds(),
                };
                self.recent.push_front(a.clone());
                self.recent.truncate(64);
                fresh.push(a)
            }
        }
        fresh
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn at() -> Time {
        "2026-12-30T10:00:00+08:00".parse().unwrap()
    }
    fn data(t: Time, p: f64, v: f64) -> V {
        json!({"status":"已同步","due":t.timestamp_millis()+300000,"plan":{"day":date(t),"open":true},"quotes":{"item":[{"thscode":"600000.SH","last_price":p,"price_change_ratio_pct":1.,"high_price":if p<10.{10.2}else{p},"low_price":p.min(9.),"volume":v,"asof":t.timestamp_millis()}]}})
    }
    #[test]
    fn once_per_session_and_event_kind() {
        let t = at();
        let mut e = Pulse::default();
        e.scan(&data(t, 10., 100.), t);
        let a = Alert {
            symbol: "600000.SH".into(),
            at: t.timestamp_millis(),
            price: 10.,
            reason: "test".into(),
            risk: false,
            lag_ms: 0,
        };
        for k in [false, false, true, true] {
            e.record_opening(k, a.clone(), t);
        }
        assert_eq!(e.recent.len(), 2);
        e.scan(
            &data(t + Duration::days(1), 10., 100.),
            t + Duration::days(1),
        );
        assert!(e.opening_seen.is_empty());
    }
    #[test]
    fn crosses_and_volume_use_elapsed_time() {
        let mut e = Pulse::default();
        let t = at();
        e.rules.levels.insert(
            "600000.SH".into(),
            Levels {
                above: Some(10.1),
                below: Some(9.9),
            },
        );
        let mut feed = |n, p, v| {
            let t = t + Duration::seconds(n);
            e.scan(&data(t, p, v), t)
        };
        assert!(feed(0, 10., 100.).is_empty());
        let x = feed(60, 10.2, 200.);
        assert!(x[0].reason.contains("设定价") && x[0].reason.contains("日高"));
        assert!(feed(60, 10.5, 220.).is_empty());
        assert!(feed(58, 12., 240.).is_empty());
        let x = feed(90, 9.8, 350.);
        assert!(x[0].risk && x[0].reason.contains("3.0 倍") && x[0].reason.contains("回落"));
        assert!(feed(120, 10.2, 400.).is_empty());
        assert!(feed(240, 10.3, 10.).is_empty());
        assert!(feed(3600 * 3, 12., 600.).is_empty());
        assert!(feed(86400, 14., 800.).is_empty());
        assert!(e.recent.is_empty());
    }
    #[test]
    fn invalidation_is_one_alert_not_a_second_order() {
        let mut e = Pulse::default();
        let t = at();
        let mut d = data(t, 9., 500.);
        d["tracking"] = json!([{"symbol":"600000.SH","status":"取消","price":9.,"last_asof":t.timestamp_millis()}]);
        let first = e.scan(&d, t);
        assert!(first[0].risk && first[0].reason.contains("失效"));
        assert!(e.scan(&d, t).is_empty());
        assert!(e.latest(None, t + Duration::minutes(1)).is_none());
        d["quotes"]["item"] = json!([]);
        e.scan(&d, t);
        assert!(e.recent.is_empty());
    }
    #[test]
    fn bad_and_old_quotes_cannot_fire() {
        let mut e = Pulse::default();
        let t = at();
        e.scan(&data(t, 10., 1.), t);
        let n = t + Duration::seconds(60);
        let mut d = data(n, 11., 10.);
        assert!(e.scan(&d, n + Duration::minutes(5)).is_empty());
        d["plan"]["open"] = json!(false);
        assert!(e.scan(&d, n).is_empty());
        assert!(
            Rules {
                move_pct: f64::NAN,
                ..Default::default()
            }
            .checked()
            .is_err()
        );
    }
}
