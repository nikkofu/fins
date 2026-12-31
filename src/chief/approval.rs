// Only the CLI may create a decision. A refreshed publication can extend the
// viewing window, but it must describe the same research and screening inputs.
use super::*;

fn scope(d: &V, routes: &V, t: Time) -> Result<V> {
    let captured = d["captured"]
        .as_str()
        .ok_or("缺少采集时间")?
        .parse::<Time>()?
        .with_timezone(&t.timezone());
    let deadline = stamp(&d["due"]).ok_or("缺少有效期")?;
    if date(captured) != date(t) || captured > t || t >= deadline {
        return Err("采集证据已过期".into());
    }
    let c = config()?;
    let saved: V = serde_json::from_str(&fs::read_to_string(format!("state/{}.json", date(t)))?)?;
    let (_, p) = analyze(&c, &saved["inputs"], captured)?;
    if saved["captured"] != d["captured"]
        || saved["inputs"]["quotes"] != d["quotes"]
        || saved["plan"] != p
        || d["plan"] != p
        || d["goal"] != c.goal
        || p["day"] != date(t)
        || p["confirmed"] != true
        || p["open"] != true
        || rows(&p["plans"]).is_empty()
        || rows(&d["quotes"]["item"]).len() != c.symbols.len()
        || !d["validation"]["error"].is_null()
        || d["validation"] != validation(&c)
        || routes != &agents::current_routes(c.auto_review)?
    {
        return Err("采集证据与当前配置不一致".into());
    }
    Ok(
        json!({"schema":1,"day":p["day"],"next":p["next"],"rules":p["rules"],
        "screens":p["screens"],"breadth":p["breadth"],"routes":routes,"validation":d["validation"]}),
    )
}

pub(super) fn bind(event: &mut V, d: &V, routes: &V, t: Time) {
    if rows(&d["plan"]["plans"]).is_empty() {
        return;
    }
    event["due"] = d["due"].clone();
    if event["approval"] == true
        && let Ok(value) = scope(d, routes, t)
    {
        event["scope"] = value;
        return;
    }
    event["event"] = json!("候选证据待核验");
    event["blocked"] = json!("计划已过期、证据不完整或配置已变化，暂停风险与策略推理");
    event["priority"] = json!(0);
    event["roles"] = json!([]);
    event["approval"] = json!(false);
}

pub(super) fn change(old: &V, new: &V) -> Option<&'static str> {
    let a = &old["scope"];
    let b = &new["scope"];
    if old["event"] != new["event"] || old["approval"] != new["approval"] {
        Some("研究事件已变化")
    } else if old["goal"] != new["goal"] {
        Some("研究目标已变化")
    } else if a["schema"] != b["schema"] {
        Some("旧事件缺少当前审批依据")
    } else if a["day"] != b["day"] || a["next"] != b["next"] {
        Some("交易日或目标日已变化")
    } else if a["rules"] != b["rules"] {
        Some("自选或筛选阈值已变化")
    } else if a["validation"] != b["validation"] {
        Some("留出实验已变化")
    } else if a["routes"] != b["routes"] {
        Some("风险或策略模型配置已变化")
    } else if old["plans"] != new["plans"] || a != b {
        Some("候选或筛选证据已变化")
    } else if old["counter"] != new["counter"]
        || (b.is_object() && old["context"] != new["context"])
    {
        Some("反证或市场背景已变化")
    } else {
        None
    }
}

pub(super) fn valid_id(id: &str, t: Time) -> bool {
    id.split_once('-').is_some_and(|(day, number)| {
        day == date(t) && number.len() == 13 && number.bytes().all(|b| b.is_ascii_digit())
    })
}

pub(crate) fn decide(v: &V, id: &str, choice: &str, t: Time) -> Result<()> {
    if v["approval"] != true
        || v["id"] != id
        || !valid_id(id, t)
        || !matches!(choice, "approve" | "reject")
        || v["scope"]["schema"] != 1
    {
        return Err("仅可确认今日具备完整审批依据的当前候选研究事件".into());
    }
    // Rebuild from the independently saved collection and current local settings.
    let c = config()?;
    let mut d = desk::payload()?;
    d["validation"] = validation(&c);
    d["goal"] = json!(c.goal);
    d["breadth"] = breadth::cached();
    d["due"] = v["due"].clone();
    let mut rebuilt = plan(&d, t, &V::Null);
    bind(&mut rebuilt, &d, &agents::current_routes(c.auto_review)?, t);
    if rebuilt["approval"] != true
        || rebuilt["at"] != v["at"]
        || change(v, &rebuilt).is_some()
        || serde_json::from_str::<V>(&fs::read_to_string("state/chief.json")?)? != *v
    {
        return Err("候选过期或依据已变化，请等待重新采集后再核验".into());
    }
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(format!("state/{id}-decision"))?;
    f.write_all(choice.as_bytes())?;
    f.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_restart_approval_without_clock_churn() {
        let template = json!({
           "approval":true, "at":10,"due":11, "goal":"假设", "event":"收盘候选",
           "scope":{"schema":1,"day":"20261225","next":"20261228",
               "rules":{"symbols":["A"],"min_gain":2},"routes":{"risk":{"model":"a"}},
               "validation":{"experiment":"1","slip":5,"fee":3}},
           "plans":[{"symbol":"A","trigger":10}],"context":"上涨 1","counter":"偏差"
        });
        let mut refreshed = template.clone();
        refreshed["at"] = json!(11);
        refreshed["due"] = json!(12);
        assert_eq!(change(&template, &refreshed), None);
        for pointer in [
            "/scope",
            "/scope/day",
            "/scope/next",
            "/scope/rules/symbols",
            "/scope/rules/min_gain",
            "/scope/validation/experiment",
            "/scope/validation/fee",
            "/scope/validation/slip",
            "/scope/routes/risk/model",
            "/context",
            "/counter",
            "/plans/0/trigger",
            "/goal",
            "/approval",
        ] {
            let mut changed = template.clone();
            *changed.pointer_mut(pointer).unwrap() = V::Null;
            assert!(change(&template, &changed).is_some(), "{pointer}");
        }
    }

    #[test]
    fn legacy_and_stale_cases_do_not_accept_decisions() {
        let t: Time = "2026-12-25T15:05:00+08:00".parse().unwrap();
        let id = format!("{}-{}", date(t), t.timestamp_millis());
        for bad in [
            "20261224-1798353859999",
            "20261225-1",
            "20261225-../../out",
            "",
        ] {
            assert!(!valid_id(bad, t));
        }
        let mut m = json!({"id":id,"approval":true});
        assert!(decide(&m, &id, "approve", t).is_err());
        m["scope"] = json!({"schema":1});
        assert!(decide(&m, &id, "approve", t + Duration::days(1)).is_err());
        assert!(decide(&m, &id, "trade", t).is_err());
        let d = json!({"plan":{"plans":[{}]},"due":t.timestamp_millis(),"captured":t.to_rfc3339()});
        bind(&mut m, &d, &V::Null, t);
        assert_eq!(m["priority"], 0);
        assert_eq!(m["approval"], false);
        assert!(m["blocked"].is_string());
    }
}
