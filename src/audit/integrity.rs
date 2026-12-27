// Daily admission must agree with the per-call journal written before each
// launch. Cache entries are projections and never count as additional calls.
use super::*;
use std::collections::BTreeSet;

fn receipt_ok(u: &V) -> bool {
    let (Some(input), Some(output), Some(total)) = (
        u["input"].as_u64(),
        u["output"].as_u64(),
        u["total"].as_u64(),
    ) else {
        return false;
    };
    input.checked_add(output).is_some_and(|n| n <= total)
        && (u["cached"].is_null() || u["cached"].is_u64())
}

pub(super) fn inspect(day: &str, state: &V, sum: &Group, unassigned: u64, matched: bool) -> V {
    let mut issues = BTreeSet::new();
    let mut numbers = BTreeSet::new();
    let calls = state["calls"].as_u64().unwrap();
    let zone = now().timezone();
    let mut reserved = 0_u64;
    let mut legacy = 0;
    let mut unreserved = 0;
    let mut cache = BTreeMap::new();
    let mut check = |role: &str, row: &V, pending: Option<&str>| {
        if role.is_empty() || !row.is_object() {
            issues.insert("record");
            return;
        }
        let id = pending.or_else(|| row["call_id"].as_str());
        if id.is_none()
            && row.get("call_id").is_none()
            && row.get("started").is_none()
            && row.get("reserved_tokens").is_none()
        {
            legacy += 1;
            return;
        }
        if !id.is_some_and(|s| {
            s.parse::<u64>()
                .is_ok_and(|n| (1..=calls).contains(&n) && s == n.to_string() && numbers.insert(n))
        }) || (pending.is_some() && row.get("call_id").is_some())
        {
            issues.insert("identifier");
        }
        let start = row["started"].as_i64();
        if start
            .and_then(|s| DateTime::from_timestamp(s, 0))
            .is_none_or(|v| date(v.with_timezone(&zone)) != day)
            || pending.is_none()
                && row["at"]
                    .as_i64()
                    .is_none_or(|v| start.is_none_or(|s| v < s))
        {
            issues.insert("time");
        }
        if !row["provider"].is_string()
            || !row["model"].is_string()
            || (pending.is_none() && !row["ok"].is_boolean())
        {
            issues.insert("record");
        }
        if row.get("cost_units").is_none()
            || (!row["cost_units"].is_null() && row["cost_units"].as_u64().is_none_or(|v| v == 0))
        {
            issues.insert("cost");
        }
        if !row["usage"].is_null() && (pending.is_some() || !receipt_ok(&row["usage"])) {
            issues.insert("receipt");
        }
        if let Some(n) = row["reserved_tokens"].as_u64() {
            if row["usage"].is_null() {
                if n == 0 {
                    unreserved += 1;
                }
                if let Some(v) = reserved.checked_add(n) {
                    reserved = v;
                } else {
                    issues.insert("reservation");
                }
            }
        } else {
            issues.insert("reservation");
        }
    };
    for entry in rows(&state["history"]) {
        let role = entry["role"].as_str().unwrap_or_default();
        let r = &entry["result"];
        check(role, r, None);
        if r["superseded"] != true && r["call_id"].is_string() {
            cache.insert(role, r);
        }
    }
    for (id, r) in state["pending"].as_object().into_iter().flatten() {
        check(r["role"].as_str().unwrap_or_default(), r, Some(id));
    }
    let partial = legacy > 0 || unassigned > 0 || (calls > 0 && !state["history"].is_array());
    for (role, latest) in state["cache"].as_object().into_iter().flatten() {
        if (!partial || latest.get("call_id").is_some() || cache.contains_key(role.as_str()))
            && cache.get(role.as_str()).copied() != Some(latest)
        {
            issues.insert("cache");
        }
    }
    if cache.iter().any(|(role, r)| state["cache"][*role] != **r) {
        issues.insert("cache");
    }
    if !matched {
        issues.insert("tokens");
    }
    let recorded = state["reserved"].as_u64();
    if (!partial && calls > 0 && recorded.is_none())
        || recorded.is_some_and(|n| n < reserved || (!partial && n != reserved))
    {
        issues.insert("reservation");
    }
    let priced = state["priced"].as_u64().unwrap_or(0);
    let cost = state["cost"].as_u64().unwrap_or(0);
    if priced < sum.priced
        || cost < sum.cost
        || (!partial && (priced != sum.priced || cost != sum.cost))
    {
        issues.insert("cost");
    }
    json!({"state":if !issues.is_empty(){"conflict"}else if partial{"partial"}else{"matched"},
      "problems":issues,"legacy_records":legacy,"unreserved_unknown":unreserved,
      "verified_reservation":(!partial && !issues.contains("reservation")).then_some(reserved)})
}

#[cfg(test)]
mod tests {
    use super::*;
    const DAY: &str = "20261225";
    fn sample() -> V {
        let t: Time = "2026-12-25T23:59:59+08:00".parse().unwrap();
        let start = t.timestamp();
        let done = json!({"call_id":"1","provider":"codex","model":"","usage":{"input":3,"output":2,"total":5},
          "ok":true,"started":start,"at":start+10,"reserved_tokens":9,"cost_units":null,"answer":"PRIVATE"});
        let late = json!({"call_id":"3","provider":"agy","model":"","started":start,"at":start,"ok":false,
                        "superseded":true,"reserved_tokens":7,"cost_units":5});
        json!({"calls":3,"known":1,"tokens":5,"priced":2,"cost":9,"reserved":16,
          "cache":{"market":done},
          "history":[{"role":"market","result":late},{"role":"market","result":done}],
          "pending":{"2":{"role":"risk","provider":"agy","model":"","started":start,"reserved_tokens":9,"cost_units":4}}})
    }
    #[test]
    fn independent_totals_preserve_late_and_inflight_reservations() {
        let state = sample();
        let report = summarize(DAY, &state).unwrap();
        assert_eq!(report["integrity"]["state"], "matched");
        assert_eq!(report["integrity"]["verified_reservation"], 16);
        assert_eq!(report["unknown_receipts"], 2);
        assert_eq!(report["details"]["unfinished"], 1);
        assert!(!report.to_string().contains("PRIVATE"));
        assert!(admission(DAY, &state, true).is_ok());
        assert!(admission("20261226", &state, true).is_err());
        assert!(admission(DAY, &json!({"calls":0,"cache":{}}), true).is_ok());
    }

    #[test]
    fn new_limit_cannot_ignore_an_earlier_unreserved_call() {
        let mut s = sample();
        s["pending"]["2"]["reserved_tokens"] = json!(0);
        s["reserved"] = json!(7);
        assert!(admission(DAY, &s, false).is_ok());
        assert!(admission(DAY, &s, true).is_err());
    }

    #[test]
    fn changed_or_duplicate_calls_are_never_admitted() {
        for (pointer, value, reason) in [
            ("/tokens", json!(0), "tokens"),
            ("/known", json!(0), "tokens"),
            ("/priced", json!(1), "cost"),
            ("/cost", json!(0), "cost"),
            ("/reserved", json!(7), "reservation"),
            (
                "/history/0/result/reserved_tokens",
                json!(-1),
                "reservation",
            ),
            ("/history/0/result/call_id", json!("2"), "identifier"),
            ("/history/0/result/call_id", json!("03"), "identifier"),
            ("/history/0/result/call_id", json!("4"), "identifier"),
            ("/history/0/result/at", json!(1), "time"),
            ("/history/1/result/usage/output", json!(99), "receipt"),
            ("/cache/market/answer", json!("stale"), "cache"),
            ("/pending/2/cost_units", json!("4"), "cost"),
            ("/pending/2/reserved_tokens", json!(u64::MAX), "reservation"),
        ] {
            let mut state = sample();
            *state.pointer_mut(pointer).unwrap() = value;
            assert!(admission(DAY, &state, true).is_err(), "{pointer}");
            let report = summarize(DAY, &state).unwrap();
            assert_eq!(report["integrity"]["state"], "conflict");
            assert!(
                rows(&report["integrity"]["problems"]).contains(&json!(reason)),
                "{pointer}"
            );
        }
    }

    #[test]
    fn missing_legacy_details_remain_readable() {
        for state in [
            json!({"calls":1,"cache":{"market":{"ok":false}}}),
            json!({"calls":1,"history":[{"role":"market","result":{"ok":false}}]}),
            json!({"calls":2,"reserved":20,"history":[]}),
        ] {
            let r = summarize(DAY, &state).unwrap();
            assert_eq!(r["integrity"]["state"], "partial");
            assert!(r["integrity"]["verified_reservation"].is_null());
            assert!(admission(DAY, &state, true).is_err());
        }
    }
}
