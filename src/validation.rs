use super::*;
pub(crate) mod forward;
mod opening;
use std::{collections::BTreeMap, path::Path};
const ARCHIVES: &str = "state/experiments";
const METHOD: &str = "gap-open-paired-v1";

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
pub(crate) fn window(c: &Config, data: &V, dates: &[&str], cost: f64) -> V {
    let (mut missing, mut signals, mut rejected, mut filled, mut unresolved) = (0, 0, 0, 0, 0);
    let (mut gross, mut net, mut benchmark) = (0., 0., 0.);
    let mut log = vec![];
    let mut exclusions = Vec::new();
    let mut reasons = BTreeMap::<&str, u64>::new();
    let mut missing_dates = vec![];
    let mut breadth_rejected = 0;
    for w in dates.windows(4) {
        let at = |s: &str, j: usize| bar(&data["bars"][s][w[j]]);
        let Some(pairs) = c
            .symbols
            .iter()
            .map(|s| Some((s, at(s, 0)?, at(s, 1)?)))
            .collect::<Option<Vec<_>>>()
        else {
            missing += 1;
            missing_dates.push(w[1]);
            continue;
        };
        let up = pairs.iter().filter(|(_, a, b)| b.close > a.close).count();
        if (up as f64) < c.min_breadth * pairs.len() as f64 {
            breadth_rejected += 1;
            continue;
        }
        let mut exclude = |symbol: &str, reason: &'static str| {
            *reasons.entry(reason).or_default() += 1;
            exclusions.push(
                json!({"symbol":symbol,"signal":w[1],"entry":w[2],"exit":w[3],"reason":reason}),
            );
        };
        let mut selected = vec![];
        for (s, a, b) in pairs {
            if !screen::qualifies(c, (b.close / a.close - 1.) * 100., b.close, b.high, b.low) {
                continue;
            }
            signals += 1;
            let Some(entry) = at(s, 2) else {
                exclude(s, "entry_missing");
                rejected += 1;
                continue;
            };
            if entry.open <= b.high || entry.high == entry.low {
                exclude(
                    s,
                    if entry.open <= b.high {
                        "open_below_or_equal_trigger"
                    } else {
                        "entry_flat"
                    },
                );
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
            let Some(exit) = at(s, 3) else {
                exclude(s, "exit_missing");
                unresolved += 1;
                continue;
            };
            if exit.high == exit.low {
                exclude(s, "exit_flat");
                unresolved += 1;
                continue;
            };
            let Some(ref basket) = basket else {
                exclude(s, "baseline_incomplete");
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
    json!({"first":dates.first(),"last":dates.last(),"windows":dates.len().saturating_sub(3),"missing":missing,"signals":signals,"no_entry":rejected,"unresolved":unresolved,"matched":filled,"gross_pct":pct(gross),"net_pct":pct(net),"baseline_pct":pct(benchmark),"excess_pct":pct(net-benchmark),"audit":log,"excluded":exclusions,"excluded_reasons":reasons,"missing_dates":missing_dates,"breadth_rejected":breadth_rejected})
}
fn calculate(c: &Config, data: &V, fee: u32, slip: u32) -> Result<V> {
    if fee > 500 || slip > 500 {
        return Err("单项成本必须在 0 到 500 基点".into());
    }
    let dates = rows(&data["dates"])
        .iter()
        .map(|v| v.as_str().ok_or("交易日期格式无效"))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let captured = data["captured"]
        .as_str()
        .ok_or("缺少输入时间")?
        .parse::<Time>()?
        .with_timezone(now().offset());
    if dates.len() < 30
        || data["adjust"] != "forward"
        || data["source"] != "fuyao"
        || dates.iter().any(|day| {
            day.len() != 8
                || !day.bytes().all(|v| v.is_ascii_digit())
                || chrono::NaiveDate::parse_from_str(day, "%Y%m%d").is_err()
        })
        || dates
            .last()
            .is_some_and(|day| *day >= date(captured).as_str())
        || dates.windows(2).any(|w| w[0] >= w[1])
        || c.symbols.iter().any(|s| !data["bars"][s].is_object())
    {
        return Err("验证集无效或自选变更，请刷新".into());
    }
    let (train, test) = dates.split_at(dates.len() * 7 / 10);
    let cost = (fee + slip) as f64 / 10000.;
    Ok(
        json!({"method":METHOD,"source":data["source"],"train":window(c,data,train,cost),
       "holdout":window(c,data,test,cost),"fee_bps":fee,"slippage_bps":slip,"captured":data["captured"],
       "adjust":data["adjust"],"symbols":c.symbols,"min_gain":c.min_gain,"max_gain":c.max_gain,
       "min_breadth":c.min_breadth,"min_position":screen::MIN_POSITION}),
    )
}

fn archive(input: &V, report: &V) -> Result<String> {
    fs::create_dir_all(ARCHIVES)?;
    let id = format!(
        "{}-{}",
        now().format("%Y%m%d-%H%M%S-%f"),
        std::process::id()
    );
    let path = format!("{ARCHIVES}/{id}.json");
    let blob = json!({"schema":1,"build":env!("FINS_BUILD"),"input":input,"report":report,"id":id});
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;
    file.write_all(blob.to_string().as_bytes())?;
    file.sync_all()?;
    Ok(id)
}

fn read_json(path: &Path) -> Result<V> {
    let raw = provider::read_limited(path, 16 * 1024 * 1024)?;
    Ok(serde_json::from_str(&raw)?)
}
fn verified_bundle(id: &str) -> Result<(V, V)> {
    if !(15..=48).contains(&id.len()) || !id.bytes().all(|b| b.is_ascii_digit() || b == b'-') {
        return Err("实验编号无效".into());
    }
    let dir = Path::new(ARCHIVES);
    if dir.is_symlink() {
        return Err("实验目录不能使用符号链接".into());
    }
    let mut raw = read_json(&dir.join(format!("{id}.json")))?;
    let cached = &raw["report"];
    if raw["schema"] != 1 || raw["id"] != id || cached["method"] != METHOD {
        return Err("报告编号或计算方法不匹配".into());
    }
    let c = checked_config(Config {
        symbols: serde_json::from_value(cached["symbols"].clone())?,
        goal: String::new(),
        min_gain: cached["min_gain"].as_f64().ok_or("缺少涨幅下限")?,
        max_gain: cached["max_gain"].as_f64().ok_or("缺少涨幅上限")?,
        min_breadth: cached["min_breadth"].as_f64().ok_or("缺少上涨比例")?,
        interval_seconds: 300,
        auto_review: false,
        retry_transient: false,
    })?;
    let mut report = calculate(
        &c,
        &raw["input"],
        serde_json::from_value(cached["fee_bps"].clone())?,
        serde_json::from_value(cached["slippage_bps"].clone())?,
    )?;
    if &report != cached {
        return Err("独立重算与已保存的逐笔记录不一致，原报告保持不变".into());
    }
    report["experiment"] = json!(id);
    report["build"] = raw["build"].clone();
    Ok((report, raw["input"].take()))
}

fn verified(id: &str) -> Result<V> {
    Ok(verified_bundle(id)?.0)
}

fn reproduce(id: &str) -> Result<V> {
    let report = verified(id)?;
    Ok(
        json!({"id":id,"verified":true,"original_build":report["build"],"verifier_build":env!("FINS_BUILD"),
             "method":METHOD,"holdout_signals":report["holdout"]["signals"],"matched":report["holdout"]["matched"]}),
    )
}

// Keep the original estimator and archived report unchanged. This descriptive
// sensitivity weights each entry session once, irrespective of trade count.
pub(crate) fn by_session(block: &V) -> V {
    let mut dates = BTreeMap::<&str, (usize, f64)>::new();
    for pair in rows(&block["audit"]) {
        let (Some(day), Some(net), Some(baseline)) = (
            pair["entry"].as_str(),
            pair["net"].as_f64(),
            pair["baseline"].as_f64(),
        ) else {
            return V::Null;
        };
        let value = dates.entry(day).or_default();
        value.0 += 1;
        value.1 += 100. * (net - baseline);
    }
    let values: Vec<_> = dates.values().map(|(n, total)| total / *n as f64).collect();
    let count = values.len();
    let sum = values.iter().sum::<f64>();
    let (min, max) = if count > 1 {
        let lo = values.iter().copied().fold(f64::INFINITY, f64::min);
        let hi = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        (
            Some((sum - hi) / (count - 1) as f64),
            Some((sum - lo) / (count - 1) as f64),
        )
    } else {
        (None, None)
    };
    json!({"days":count,"matched":rows(&block["audit"]).len(),
        "excess_pct":if count>0{Some(sum/count as f64)}else{None},
        "leave_one_out_min_pct":min,"leave_one_out_max_pct":max})
}

pub(crate) fn matches_settings(v: &V, c: &Config) -> bool {
    v["symbols"] == json!(c.symbols)
        && v["min_gain"] == c.min_gain
        && v["max_gain"] == c.max_gain
        && v["min_breadth"] == c.min_breadth
        && v["min_position"] == screen::MIN_POSITION
}

pub(crate) fn current() -> Result<V> {
    let path = Path::new("state/validation.json");
    if !path.try_exists()? && !path.is_symlink() {
        return Ok(V::Null);
    }
    let mut v = read_json(path)?;
    if !v.is_object() {
        return Err("实验报告格式错误".into());
    }
    if v.get("experiment").is_none() && v["method"] != METHOD {
        v["verified"] = json!(false);
        return Ok(v);
    }
    let id = v["experiment"].as_str().ok_or("当前报告缺少归档编号")?;
    if verified(id)? != v {
        return Err("最新报告与归档重算不一致，不能引用".into());
    }
    if v["captured"]
        .as_str()
        .and_then(|s| s.parse::<Time>().ok())
        .is_none_or(|at| at > now())
    {
        return Err("实验输入时间异常".into());
    }
    v["verified"] = json!(true);
    v["session_summary"] =
        json!({"train":by_session(&v["train"]),"holdout":by_session(&v["holdout"])});
    Ok(v)
}

pub(crate) fn months(block: &V) -> Vec<V> {
    let mut groups = BTreeMap::<String, Vec<&V>>::new();
    for item in rows(&block["audit"]) {
        if let Some(month) = item["entry"].as_str().and_then(|d| d.get(..6)) {
            groups.entry(month.into()).or_default().push(item);
        }
    }
    groups
        .into_iter()
        .map(|(month, items)| {
            let mut summary = by_session(&json!({"audit":items}));
            summary["month"] = json!(month);
            summary
        })
        .collect()
}
fn check_current() -> Result<V> {
    let v = current()?;
    if v["verified"] != true {
        return Err("没有可验证归档的当前报告".into());
    }
    Ok(json!({"experiment":v["experiment"],"verified":true,
        "matches_current_settings":config().ok().map(|c|matches_settings(&v,&c)),
        "original_build":v["build"],"verifier_build":env!("FINS_BUILD"),
        "method":v["method"],"asof":v["holdout"]["last"],"session_summary":v["session_summary"],"holdout_months":months(&v["holdout"])}))
}

pub fn run() -> Result<()> {
    let args: Vec<_> = env::args().skip(2).collect();
    match args.as_slice() {
        [op, rest @ ..] if op == "--opening" => return opening::run(rest),
        [op, rest @ ..] if op == "--forward" => return forward::run(rest),
        [op] if op == "--check" => {
            outln!("{}", check_current()?);
            return Ok(());
        }
        [op, id] if op == "--reproduce" => {
            outln!("{}", reproduce(id)?);
            return Ok(());
        }
        [op] if op == "--list" => {
            if Path::new(ARCHIVES).is_dir() {
                let mut entries = fs::read_dir(ARCHIVES)?
                    .filter_map(|e| e.ok()?.path().file_stem()?.to_str().map(str::to_string))
                    .filter(|s| s.bytes().all(|c| c.is_ascii_digit() || c == b'-'))
                    .collect::<Vec<_>>();
                entries.sort();
                for id in entries.iter().rev() {
                    outln!("{id}")
                }
            }
            return Ok(());
        }
        [] => (),
        [v] if v == "--refresh" => (),
        _ => return Err(
            "validate [--refresh | --list | --check | --opening [实验编号] | --forward [实验编号] | --reproduce 实验编号]"
                .into(),
        ),
    }
    let c = config()?;
    fs::create_dir_all("state")?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open("state/validation.lock")?;
    lock.try_lock()?;
    let fee = env::var("FINS_FEE_BPS")
        .unwrap_or("3".into())
        .parse::<u32>()?;
    let slip = env::var("FINS_SLIP_BPS")
        .unwrap_or("5".into())
        .parse::<u32>()?;
    if fee > 500 || slip > 500 {
        return Err("费用与滑点设置不在允许范围内".into());
    }
    if !args.is_empty() {
        refresh(&c)?
    }
    let data: V = serde_json::from_str(
        &fs::read_to_string(INPUT).map_err(|_| "先执行 ./start.sh validate --refresh")?,
    )?;
    let mut report = calculate(&c, &data, fee, slip)?;
    let id = archive(&data, &report)?;
    reproduce(&id)?;
    report["experiment"] = json!(id);
    report["build"] = json!(env!("FINS_BUILD"));
    save("state/validation.json", &report.to_string())?;
    for k in ["train", "holdout"] {
        for key in ["audit", "excluded", "missing_dates"] {
            report[k].as_object_mut().unwrap().remove(key);
        }
    }
    outln!("{report}");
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

#[test]
fn day_weighting_and_sensitivity() {
    let sample = |day: &str, pct: f64| json!({"entry":day,"net":pct/100.,"baseline":0.});
    let stats = by_session(&json!({"audit":[sample("D1",1.),sample("D1",3.),sample("D2",-4.)]}));
    assert_eq!(stats["days"], 2);
    assert_eq!(stats["matched"], 3);
    assert_eq!(stats["excess_pct"], -1.);
    assert_eq!(stats["leave_one_out_min_pct"], -4.);
    assert_eq!(stats["leave_one_out_max_pct"], 2.);
    assert!(by_session(&json!({"audit":[sample("D1",2.)]}))["leave_one_out_min_pct"].is_null());
    assert!(by_session(&json!({"audit":[]}))["excess_pct"].is_null());
}
