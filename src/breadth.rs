use super::*;
use std::collections::HashSet;
pub fn scan() -> Result<V> {
    let t = now();
    let key = api_key(t)?;
    let mut seen = HashSet::new();
    let (mut up, mut down, mut flat) = (0, 0, 0);
    let mut stamp_ms = i64::MAX;
    let mut count = None;
    for i in 0..12 {
        if i > 0 {
            pause(2)
        }
        let d = fetch(
            &format!("a-share/prices/snapshot?limit=1000&offset={}", seen.len()),
            &key,
        )?;
        let total = d["total"].as_u64().ok_or("未返回市场总数")? as usize;
        if total == 0 || count.is_some_and(|n| n != total) {
            return Err("全市场分页总数异常".into());
        }
        count = Some(total);
        let ts = d["timestamp"].as_i64().ok_or("市场时间缺失")?;
        stamp_ms = stamp_ms.min(ts);
        for x in rows(&d["item"]) {
            let id = x["thscode"].as_str().ok_or("缺少证券代码")?;
            if !seen.insert(id.to_owned()) {
                return Err("分页存在重复".into());
            }
            if let Some(g) = x["price_change_ratio_pct"].as_f64()
                && x["volume"].as_f64().is_some_and(|v| v > 0.)
            {
                if g > 0. {
                    up += 1
                } else if g < 0. {
                    down += 1
                } else {
                    flat += 1
                }
            }
        }
        if seen.len() == total {
            let summary = json!({"timestamp":stamp_ms,"total":total,"up":up,"down":down,"flat":flat,"excluded":total-up-down-flat,"checked":t.timestamp()});
            save("state/breadth.json", &summary.to_string())?;
            return Ok(summary);
        }
        if rows(&d["item"]).is_empty() {
            break;
        }
    }
    Err("市场覆盖不完整，已保留上一轮".into())
}
pub fn cached() -> V {
    fs::read_to_string("state/breadth.json")
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}
pub fn context(d: &V, up: usize, n: usize) -> String {
    let b = &d["breadth"];
    let (Some(a), Some(z), Some(ts), Some(quote)) = (
        b["up"].as_u64(),
        b["down"].as_u64(),
        stamp(&b["timestamp"]),
        stamp(&d["quotes"]["timestamp"]),
    ) else {
        return "全市场数据缺失".into();
    };
    if date(quote) != date(ts) || (quote - ts).num_seconds().abs() > 3600 {
        return "全市场快照过期".into();
    }
    let divergence = if (a < z && up * 2 > n) || (a > z && up * 2 < n) {
        "，自选上涨占比与市场涨跌家数方向分化"
    } else {
        ""
    };
    format!("全市场上涨 {a} 下跌 {z}{divergence}")
}
#[test]
fn divergence() {
    let t = now().timestamp_millis();
    let mut d = json!({"breadth":{"timestamp":t,"up":3,"down":7},"quotes":{"timestamp":t}});
    assert!(context(&d, 3, 3).contains("分化"));
    d["quotes"]["timestamp"] = json!(t + 3700000);
    assert!(context(&d, 3, 3).contains("过期"))
}
