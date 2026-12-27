use super::*;
const PATH: &str = "state/paper.json";
pub(crate) fn account() -> Result<V> {
    match fs::read_to_string(PATH) {
        Ok(s) => Ok(serde_json::from_str(&s)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Ok(json!({"cash_cents":10000000,"positions":{},"fills":[]}))
        }
        Err(e) => Err(e.into()),
    }
}
fn apply(a: &mut V, t: Time, side: &str, s: &str, qty: i64, price: f64) -> Result<()> {
    if !(1..=1_000_000).contains(&qty) || !price.is_finite() || price <= 0. || price > 1e6 {
        return Err("模拟数量或价格无效".into());
    }
    let cents = (price * 100.).round() as i64;
    if cents < 1 {
        return Err("价格过小".into());
    }
    let amount = cents * qty;
    let day = date(t);
    let p = &a["positions"][s];
    let total = p["qty"].as_i64().unwrap_or(0);
    let locked = if p["day"] == day {
        p["locked"].as_i64().ok_or("模拟持仓异常")?
    } else {
        0
    };
    let cash = a["cash_cents"].as_i64().ok_or("模拟账本异常")?;
    let (delta, lock) = match side {
        "buy" if amount <= cash => (qty, locked + qty),
        "sell" if qty <= total - locked => (-qty, locked),
        _ => return Err("模拟资金或隔日可卖数量不足，或方向无效".into()),
    };
    a["cash_cents"] = json!(cash - cents * delta);
    a["positions"][s] = json!({"day":day,"qty":total+delta,"locked":lock});
    a["fills"]
        .as_array_mut()
        .ok_or("模拟账本异常")?
        .push(json!({"time":t.to_rfc3339(),"symbol":s,"side":side,"qty":qty,"price_cents":cents}));
    Ok(())
}
pub fn run(c: &Config) -> Result<()> {
    let args: Vec<_> = env::args().skip(2).collect();
    let lock = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open("state/paper.lock")?;
    lock.try_lock()?;
    let mut account = account()?;
    if !args.is_empty() {
        let [side, s, qty, confirm] = args.as_slice() else {
            return Err("paper buy|sell 代码 股数 --confirm".into());
        };
        if confirm != "--confirm" || !c.symbols.contains(s) {
            return Err("仅允许明确确认的自选模拟记账".into());
        }
        let t = now();
        let d: V = serde_json::from_str(&fs::read_to_string(format!("state/{}.json", date(t)))?)?;
        let q = &d["inputs"]["quotes"];
        if !stamp(&q["timestamp"]).is_some_and(|ts| session::fresh(t, ts))
            || !rows(&d["inputs"]["calendar"]["item"])
                .iter()
                .any(|x| x["date"] == date(t))
        {
            return Err("非交易窗口或快照失效".into());
        }
        let price = rows(&q["item"])
            .iter()
            .find(|x| {
                x["thscode"] == *s
                    && stamp(&x["asof"]).is_some_and(|ts| session::fresh(t, ts))
                    && x["volume"].as_f64().unwrap_or(0.) > 0.
            })
            .and_then(|x| x["last_price"].as_f64())
            .ok_or("可用价格缺失")?;
        apply(&mut account, t, side, s, qty.parse()?, price)?;
        save(PATH, &account.to_string())?;
    }
    println!("仅模拟 · 金额单位分 · 未计费用与滑点\n{account}");
    Ok(())
}
#[test]
fn settlement() {
    let t = now();
    let mut a = json!({"cash_cents":10000,"fills":[],"positions":{}});
    assert!(apply(&mut a, t, "buy", "X", 11, 10.).is_err());
    apply(&mut a, t, "buy", "X", 10, 10.).unwrap();
    assert!(apply(&mut a, t, "sell", "X", 1, 11.).is_err());
    apply(&mut a, t + Duration::days(1), "sell", "X", 10, 11.).unwrap();
    assert_eq!(a["cash_cents"], 11000)
}
