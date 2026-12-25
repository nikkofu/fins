use super::*;
use std::collections::BTreeMap;

const INPUT: &str = "state/validation-input.json";
pub fn refresh(c: &Config) -> Result<()> {
    let t = now();
    let key = api_key(t)?;
    let start = t - Duration::days(730);
    let end = t - Duration::days(1);
    let cal = fetch(
        &format!(
            "a-share/calendar/trading-days?start_date={}&end_date={}",
            date(start),
            date(end)
        ),
        &key,
    )?;
    let mut dates: Vec<_> = rows(&cal["item"])
        .iter()
        .filter_map(|v| v["date"].as_str())
        .filter(|s| s.len() == 8 && s.bytes().all(|v| v.is_ascii_digit()) && *s < date(t).as_str())
        .collect();
    dates.sort_unstable();
    dates.dedup();
    if dates.len() < 30 {
        return Err("交易日覆盖不足".into());
    }
    let mut data = json!({"dates":dates,"captured":t.to_rfc3339(),"adjust":"forward","source":"fuyao","bars":{}});
    for symbol in &c.symbols {
        pause(2);
        let d = fetch(
            &format!(
                "a-share/prices/historical?thscode={symbol}&interval=1d&start={}&end={}&adjust=forward",
                start.timestamp_millis(),
                t.timestamp_millis()
            ),
            &key,
        )?;
        let mut series = BTreeMap::new();
        for [ts, o, h, l, p, v] in desk::compact(&d) {
            if let Some(t) = stamp(&json!(ts as i64)) {
                series.insert(date(t), [o, h, l, p, v]);
            }
        }
        if series.is_empty() {
            return Err("复权日线缺失".into());
        }
        data["bars"][symbol] = json!(series);
    }
    save(
        &format!("state/validation-input-{}.json", t.timestamp()),
        &data.to_string(),
    )?;
    save(INPUT, &data.to_string())
}
#[derive(Clone, Copy)]
struct Bar {
    open: f64,
    high: f64,
    low: f64,
    close: f64,
}
fn bar(v: &V) -> Option<Bar> {
    let b = Bar {
        open: v[0].as_f64()?,
        high: v[1].as_f64()?,
        low: v[2].as_f64()?,
        close: v[3].as_f64()?,
    };
    (v[4].as_f64()? > 0.
        && b.low > 0.
        && b.low <= b.open.min(b.close)
        && b.high >= b.open.max(b.close))
    .then_some(b)
}
fn window(c: &Config, data: &V, dates: &[&str], cost: f64) -> V {
    let (mut missing, mut signals, mut rejected, mut filled, mut unresolved) = (0, 0, 0, 0, 0);
    let (mut gross, mut net, mut benchmark) = (0., 0., 0.);
    let mut log = vec![];
    for w in dates.windows(4) {
        let at = |s: &str, j: usize| bar(&data["bars"][s][w[j]]);
        let Some(pairs) = c
            .symbols
            .iter()
            .map(|s| Some((s, at(s, 0)?, at(s, 1)?)))
            .collect::<Option<Vec<_>>>()
        else {
            missing += 1;
            continue;
        };
        let up = pairs.iter().filter(|(_, a, b)| b.close > a.close).count();
        if (up as f64) < c.min_breadth * pairs.len() as f64 {
            continue;
        }
        let mut selected = vec![];
        for (s, a, b) in pairs {
            if !screen::qualifies(c, (b.close / a.close - 1.) * 100., b.close, b.high, b.low) {
                continue;
            }
            signals += 1;
            let Some(entry) = at(s, 2) else {
                rejected += 1;
                continue;
            };
            if entry.open <= b.high || entry.high == entry.low {
                rejected += 1;
                continue;
            }
            selected.push((s, entry.open))
        }
        if selected.is_empty() {
            continue;
        }
        let basket = c
            .symbols
            .iter()
            .map(|s| {
                let a = at(s, 2)?;
                let b = at(s, 3)?;
                (a.high > a.low && b.high > b.low).then_some(b.open / a.open)
            })
            .collect::<Option<Vec<_>>>();
        for (s, p) in selected {
            let Some(exit) = at(s, 3).filter(|x| x.high > x.low) else {
                unresolved += 1;
                continue;
            };
            let Some(ref basket) = basket else {
                unresolved += 1;
                continue;
            };
            let ratio = exit.open / p;
            let base = basket.iter().sum::<f64>() / basket.len() as f64;
            let factor = (1. - cost) / (1. + cost);
            gross += ratio - 1.;
            net += ratio * factor - 1.;
            benchmark += base * factor - 1.;
            filled += 1;
            log.push(json!({"symbol":s,"signal":w[1],"entry":w[2],"exit":w[3],"buy":p,"sell":exit.open,"net":ratio*factor-1.,"baseline":base*factor-1.}));
        }
    }
    let pct = |v: f64| {
        if filled > 0 {
            Some(v * 100. / filled as f64)
        } else {
            None
        }
    };
    json!({"first":dates.first(),"last":dates.last(),"windows":dates.len().saturating_sub(3),"missing":missing,"signals":signals,"no_entry":rejected,"unresolved":unresolved,"matched":filled,"gross_pct":pct(gross),"net_pct":pct(net),"baseline_pct":pct(benchmark),"excess_pct":pct(net-benchmark),"audit":log})
}
pub fn run(c: &Config) -> Result<()> {
    if env::args().nth(2).as_deref() == Some("--refresh") {
        refresh(c)?
    }
    let data: V = serde_json::from_str(
        &fs::read_to_string(INPUT).map_err(|_| "先执行 ./start.sh validate --refresh")?,
    )?;
    let dates: Vec<_> = rows(&data["dates"]).iter().filter_map(V::as_str).collect();
    if dates.len() < 30
        || data["adjust"] != "forward"
        || dates.windows(2).any(|w| w[0] >= w[1])
        || c.symbols.iter().any(|s| !data["bars"][s].is_object())
    {
        return Err("验证集无效或自选变更，请刷新".into());
    }
    let (train, test) = dates.split_at(dates.len() * 7 / 10);
    let fee = env::var("FINS_FEE_BPS")
        .unwrap_or("3".into())
        .parse::<u32>()?;
    let slip = env::var("FINS_SLIP_BPS")
        .unwrap_or("5".into())
        .parse::<u32>()?;
    if fee > 500 || slip > 500 {
        return Err("单项成本必须在 0 到 500 基点".into());
    }
    let cost = (fee + slip) as f64 / 10000.;
    let mut report = json!({"train":window(c,&data,train,cost),"holdout":window(c,&data,test,cost),"fee_bps":fee,"slippage_bps":slip,"captured":data["captured"],"adjust":data["adjust"],"symbols":c.symbols,"min_gain":c.min_gain,"max_gain":c.max_gain,"min_breadth":c.min_breadth});
    save("state/validation.json", &report.to_string())?;
    for k in ["train", "holdout"] {
        report[k].as_object_mut().unwrap().remove("audit");
    }
    println!("{report}");
    Ok(())
}
#[test]
fn simulation() {
    let mut c: Config = toml::from_str(include_str!("../fins.example.toml")).unwrap();
    c.symbols = vec!["S".into()];
    let mut d = json!({"bars":{"S":{"a":[10,10,9,10,1],"b":[10,10.2,10,10.2,1],"c":[10.3,11,10,10.5,1],"d":[10.4,11,10,10.6,1]}}});
    let w = |d: &V| window(&c, d, &["a", "b", "c", "d"], 0.001);
    let r = w(&d);
    assert_eq!(r["matched"], 1);
    assert!(r["net_pct"].as_f64() < r["gross_pct"].as_f64());
    assert_eq!(r["excess_pct"], 0.);
    d["bars"]["S"]["d"] = V::Null;
    assert_eq!(w(&d)["unresolved"], 1);
    d["bars"]["S"]["c"][4] = json!(0);
    assert_eq!(w(&d)["no_entry"], 1);
}
