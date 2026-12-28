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
        || rows(&tracking["plans"]).len() != rows(&plan["plans"]).len()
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

fn check_samples(row: &V, target: &str, t: Time) -> std::result::Result<(), &'static str> {
    let status = row["status"].as_str();
    let crossing = matches!(status, Some("突破" | "取消"));
    let count = match row.get("samples") {
        None => 0,
        Some(n) => n.as_u64().ok_or("采样计数无效")?,
    };
    if !row["status"].is_null()
        && !matches!(
            status,
            Some("突破" | "取消" | "到期无有效采样" | "到期未观察到越界")
        )
    {
        return Err("未知跟踪状态");
    }
    if !crossing && (!row["observed"].is_null() || !row["price"].is_null()) {
        return Err("状态与越界记录不一致");
    }
    if count == 0 {
        if crossing
            || status == Some("到期未观察到越界")
            || !row["first_asof"].is_null()
            || !row["last_asof"].is_null()
        {
            return Err("缺少有效采样次数");
        }
        return Ok(());
    }
    let first = stamp(&row["first_asof"]).ok_or("缺少首笔逐股时间")?;
    let last = stamp(&row["last_asof"]).ok_or("缺少末笔逐股时间")?;
    if [first, last]
        .into_iter()
        .any(|at| date(at) != target || !session::trading(at) || at > t + Duration::seconds(10))
    {
        return Err("采样不在目标交易时段");
    }
    if first > last
        || (count == 1) != (first == last)
        || count > (last - first).num_milliseconds() as u64 + 1
    {
        return Err("首末时间与采样次数矛盾");
    }
    if status == Some("到期无有效采样") {
        return Err("到期状态与采样次数矛盾");
    }
    if crossing {
        let observed = row["observed"]
            .as_str()
            .and_then(|s| s.parse::<Time>().ok())
            .map(|at| at.with_timezone(t.offset()))
            .ok_or("缺少越界观察时间")?;
        if observed > t || !session::fresh(observed, last) {
            return Err("越界时末笔报价已过期或时间异常");
        }
    }
    Ok(())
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
        let mut invalid = track.and_then(|row| check_samples(row, target, t).err());
        let observed = if waiting {
            invalid = None;
            "待到目标日开盘"
        } else if !tracking.is_null() && track.is_none() {
            "跟踪与计划不匹配"
        } else if invalid.is_some() {
            "越界证据无效"
        } else if let Some(row) = track {
            let value = row["price"].as_f64();
            match row["status"].as_str() {
                Some("突破") if value.is_some_and(|p| p > high) => "观察到突破",
                Some("取消") if value.is_some_and(|p| p > 0. && p < low) => "观察到失效",
                Some("突破" | "取消") => {
                    invalid = Some("越界价格与原阈值不符");
                    "越界证据无效"
                }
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
        let missing_daily = matches!(daily, "无对应日线" | "日线日期重复" | "日线无效");
        let sufficient = !waiting
            && invalid.is_none()
            && samples.is_some_and(|n| n > 0)
            && !missing_daily
            && !conflict
            && !missed;
        let issue = matches!(
            observed,
            "越界证据无效" | "跟踪与计划不匹配" | "无有效采样证据"
        ) || conflict
            || missed
            || missing_daily;
        outcomes.push(json!({"review":issue,"reason":invalid,"sufficient":sufficient,"symbol":s,"trigger":high,"invalidate":low,"samples":if waiting{None}else{samples},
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
             "review_ready":!outcomes.is_empty() && outcomes.iter().all(|x|x["sufficient"]==true),
             "discrepancies":outcomes.iter().filter(|x|x["review"]==true).count()}),
    )
}

// Reconcile against the independently captured, unadjusted target close.
// A daily range can agree about the direction but disagree on the prices.
pub(crate) fn against_target(source: &V, tracking: &V, bars: &V, t: Time, target: &V) -> Result<V> {
    let mut result = assess(source, tracking, bars, t, true)?;
    let day = source["plan"]["next"].as_str().ok_or("目标日期缺失")?;
    if target["plan"]["day"] != day || records::verify_close(target, t)? != "verified" {
        return Err("目标收盘档案无法复核".into());
    }
    let mut extra = 0;
    for row in result["outcomes"].as_array_mut().ok_or("观察记录无效")? {
        let code = row["symbol"].as_str().ok_or("标的缺失")?;
        let quote = rows(&target["quotes"]["item"])
            .iter()
            .find(|q| q["thscode"] == code);
        let candle = rows(&bars[code]).iter().find(|c| {
            c[0].as_f64()
                .and_then(|ms| stamp(&json!(ms as i64)))
                .is_some_and(|at| date(at) == day)
        });
        let matched = quote.zip(candle).is_some_and(|(q, c)| {
            [(2, "high_price"), (3, "low_price"), (4, "last_price")]
                .iter()
                .all(|(i, k)| {
                    c[*i]
                        .as_f64()
                        .zip(q[*k].as_f64())
                        .is_some_and(|(x, y)| (x - y).abs() <= 0.010001)
                })
        });
        row["target_prices_match"] = json!(matched);
        if !matched {
            if row["review"] != true {
                extra += 1;
            }
            row["review"] = json!(true);
            row["sufficient"] = json!(false);
            if row["reason"].is_null() {
                row["reason"] = json!("目标日收盘与日线缺失或高低收不一致");
            }
        }
    }
    if extra > 0 {
        result["review_ready"] = json!(false);
        result["discrepancies"] =
            json!(result["discrepancies"].as_u64().unwrap_or_default() + extra);
    }
    Ok(result)
}

pub(crate) fn tracking(target: &str, t: Time) -> Result<V> {
    let day = parse_day(target)?;
    let path = format!("state/{target}-tracking.json");
    let file = std::path::Path::new(&path);
    if day > t.date_naive() || (!file.is_symlink() && !file.try_exists()?) {
        return Ok(V::Null);
    }
    Ok(serde_json::from_str(&provider::read_limited(
        file, 4_194_304,
    )?)?)
}

pub fn from_close(close: &V, t: Time) -> Result<V> {
    let target = close["plan"]["next"].as_str().ok_or("缺少目标日期")?;
    let day = parse_day(target)?;
    let tracking = tracking(target, t)?;
    let target_close = if day == t.date_naive() && t.hour() >= 15 {
        records::lookup_close(Some(target))?
    } else {
        None
    };
    let end = target_close.is_some();
    let bars = if (end || day < t.date_naive()) && !rows(&close["plan"]["plans"]).is_empty() {
        provider::read_limited(std::path::Path::new("state/history.json"), 16 * 1024 * 1024)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    } else {
        V::Null
    };
    // History can describe a quote without authorizing a new model task.
    let source = records::verify_close(close, t).unwrap_or("invalid");
    let verified = target_close
        .as_ref()
        .filter(|v| matches!(records::verify_close(v, t), Ok("verified")));
    let target_ok = t.hour() < 15 || verified.is_some();
    let mut report = if let Some(target) = verified {
        against_target(close, &tracking, &bars, t, target)?
    } else {
        assess(close, &tracking, &bars, t, end)?
    };
    report["source_proof"] = json!(source);
    report["model_ready"] = json!(
        report["review_ready"] == true
            && source == "verified"
            && day == t.date_naive()
            && target_ok
    );
    Ok(report)
}

pub(crate) fn readiness(report: &V) -> &'static str {
    match report["source_proof"].as_str() {
        Some("legacy") => "旧档案缺少规则或日历，仅供本地核对",
        Some("verified") if report["model_ready"] == true => {
            "原计划和当日观察可核对，模型任务另受预算与时效约束"
        }
        Some("verified") => "原计划重算一致，未达到当日自动复核条件",
        _ => "原收盘证据无法重算，暂停模型复核",
    }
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
        outln!("{result}");
        return Ok(());
    }
    outln!(
        "{} → {}   {}   {} 只",
        clean(&result["source_day"]),
        clean(&result["target_day"]),
        clean(&result["phase"]),
        rows(&result["outcomes"]).len()
    );
    outln!("{}", readiness(&result));
    for item in rows(&result["outcomes"]) {
        outln!(
            "{}   轮询 {}   日线 {}  {}",
            clean(&item["symbol"]),
            clean(&item["observed"]),
            clean(&item["daily"]),
            if item["reason"].is_string() {
                item["reason"].as_str().unwrap_or_default()
            } else if item["conflict"] == true {
                " · 证据冲突"
            } else if item["sampling_gap"] == true {
                " · 可能漏采"
            } else {
                ""
            }
        )
    }
    outln!("仅核验观察记录，不代表成交。");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn proof_requires_count_order_time_and_freshness() {
        let t: Time = "2026-12-28T11:00:00+08:00".parse().unwrap();
        let last = t - Duration::minutes(1);
        let proof = json!({"status":"突破","price":11.1,"observed":last.to_rfc3339(),
            "samples":2,"first_asof":(last-Duration::minutes(1)).timestamp_millis(),"last_asof":last.timestamp_millis()});
        assert!(check_samples(&proof, "20261228", t).is_ok());
        for (field, value) in [
            ("first_asof", V::Null),
            ("last_asof", V::Null),
            (
                "first_asof",
                json!((last + Duration::seconds(1)).timestamp_millis()),
            ),
            (
                "last_asof",
                json!((last + Duration::days(1)).timestamp_millis()),
            ),
            (
                "observed",
                json!((last - Duration::seconds(11)).to_rfc3339()),
            ),
            (
                "observed",
                json!((last + Duration::minutes(5)).to_rfc3339()),
            ),
            ("samples", json!(0)),
            ("samples", json!(1)),
            ("samples", json!(-1)),
            ("status", json!("未知")),
            ("status", json!("到期无有效采样")),
        ] {
            let mut changed = proof.clone();
            changed[field] = value;
            assert!(
                check_samples(&changed, "20261228", t + Duration::hours(1)).is_err(),
                "{field}"
            );
        }
    }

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
        let old = assess(&close, &tracking, &bars, t, true).unwrap();
        assert_eq!(old["outcomes"][0]["observed"], "越界证据无效");
        assert_eq!(old["review_ready"], false);
        let at: Time = "2026-12-28T10:44:58+08:00".parse().unwrap();
        tracking["plans"][0]["samples"] = json!(1);
        for k in ["first_asof", "last_asof"] {
            tracking["plans"][0][k] = json!(at.timestamp_millis());
        }
        let result = assess(&close, &tracking, &bars, t, true).unwrap();
        assert_eq!(result["outcomes"][0]["observed"], "观察到突破");
        assert_eq!(result["outcomes"][0]["conflict"], false);
        assert_eq!(result["review_ready"], true);
        assert_eq!(
            assess(&close, &tracking, &V::Null, t, true).unwrap()["review_ready"],
            false
        );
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
