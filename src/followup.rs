//! Reconcile a confirmed research plan with the target session only.
//! Observed quotes, daily ranges, and executions have separate meanings.
use super::*;
use chrono::NaiveDate;

fn parse_day(x: &str) -> Result<NaiveDate> {
    if x.len() != 8 || !x.bytes().all(|b| b.is_ascii_digit()) {
        return Err("日期应为 YYYYMMDD".into());
    }
    Ok(NaiveDate::parse_from_str(x, "%Y%m%d")?)
}

fn matching_tracking<'a>(tracking: &'a V, plan: &V, item: &V) -> Option<&'a V> {
    if tracking["next"] != plan["next"]
        || tracking["day"] != plan["day"]
        || tracking["rules"] != plan["rules"]
        || tracking["confirmed"] != true
    {
        return None;
    }
    let mut same = rows(&tracking["plans"])
        .iter()
        .filter(|x| x["symbol"] == item["symbol"]);
    let candidate = same.next()?;
    if same.next().is_some()
        || ["trigger", "invalidate", "close"]
            .iter()
            .any(|k| candidate[*k] != item[*k])
    {
        return None;
    }
    Some(candidate)
}

fn range(bars: &V, symbol: &str, target: &str, high: f64, low: f64) -> &'static str {
    let mut matches = rows(&bars[symbol]).iter().filter(|row| {
        row[0]
            .as_f64()
            .and_then(|x| stamp(&json!(x as i64)))
            .is_some_and(|ts| date(ts) == target)
    });
    let Some(row) = matches.next() else {
        return "无对应日线";
    };
    if matches.next().is_some() {
        return "日线日期重复";
    }
    let Ok([_, o, h, l, c, v]) = serde_json::from_value::<[f64; 6]>(row.clone()) else {
        return "日线无效";
    };
    if v <= 0. || l <= 0. || l > o.min(c) || h < o.max(c) {
        return "日线无效";
    }
    match (h > high, l < low) {
        (true, true) => "双向越界，先后未知",
        (true, false) => "仅高于上界",
        (false, true) => "仅低于下界",
        (false, false) => "未越界",
    }
}

fn assess(close: &V, tracking: &V, bars: &V, t: Time, confirmed_end: bool) -> Result<V> {
    let plan = &close["plan"];
    let day = plan["day"].as_str().ok_or("缺少计划日期")?;
    let target = plan["next"].as_str().ok_or("缺少目标日期")?;
    let source = parse_day(day)?;
    let next = parse_day(target)?;
    if source >= next || source > t.date_naive() || plan["confirmed"] != true {
        return Err("未确认计划或目标日期无效".into());
    }
    let finished =
        next < t.date_naive() || (next == t.date_naive() && t.hour() >= 15 && confirmed_end);
    let waiting =
        next > t.date_naive() || (next == t.date_naive() && t.hour() * 100 + t.minute() < 930);
    let plans = plan["plans"].as_array().ok_or("候选结构无效")?;
    let mut outcomes = vec![];
    let mut seen = std::collections::HashSet::new();
    for item in plans {
        let (Some(s), Some(high), Some(low)) = (
            item["symbol"].as_str(),
            item["trigger"].as_f64(),
            item["invalidate"].as_f64(),
        ) else {
            return Err("候选阈值缺失".into());
        };
        if !seen.insert(s) || high <= low || low <= 0. {
            return Err("重复标的或阈值无效".into());
        }
        let track = matching_tracking(tracking, plan, item);
        let samples = track.and_then(|row| row["samples"].as_u64());
        let bad_sample = track.is_some_and(|row| {
            samples.is_some_and(|n| n > 0)
                && ["first_asof", "last_asof"].iter().any(|field| {
                    stamp(&row[*field]).is_none_or(|at| {
                        date(at) != target
                            || !session::trading(at)
                            || at > t + Duration::seconds(10)
                    })
                })
        });

        let observed = if waiting {
            "待到目标日开盘"
        } else if !tracking.is_null() && track.is_none() {
            "跟踪与计划不匹配"
        } else if bad_sample {
            "越界证据无效"
        } else if let Some(row) = track {
            let value = row["price"].as_f64();
            let valid = row["observed"]
                .as_str()
                .and_then(|v| v.parse::<Time>().ok())
                .is_some_and(|at| {
                    let local = at.with_timezone(t.offset());
                    date(local) == target && session::trading(local) && local <= t
                });
            match row["status"].as_str() {
                Some("突破") if valid && value.is_some_and(|p| p > high) => "观察到突破",
                Some("取消") if valid && value.is_some_and(|p| p > 0. && p < low) => "观察到失效",
                Some("突破" | "取消") => "越界证据无效",
                _ if finished && samples.is_some_and(|n| n > 0) => "到期未观察到越界",
                _ if finished => "无有效采样证据",
                _ => "观察中",
            }
        } else if finished {
            "无有效采样证据"
        } else {
            "待采样"
        };
        let daily = if finished {
            range(bars, s, target, high, low)
        } else {
            "待收盘核验"
        };
        let conflict = matches!(
            (observed, daily),
            ("观察到突破", "未越界" | "仅低于下界") | ("观察到失效", "未越界" | "仅高于上界")
        );
        let missed = matches!(observed, "无有效采样证据" | "到期未观察到越界")
            && matches!(daily, "仅高于上界" | "仅低于下界" | "双向越界，先后未知");
        let issue = matches!(observed, "越界证据无效" | "跟踪与计划不匹配") || conflict || missed;
        outcomes.push(json!({"review":issue,"symbol":s,"trigger":high,"invalidate":low,"samples":if waiting{None}else{samples},
            "observed":observed,"daily":daily,"conflict":conflict,"sampling_gap":missed}));
    }
    let phase = if plans.is_empty() {
        "无候选"
    } else if waiting {
        "等待目标交易日"
    } else if finished {
        "到期复核"
    } else {
        "目标日观察"
    };
    Ok(
        json!({"source_day":day,"target_day":target,"captured":close["captured"],"origin":close["origin"],
             "phase":phase,"outcomes":outcomes,"confirmed_end":finished,
             "discrepancies":outcomes.iter().filter(|x|x["review"]==true).count()}),
    )
}

pub fn from_close(close: &V, t: Time) -> Result<V> {
    let target = close["plan"]["next"].as_str().ok_or("缺少目标日期")?;
    let day = parse_day(target)?;
    let path = format!("state/{target}-tracking.json");
    let tracking = if day > t.date_naive() {
        V::Null
    } else {
        match fs::read_to_string(path) {
            Ok(s) => serde_json::from_str(&s)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => V::Null,
            Err(e) => return Err(e.into()),
        }
    };
    let end = day == t.date_naive() && t.hour() >= 15 && records::close(Some(target)).is_ok();
    let bars = if (end || day < t.date_naive()) && !rows(&close["plan"]["plans"]).is_empty() {
        fs::read_to_string("state/history.json")
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    } else {
        V::Null
    };
    assess(close, &tracking, &bars, t, end)
}

pub fn due(t: Time) -> Result<V> {
    let day = date(t);
    for back in 1..=30 {
        let source = date(t - Duration::days(back));
        if let Some(close) = records::lookup_close(Some(&source))? {
            if close["plan"]["next"] == day {
                return from_close(&close, t);
            }
            // Only the immediately preceding confirmed plan can be due.
            break;
        }
    }
    Ok(V::Null)
}
pub fn cli() -> Result<()> {
    let args: Vec<_> = env::args().skip(2).collect();
    let day = args.iter().find(|a| *a != "--json");
    if args.len() > 2
        || args.iter().filter(|v| v.as_str() == "--json").count() > 1
        || (args.len() == 2 && !args.iter().any(|v| v == "--json"))
    {
        return Err("followup [计划日期] [--json]".into());
    }
    let close = records::close(day.map(String::as_str))?;
    let result = from_close(&close, now())?;
    if args.iter().any(|v| v == "--json") {
        println!("{result}");
        return Ok(());
    }
    println!(
        "{} → {}   {}   {} 只",
        clean(&result["source_day"]),
        clean(&result["target_day"]),
        clean(&result["phase"]),
        rows(&result["outcomes"]).len()
    );
    for item in rows(&result["outcomes"]) {
        println!(
            "{}   轮询 {}   日线 {}{}",
            clean(&item["symbol"]),
            clean(&item["observed"]),
            clean(&item["daily"]),
            if item["conflict"] == true {
                " · 证据冲突"
            } else if item["sampling_gap"] == true {
                " · 可能漏采"
            } else {
                ""
            }
        )
    }
    println!("仅核验观察记录，不代表成交。");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_target_and_missing_are_distinct() {
        let t: Time = "2026-12-29T16:00:00+08:00".parse().unwrap();
        let plan = json!({"confirmed":true,"day":"20261225","next":"20261228","plans":[{"symbol":"S","trigger":11,"invalidate":9}]});
        let close = json!({"plan":plan});
        let bars = json!({"S":[[(t-Duration::days(1)).timestamp_millis(),10,12,8,10,1],[t.timestamp_millis(),10,10,10,10,1]]});
        let missed = assess(&close, &V::Null, &bars, t, false).unwrap();
        assert_eq!(missed["outcomes"][0]["sampling_gap"], true);
        assert_eq!(missed["outcomes"][0]["daily"], "双向越界，先后未知");
        let weekend = assess(&close, &V::Null, &bars, t - Duration::days(2), false).unwrap();
        assert_eq!(weekend["phase"], "等待目标交易日");
        assert_eq!(weekend["outcomes"][0]["daily"], "待收盘核验");
        let mut tracking = plan.clone();
        tracking["plans"][0]["trigger"] = json!(12);
        assert_eq!(
            assess(&close, &tracking, &bars, t, true).unwrap()["outcomes"][0]["observed"],
            "跟踪与计划不匹配"
        );
        tracking = plan;
        tracking["plans"][0]["status"] = json!("突破");
        tracking["plans"][0]["observed"] = json!("2026-12-28T10:45:00+08:00");
        tracking["plans"][0]["price"] = json!(11.1);
        let result = assess(&close, &tracking, &bars, t, true).unwrap();
        assert_eq!(result["outcomes"][0]["observed"], "观察到突破");
        assert_eq!(result["outcomes"][0]["conflict"], false);
        let no_cross = json!({"S":[[(t-Duration::days(1)).timestamp_millis(),10,11,9,10,1]]});
        assert_eq!(
            assess(&close, &tracking, &no_cross, t, true).unwrap()["discrepancies"],
            1
        );
        tracking["plans"][0]["price"] = json!(8.);
        assert_eq!(
            assess(&close, &tracking, &bars, t, true).unwrap()["outcomes"][0]["observed"],
            "越界证据无效"
        );
    }
}
