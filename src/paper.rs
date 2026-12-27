//! Local simulated cash and positions. The append-only fill list must reconstruct
//! every balance before it can be displayed or an explicitly confirmed fill added.
use super::*;
const PATH: &str = "state/paper.json";
const MAX_BYTES: u64 = 32 * 1024 * 1024;

fn empty() -> V {
    json!({"cash_cents":10_000_000,"positions":{},"fills":[]})
}

pub(crate) fn account() -> Result<V> {
    match fs::symlink_metadata(PATH) {
        Ok(_) => {
            let a: V = serde_json::from_str(&provider::read_limited(
                std::path::Path::new(PATH),
                MAX_BYTES,
            )?)?;
            reconcile(&a, now())?;
            Ok(a)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(empty()),
        Err(e) => Err(e.into()),
    }
}

fn book(a: &mut V, t: Time, side: &str, s: &str, qty: i64, cents: i64) -> Result<()> {
    if !(1..=1_000_000).contains(&qty) || !(1..=100_000_000).contains(&cents) || !valid_symbol(s) {
        return Err("模拟代码、数量或价格无效".into());
    }
    let day = date(t);
    let p = &a["positions"][s];
    let total = p["qty"].as_i64().unwrap_or_default();
    let locked = if p["day"] == day {
        p["locked"].as_i64().ok_or("持仓锁定无效")?
    } else {
        0
    };
    let cash = a["cash_cents"].as_i64().ok_or("模拟现金无效")?;
    let (delta, lock) = match side {
        "buy" if qty * cents <= cash => (qty, locked.checked_add(qty).ok_or("数量超限")?),
        "sell" if qty <= total - locked => (-qty, locked),
        _ => return Err("模拟资金或隔日可卖数量不足，或方向无效".into()),
    };
    let after = cash.checked_sub(cents * delta).ok_or("金额超限")?;
    let shares = total.checked_add(delta).ok_or("数量超限")?;
    a["cash_cents"] = json!(after);
    a["positions"][s] = json!({"day":day,"qty":shares,"locked":lock});
    Ok(())
}

fn fill_price(proof: &V, t: Time, s: &str) -> Result<i64> {
    let q = &proof["quote"];
    let captured = proof["captured"]
        .as_str()
        .and_then(|v| v.parse::<Time>().ok())
        .map(|v| v.with_timezone(t.offset()))
        .ok_or("采集时间无效")?;
    let batch = stamp(&proof["batch"]).ok_or("缺少整批就绪时间")?;
    let at = stamp(&q["asof"]).ok_or("缺少逐股就绪时间")?;
    if proof["schema"] != 1
        || proof["source"] != "fuyao"
        || proof["day"] != date(t)
        || q["thscode"] != s
        || captured > t
        || !session::fresh(t, captured)
        || !session::fresh(t, batch)
        || !session::fresh(t, at)
        || at < batch
        || at > captured + Duration::seconds(10)
    {
        return Err("非交易窗口或模拟报价证据失效".into());
    }
    let price = screen::valid_bar(q).ok_or("模拟报价区间或成交量无效")?.0;
    let cents = (price * 100.).round() as i64;
    if !(1..=100_000_000).contains(&cents) {
        return Err("模拟价格无效".into());
    }
    Ok(cents)
}

fn reconcile(a: &V, now: Time) -> Result<usize> {
    let mut replay = empty();
    let mut previous = None;
    let mut evidenced = 0;
    for fill in a["fills"].as_array().ok_or("模拟明细缺失")? {
        let t = fill["time"]
            .as_str()
            .ok_or("模拟成交时间缺失")?
            .parse::<Time>()?
            .with_timezone(now.offset());
        if t > now || !session::trading(t) || previous.is_some_and(|prev| t < prev) {
            return Err("模拟明细时间或顺序异常".into());
        }
        previous = Some(t);
        let symbol = fill["symbol"].as_str().ok_or("模拟代码缺失")?;
        let cents = fill["price_cents"].as_i64().ok_or("模拟金额缺失")?;
        if let Some(proof) = fill.get("evidence") {
            if fill_price(proof, t, symbol)? != cents {
                return Err("模拟成交与记录报价不一致".into());
            }
            evidenced += 1;
        }
        book(
            &mut replay,
            t,
            fill["side"].as_str().ok_or("模拟方向缺失")?,
            symbol,
            fill["qty"].as_i64().ok_or("模拟数量缺失")?,
            cents,
        )?;
    }
    if replay["cash_cents"] != a["cash_cents"] || replay["positions"] != a["positions"] {
        return Err("模拟账户的现金、持仓或隔日锁定与成交明细不符，原件已保留".into());
    }
    Ok(evidenced)
}

fn record(a: &mut V, snapshot: &V, t: Time, side: &str, s: &str, qty: i64) -> Result<()> {
    let day = date(t);
    let input = &snapshot["inputs"];
    if snapshot["plan"]["day"] != day
        || snapshot["plan"]["open"] != true
        || !rows(&input["calendar"]["item"])
            .iter()
            .any(|x| x["date"] == day)
    {
        return Err("日历未确认当日交易".into());
    }
    let quotes = &input["quotes"];
    let mut selected = rows(&quotes["item"]).iter().filter(|q| q["thscode"] == s);
    let q = selected.next().ok_or("缺少逐股行情")?;
    if selected.next().is_some() {
        return Err("同一标的报价重复".into());
    }
    let proof = json!({"schema":1,"source":"fuyao","day":day,"captured":snapshot["captured"],
       "batch":quotes["timestamp"],"build":env!("FINS_BUILD"),
       "quote":{"thscode":s,"asof":q["asof"],"last_price":q["last_price"],
         "low_price":q["low_price"],"high_price":q["high_price"],"volume":q["volume"],
         "price_change_ratio_pct":q["price_change_ratio_pct"]}});
    let cents = fill_price(&proof, t, s)?;
    book(a, t, side, s, qty, cents)?;
    a["fills"].as_array_mut().ok_or("模拟账本异常")?
        .push(json!({"time":t.to_rfc3339(),"symbol":s,"side":side,"qty":qty,"price_cents":cents,"evidence":proof}));
    reconcile(a, t)?;
    Ok(())
}

pub fn run(c: &Config) -> Result<()> {
    let args: Vec<_> = env::args().skip(2).collect();
    if args.is_empty() || args == ["audit"] {
        let a = account()?;
        if args.is_empty() {
            println!("仅模拟 · 金额单位分 · 未计费用与滑点\n{a}");
        } else {
            let n = rows(&a["fills"]).len();
            let checked = reconcile(&a, now())?;
            println!(
                "仅模拟 · 现金、持仓与锁定重算一致 · 共 {n} 笔 · 有报价依据 {checked} 笔 · 旧记录无报价依据 {} 笔",
                n - checked
            );
        }
        return Ok(());
    }
    let [side, s, qty, confirm] = args.as_slice() else {
        return Err("paper audit 或 paper buy|sell 代码 股数 --confirm".into());
    };
    if confirm != "--confirm" || !c.symbols.contains(s) || !matches!(side.as_str(), "buy" | "sell")
    {
        return Err("仅允许明确确认的自选模拟记账".into());
    }
    let lock = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open("state/paper.lock")?;
    lock.try_lock()?;
    let mut a = account()?;
    let t = now();
    let d: V = serde_json::from_str(&fs::read_to_string(format!("state/{}.json", date(t)))?)?;
    record(&mut a, &d, t, side, s, qty.parse()?)?;
    let raw = a.to_string();
    if raw.len() as u64 > MAX_BYTES {
        return Err("模拟账本超过 32 MiB，未写入".into());
    }
    save(PATH, &raw)?;
    println!("仅模拟 · 金额单位分 · 未计费用与滑点\n{a}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const A: &str = "601398.SH";
    fn time() -> Time {
        "2026-12-25T10:00:00+08:00".parse().unwrap()
    }
    fn snapshot(t: Time) -> V {
        let c: Config = toml::from_str(include_str!("../fins.example.toml")).unwrap();
        let input = demo(&c, t);
        let plan = analyze(&c, &input, t).unwrap().1;
        json!({"captured":t.to_rfc3339(),"inputs":input,"plan":plan})
    }

    #[test]
    fn settlement() {
        let t = time();
        let next = t + Duration::days(3);
        let mut a = empty();
        let quote = snapshot(t);
        assert!(record(&mut a, &quote, t, "buy", A, 1_000_000).is_err());
        record(&mut a, &quote, t, "buy", A, 500).unwrap();
        assert!(record(&mut a, &quote, t, "sell", A, 1).is_err());
        let next_quote = snapshot(next);
        record(&mut a, &next_quote, next, "buy", A, 100).unwrap();
        record(&mut a, &next_quote, next, "sell", A, 500).unwrap();
        assert_eq!(a["cash_cents"], 9_891_000);
        assert_eq!(a["positions"][A]["locked"], 100);
        assert_eq!(a["positions"][A]["qty"], 100);
        assert!(record(&mut a, &next_quote, next, "sell", A, 1).is_err());
        assert_eq!(reconcile(&a, next).unwrap(), 3);
        assert!(reconcile(&a, t).is_err());
        a["fills"][0].as_object_mut().unwrap().remove("evidence");
        assert_eq!(reconcile(&a, next).unwrap(), 2);
    }
    #[test]
    fn replay_detects_changed_balances_locks_and_prices() {
        let t = time();
        let mut a = empty();
        record(&mut a, &snapshot(t), t, "buy", A, 100).unwrap();
        for (field, value) in [
            ("/cash_cents", json!(i64::MAX)),
            ("/positions/601398.SH/locked", json!(-1)),
            ("/positions/601398.SH/qty", json!(i64::MAX)),
            ("/fills/0/qty", json!(10)),
            ("/fills/0/price_cents", json!(-1)),
            ("/fills/0/symbol", json!("000001.SZ")),
            ("/fills/0/side", json!("sell")),
            ("/fills/0/evidence/quote/last_price", json!(10.4)),
            ("/fills/0/evidence/quote/asof", json!(0)),
            ("/fills/0/evidence", V::Null),
        ] {
            let mut damaged = a.clone();
            *damaged.pointer_mut(field).unwrap() = value;
            assert!(reconcile(&damaged, t).is_err(), "{field}");
        }
        let mut reversed = a.clone();
        let next = t + Duration::days(3);
        record(&mut reversed, &snapshot(next), next, "buy", A, 100).unwrap();
        reversed["fills"].as_array_mut().unwrap().reverse();
        assert!(reconcile(&reversed, next).is_err());
    }
    #[test]
    fn snapshot_excludes_ambiguous_stale_and_unconfirmed_quotes() {
        let t = time();
        let sample = snapshot(t);
        for (pointer, value) in [
            ("/captured", json!((t + Duration::seconds(1)).to_rfc3339())),
            ("/plan/open", json!(false)),
            ("/plan/day", json!("20261226")),
            ("/inputs/calendar/item", json!([])),
            ("/inputs/quotes/timestamp", json!(0)),
            ("/inputs/quotes/item/0/asof", json!(0)),
            ("/inputs/quotes/item/0/high_price", json!(1)),
            ("/inputs/quotes/item/0/volume", json!(0)),
            ("/inputs/quotes/item/1/thscode", json!(A)),
        ] {
            let mut changed = sample.clone();
            *changed.pointer_mut(pointer).unwrap() = value;
            let mut a = empty();
            assert!(
                record(&mut a, &changed, t, "buy", A, 1).is_err(),
                "{pointer}"
            );
            assert_eq!(a, empty());
        }
        assert!(
            record(
                &mut empty(),
                &sample,
                t + Duration::minutes(5),
                "buy",
                A,
                10
            )
            .is_err()
        );
        assert!(record(&mut empty(), &sample, t, "buy", A, 0).is_err());
    }
}
