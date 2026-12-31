//! Descriptive intraday replay. Neither an entry rule nor an execution simulation.
use super::minute::{Point, clock};
use super::*;

pub(super) fn expected(i: usize) -> usize {
    if i < 120 { 571 + i } else { 781 + i - 120 }
}

pub(super) fn first_break(
    bars: impl Iterator<Item = Candle>,
    high: f64,
    low: f64,
) -> Option<(usize, bool)> {
    bars.enumerate()
        .find(|(_, bar)| bar.close > high || bar.close < low)
        .map(|(i, bar)| (i, bar.close > high))
}

// Emit only on the first break and the first return, never on a catch-up scan.
pub(super) fn live(points: &[Point], t: Time, code: &str) -> Option<(bool, pulse::Alert)> {
    let m = (t.hour() * 60 + t.minute()) as usize;
    if !session::trading(t) || !(601..=897).contains(&m) {
        return None;
    }
    let n = points.partition_point(|p| p.end <= m);
    let data = &points[..n];
    if n <= 30
        || n > 237
        || data.last()?.end != m
        || data.iter().enumerate().any(|(i, x)| {
            x.provisional
                || x.end != expected(i)
                || x.bar.volume <= 0.
                || x.bar.day != t.date_naive()
        })
    {
        return None;
    }
    let high = data[..30].iter().map(|x| x.bar.high).fold(0., f64::max);
    let low = data[..30]
        .iter()
        .map(|x| x.bar.low)
        .fold(f64::INFINITY, f64::min);
    if high <= low {
        return None;
    }
    let tail = &data[30..];
    let (hit, up) = first_break(tail.iter().map(|x| x.bar), high, low)?;
    let back = tail[hit + 1..].iter().position(|x| {
        if up {
            x.bar.close <= high
        } else {
            x.bar.close >= low
        }
    });
    let returned = if hit + 1 == tail.len() {
        false
    } else if back.is_some_and(|pos| hit + 2 + pos == tail.len()) {
        true
    } else {
        return None;
    };
    let level = if up { high } else { low };
    let action = match (returned, up) {
        (false, true) => "首次站上上沿",
        (false, false) => "首次跌破下沿",
        (true, true) => "跌回上沿或以下",
        (true, false) => "收复下沿",
    };
    let at = t.with_second(0)?.with_nanosecond(0)?.timestamp_millis();
    Some((
        returned,
        pulse::Alert {
            symbol: code.into(),
            at,
            price: data.last()?.bar.close,
            risk: returned == up,
            reason: format!("开盘区间 · 分钟收盘{action} {level:.2}"),
            lag_ms: t.timestamp_millis() - at,
        },
    ))
}

pub(super) fn report(points: &[Point], cutoff: usize) -> Result<String> {
    let until = cutoff.min(14 * 60 + 57);
    let data: Vec<_> = points
        .iter()
        .take_while(|x| x.end <= until && !x.provisional)
        .collect();
    if data.len() < 30 {
        return Err("等待 10:00 完成开盘半小时".into());
    }
    if data.len() > 240
        || data.iter().enumerate().any(|(i, p)| {
            p.end != expected(i) || p.bar.day != data[0].bar.day || p.bar.volume <= 0.
        })
    {
        return Err("分钟线中断或无成交，暂停判断".into());
    }
    let last = data.last().unwrap();
    let high = data[..30].iter().map(|x| x.bar.high).fold(0., f64::max);
    let low = data[..30]
        .iter()
        .map(|x| x.bar.low)
        .fold(f64::INFINITY, f64::min);
    if high <= low {
        return Err("开盘区间无波动".into());
    }
    let mut out = vec![
        format!(
            "{} 截至 {} · {} 根已结束分钟线",
            last.bar.day,
            clock(last.end),
            data.len()
        ),
        format!(
            "开盘半小时  低 {low:.2}  高 {high:.2}  ·  当前分钟收盘 {:.2}",
            last.bar.close
        ),
    ];
    if cutoff > until {
        out.push("仅复盘至 14:57，不含收盘集合竞价。".into());
    }
    if last.end < until && !(last.end == 690 && until <= 780) {
        out.push(format!(
            "只分析已取得的分钟线，{} 后的数据未计入。",
            clock(last.end)
        ));
    }
    let tail = &data[30..];
    if let Some((i, up)) = first_break(tail.iter().map(|x| x.bar), high, low) {
        let hit = tail[i];
        out.push(format!(
            "{} 首次{}，分钟收盘 {:.2}",
            clock(hit.end),
            if up {
                "站上区间上沿"
            } else {
                "跌破区间下沿"
            },
            hit.bar.close
        ));
        let back = tail[i + 1..].iter().find(|x| {
            if up {
                x.bar.close <= high
            } else {
                x.bar.close >= low
            }
        });
        out.push(
            back.map(|x| {
                format!(
                    "{} 已{}，首次突破未持续",
                    clock(x.end),
                    if up {
                        "跌回上沿或以下"
                    } else {
                        "收复下沿"
                    }
                )
            })
            .unwrap_or_else(|| "此后尚未观察到收回突破价位".into()),
        );
    } else {
        out.push("10:00 后未见分钟收盘突破开盘区间".into())
    }
    if data.len() >= 6 && last.end - data[data.len() - 6].end == 5 {
        let avg = data[data.len() - 6..data.len() - 1]
            .iter()
            .map(|p| p.bar.volume)
            .sum::<f64>()
            / 5.;
        out.push(format!(
            "最后一分钟成交量为此前五分钟均量的 {:.2} 倍",
            last.bar.volume / avg
        ));
    }
    out.push("只比较分钟收盘价，不代表实际成交或次日收益。".into());
    Ok(out.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> Vec<Point> {
        (0..240)
            .map(|i| Point {
                end: expected(i),
                provisional: false,
                bar: Candle {
                    day: NaiveDate::from_ymd_opt(2026, 12, 30).unwrap(),
                    high: 11.,
                    low: 9.,
                    close: 10.,
                    open: 10.,
                    volume: 100.,
                },
            })
            .collect()
    }
    #[test]
    fn event_must_be_current_complete_and_first() {
        let t: Time = "2026-12-30T10:01:30+08:00".parse().unwrap();
        let mut v = sample();
        v[30].bar.high = 12.;
        v[30].bar.close = 12.;
        let (back, signal) = live(&v, t, "X").unwrap();
        assert!(!back && !signal.risk);
        assert!(live(&v, t + Duration::minutes(1), "X").unwrap().1.risk);
        assert!(live(&v, t + Duration::minutes(2), "X").is_none());
        assert!(live(&v, t + Duration::days(1), "X").is_none());
        assert!(live(&v, t + Duration::hours(2), "X").is_none());
        v[30].provisional = true;
        assert!(live(&v, t, "X").is_none());
    }
    #[test]
    fn no_future_leak_and_no_wick_signal() {
        let mut v = sample();
        assert!(report(&v, 599).is_err());
        v[30].bar.high = 12.;
        let before = report(&v, 601).unwrap();
        assert!(before.contains("未见"));
        v[31].bar.close = 12.;
        v[31].bar.high = 12.;
        assert_eq!(before, report(&v, 601).unwrap());
        assert!(report(&v, 602).unwrap().contains("10:02 首次站上"));
        assert!(!report(&v, 602).unwrap().contains("未持续"));
        assert!(report(&v, 603).unwrap().contains("未持续"));
        v[31].provisional = true;
        let partial = report(&v, 610).unwrap();
        let notice = "只分析已取得的分钟线，10:01 后的数据未计入。\n";
        assert!(partial.contains(notice));
        assert_eq!(before, partial.replace(notice, ""));
    }
    #[test]
    fn closing_auction_cannot_invalidate_a_continuous_session() {
        let mut v = sample();
        v[238].bar.volume = 0.;
        v[239].bar.close = 12.;
        let s = report(&v, 900).unwrap();
        assert!(s.contains("14:57") && s.contains("未见") && s.contains("不含收盘集合竞价"));
        v[236].bar.volume = 0.;
        assert!(report(&v, 900).is_err());
    }
    #[test]
    fn no_cross_lunch_volume_or_missing_bars() {
        let mut v = sample();
        v[120].bar.close = 8.;
        v[120].bar.low = 8.;
        let s = report(&v, 781).unwrap();
        assert!(s.contains("跌破") && !s.contains("均量"));
        assert!(report(&v, 786).unwrap().contains("均量"));
        v.remove(21);
        assert!(report(&v, 900).is_err());
    }
}
