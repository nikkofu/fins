//! Read-only usage reconciliation. Never export prompts or model responses.
use super::*;
mod integrity;
pub(crate) mod week;
use std::collections::BTreeMap;

pub fn validate(state: &V) -> Result<()> {
    let calls = state["calls"].as_u64().ok_or("模型调用计数无效")?;
    for k in ["known", "tokens", "reserved", "priced", "cost"] {
        if state.get(k).is_some() && !state[k].is_u64() {
            return Err(format!("用量字段异常 {k}").into());
        }
    }
    let known = state["known"].as_u64().unwrap_or(0);
    let priced = state["priced"].as_u64().unwrap_or(0);
    if known > calls
        || priced > calls
        || (known > 0 && state["tokens"].is_null())
        || (priced > 0 && state["cost"].is_null())
    {
        return Err("预算账本不一致，暂停自动推理".into());
    }
    if (state.get("history").is_some() && !state["history"].is_array())
        || (state.get("pending").is_some() && !state["pending"].is_object())
        || (state.get("cache").is_some() && !state["cache"].is_object())
    {
        return Err("用量明细格式错误".into());
    }
    Ok(())
}

#[derive(Default)]
struct Group {
    count: u64,
    failed: u64,
    late: u64,
    known: u64,
    unfinished: u64,
    tokens: [u64; 4],
    samples: [u64; 4],
    cost: u64,
    priced: u64,
    peak: Option<u64>,
    comparable: u64,
    above: u64,
    excess: u64,
    largest_excess: u64,
}
impl Group {
    fn add(&mut self, r: &V, unfinished: bool) -> Result<()> {
        self.count += 1;
        self.unfinished += u64::from(unfinished);
        self.failed += u64::from(r["ok"] == false);
        self.late += u64::from(r["superseded"] == true);
        if let Some(n) = r["cost_units"].as_u64() {
            self.cost = self.cost.checked_add(n).ok_or("成本溢出")?;
            self.priced += 1;
        }
        for (i, k) in ["input", "cached", "output", "total"]
            .into_iter()
            .enumerate()
        {
            if let Some(n) = r["usage"][k].as_u64() {
                self.tokens[i] = self.tokens[i].checked_add(n).ok_or("回执计数溢出")?;
                self.samples[i] += 1;
            }
        }
        if !unfinished && let Some(total) = r["usage"]["total"].as_u64() {
            self.peak = Some(self.peak.unwrap_or(0).max(total));
            if let Some(saved) = r["reserved_tokens"].as_u64() {
                let gap = total.saturating_sub(saved);
                self.comparable += 1;
                self.above += u64::from(gap > 0);
                self.excess = self.excess.checked_add(gap).ok_or("超预留统计溢出")?;
                self.largest_excess = self.largest_excess.max(gap);
            }
        }
        self.known = self.samples[3];
        Ok(())
    }
    fn summary(&self) -> V {
        let value = |i: usize| (self.samples[i] > 0).then_some(self.tokens[i]);
        json!({"attempts":self.count,"failed":self.failed,"superseded":self.late,
               "unfinished":self.unfinished,"receipts":self.known,"unknown":self.count-self.known,
               "reported_input":value(0),"reported_cached":value(1),"cache_receipts":self.samples[1],
               "reported_output":value(2),"reported_total":value(3),
               "peak_tokens":self.peak,"comparable":self.comparable,
               "above_reserve":(self.comparable>0).then_some(self.above),
               "excess_tokens":(self.comparable>0).then_some(self.excess),
               "largest_excess":(self.comparable>0).then_some(self.largest_excess),
               "priced":self.priced,"cost_units":(self.priced>0).then_some(self.cost)})
    }
}

fn summarize(day: &str, state: &V) -> Result<V> {
    validate(state)?;
    let mut groups = BTreeMap::<(String, String, String), Group>::new();
    let mut all = Group::default();
    let mut add = |role: &str, r: &V, unfinished: bool| -> Result<()> {
        let key = (role.to_owned(), clean(&r["provider"]), clean(&r["model"]));
        groups.entry(key).or_default().add(r, unfinished)?;
        all.add(r, unfinished)
    };
    if let Some(history) = state["history"].as_array() {
        for item in history {
            add(&clean(&item["role"]), &item["result"], false)?
        }
    } else if let Some(cache) = state["cache"].as_object() {
        for (role, r) in cache {
            add(role, r, false)?
        }
    }
    if let Some(pending) = state["pending"].as_object() {
        for entry in pending.values() {
            add(&clean(&entry["role"]), entry, true)?
        }
    }
    let calls = state["calls"].as_u64().unwrap();
    let known = state["known"].as_u64().unwrap_or(0);
    let unassigned = calls.checked_sub(all.count).ok_or("任务明细多于调用计数")?;
    let matched = all.known == known && state["tokens"].as_u64().unwrap_or(0) == all.tokens[3];
    let list=groups.iter().map(|((role,provider,model),g)|json!({"role":role,"provider":provider,"model":model,"usage":g.summary()})).collect::<Vec<_>>();
    Ok(
        json!({"day":day,"calls":calls,"unknown_receipts":calls-known,
        "unassigned_calls":unassigned,"saved_reservation":state["reserved"],
        "recorded_tokens":state["tokens"],"recorded_cost_units":state["cost"],
        "integrity":integrity::inspect(day,state,&all,unassigned,matched),
        "token_totals_match":matched,"details":all.summary(),"groups":list}),
    )
}
pub fn admission(day: &str, state: &V, token_limit: bool) -> Result<()> {
    let report = summarize(day, state)?;
    if let Some(warning) = warning(&report) {
        return Err(format!("{warning}，暂停自动推理，原账本保留").into());
    }
    if token_limit && report["integrity"]["unreserved_unknown"] != 0 {
        return Err("当日存在未预留的未知用量，暂停自动推理".into());
    }
    Ok(())
}

pub fn warning(report: &V) -> Option<&'static str> {
    let details = &report["integrity"];
    match details["state"].as_str() {
        Some("matched") => None,
        Some("partial") => Some("旧账本或明细不足，无法完整核对"),
        _ => Some(match details["problems"][0].as_str() {
            Some("tokens") => "回执合计与账本不一致",
            Some("cost") => "费用与任务明细不一致",
            Some("reservation") => "预留额度与任务明细不一致",
            Some("cache") => "模型缓存与已完成任务不一致",
            Some("identifier") => "调用编号缺失、重复或超出范围",
            Some("time") => "任务时间与归属日期不一致",
            Some("receipt") => "用量回执格式异常",
            _ => "调用账本明细异常",
        }),
    }
}

pub(crate) fn load_ledger(day: &str) -> Result<Option<V>> {
    use std::io::Read;
    if day.len() != 8
        || !day.bytes().all(|b| b.is_ascii_digit())
        || chrono::NaiveDate::parse_from_str(day, "%Y%m%d").is_err()
    {
        return Err("用量日期必须为 YYYYMMDD".into());
    }
    let path = format!("state/{day}-agents.json");
    const LIMIT: u64 = 32 * 1024 * 1024;
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Ok(m) if m.is_file() && m.len() <= LIMIT => (),
        _ => return Err("无法读取所选日期账本".into()),
    }
    let mut raw = Vec::new();
    fs::File::open(&path)?
        .take(LIMIT + 1)
        .read_to_end(&mut raw)?;
    if raw.len() as u64 > LIMIT {
        return Err("所选账本过大".into());
    }
    serde_json::from_slice::<V>(&raw)
        .map(Some)
        .map_err(|_| "所选账本格式异常".into())
}
fn ledger(day: &str) -> Result<V> {
    load_ledger(day)?.ok_or_else(|| "无法读取所选日期账本".into())
}
pub fn read(day: &str) -> Result<V> {
    summarize(day, &ledger(day)?)
}
// Keep prompts and output out of both display records and the JSON interface.
pub fn terminal(day: &str) -> Result<V> {
    terminal_snapshot(day, &ledger(day)?)
}
pub(crate) fn terminal_snapshot(day: &str, state: &V) -> Result<V> {
    let mut report = summarize(day, state)?;
    let mut events = vec![];
    let mut add = |role: &str, r: &V, pending: bool| {
        events.push(
            json!({"role":role,"provider":clean(&r["provider"]),"model":clean(&r["model"]),
            "time":r["started"].as_i64().or_else(||r["at"].as_i64()),"ms":r["ms"].as_u64(),
            "pending":pending,"failure":r["failure"].as_str().and_then(provider::describe),"ok":r["ok"].as_bool(),"superseded":r["superseded"].as_bool(),
            "reserve":r["reserved_tokens"].as_u64(),"total":r["usage"]["total"].as_u64()}),
        );
    };
    for entry in state["pending"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.values())
    {
        add(&clean(&entry["role"]), entry, true);
    }
    if let Some(history) = state["history"].as_array() {
        for row in history.iter().rev() {
            add(&clean(&row["role"]), &row["result"], false);
        }
    } else if let Some(cache) = state["cache"].as_object() {
        for (name, record) in cache {
            add(name, record, false)
        }
    }
    report["events"] = V::Array(events);
    Ok(report)
}
pub fn run(day: &str) -> Result<()> {
    let result = read(day)?;
    outln!("{}", serde_json::to_string_pretty(&result)?);
    if result["integrity"]["state"] == "conflict" {
        return Err(warning(&result).unwrap_or("调用账本不一致").into());
    }
    Ok(())
}
#[test]
fn preserves_unknowns_and_boundaries() {
    let mut state = json!({"calls":4,"known":1,"tokens":30,"reserved":12,"history":[
        {"role":"market","result":{"provider":"codex","at":1798214401_i64,"usage":{"input":25,"cached":8,"output":5,"total":30},"answer":"private","superseded":true}},
        {"role":"market","result":{"provider":"agy","ok":false}}],
        "pending":{"4":{"role":"risk","provider":"codex","cost_units":4}}});
    let r = summarize("20261225", &state).unwrap();
    assert_eq!(r["day"], "20261225");
    assert_eq!(r["unknown_receipts"], 3);
    assert_eq!(r["details"]["unfinished"], 1);
    assert_eq!(r["details"]["reported_total"], 30);
    assert_eq!(r["unassigned_calls"], 1);
    assert!(!r.to_string().contains("private"));
    state["tokens"] = json!(33);
    assert_eq!(
        summarize("20261225", &state).unwrap()["token_totals_match"],
        false
    );
    state["known"] = json!(5);
    assert!(validate(&state).is_err());
    let old = json!({"calls":1,"cache":{"market":{"ok":true}}});
    assert!(summarize("20261225", &old).unwrap()["details"]["reported_total"].is_null());
}

#[test]
fn calibration_uses_only_matching_pairs_and_preserves_missing_receipts() {
    let mut group = Group::default();
    group.add(&json!({"reserved_tokens":25}), true).unwrap();
    group.add(&json!({"usage":{"total":33}}), false).unwrap();
    let partial = group.summary();
    assert_eq!(partial["peak_tokens"], 33);
    assert_eq!(partial["comparable"], 0);
    assert!(partial["above_reserve"].is_null());
    assert!(partial["excess_tokens"].is_null());
    group
        .add(&json!({"reserved_tokens":7,"usage":{"total":3}}), false)
        .unwrap();
    assert_eq!(group.summary()["above_reserve"], 0);
    for (total, saved) in [(9, 9), (24, 8), (43, 30)] {
        group.add(&json!({"reserved_tokens":saved,"usage":{"total":total},"ok":false,"superseded":true}),false).unwrap();
    }
    let compared = group.summary();
    assert_eq!(compared["peak_tokens"], 43);
    assert_eq!(compared["above_reserve"], 2);
    assert_eq!(compared["comparable"], 4);
    assert_eq!(compared["excess_tokens"], 29);
    assert_eq!(compared["largest_excess"], 16);
}
