use super::*;
use std::collections::BTreeMap;

fn outcome(h: f64, l: f64, next: Option<&[f64; 3]>) -> usize {
    match next {
        None => 4,
        Some([_, hi, lo]) => match (*hi > h, *lo < l) {
            (true, false) => 0,
            (false, true) => 1,
            (true, true) => 2,
            (false, false) => 3,
        },
    }
}
pub fn study(c: &Config, bars: &V, t: Time) -> V {
    let mut days = BTreeMap::<chrono::NaiveDate, BTreeMap<&str, [f64; 3]>>::new();
    for symbol in &c.symbols {
        for b in rows(&bars[symbol]) {
            let Some(ts) = b[0]
                .as_f64()
                .and_then(|ms| DateTime::from_timestamp_millis(ms as i64))
            else {
                continue;
            };
            let day = ts.with_timezone(t.offset()).date_naive();
            if day >= t.date_naive() {
                continue;
            }
            let by_symbol = days.entry(day).or_default();
            if let (Some(close), Some(high), Some(low), Some(volume)) =
                (b[4].as_f64(), b[2].as_f64(), b[3].as_f64(), b[5].as_f64())
                && volume > 0.
                && low > 0.
                && low <= close
                && close <= high
            {
                by_symbol.insert(symbol, [close, high, low]);
            }
        }
    }
    let dates = days.keys().collect::<Vec<_>>();
    let mut counts = [0usize; 5];
    let mut eligible = 0;
    let mut skipped = 0;
    for window in dates.windows(3) {
        let prev = &days[window[0]];
        let today = &days[window[1]];
        let next = &days[window[2]];
        if prev.len() != c.symbols.len() || today.len() != c.symbols.len() {
            skipped += 1;
            continue;
        }
        eligible += 1;
        let up = today.iter().filter(|(s, b)| b[0] > prev[**s][0]).count();
        if (up as f64) < c.min_breadth * today.len() as f64 {
            continue;
        }
        for (s, [close, high, low]) in today {
            let g = ((close / prev[s][0] - 1.) * 1e8).round() / 1e6;
            if screen::qualifies(c, g, *close, *high, *low) {
                counts[outcome(*high, *low, next.get(s))] += 1
            }
        }
    }
    let label = |d: &&chrono::NaiveDate| d.format("%Y%m%d").to_string();
    json!({"start":dates.first().map(label),"end":dates.last().map(label),"eligible":eligible,"skipped":skipped,"signals":counts.iter().sum::<usize>(),"breakout":counts[0],"invalid":counts[1],"both":counts[2],"neither":counts[3],"missing":counts[4]})
}
#[test]
fn cases() {
    assert_eq!(outcome(10., 8., None), 4);
    for (i, (h, l)) in [(11., 8.), (10., 7.), (11., 7.), (10., 8.)]
        .into_iter()
        .enumerate()
    {
        assert_eq!(outcome(10., 8., Some(&[9., h, l])), i)
    }
}
#[test]
fn no_incomplete_day() {
    let mut c: Config = toml::from_str(include_str!("../fins.example.toml")).unwrap();
    c.symbols = vec!["A".into()];
    let t: Time = "2026-12-25T12:00:00+08:00".parse().unwrap();
    let row = |n, h, close| {
        json!([
            (t - Duration::days(n)).timestamp_millis(),
            10,
            h,
            9,
            close,
            1
        ])
    };
    let b = json!({"A":[row(3,10.,10.),row(2,10.2,10.2),row(1,11.,10.),row(0,12.,11.)]});
    let r = study(&c, &b, t);
    assert_eq!(r["start"], "20261222");
    assert_eq!(r["end"], "20261224");
    assert_eq!(r["eligible"], 1);
    assert_eq!(r["breakout"], 1)
}
