use super::*;
mod approval;
pub(crate) mod closing;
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
/// A provider timestamp is a readiness time, not proof that trading has begun.
pub(crate) fn price_ready(d: &V, t: Time) -> bool {
    let p = &d["plan"];
    let q = &d["quotes"];
    let items = rows(&q["item"]);
    let symbols = rows(&p["rules"]["symbols"]);
    let Some(next) = p["next"]
        .as_str()
        .and_then(|v| chrono::NaiveDate::parse_from_str(v, "%Y%m%d").ok())
    else {
        return false;
    };
    if p["day"] != date(t)
        || p["open"] != true
        || next <= t.date_naive()
        || items.is_empty()
        || symbols.len() != items.len()
        || !symbols.iter().enumerate().all(|(i, s)| {
            s.is_string()
                && !symbols[..i].contains(s)
                && items.iter().filter(|x| x["thscode"] == *s).count() == 1
        })
        || q["timestamp"].as_i64() != items.iter().filter_map(|row| row["asof"].as_i64()).min()
    {
        return false;
    }
    let minute = t.hour() * 100 + t.minute();
    items.iter().all(|row| {
        let Some(at) = stamp(&row["asof"]) else {
            return false;
        };
        if screen::valid_bar(row).is_none() || date(at) != date(t) || at > t + Duration::seconds(10)
        {
            return false;
        }
        let ready_at = at.hour() * 100 + at.minute();
        match minute {
            930..=1130 => p["confirmed"] == false && ready_at <= 1130 && session::fresh(t, at),
            1300..=1459 => p["confirmed"] == false && ready_at < 1500 && session::fresh(t, at),
            1131..=1259 => p["confirmed"] == false && (1130..1300).contains(&ready_at),
            1500.. => p["confirmed"] == true && ready_at >= 1500,
            _ => false,
        }
    })
}

pub fn plan(d: &V, t: Time, previous: &V) -> V {
    let day = date(t);
    let q = rows(&d["quotes"]["item"]);
    let n = q.len();
    let up = q
        .iter()
        .filter(|x| x["price_change_ratio_pct"].as_f64().is_some_and(|v| v > 0.))
        .count();
    let expired = !price_ready(d, t);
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
    } else if p["open"] == true && t.hour() * 100 + t.minute() < 930 {
        (
            "等待开盘",
            0,
            vec!["news", "heat"],
            "日历已确认开市，开盘前只核查有时间依据的资讯和热榜。".into(),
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
    if !expired && (1131..1300).contains(&(t.hour() * 100 + t.minute())) {
        counter += "。午休仅核对上午盘后快照";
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
    closing::store(d, &event, t)?;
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
        outln!("{}", serde_json::to_string_pretty(&v)?);
        return Ok(());
    }
    let [id, choice] = args.as_slice() else {
        return Err("chief 事件ID approve|reject".into());
    };
    approval::decide(&v, id, choice, now())?;
    outln!("已记录研究决定，下次采集生效，不涉及交易");
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    fn at(time: &str) -> Time {
        format!("2026-12-25T{time}:00+08:00").parse().unwrap()
    }
    fn fixture(t: Time) -> V {
        let c: Config = toml::from_str(include_str!("../fins.example.toml")).unwrap();
        let raw = demo(&c, t);
        let (_, plan) = analyze(&c, &raw, t).unwrap();
        json!({"plan":plan,"quotes":raw["quotes"],"breadth":{"timestamp":t.timestamp_millis(),"up":1,"down":9}})
    }
    #[test]
    fn events() {
        let t = at("10:00");
        let data = fixture(t);
        assert_eq!(plan(&data, t, &V::Null)["priority"], 2);
        assert_eq!(
            plan(&data, t + Duration::minutes(5), &V::Null)["priority"],
            0
        );
        let closing = at("15:00");
        assert_eq!(plan(&fixture(closing), closing, &V::Null)["priority"], 1);
    }
    #[test]
    fn stale_preopen_lunch_and_unconfirmed_close() {
        for time in ["00:01", "08:59", "09:29"] {
            let t = at(time);
            let event = plan(&fixture(t), t, &V::Null);
            assert_eq!(event["event"], "等待开盘");
            assert_eq!(event["priority"], 0);
            assert_eq!(event["roles"], json!(["news", "heat"]));
        }
        assert!(price_ready(&fixture(at("09:30")), at("09:30")));
        assert!(!price_ready(&fixture(at("09:29")), at("09:30")));
        assert!(!price_ready(&fixture(at("10:10")), at("11:31")));
        assert!(price_ready(&fixture(at("11:30")), at("12:58")));
        assert!(price_ready(&fixture(at("12:58")), at("12:58")));
        assert!(!price_ready(&fixture(at("12:59")), at("13:00")));
        assert!(!price_ready(&fixture(at("14:59")), at("15:00")));
        assert!(price_ready(&fixture(at("15:01")), at("21:31")));
        let mut data = fixture(at("15:10"));
        data["plan"]["confirmed"] = json!(false);
        assert!(!price_ready(&data, at("15:11")));
    }
    #[test]
    fn calendar_quotes_and_symbols_must_agree() {
        let t = at("10:10");
        let data = fixture(t);
        for (key, value) in [
            ("/plan/next", V::Null),
            ("/plan/next", json!(date(t))),
            ("/plan/open", V::Null),
            ("/quotes/timestamp", json!(0)),
            ("/quotes/item/0/volume", json!(0)),
            ("/quotes/item/0/last_price", json!(0)),
            ("/quotes/item/0/asof", V::Null),
            (
                "/quotes/item/0/thscode",
                data["quotes"]["item"][1]["thscode"].clone(),
            ),
        ] {
            let mut other = data.clone();
            *other.pointer_mut(key).unwrap() = value;
            assert!(!price_ready(&other, t), "{key}");
        }
    }
}
