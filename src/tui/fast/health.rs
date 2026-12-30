//! Per-symbol diagnostics. Count each response once, independent of screen redraws.
use super::*;
#[derive(Default)]
struct Source {
    calls: u64,
    usable: u64,
    delayed: u64,
    last: Option<i64>,
    lag: Option<i64>,
    price: Option<f64>,
    prev: Option<f64>,
    error: Option<&'static str>,
}
impl Source {
    fn record(&mut self, result: &Batch, sym: &str, t: Time) {
        self.calls += 1;
        let items = match result {
            Err(e) => {
                self.error = Some(e);
                return;
            }
            Ok(items) => items,
        };
        let Some(q) = items.iter().find(|q| q["thscode"] == sym) else {
            self.error = Some("缺少该股");
            return;
        };
        let Some(at) = stamp(&q["asof"]) else {
            self.error = Some("无报价时间");
            return;
        };
        self.lag = Some((t - at).num_milliseconds());
        if !session::fresh(t, at) || (t - at).num_milliseconds() >= 30000 {
            self.error = Some("报价时间异常或过期");
            return;
        }
        if self.last.is_some_and(|n| at.timestamp_millis() < n) {
            self.error = Some("报价比上次旧");
            return;
        }
        if self.last == Some(at.timestamp_millis()) {
            self.delayed += 1
        }
        self.usable += 1;
        self.last = Some(at.timestamp_millis());
        self.error = None;
        self.price = q["last_price"].as_f64();
        self.prev = q["prev_price"].as_f64();
    }
    fn summary(&self, label: &str) -> String {
        let delay = match self.lag {
            Some(ms) if self.error.is_none() && ms < 0 => format!("时间超前 {} ms", -ms),
            Some(ms) if self.error.is_none() => format!("时间差 {ms} ms"),
            _ => self.error.unwrap_or("等待查询").to_owned(),
        };
        format!(
            "{label}  有效 {}/{}  重复 {}  {delay}",
            self.usable, self.calls, self.delayed
        )
    }
}
#[derive(Default)]
pub(super) struct Health {
    tencent: Source,
    tdx: Source,
    east: Source,
    checks: u64,
    matched: u64,
    checked: Option<i64>,
}
impl Health {
    pub fn push(&mut self, s: &str, row: &V, t: Time) {
        self.tdx.record(&Ok(vec![row.clone()]), s, t);
    }
    pub fn record(&mut self, east: bool, s: &str, result: &Batch, t: Time) {
        let source = if east {
            &mut self.east
        } else {
            &mut self.tencent
        };
        source.record(result, s, t);
        let Some(at) = source.last else { return };
        if source.error.is_none() && self.tencent.last == self.east.last && self.checked != Some(at)
        {
            self.checked = Some(at);
            self.checks += 1;
            if self.tencent.price == self.east.price && self.tencent.prev == self.east.prev {
                self.matched += 1;
            }
        }
    }
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![];
        if self.tdx.calls > 0 {
            lines.push(self.tdx.summary("通达信推送"));
        }
        if self.tencent.calls > 0 {
            lines.push(self.tencent.summary("腾讯"))
        }
        if self.east.calls > 0 {
            lines.push(self.east.summary("东财"))
        }
        if self.tencent.calls == 0 || self.east.calls == 0 {
            return lines;
        }
        lines.push(if self.checks == 0 {
            "暂未取得同秒报价".into()
        } else {
            format!("同秒最新价和昨收价一致 {}/{} 次", self.matched, self.checks)
        });
        lines
    }
}
#[test]
fn count_once_per_matching_timestamp() {
    let mut h = Health::default();
    let t: Time = "2026-12-30T10:00:00+08:00".parse().unwrap();
    let quote = |price| {
        Ok(vec![
            json!({"thscode":"X","asof":t.timestamp_millis(),"last_price":price,"prev_price":9.}),
        ])
    };
    h.push("X", &quote(10.).unwrap()[0], t);
    assert!(h.lines()[0].contains("通达信推送  有效 1/1"));
    h.record(false, "X", &quote(10.), t);
    h.record(true, "X", &Err("响应为空"), t);
    h.record(true, "X", &quote(10.), t);
    h.record(true, "X", &quote(10.), t);
    assert_eq!(
        (
            h.checks,
            h.matched,
            h.east.usable,
            h.east.calls,
            h.east.delayed
        ),
        (1, 1, 2, 3, 1)
    );
    h.record(true, "X", &quote(11.), t + Duration::seconds(31));
    assert_eq!(h.east.usable, 2);
}
