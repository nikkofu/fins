//! A reproducible observation plan: local screens, no execution or order routing.
use super::*;

pub const MIN_POSITION: f64 = 0.75;
pub fn position(price: f64, high: f64, low: f64) -> Option<f64> {
    if high <= low || price > high || price < low || low <= 0. {
        return None;
    }
    Some((price - low) / (high - low))
}
pub fn qualifies(c: &Config, gain: f64, p: f64, h: f64, l: f64) -> bool {
    (c.min_gain..=c.max_gain).contains(&gain)
        && position(p, h, l).is_some_and(|v| v >= MIN_POSITION)
}
pub fn valid_bar(row: &V) -> Option<(f64, f64, f64, f64, f64)> {
    let p = row["last_price"].as_f64()?;
    let g = row["price_change_ratio_pct"].as_f64()?;
    let h = row["high_price"].as_f64()?;
    let l = row["low_price"].as_f64()?;
    let v = row["volume"].as_f64()?;
    (v > 0. && l > 0. && l <= p && p <= h).then_some((p, g, h, l, v))
}

pub fn reasons(c: &Config, quotes: &V) -> Vec<V> {
    c.symbols.iter().map(|symbol|{
        let row=rows(&quotes["item"]).iter().find(|q|q["thscode"]==*symbol);
        let Some((p,g,h,l,_))=row.and_then(valid_bar) else{
            return json!({"symbol":symbol,"passes":false,"reason":"缺少有效价格或成交量"});
        };
        let pos=position(p,h,l);
        let mut misses=Vec::new();
        if g<c.min_gain{misses.push(format!("涨幅 {g:+.3}% 低于 {:.3}%",c.min_gain))}
        if g>c.max_gain{misses.push(format!("涨幅 {g:+.3}% 高于 {:.3}%",c.max_gain))}
        match pos{
            None=>misses.push("日内无波幅".to_string()),
            Some(x) if x<MIN_POSITION=>misses.push(format!("价格位置 {:.2}% 低于 {:.0}%",x*100.,MIN_POSITION*100.)),
            _=>()
        }
        let reason=if misses.is_empty(){"个股条件满足".to_owned()}else{misses.join("；")};
        json!({"symbol":symbol,"passes":qualifies(c,g,p,h,l),"gain":g,"position":pos,"reason":reason})
    }).collect()
}
pub fn rules(c: &Config) -> V {
    json!({"min_gain":c.min_gain,"max_gain":c.max_gain,"min_breadth":c.min_breadth,
           "min_position":MIN_POSITION,"symbols":c.symbols})
}

// A missed session must not be represented as a trade or a verified non-event.
pub fn observe(state: &mut V, d: &V, t: Time) -> Result<bool> {
    let today = date(t);
    let Some(target) = state["next"].as_str().map(str::to_owned) else {
        return Ok(false);
    };
    let target_date = chrono::NaiveDate::parse_from_str(&target, "%Y%m%d")?;
    if target_date > t.date_naive() {
        return Ok(false);
    }
    let open = rows(&d["calendar"]["item"])
        .iter()
        .any(|v| v["date"] == today);
    let tick = open && today == target && session::trading(t);
    let expired = target_date < t.date_naive() || (today == target && t.hour() >= 15);
    let mut changed = false;
    for item in state["plans"].as_array_mut().ok_or("观察计划无效")? {
        if !item["status"].is_null() {
            continue;
        }
        if tick
            && let Some(q) = rows(&d["quotes"]["item"])
                .iter()
                .find(|q| q["thscode"] == item["symbol"])
            && let Some(at) = stamp(&q["asof"])
            && session::fresh(t, at)
            && at.timestamp_millis() > item["last_asof"].as_i64().unwrap_or(0)
            && let Some((price, _, _, _, _)) = valid_bar(q)
        {
            let trigger = item["trigger"].as_f64().ok_or("突破阈值缺失")?;
            let invalid = item["invalidate"].as_f64().ok_or("失效阈值缺失")?;
            if invalid <= 0. || trigger <= invalid {
                return Err("观察阈值无效".into());
            }
            item["samples"] = json!(item["samples"].as_u64().unwrap_or(0) + 1);
            item["last_asof"] = q["asof"].clone();
            if item["first_asof"].is_null() {
                item["first_asof"] = q["asof"].clone()
            }
            if price > trigger || price < invalid {
                item["status"] = json!(if price > trigger { "突破" } else { "取消" });
                item["observed"] = json!(t.to_rfc3339());
                item["price"] = json!(price);
            }
            changed = true;
        }
        let waiting_close = today == target
            && t.hour() == 15
            && t.minute() == 0
            && stamp(&d["quotes"]["timestamp"]).is_some_and(|s| s.hour() < 15)
            && !stamp(&item["last_asof"]).is_some_and(|s| s.hour() >= 15);
        if expired && !waiting_close && item["status"].is_null() {
            item["status"] = json!(if item["samples"].as_u64().unwrap_or(0) > 0 {
                "到期未观察到越界"
            } else {
                "到期无有效采样"
            });
            item["expired_at"] = json!(t.to_rfc3339());
            changed = true;
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(t: Time) -> (V, V) {
        let ts = t.timestamp_millis();
        let d = json!({"calendar":{"item":[{"date":date(t)}]},"quotes":{"timestamp":ts,"item":[{"thscode":"A","asof":ts,"last_price":11.,"low_price":9,"high_price":12,"volume":3,"price_change_ratio_pct":1.}]}});
        let s = json!({"day":"20261224","next":date(t),"plans":[{"symbol":"A","invalidate":9.,"trigger":11.},{"symbol":"B","invalidate":8.,"trigger":10.}]});
        (d, s)
    }
    #[test]
    fn missed_and_unobserved_are_different() {
        let t: Time = "2026-12-25T10:00:00+08:00".parse().unwrap();
        let (d, mut s) = fixture(t);
        assert!(observe(&mut s, &d, t).unwrap());
        assert!(!observe(&mut s, &d, t + Duration::seconds(15)).unwrap());
        assert_eq!(s["plans"][0]["samples"], 1);
        assert!(observe(&mut s, &d, t + Duration::hours(6)).unwrap());
        assert_eq!(s["plans"][0]["status"], "到期未观察到越界");
        assert_eq!(s["plans"][1]["status"], "到期无有效采样");
        assert!(!observe(&mut s, &d, t + Duration::days(1)).unwrap());
    }
    #[test]
    fn invalid_ticks_and_first_cross() {
        let t: Time = "2026-12-25T10:00:00+08:00".parse().unwrap();
        let (mut d, mut s) = fixture(t);
        d["quotes"]["item"][0]["last_price"] = json!(11.5);
        let mut no_day = d.clone();
        no_day["calendar"] = V::Null;
        assert!(!observe(&mut s, &no_day, t).unwrap());
        assert!(!observe(&mut s, &d, t + Duration::minutes(5)).unwrap());
        assert!(observe(&mut s, &d, t).unwrap());
        d["quotes"]["item"][0]["asof"] = json!((t + Duration::minutes(1)).timestamp_millis());
        d["quotes"]["item"][0]["last_price"] = json!(7);
        d["quotes"]["item"][0]["low_price"] = json!(6);
        assert!(!observe(&mut s, &d, t + Duration::minutes(1)).unwrap());
        assert_eq!(s["plans"][0]["status"], "突破");
    }
    #[test]
    fn thresholds_agree() {
        let mut c: Config = toml::from_str(include_str!("../fins.example.toml")).unwrap();
        c.symbols = vec!["A".into()];
        let t = now();
        let (mut d, _) = fixture(t);
        for gain in [0., c.min_gain, c.max_gain, 10.] {
            for price in [10., 11.25, 12.] {
                d["quotes"]["item"][0]["last_price"] = json!(price);
                d["quotes"]["item"][0]["price_change_ratio_pct"] = json!(gain);
                let row = &reasons(&c, &d["quotes"])[0];
                assert_eq!(row["passes"], qualifies(&c, gain, price, 12., 9.));
            }
        }
    }
}
