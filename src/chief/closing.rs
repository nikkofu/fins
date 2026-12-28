//! A coalesced research event can span several independently captured closes.
//! Keep the last matching review separately, without writing an approval.
use super::*;
use std::path::Path;

pub(crate) fn historical(value: &V, day: &str) -> bool {
    value.is_null()
        || (value["error"].is_null()
            && value["asof"].as_str().is_some_and(|d| {
                d.len() == 8 && d < day && chrono::NaiveDate::parse_from_str(d, "%Y%m%d").is_ok()
            }))
}

fn receipt(d: &V, event: &V, t: Time) -> Option<V> {
    let p = &d["plan"];
    let captured = d["captured"]
        .as_str()?
        .parse::<Time>()
        .ok()?
        .with_timezone(t.offset());
    if p["confirmed"] != true
        || date(captured) != date(t)
        || captured > t
        || !price_ready(d, captured)
        || event["at"] != d["captured"]
        || event["plans"] != p["plans"]
        || event["validation"] != d["validation"]
        || !historical(&d["validation"], &date(t))
        || !event["blocked"].is_null()
        || (!rows(&p["plans"]).is_empty()
            && (event["approval"] != true || event["scope"]["schema"] != 1))
        || !approval::valid_id(event["id"].as_str()?, t)
    {
        return None;
    }
    let b = &d["breadth"];
    Some(
        json!({"schema":1,"captured":d["captured"],"plan":p,"quotes":d["quotes"],
        "breadth":{"up":b["up"],"down":b["down"],"timestamp":b["timestamp"]},
        "validation":d["validation"],"event":event["event"],"id":event["id"],
        "counter":event["counter"],"context":event["context"]}),
    )
}

pub(crate) fn store(d: &V, event: &V, t: Time) -> Result<()> {
    if let Some(item) = receipt(d, event, t) {
        save(
            &format!("state/{}-close-review.json", date(t)),
            &item.to_string(),
        )?;
    }
    Ok(())
}

fn replay(close: &V, review: &V) -> Option<String> {
    let t = close["captured"]
        .as_str()?
        .parse::<Time>()
        .ok()?
        .with_timezone(now().offset());
    if review["schema"] != 1
        || ["captured", "plan", "quotes"]
            .iter()
            .any(|k| review[*k] != close[*k])
        || !price_ready(close, t)
        || close["plan"]["confirmed"] != true
        || !approval::valid_id(review["id"].as_str()?, t)
        || !historical(&review["validation"], &date(t))
    {
        return None;
    }
    let rebuilt = plan(review, t, &V::Null);
    if ["event", "counter", "context"]
        .iter()
        .any(|k| review[*k] != rebuilt[*k])
    {
        return None;
    }
    Some(
        rebuilt["counter"]
            .as_str()?
            .chars()
            .filter(|c| !c.is_control())
            .take(420)
            .collect(),
    )
}

/// Only use the legacy event log if the new receipt is absent. A damaged
/// or mismatched receipt must not silently select a different source.
pub(crate) fn counter(close: &V) -> Result<Option<String>> {
    let day = close["plan"]["day"].as_str().ok_or("缺少收盘日期")?;
    let path = format!("state/{day}-close-review.json");
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Ok(meta) if meta.is_file() && meta.len() <= 4_194_304 => {
            let review: V =
                serde_json::from_str(&provider::read_limited(Path::new(&path), 4_194_304)?)?;
            replay(close, &review)
                .map(Some)
                .ok_or_else(|| "复核依据与收盘批次不匹配".into())
        }
        _ => Err("收盘复核文件无效".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_candidates_still_has_a_reproducible_counter_without_an_approval() {
        let t: Time = "2026-12-25T15:30:00+08:00".parse().unwrap();
        let mut c: Config = toml::from_str(include_str!("../../fins.example.toml")).unwrap();
        c.min_breadth = 1.;
        let input = demo(&c, t);
        let mut d = json!({"plan":analyze(&c,&input,t).unwrap().1,
            "captured":t.to_rfc3339(),"quotes":input["quotes"],
            "breadth":{"timestamp":t.timestamp_millis(),"up":100,"down":200},
            "validation":{"asof":"20261224","days":7,"matched":8,"excess":-1.4}});
        let event = plan(&d, t, &V::Null);
        assert!(rows(&d["plan"]["plans"]).is_empty());
        assert_eq!(event["approval"], false);
        let saved = receipt(&d, &event, t).unwrap();
        assert!(saved.get("approval").is_none() && saved.get("decision").is_none());
        let counter = replay(&d, &saved).unwrap();
        assert_eq!(saved["event"], "自选与市场分化");
        assert!(counter.contains("样本偏差") && counter.contains("20261224"));
        for (path, value) in [
            ("/captured", json!((t + Duration::seconds(1)).to_rfc3339())),
            ("/quotes/item/0/last_price", json!(0)),
            ("/plan/rules/max_gain", json!(0.5)),
            ("/breadth/up", json!(991)),
            ("/counter", json!("PRIVATE")),
            ("/id", json!("20261224-1000000000000")),
            ("/context", json!("changed")),
            ("/validation/excess", json!(0.3)),
            ("/validation/asof", json!("20261225")),
            ("/validation/asof", json!("20261228")),
        ] {
            let mut changed = saved.clone();
            *changed.pointer_mut(path).unwrap() = value;
            assert!(replay(&d, &changed).is_none(), "{path}");
        }
        d["validation"]["asof"] = json!("20261225");
        assert!(receipt(&d, &plan(&d, t, &V::Null), t).is_none());
        d["validation"] = V::Null;
        let mut blocked = plan(&d, t, &V::Null);
        blocked["blocked"] = json!("test");
        assert!(receipt(&d, &blocked, t).is_none());
    }
}
