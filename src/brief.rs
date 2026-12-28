//! A research brief is a read-only projection of a dated closing artifact.
//! It must never borrow today's settings or a later experiment for yesterday.
use super::*;
use std::io::BufRead;

fn verify_close(close: &V, t: Time) -> Result<&'static str> {
    let plan = &close["plan"];
    let at = close["captured"]
        .as_str()
        .ok_or("收盘时间缺失")?
        .parse::<Time>()?
        .with_timezone(t.offset());
    if date(at) != plan["day"] || at > t || at.hour() < 15 || plan["confirmed"] != true {
        return Err("收盘时间与计划日不一致".into());
    }
    let r = &plan["rules"];
    if r.is_null() || close["calendar"].is_null() {
        return Ok("legacy");
    }
    let c = checked_config(Config {
        symbols: serde_json::from_value(r["symbols"].clone())?,
        goal: String::new(),
        min_gain: r["min_gain"].as_f64().ok_or("缺少涨幅下限")?,
        max_gain: r["max_gain"].as_f64().ok_or("缺少涨幅上限")?,
        min_breadth: r["min_breadth"].as_f64().ok_or("缺少上涨比例")?,
        interval_seconds: 300,
        auto_review: false,
    })?;
    let input = json!({"calendar":{"item":close["calendar"]},"quotes":close["quotes"]});
    let (_, replayed) = analyze(&c, &input, at)?;
    if !chief::price_ready(close, at)
        || [
            "day",
            "next",
            "plans",
            "screens",
            "confirmed",
            "rules",
            "breadth",
            "reasons",
        ]
        .iter()
        .any(|k| plan[*k] != replayed[*k])
    {
        return Err("原始报价、日历和筛选记录重算不一致，暂停生成简报".into());
    }
    Ok("verified")
}

fn archived_counter(close: &V) -> Option<String> {
    let plan = &close["plan"];
    let day = plan["day"].as_str()?;
    let path = format!("state/{day}-chief.jsonl");
    let meta = fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > 16_777_216 {
        return None;
    }
    let mut answer = None;
    for line in std::io::BufReader::new(fs::File::open(path).ok()?).lines() {
        let entry: V = serde_json::from_str(&line.ok()?).ok()?;
        let scope = &entry["scope"];
        if entry["at"] == close["captured"]
            && entry["plans"] == plan["plans"]
            && scope["schema"] == 1
            && scope["day"] == day
            && scope["next"] == plan["next"]
            && scope["rules"] == plan["rules"]
            && scope["screens"] == plan["screens"]
            && entry["validation"] == scope["validation"]
            && scope["breadth"] == plan["breadth"]
            && entry["quotes"] == close["quotes"]["timestamp"]
            && chief::closing::historical(&entry["validation"], day)
        {
            answer = entry["counter"]
                .as_str()
                .map(|s| s.chars().filter(|c| !c.is_control()).take(420).collect());
        }
    }
    answer
}

fn compose(close: &V, review: &V, proof: &str, counter: Option<String>) -> V {
    let p = &close["plan"];
    let quotes = rows(&close["quotes"]["item"]);
    let candidates = rows(&p["plans"]);
    let verified = matches!(proof, "verified" | "demo");
    let screens = if verified { rows(&p["screens"]) } else { &[] };
    let mut items = vec![];
    for x in if screens.is_empty() {
        candidates
    } else {
        screens
    } {
        let sym = &x["symbol"];
        let q = candidates.iter().find(|v| v["symbol"] == *sym);
        let observed = rows(&review["outcomes"])
            .iter()
            .find(|v| v["symbol"] == *sym);
        let reason = if !verified {
            "旧档案仅列原计划，无法重算"
        } else if q.is_none() && x["passes"] == true {
            "个股通过，整体条件未满足"
        } else {
            x["reason"].as_str().unwrap_or("依据缺失")
        };
        items.push(json!({"symbol":sym,"candidate":q.is_some(),"reason":reason,
            "upper":q.map(|v|&v["trigger"]),"lower":q.map(|v|&v["invalidate"]),
            "close":q.map(|v|&v["close"]),"outcome":observed}));
    }
    let mut notes = vec![];
    if proof == "legacy" {
        notes.push("旧记录缺少完整参数或日历，未引用当前自选重算。");
    }
    if candidates.is_empty() {
        notes.push("本次无收盘候选，不生成替代标的。");
    } else {
        notes.push("先下破失效价则取消观察。日线双向越界不能确定先后，轮询也可能漏采。");
        if review["discrepancies"].as_u64().is_some_and(|n| n > 0) {
            notes.push("存在采样缺口、证据缺失或冲突，请逐项核对目标日记录。");
        } else if review["confirmed_end"] != true {
            notes.push("目标日尚未完成核验，不推定全天结果。");
        }
    }
    if verified && counter.is_none() {
        notes.push("未匹配到同批次 Chief 反例，不引用后续实验。");
    }
    if review["error"].is_string() {
        notes.push("目标日跟踪记录异常，无法复核观察结果。");
    }
    json!({"day":p["day"],"target":p["next"],"captured":close["captured"],"origin":close["origin"],
        "proof":proof,"rules":if verified{&p["rules"]}else{&V::Null},
        "quotes_valid":quotes.iter().filter(|v|screen::valid_bar(v).is_some()).count(),
        "universe":if verified{Some(rows(&p["rules"]["symbols"]).len())}else{None},
        "breadth":if verified{&p["breadth"]}else{&V::Null},
        "reasons":p["reasons"],"candidates":candidates.len(),"items":items,"phase":review["phase"],
        "counter":counter,"notes":notes,"discrepancies":review["discrepancies"],"read_only":true})
}

pub fn load(day: Option<&str>) -> Result<V> {
    load_at(day, now())
}
pub(crate) fn load_at(day: Option<&str>, t: Time) -> Result<V> {
    if day.is_none() && !std::path::Path::new("state").try_exists()? {
        return Ok(V::Null);
    }
    let Some(close) = records::lookup_close(day)? else {
        return Ok(V::Null);
    };
    let proof = verify_close(&close, t)?;
    let review = followup::from_close(&close, t)
        .unwrap_or_else(|_| json!({"error":"invalid","phase":"待人工核对"}));
    let (counter, origin) = if proof == "verified" {
        match chief::closing::counter(&close) {
            Ok(Some(text)) => (Some(text), "replayed"),
            Ok(None) => match archived_counter(&close) {
                Some(text) => (Some(text), "event"),
                None => (None, "absent"),
            },
            Err(_) => (None, "mismatch"),
        }
    } else {
        (None, "legacy")
    };
    let mut result = compose(&close, &review, proof, counter);
    result["counter_proof"] = json!(origin);
    Ok(result)
}
pub fn example(data: &V) -> V {
    compose(
        &json!({"origin":"合成演示","captured":data["captured"],"quotes":data["quotes"],"plan":data["plan"]}),
        &json!({"phase":"等待目标交易日","discrepancies":0}),
        "demo",
        Some(clean(&data["agents"]["chief"]["counter"])),
    )
}
fn number(n: &V) -> String {
    n.as_f64().map(|n| format!("{n:.2}")).unwrap_or("—".into())
}
pub fn lines(v: &V) -> Vec<String> {
    if v.is_null() {
        return vec!["没有已确认的收盘记录。休市或盘中不补造收盘计划。".into()];
    }
    if v["error"].is_string() {
        return vec!["收盘证据异常，暂停展示简报。".into()];
    }
    let proof = match v["proof"].as_str() {
        Some("verified") => "原始记录重算一致",
        Some("demo") => "演示",
        _ => "旧记录待核验",
    };
    let n = v["universe"]
        .as_u64()
        .map(|x| x.to_string())
        .unwrap_or("未知".into());
    let mut out = vec![
        format!(
            "{} → {}  ·  {}  ·  候选 {} 只",
            clean(&v["day"]),
            clean(&v["target"]),
            clean(&v["phase"]),
            v["candidates"]
        ),
        format!(
            "{}  ·  {}  ·  {proof}",
            clean(&v["origin"]),
            clean(&v["captured"])
        ),
        format!("有效价格 {}/{}", v["quotes_valid"], n),
    ];
    let r = &v["rules"];
    if r.is_object() {
        out.push(format!(
            "原阈值  涨幅 {}% 至 {}%   位置 ≥ {:.1}%   上涨比例 {:.1}% / 要求 {:.1}%",
            number(&r["min_gain"]),
            number(&r["max_gain"]),
            r["min_position"].as_f64().unwrap_or_default() * 100.,
            v["breadth"].as_f64().unwrap_or_default() * 100.,
            r["min_breadth"].as_f64().unwrap_or_default() * 100.
        ));
    }
    out.extend(rows(&v["reasons"]).iter().map(clean));
    for item in rows(&v["items"]) {
        let label = if item["candidate"] == true {
            "候选"
        } else {
            "未入选"
        };
        out.push(format!(
            "{}  {}  {}",
            clean(&item["symbol"]),
            label,
            clean(&item["reason"])
        ));
        if item["candidate"] != true {
            continue;
        }
        out.push(format!(
            "  收盘 {}   严格高于 {} 观察突破   低于 {} 失效",
            number(&item["close"]),
            number(&item["upper"]),
            number(&item["lower"])
        ));
        let evidence = &item["outcome"];
        if evidence.is_object() {
            let tag = if evidence["conflict"] == true {
                " · 证据冲突"
            } else if evidence["sampling_gap"] == true {
                " · 可能漏采"
            } else {
                ""
            };
            out.push(format!(
                "  轮询 {}   日线 {}{tag}",
                clean(&evidence["observed"]),
                clean(&evidence["daily"])
            ));
            if evidence["reason"].is_string() {
                out.push(format!("  {}", clean(&evidence["reason"])));
            }
        }
    }
    if let Some(counter) = v["counter"].as_str() {
        let method = match v["counter_proof"].as_str() {
            Some("replayed") => " · 独立复核重算一致",
            Some("event") => " · 同时点事件",
            _ => "",
        };
        out.push(format!("原批次反例{method}  {counter}"));
    }
    out.extend(rows(&v["notes"]).iter().map(clean));
    out.push("只读研究 · 观察不代表成交，不会触发审批、下单或模拟记账。".into());
    out
}
pub fn cli() -> Result<()> {
    let mut args = env::args().skip(2).collect::<Vec<_>>();
    let json = args.iter().any(|v| v == "--json");
    let original = args.len();
    args.retain(|v| v != "--json");
    if args.len() > 1 || original > args.len() + usize::from(json) {
        return Err("brief [YYYYMMDD] [--json]".into());
    }
    let report = load(args.first().map(String::as_str))?;
    if json {
        outln!("{report}");
    } else {
        outln!("FINS  /  T+1 收盘简报");
        for line in lines(&report) {
            outln!("{line}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(t: Time) -> V {
        let c: Config = toml::from_str(include_str!("../fins.example.toml")).unwrap();
        let raw = demo(&c, t);
        let (_, plan) = analyze(&c, &raw, t).unwrap();
        json!({"plan":plan,"calendar":raw["calendar"]["item"],"captured":t.to_rfc3339(),"quotes":raw["quotes"]})
    }
    #[test]
    fn independently_replays_original_thresholds_and_detects_plan_edits() {
        let t: Time = "2026-12-25T15:10:00+08:00".parse().unwrap();
        let close = sample(t);
        assert_eq!(verify_close(&close, t).unwrap(), "verified");
        assert!(verify_close(&close, t - Duration::seconds(1)).is_err());
        for (path, value) in [
            ("/plan/plans/0/trigger", json!(3)),
            ("/plan/screens/2/reason", json!("changed")),
            ("/plan/next", json!("20261226")),
            ("/plan/rules/max_gain", json!(0.8)),
            ("/quotes/item/0/last_price", json!(5)),
            ("/calendar/0/date", json!("20261222")),
        ] {
            let mut changed = close.clone();
            *changed.pointer_mut(path).unwrap() = value;
            assert!(verify_close(&changed, t).is_err(), "{path}");
        }
        let report = compose(&close, &json!({"phase":"等待目标交易日"}), "verified", None);
        assert_eq!(report["candidates"], 2);
        assert_eq!(rows(&report["items"]).len(), 3);
        assert_eq!(report["items"][2]["candidate"], false);
        let text = lines(&report).join(" ");
        assert!(text.contains("低于") && text.contains("不引用后续实验"));
    }
    #[test]
    fn old_records_have_no_invented_denominator() {
        let t: Time = "2026-12-25T15:10:00+08:00".parse().unwrap();
        let mut old = sample(t);
        old["calendar"] = V::Null;
        assert_eq!(verify_close(&old, t).unwrap(), "legacy");
        let v = compose(
            &old,
            &json!({"phase":"到期复核","outcomes":[{"symbol":"601398.SH",
             "observed":"观察到突破","daily":"未越界","conflict":true}]}),
            "legacy",
            None,
        );
        assert!(v["rules"].is_null() && v["universe"].is_null());
        assert!(lines(&v).join(" ").contains("证据冲突"));
    }
}
