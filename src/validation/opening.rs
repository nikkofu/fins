//! Describe how the old full-day filters affect an already archived experiment.
//! All signal rows (paired and excluded) are considered. Only open prices
//! determine this alternative's trigger, exit and contemporaneous benchmark.
use super::*;

fn price(data: &V, symbol: &str, date: &str) -> Option<f64> {
    data["bars"][symbol][date][0]
        .as_f64()
        .filter(|v| v.is_finite() && *v > 0.)
}

fn pair(
    data: &V,
    symbols: &[String],
    item: &V,
    cost: f64,
) -> std::result::Result<(f64, f64), &'static str> {
    let s = item["symbol"].as_str().ok_or("symbol_missing")?;
    let day = item["signal"].as_str().ok_or("signal_missing")?;
    let entry = item["entry"].as_str().ok_or("entry_missing")?;
    let exit = item["exit"].as_str().ok_or("exit_missing")?;
    let high = data["bars"][s][day][1].as_f64().ok_or("trigger_missing")?;
    let buy = price(data, s, entry).ok_or("entry_open_missing")?;
    if buy <= high {
        return Err("open_below_or_equal_trigger");
    }
    let sell = price(data, s, exit).ok_or("exit_open_missing")?;
    let mut basket = 0.;
    for symbol in symbols {
        let a = price(data, symbol, entry).ok_or("baseline_open_missing")?;
        let b = price(data, symbol, exit).ok_or("baseline_open_missing")?;
        basket += b / a;
    }
    let factor = (1. - cost) / (1. + cost);
    let net = sell / buy * factor - 1.;
    let base = basket / symbols.len() as f64 * factor - 1.;
    if !(net.is_finite() && base.is_finite()) {
        return Err("invalid_ratio");
    }
    Ok((net, base))
}

fn compare(data: &V, symbols: &[String], block: &V, cost: f64, details: bool) -> Result<V> {
    let mut paired = Vec::new();
    let mut skips = BTreeMap::<&str, usize>::new();
    let mut recovery = BTreeMap::<&str, usize>::new();
    let mut input_rows: Vec<_> = rows(&block["audit"])
        .iter()
        .chain(rows(&block["excluded"]))
        .collect();
    if Some(input_rows.len() as u64) != block["signals"].as_u64() {
        return Err("原报告信号数量不一致".into());
    }
    input_rows.sort_by_key(|r| (r["signal"].as_str(), r["symbol"].as_str()));
    let mut added = 0;
    let mut changed = vec![];
    let mut no_volume = 0;
    let mut flat = 0;
    for item in input_rows {
        let original = item["reason"].as_str();
        match pair(data, symbols, item, cost) {
            Err(why) => {
                if original.is_none() {
                    return Err("原配对记录缺少有效开盘价".into());
                }
                *skips.entry(why).or_default() += 1;
                if details && original != Some(why) {
                    changed.push(json!({"symbol":item["symbol"],"signal":item["signal"],
                        "entry":item["entry"],"exit":item["exit"],"original":original,"opening":why}));
                }
            }
            Ok((net, base)) => {
                if let Some(reason) = original {
                    added += 1;
                    *recovery.entry(reason).or_default() += 1;
                    if details {
                        changed.push(json!({"symbol":item["symbol"],"signal":item["signal"],"entry":item["entry"],
                            "exit":item["exit"],"original":original,"opening":"paired","net":net,"baseline":base}));
                    }
                }
                // Full-day information is only used here, after pairing, as a
                // warning about the unverified execution hypothesis.
                let s = item["symbol"].as_str().ok_or("无标的")?;
                let rows =
                    ["entry", "exit"].map(|key| &data["bars"][s][item[key].as_str().unwrap_or("")]);
                no_volume +=
                    usize::from(rows.iter().any(|r| r[4].as_f64().is_none_or(|x| x <= 0.)));
                flat += usize::from(rows.iter().any(|r| r[1].as_f64().is_some() && r[1] == r[2]));
                paired.push(json!({"entry":item["entry"],"net":net,"baseline":base}));
            }
        }
    }
    let count = paired.len();
    let mean = |key: &str| {
        if count == 0 {
            None
        } else {
            Some(paired.iter().filter_map(|v| v[key].as_f64()).sum::<f64>() * 100. / count as f64)
        }
    };
    let net = mean("net");
    let baseline = mean("baseline");
    let excess = net.zip(baseline).map(|(n, b)| n - b);
    let delta = excess
        .zip(block["excess_pct"].as_f64())
        .map(|(a, b)| if (a - b).abs() < 1e-12 { 0. } else { a - b });
    let mut result = json!({"first":block["first"],"last":block["last"],"signals":block["signals"],
       "original_matched":block["matched"],"original_excess_pct":block["excess_pct"],
       "matched":count,"additional_pairs":added,"additional_by_reason":recovery,"excluded":skips,
       "net_pct":net,"baseline_pct":baseline,"excess_pct":excess,"delta_pp":delta,
       "paired_without_positive_volume":no_volume,"paired_with_flat_day":flat,
       "by_entry_day":by_session(&json!({"audit":paired}))});
    if details {
        result["changes"] = json!(changed);
    }
    Ok(result)
}

pub(super) fn report(id: Option<&str>, details: bool) -> Result<V> {
    let (v, data) = if let Some(id) = id {
        verified_bundle(id)?
    } else {
        let latest = read_json(Path::new("state/validation.json"))?;
        let id = latest["experiment"].as_str().ok_or("没有当前实验编号")?;
        let bundle = verified_bundle(id)?;
        if bundle.0 != latest {
            return Err("当前报告与原实验重算不一致".into());
        }
        bundle
    };
    if v["captured"]
        .as_str()
        .and_then(|s| s.parse::<Time>().ok())
        .is_none_or(|t| t > now())
    {
        return Err("实验采集时间异常".into());
    }
    let symbols: Vec<String> = serde_json::from_value(v["symbols"].clone())?;
    let cost = (v["fee_bps"].as_f64().ok_or("费用缺失")?
        + v["slippage_bps"].as_f64().ok_or("滑点缺失")?)
        / 10000.;
    Ok(
        json!({"experiment":v["experiment"],"method":"archived-open-only-v1","original":v["method"],
        "verified":true,"fee_bps":v["fee_bps"],"slippage_bps":v["slippage_bps"],
        "train":compare(&data,&symbols,&v["train"],cost,details)?,
        "holdout":compare(&data,&symbols,&v["holdout"],cost,details)?,
        "limitations":"固定历史信号，按开盘报价假设配对。无法确认成交、排队或可交易性，前复权与事后选样偏差仍在。"}),
    )
}

pub(super) fn run(args: &[String]) -> Result<()> {
    let mut id = None;
    let mut details = false;
    let mut json_output = false;
    for arg in args {
        match arg.as_str() {
            "--details" if !details => details = true,
            "--json" if !json_output => json_output = true,
            _ if !arg.starts_with('-') && id.is_none() => id = Some(arg.as_str()),
            _ => return Err("validate --opening [实验编号] [--json] [--details]".into()),
        }
    }
    let r = report(id, details)?;
    if json_output {
        outln!("{}", serde_json::to_string_pretty(&r)?);
        return Ok(());
    }
    outln!(
        "FINS  /  开盘价对照   每边费用 {} bp   滑点 {} bp",
        r["fee_bps"],
        r["slippage_bps"]
    );
    let pp = |v: &V| v.as_f64().map(|n| format!("{n:+.3}")).unwrap_or("—".into());
    for (key, title) in [("train", "训练段"), ("holdout", "留出段")] {
        let b = &r[key];
        outln!(
            "{title}   {} 至 {}   信号 {}   原配对 {}   开盘价配对 {}   新增 {}",
            clean(&b["first"]),
            clean(&b["last"]),
            b["signals"],
            b["original_matched"],
            b["matched"],
            b["additional_pairs"]
        );
        outln!(
            "  相对基准 {} → {} 个百分点   变化 {} 个百分点",
            pp(&b["original_excess_pct"]),
            pp(&b["excess_pct"]),
            pp(&b["delta_pp"])
        );
        outln!(
            "  事后检查 · 缺正成交量依据 {} 笔   含无波幅日 {} 笔",
            b["paired_without_positive_volume"],
            b["paired_with_flat_day"]
        );
        if details {
            for x in rows(&b["changes"]) {
                outln!(
                    "  {}  {}  {} → {}",
                    clean(&x["signal"]),
                    clean(&x["symbol"]),
                    clean(&x["original"]),
                    clean(&x["opening"])
                );
            }
        }
    }
    outln!("{}", r["limitations"].as_str().unwrap_or_default());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn outcome_is_not_selected_by_entry_or_exit_day_range_and_volume() {
        let symbols = vec!["X".into(), "Y".into()];
        let row = json!({"symbol":"X","signal":"a","entry":"b","exit":"c"});
        let mut d = json!({"bars":{"X":{"a":[10,11,9,10],"b":[12,13,10,12,9],"c":[13,16,12,13,12]},
               "Y":{"b":[5,6,4,5,12],"c":[6,7,3,6,20]}}});
        let result = pair(&d, &symbols, &row, 0.0008).unwrap();
        for s in &symbols {
            for k in ["b", "c"] {
                d["bars"][s][k] = json!([d["bars"][s][k][0], null, null, null, 0]);
            }
        }
        assert_eq!(pair(&d, &symbols, &row, 0.0008).unwrap(), result);
        d["bars"]["Y"]["c"][0] = V::Null;
        assert_eq!(
            pair(&d, &symbols, &row, 0.0008).unwrap_err(),
            "baseline_open_missing"
        );
        d["bars"]["X"]["c"][0] = V::Null;
        assert_eq!(
            pair(&d, &symbols, &row, 0.0008).unwrap_err(),
            "exit_open_missing"
        );
        d["bars"]["X"]["b"][0] = json!(11.);
        assert_eq!(
            pair(&d, &symbols, &row, 0.0008).unwrap_err(),
            "open_below_or_equal_trigger"
        );
        d["bars"]["X"]["b"][0] = V::Null;
        assert_eq!(
            pair(&d, &symbols, &row, 0.0008).unwrap_err(),
            "entry_open_missing"
        );
    }
}
