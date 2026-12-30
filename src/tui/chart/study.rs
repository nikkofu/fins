//! Fixed-rule descriptive replay. Only inspect bars through the decision before pricing the trade.
use super::minute::clock;
use super::opening::{expected, first_break};
use super::*;
const COST: f64 = 0.0008;

fn candle(row: &V, day: &str, i: usize) -> Option<Candle> {
    let at = stamp(&row[0])?;
    if date(at) != day || (at.hour() * 60 + at.minute()) as usize != expected(i) || at.second() != 0
    {
        return None;
    }
    let b = Candle {
        day: at.date_naive(),
        open: row[1].as_f64()?,
        high: row[2].as_f64()?,
        low: row[3].as_f64()?,
        close: row[4].as_f64()?,
        volume: row[5].as_f64()?,
    };
    (b.volume > 0. && b.low > 0. && b.low <= b.close.min(b.open) && b.high >= b.open.max(b.close))
        .then_some(b)
}
fn costed(entry: f64, exit: f64, side: f64) -> f64 {
    100. * (exit * (1. - side) / (entry * (1. + side)) - 1.)
}

#[derive(Default)]
struct Stats {
    paired: usize,
    positive: usize,
    signals: usize,
    no_signal: usize,
    excluded: usize,
    net: f64,
    benchmark: f64,
    stressed: f64,
    with_flow: usize,
    flow_net: f64,
    unknown: usize,
}
impl Stats {
    fn inspect(&mut self, today: &V, next: &V) -> String {
        let day = clean(&today["day"]);
        let bars = rows(&today["bars"]);
        let get = |i| candle(&bars[i], &day, i);
        let mut opening = Vec::new();
        for i in 0..30 {
            let Some(bar) = bars.get(i).and_then(|_| get(i)) else {
                self.excluded += 1;
                return "开盘半小时不完整".into();
            };
            opening.push(bar);
        }
        let upper = opening.iter().map(|b| b.high).fold(0., f64::max);
        let lower = opening.iter().map(|b| b.low).fold(f64::INFINITY, f64::min);
        if lower >= upper {
            self.excluded += 1;
            return "开盘无波幅".into();
        }
        let mut hit = None;
        for i in 30..237 {
            let Some(bar) = bars.get(i).and_then(|_| get(i)) else {
                self.excluded += 1;
                return "信号前缺少有效分钟线".into();
            };
            if let Some((_, up)) = first_break(std::iter::once(bar), upper, lower) {
                if !up {
                    self.no_signal += 1;
                    return format!("{} 先跌破，不入场", clock(expected(i)));
                }
                hit = Some(i);
                break;
            }
        }
        let Some(i) = hit else {
            self.no_signal += 1;
            return "区间内，未触发".into();
        };
        self.signals += 1;
        let signal = clock(expected(i));
        if i == 236 {
            return format!("{signal} 突破，已到连续竞价截止时间");
        }
        let Some(entry) = bars.get(i + 1).and_then(|_| get(i + 1)) else {
            return format!("{signal} 突破，下一分钟无有效成交");
        };
        if entry.high == entry.low {
            return format!("{signal} 突破，入场分钟无波幅，未计成交");
        }
        let exit_day = clean(&next["day"]);
        let Some(exit) = candle(&next["bars"][0], &exit_day, 0) else {
            return format!("{signal} 突破，次日开盘缺失，结果未知");
        };
        if exit.high == exit.low {
            return format!("{signal} 突破，次日开盘无波幅，结果未知");
        }
        let net = costed(entry.open, exit.open, COST);
        self.paired += 1;
        self.positive += usize::from(net > 0.);
        self.net += net;
        self.stressed += costed(entry.open, exit.open, COST * 2.);
        self.benchmark += costed(get(30).unwrap().open, exit.open, COST);
        let flow = match today["prior_net"].as_f64() {
            Some(n) if n > 0. => {
                self.with_flow += 1;
                self.flow_net += net;
                "净买入"
            }
            Some(_) => "非正",
            None => {
                self.unknown += 1;
                "未知"
            }
        };
        format!(
            "{signal} 突破  {} 入 {:.2} → {exit_day} 开 {:.2}   {net:+.2}%   前日大单{flow}",
            clock(expected(i + 1) - 1),
            entry.open,
            exit.open
        )
    }
    fn lines(&self, label: &str) -> Vec<String> {
        let mut out = vec![format!(
            "{label} · 突破 {}  有结果 {}  未决 {}  未触发 {}  缺失/无效 {}",
            self.signals,
            self.paired,
            self.signals - self.paired,
            self.no_signal,
            self.excluded
        )];
        if self.paired == 0 {
            out.push("无完整交易对，不计算收益。".into());
            return out;
        }
        let n = self.paired as f64;
        out.push(format!(
            " 单笔平均 {:+.2}%   正收益 {}/{}   同股基准 {:+.2}%   成本翻倍 {:+.2}%",
            self.net / n,
            self.positive,
            self.paired,
            self.benchmark / n,
            self.stressed / n
        ));
        let avg = if self.with_flow > 0 {
            format!("{:+.2}%", self.flow_net / self.with_flow as f64)
        } else {
            "—".into()
        };
        out.push(format!(
            " 前日特大单和大单合计净买入 {} 笔，平均 {avg} · 前日资金未知 {} 笔",
            self.with_flow, self.unknown
        ));
        out
    }
}
pub(in crate::tui) fn summarize(data: &V) -> std::result::Result<V, &'static str> {
    let sessions = rows(data);
    if sessions.len() != 21
        || sessions
            .iter()
            .any(|s| chrono::NaiveDate::parse_from_str(&clean(&s["day"]), "%Y%m%d").is_err())
        || sessions
            .windows(2)
            .any(|w| w[0]["day"] != w[1]["previous"] || clean(&w[0]["day"]) >= clean(&w[1]["day"]))
    {
        return Err("交易日历不完整，暂停回测");
    }
    let mut stats = [Stats::default(), Stats::default()];
    let mut detail = vec![];
    for (i, pair) in sessions.windows(2).enumerate() {
        let k = usize::from(i >= 14);
        let note = stats[k].inspect(&pair[0], &pair[1]);
        detail.push(format!(
            "{}  {}  {}",
            clean(&pair[0]["day"]),
            if k == 0 { "前段" } else { "后段" },
            note
        ));
    }
    let mut out = vec![
        format!(
            "{} 至 {} · 20 个观察日，按入场日期分段",
            clean(&sessions[0]["day"]),
            clean(&sessions[19]["day"])
        ),
        "首个收盘价突破开盘半小时高点 → 下分钟开盘模拟买入 → 下一交易日开盘退出".into(),
        "每边费用 3 基点、滑点 5 基点。同股基准按相同交易日 10:00 买入，次日开盘退出。".into(),
    ];
    out.extend(stats[1].lines("后 6 日"));
    out.extend(stats[0].lines("前 14 日"));
    out.push(
        "不复权，未模拟排队及除权。小样本仅供研究，未决不计入均值，不能据此推算实际收益。".into(),
    );
    let review = out.join("\n");
    out.extend(detail.into_iter().rev());
    Ok(json!({"lines":out,"review":review}))
}
#[cfg(test)]
mod tests {
    use super::*;
    fn day(s: &str) -> V {
        let at = chrono::NaiveDate::parse_from_str(s, "%Y%m%d")
            .unwrap()
            .and_hms_opt(0, 0, 0)
            .unwrap()
            .and_local_timezone(*now().offset())
            .single()
            .unwrap();
        let bars = (0..240)
            .map(|i| {
                json!([
                    (at + Duration::minutes(expected(i) as i64)).timestamp_millis(),
                    if i == 31 { 12 } else { 10 },
                    if i >= 30 { 13 } else { 11 },
                    9,
                    if i == 30 { 12 } else { 10 },
                    100
                ])
            })
            .collect::<Vec<_>>();
        json!({"day":s,"bars":bars,"prior_net":3})
    }
    #[test]
    fn summary_excludes_raw_quotes_symbols_and_per_day_returns() {
        let sessions = (1..=21)
            .map(|i| {
                let mut data = day(&format!("202612{i:02}"));
                data["previous"] = json!(format!("202612{:02}", i - 1));
                data["symbol"] = json!("SECRET");
                data
            })
            .collect::<Vec<_>>();
        let r = summarize(&json!(sessions)).unwrap();
        let summary = r["review"].as_str().unwrap();
        assert!(
            summary.contains("前 14 日")
                && summary.contains("后 6 日")
                && summary.contains("成本翻倍")
        );
        assert!(
            !summary.contains("SECRET")
                && !summary.contains("10:01 入")
                && !summary.contains("bars")
        );
        assert!(r["lines"].as_array().unwrap().len() > 20);
    }
    #[test]
    fn next_bar_only_and_no_future_filter() {
        let mut a = day("20261228");
        let mut b = day("20261229");
        let mut stats = Stats::default();
        let result = stats.inspect(&a, &b);
        assert!(result.contains("10:01 入 12.00"));
        assert_eq!(stats.paired, 1);
        assert!((stats.net - costed(12., 10., COST)).abs() < 1e-9);
        a["bars"][55] = V::Null;
        assert_eq!(result, Stats::default().inspect(&a, &b));
        b["bars"][0] = V::Null;
        let mut stats = Stats::default();
        stats.inspect(&a, &b);
        assert_eq!((stats.signals, stats.paired), (1, 0));
        a["bars"][0] = V::Null;
        assert!(stats.inspect(&a, &b).contains("不完整"));
    }
    #[test]
    fn first_down_cancels_long() {
        let mut a = day("20261228");
        a["bars"][30][3] = json!(8);
        a["bars"][30][4] = json!(8);
        assert!(
            Stats::default()
                .inspect(&a, &day("20261229"))
                .contains("先跌破")
        );
    }
}
