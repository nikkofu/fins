//! A forward observation uses actual dated closes, never reruns historical
//! parameter searches or interprets a polling outcome as an execution.
use super::*;
use chrono::{NaiveDate, NaiveDateTime, TimeZone};
use std::collections::BTreeSet;

fn freeze(v: &V, t: Time) -> Result<String> {
    let (raw, pid) = v["experiment"]
        .as_str()
        .and_then(|id| id.rsplit_once('-'))
        .ok_or("实验编号缺少时间")?;
    let stamp = NaiveDateTime::parse_from_str(raw, "%Y%m%d-%H%M%S-%f")?;
    let at = t
        .offset()
        .from_local_datetime(&stamp)
        .single()
        .ok_or("实验生成时点异常")?;
    let start = v["captured"]
        .as_str()
        .ok_or("实验输入时间缺失")?
        .parse::<Time>()?;
    if pid.parse::<u32>().is_err()
        || at > t
        || start > at
        || v["holdout"]["last"]
            .as_str()
            .is_none_or(|d| d >= date(at).as_str())
    {
        return Err("实验与样本截止时间不一致".into());
    }
    Ok(date(at))
}

fn close(day: &str, t: Time) -> Result<V> {
    let path = format!("state/{day}-close.json");
    let v = read_json(Path::new(&path))?;
    if v["plan"]["day"] != day || records::verify_close(&v, t)? != "verified" {
        return Err("无法重算收盘档案".into());
    }
    Ok(v)
}

fn same_rules(plan: &V, v: &V) -> bool {
    [
        "symbols",
        "min_gain",
        "max_gain",
        "min_breadth",
        "min_position",
    ]
    .iter()
    .all(|k| plan["rules"][*k] == v[*k])
}

fn until_today(t: Time) -> String {
    date(if t.hour() >= 15 {
        t
    } else {
        t - Duration::days(1)
    })
}

fn valid_day(day: &str) -> bool {
    day.len() == 8
        && day.bytes().all(|b| b.is_ascii_digit())
        && NaiveDate::parse_from_str(day, "%Y%m%d").is_ok()
}

fn observe(day: &str, v: &V, t: Time, known: &mut BTreeSet<String>, history: &mut Option<V>) -> V {
    let mut row = json!({"day":day});
    let Ok(source) = close(day, t) else {
        row["state"] = json!("invalid_close");
        return row;
    };
    let p = &source["plan"];
    let today = until_today(t);
    for entry in rows(&source["calendar"]) {
        if let Some(value) = entry["date"]
            .as_str()
            .filter(|d| valid_day(d) && *d > day && *d <= today.as_str())
        {
            known.insert(value.into());
        }
    }
    let next = p["next"].as_str().unwrap_or_default();
    row["target"] = json!(next);
    if !same_rules(p, v) {
        row["state"] = json!("rules_changed");
        return row;
    }
    let candidates = rows(&p["plans"]);
    row["candidates"] = json!(candidates.len());
    if candidates.is_empty() {
        row["state"] = json!("no_candidates");
    } else if next > today.as_str() {
        row["state"] = json!(if next == date(t) && t.hour() * 100 + t.minute() >= 930 {
            "observing"
        } else {
            "waiting"
        });
    } else {
        let Ok(target) = close(next, t) else {
            row["state"] = json!("target_unverified");
            return row;
        };
        let bars = history
            .get_or_insert_with(|| read_json(Path::new("state/history.json")).unwrap_or_default());
        let paired = followup::tracking(next, t)
            .and_then(|track| followup::against_target(&source, &track, bars, t, &target));
        if let Ok(result) = paired {
            row["state"] = json!(if result["review_ready"] == true {
                "matched"
            } else {
                "review"
            });
            row["issues"] = result["discrepancies"].clone();
            row["outcomes"] = result["outcomes"].clone();
        } else {
            row["state"] = json!("review");
        }
    }
    row
}

fn calculate_forward(v: &V, t: Time) -> Result<V> {
    let frozen = freeze(v, t)?;
    let cutoff = until_today(t);
    let mut days = BTreeSet::new();
    for entry in fs::read_dir("state")? {
        let name = entry?.file_name();
        if let Some(day) = name
            .to_str()
            .and_then(|s| s.strip_suffix("-close.json"))
            .filter(|d| valid_day(d) && *d > frozen.as_str() && *d <= cutoff.as_str())
        {
            days.insert(day.to_string());
        }
    }
    let mut records = BTreeMap::new();
    let mut known = BTreeSet::new();
    let mut history = None;
    for day in &days {
        let row = observe(day, v, t, &mut known, &mut history);
        records.insert(day.clone(), row);
    }
    for day in known.difference(&days) {
        records.insert(day.clone(), json!({"day":day,"state":"missing_close"}));
    }
    let count = |key: &str| records.values().filter(|v| v["state"] == key).count();
    let pending = count("waiting") + count("observing");
    let excluded = count("rules_changed") + count("invalid_close") + count("missing_close");
    let matched = count("matched");
    let reviewed = count("target_unverified") + count("review");
    let candidates: u64 = records
        .values()
        .filter_map(|r| r["candidates"].as_u64())
        .sum();
    let mut outcomes = BTreeMap::<String, usize>::new();
    for row in records.values().filter(|v| v["state"] == "matched") {
        for item in rows(&row["outcomes"]) {
            let label = item["observed"].as_str().ok_or("复核记录不完整")?;
            *outcomes.entry(label.into()).or_default() += 1;
        }
    }
    Ok(
        json!({"method":"forward-close-observation-v1","experiment":v["experiment"],
        "frozen_day":frozen,"asof":t.to_rfc3339(),"cutoff":cutoff,"experiment_verified":true,
        "recorded":days.len(),"missing":count("missing_close"),"excluded":excluded,
        "no_candidates":count("no_candidates"),"waiting":pending,"matched":matched,"review":reviewed,
        "candidates":candidates,"outcomes":outcomes,"read_only":true,
        "days":records.into_values().rev().collect::<Vec<_>>(),
        "coverage":"仅统计归档日之后已保存的收盘记录和这些记录的日历明确列出的缺口。其他日期覆盖未知。",
        "limitations":"实际轮询和日线对照，非成交或收益。归档日期按本地编号判断，不能证明参数未曾调整。"}),
    )
}

pub(crate) fn report(id: Option<&str>) -> Result<V> {
    let v = match id {
        Some(id) => verified(id)?,
        None => {
            let v = current()?;
            if v["verified"] != true {
                return Err("缺少可重算的当前实验".into());
            }
            v
        }
    };
    calculate_forward(&v, now())
}

pub(crate) fn label(row: &V) -> &'static str {
    match row["state"].as_str() {
        Some("no_candidates") => "无候选",
        Some("rules_changed") => "自选或阈值变化",
        Some("invalid_close") => "收盘档案异常",
        Some("missing_close") => "已知交易日缺档",
        Some("waiting") => "等待目标日",
        Some("observing") => "目标日观察中",
        Some("matched") => "轮询与日线可核对",
        Some("target_unverified") => "缺少目标日收盘确认",
        _ => "证据待复核",
    }
}

pub(crate) fn lines(v: &V) -> Vec<String> {
    let mut output = vec![
        format!(
            "实验 {}   只纳入 {} 以后生成的收盘计划",
            clean(&v["experiment"]),
            clean(&v["frozen_day"])
        ),
        format!(
            "收盘档案 {} 份   已知缺档 {} 天   排除 {} 天   无候选 {} 天",
            v["recorded"], v["missing"], v["excluded"], v["no_candidates"]
        ),
        format!(
            "候选 {} 项   可核对 {} 天   等待 {} 天   待复核 {} 天",
            v["candidates"], v["matched"], v["waiting"], v["review"]
        ),
        clean(&v["coverage"]),
        clean(&v["limitations"]),
    ];
    for row in rows(&v["days"]) {
        let target = row["target"].as_str().unwrap_or("—");
        output.push(format!(
            "{} → {target}   {}",
            clean(&row["day"]),
            label(row)
        ));
        for outcome in rows(&row["outcomes"]) {
            output.push(format!(
                "   {}   轮询 {}   日线 {}",
                clean(&outcome["symbol"]),
                clean(&outcome["observed"]),
                clean(&outcome["daily"])
            ));
            if let Some(reason) = outcome["reason"].as_str() {
                output.push(format!("     {reason}"));
            } else if outcome["sampling_gap"] == true {
                output.push("     日线越界，轮询可能漏采".into());
            } else if outcome["conflict"] == true {
                output.push("     轮询与日线冲突".into());
            }
        }
    }
    output
}

pub(super) fn run(args: &[String]) -> Result<()> {
    let mut id = None;
    let mut json_output = false;
    for arg in args {
        match arg.as_str() {
            "--json" if !json_output => json_output = true,
            _ if id.is_none() && !arg.starts_with('-') => id = Some(arg.as_str()),
            _ => return Err("validate --forward [实验编号] [--json]".into()),
        }
    }
    let result = report(id)?;
    if json_output {
        outln!("{}", result)
    } else {
        for line in lines(&result) {
            outln!("{line}")
        }
    }
    Ok(())
}
