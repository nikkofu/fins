use super::*;
mod approval;
#[cfg(test)]
pub(crate) use approval::decide;
use std::io::BufRead;
pub fn validation(c: &Config) -> V {
    let v = match validation::current() {
        Ok(v) => v,
        Err(_) => return json!({"error":"留出实验与归档核对失败，暂停引用"}),
    };
    if v["verified"] != true || !validation::matches_settings(&v, c) {
        return V::Null;
    }
    json!({"days":v["session_summary"]["holdout"]["days"],"experiment":v["experiment"],"method":v["method"],"matched":v["holdout"]["matched"],"excess":v["holdout"]["excess_pct"],"asof":v["holdout"]["last"],"fee":v["fee_bps"],"slip":v["slippage_bps"]})
}
fn prior() -> Result<V> {
    for i in 1..=30 {
        let day = date(now() - Duration::days(i));
        let name = format!("state/{day}-chief.jsonl");
        if !std::path::Path::new(&name).is_file() {
            continue;
        }
        let Some(line) = std::io::BufReader::new(fs::File::open(name)?)
            .lines()
            .last()
        else {
            continue;
        };
        let v: V = serde_json::from_str(&line?)?;
        return Ok(
            json!({"day":day,"event":v["event"],"id":v["id"],"age_days":i,"hypothesis":v["counter"]}),
        );
    }
    Ok(V::Null)
}
pub fn plan(d: &V, t: Time, previous: &V) -> V {
    let day = date(t);
    let q = rows(&d["quotes"]["item"]);
    let n = q.len();
    let up = q
        .iter()
        .filter(|x| x["price_change_ratio_pct"].as_f64().is_some_and(|v| v > 0.))
        .count();
    let expired = n == 0
        || d["plan"]["open"] != true
        || q.iter().any(|x| {
            stamp(&x["asof"]).is_none_or(|s| {
                date(s) != day
                    || s > t + Duration::seconds(10)
                    || (session::trading(t) && !session::fresh(t, s))
            }) || x["price_change_ratio_pct"].as_f64().is_none()
                || x["volume"].as_f64().unwrap_or_default() <= 0.
        });
    let context = breadth::context(d, up, n);
    let split = context.contains("分化");
    let p = &d["plan"];
    let candidate = p["confirmed"] == true && !rows(&p["plans"]).is_empty();
    let closed = p["open"] == false && p["phase"] == "休市" && p["next"].is_string();
    let (event, priority, roles, mut counter) = if closed {
        (
            "休市观察",
            0,
            vec!["news", "heat"],
            "休市暂停价格推理。仅检查有时间依据的新闻与热榜，历史计划不自动沿用。".into(),
        )
    } else if expired {
        (
            "行情待核验",
            0,
            vec!["market"],
            "样本不完整或过期，暂停价格相关推理".to_owned(),
        )
    } else if candidate {
        (
            "收盘候选",
            1,
            vec!["risk", "strategy", "review"],
            "核对个股失效条件，突破不代表成交".to_owned(),
        )
    } else if split {
        (
            "自选与市场分化",
            2,
            vec!["sentiment", "market", "technical"],
            "检查样本偏差，不能把自选上涨外推为市场强势".to_owned(),
        )
    } else if p["confirmed"] == true {
        (
            "收盘复盘",
            3,
            vec!["review", "memory"],
            "未入选不代表没有机会，检查样本和筛选偏差".to_owned(),
        )
    } else {
        (
            "常规观察",
            4,
            vec!["market", "sentiment"],
            "关注下一快照能否重复当前观察".to_owned(),
        )
    };
    let v = &d["validation"];
    if let Some(excess) = v["excess"].as_f64() {
        if !counter.ends_with('。') {
            counter.push('。')
        }
        counter += &format!(
            "截至 {} 的留出段共 {} 笔、{} 个入场日，平均相对基准 {excess:+.3} 个百分点，存在选样与成交偏差",
            clean(&v["asof"]),
            v["matched"],
            v["days"]
        )
    } else if let Some(error) = v["error"].as_str() {
        counter += &format!("。{error}");
    }
    if candidate && split {
        counter += "。自选与市场方向分化"
    }
    let id = format!("{day}-{}", t.timestamp_millis());
    json!({"event":event,"id":id,"priority":priority,"roles":roles,"counter":counter,"goal":d["goal"],"at":d["captured"],"previous":previous,"context":context,"validation":v,"plans":p["plans"],"quotes":d["quotes"]["timestamp"],"breadth":d["breadth"]["timestamp"],"approval":candidate&&!expired})
}
pub fn record(d: &V, routes: &V, t: Time) -> Result<V> {
    let mut event = plan(d, t, &prior()?);
    approval::bind(&mut event, d, routes, t);
    event["due_review"] =
        followup::due(t).unwrap_or_else(|_| json!({"phase":"跟踪证据不完整","outcomes":[]}));

    let path = format!("state/{}-chief.jsonl", date(t));
    if std::path::Path::new(&path).exists()
        && let Some(line) = std::io::BufReader::new(fs::File::open(&path)?)
            .lines()
            .last()
    {
        let old: V = serde_json::from_str(&line?)?;
        let id = old["id"]
            .as_str()
            .filter(|id| approval::valid_id(id, t))
            .ok_or("历史研究事件编号无效")?;
        if let Some(reason) = approval::change(&old, &event) {
            if old["approval"] == true {
                event["reset"] = json!(reason);
            }
            let previous_ms: i64 = id[9..].parse()?;
            if t.timestamp_millis() <= previous_ms {
                event["id"] = json!(format!("{}-{}", date(t), previous_ms + 1));
            }
            append(&path, &event)?
        } else {
            event["id"] = old["id"].clone();
            event["reset"] = old["reset"].clone();
        }
    } else {
        append(&path, &event)?
    }
    if event["approval"] == true {
        match fs::read_to_string(format!("state/{}-decision", clean(&event["id"]))) {
            Ok(s) if matches!(s.as_str(), "approve" | "reject") => event["decision"] = json!(s),
            Ok(_) => event["blocked"] = json!("研究决定无法识别，需人工核查"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    save("state/chief.json", &event.to_string())?;
    Ok(event)
}
fn append(path: &str, event: &V) -> Result<()> {
    writeln!(
        fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(path)?,
        "{event}"
    )?;
    Ok(())
}
pub fn cli() -> Result<()> {
    let v: V = serde_json::from_str(&fs::read_to_string("state/chief.json")?)?;
    let args = env::args().skip(2).collect::<Vec<_>>();
    if args.is_empty() {
        println!("{}", serde_json::to_string_pretty(&v)?);
        return Ok(());
    }
    let [id, choice] = args.as_slice() else {
        return Err("chief 事件ID approve|reject".into());
    };
    approval::decide(&v, id, choice, now())?;
    println!("已记录研究决定，下次采集生效，不涉及交易");
    Ok(())
}
#[test]
fn events() {
    let t: Time = "2026-12-25T10:00:00+08:00".parse().unwrap();
    let ts = t.timestamp_millis();
    let mut d = json!({"plan":{"open":true},"quotes":{"timestamp":ts,"item":[{"asof":ts,"price_change_ratio_pct":1,"volume":10}]},"breadth":{"timestamp":ts,"up":1,"down":9}});
    assert_eq!(plan(&d, t, &V::Null)["priority"], 2);
    d["plan"] = json!({"open":true,"confirmed":true,"plans":[{}]});
    assert_eq!(plan(&d, t, &V::Null)["priority"], 1);
    assert_eq!(plan(&d, t + Duration::minutes(5), &V::Null)["priority"], 0);
}
