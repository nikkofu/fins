//! Diagnose routing and existing receipts without launching any provider.
use super::*;
use std::{
    collections::BTreeSet,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::Path,
};

// Count distinct executables without resolving identities into a report.
// Hard links, symlink aliases and repeated PATH entries identify one file.
fn installations(route: &Route) -> usize {
    let identity = |path: &Path| {
        path.metadata()
            .ok()
            .filter(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            .map(|m| (m.dev(), m.ino()))
    };
    if let Some(s) = &route.cli {
        return usize::from(identity(Path::new(s)).is_some());
    }
    let Some(path) = env::var_os("PATH") else {
        return 0;
    };
    env::split_paths(&path)
        .filter(|p| p.is_absolute())
        .filter_map(|p| identity(&p.join(&route.provider)))
        .collect::<BTreeSet<_>>()
        .len()
}

// Shared by the read-only projection and the automatic launch check.
pub(super) fn denied(s: &Settings, r: &Route, state: &V) -> Option<&'static str> {
    let n = |name: &str| state[name].as_u64().unwrap_or_default();
    let calls = n("calls");
    if calls >= s.daily_calls {
        return Some(if s.daily_calls == 0 {
            "自动调用已关闭"
        } else {
            "当日调用次数已用完"
        });
    }
    let price = s.cost_per_call.get(&r.provider).copied().unwrap_or(0);
    if let Some(limit) = s.daily_cost_units {
        if n("priced") < calls {
            return Some("当日存在未计价调用");
        }
        if n("cost").checked_add(price).is_none_or(|cost| cost > limit) {
            return Some("费用单位余额不足");
        }
    }
    if let Some(limit) = s.daily_tokens {
        if n("tokens") >= limit {
            return Some("已报 Token 达到上限");
        }
        if n("tokens")
            .checked_add(n("reserved"))
            .and_then(|v| v.checked_add(s.reservation(r)))
            .is_none_or(|v| v > limit)
        {
            return Some("剩余额度不足以预留下次调用");
        }
    }
    None
}

pub(super) fn failure_pause(role: &str, r: &Route, state: &V, t: Time) -> Option<String> {
    let policy = r.failure_cooldown?;
    let mut failures = 0;
    let mut deadline = None;
    for entry in rows(&state["history"]).iter().rev() {
        let result = &entry["result"];
        if entry["role"] != role
            || result["provider"] != r.provider
            || result["model"] != r.model
            || result["thinking"] != r.thinking
        {
            continue;
        }
        if result["ok"] != false {
            break;
        }
        let at = DateTime::from_timestamp(result["at"].as_i64()?, 0)?.with_timezone(t.offset());
        if date(at) != date(t) {
            break;
        }
        deadline.get_or_insert(at.checked_add_signed(Duration::seconds(policy.seconds))?);
        failures += 1;
    }
    let until = deadline?;
    if failures < policy.after || t >= until {
        return None;
    }
    let end = if date(until) != date(t) {
        "次日 00:00:00".into()
    } else {
        until.format("%H:%M:%S").to_string()
    };
    Some(format!(
        "同路由连续失败 {failures} 次 · 暂停至 {end}，不占用新额度"
    ))
}

pub(crate) fn activity(a: &V) -> Option<String> {
    let items = a["items"].as_array()?;
    let enabled = items
        .iter()
        .filter(|row| matches!(row["provider"].as_str(), Some("codex" | "agy" | "opencode")))
        .count();
    if enabled == 0 {
        return Some("模型角色未启用 · 使用本地规则".into());
    }
    let (calls, budget) = (a["calls"].as_u64()?, a["budget"].as_u64()?);
    let count = |matcher: fn(&str) -> bool| {
        items
            .iter()
            .filter(|row| row["status"].as_str().is_some_and(matcher))
            .count()
    };
    let blocked = count(|s| s == "预算已用完");
    let cooling = count(|s| matches!(s, "冷却中" | "新事件等待冷却" | "连续失败冷却"));
    let why = if budget == 0 {
        "已关闭自动调用".to_owned()
    } else if calls >= budget {
        "日次数已用完 · 上海时间次日重置".to_owned()
    } else if blocked > 0 {
        format!("{blocked} 项预算受限")
    } else if cooling > 0 {
        format!("{cooling} 项冷却中")
    } else if a["chief"]["priority"] == 0 {
        "价格任务等待交易时段或完整数据".into()
    } else {
        "按角色条件调度".to_owned()
    };
    Some(format!(
        "启用 {enabled} 个模型角色   已用 {calls}/{budget} 次   {why}"
    ))
}

pub(crate) fn doctor() -> Result<()> {
    let c = config().map_err(|_| "fins.toml 缺失或配置无效")?;
    let s =
        settings(c.auto_review).map_err(|_| "agents.toml 配置无效，请检查提供方、参数与预算")?;
    let t = now();
    let day = date(t);
    let state = audit::load_ledger(&day)?.unwrap_or_else(|| json!({"calls":0,"cache":{}}));
    audit::admission(&day, &state, s.daily_tokens.is_some())?;
    let calls = state["calls"].as_u64().ok_or("账本计数缺失")?;
    outln!("FINS  /  模型诊断   上海日期 {day}   只读 · 不启动模型");
    outln!(
        "日次数 {calls}/{}   剩余 {}   预留中 {} Token   并发上限 {}",
        s.daily_calls,
        s.daily_calls.saturating_sub(calls),
        state["reserved"].as_u64().unwrap_or_default(),
        s.max_parallel
    );
    let mut enabled = 0;
    for (name, r) in s.agents.iter().filter(|(_, v)| v.enabled) {
        enabled += 1;
        let candidates = installations(r);
        let recent = rows(&state["history"])
            .iter()
            .rev()
            .filter(|v| v["role"] == *name)
            .map(|v| &v["result"])
            .find(|v| {
                v["provider"] == r.provider && v["model"] == r.model && v["thinking"] == r.thinking
            });
        let last = match recent {
            Some(v) if v["superseded"] == true => "已失效",
            Some(v) if v["ok"] == true => "已完成",
            Some(v) => v["failure"]
                .as_str()
                .and_then(provider::describe)
                .unwrap_or("未分类失败"),
            None => "当日无匹配调用",
        };
        let pause = failure_pause(name, r, &state, t);
        let before = denied(&s, r, &state)
            .or(pause.as_deref())
            .unwrap_or_else(|| {
                if cached(&state["cache"][name], r, t.timestamp()) {
                    "冷却中"
                } else {
                    "需核对事件、证据和审批"
                }
            });
        outln!(
            "{name} / {}   {}   最近 {last}   {before}",
            r.provider,
            if candidates > 0 {
                "已找到可执行文件"
            } else {
                "未找到可执行文件"
            }
        );
        if r.cli.is_some() {
            outln!("  路径来源  角色指定的绝对路径");
        } else if candidates > 1 {
            outln!("  路径来源  PATH 中有 {candidates} 个不同安装，后台可能选用不同版本");
        } else {
            outln!("  路径来源  PATH");
        }
        if recent.is_some_and(|v| v["ok"] == false && v["failure"] == "auth") {
            outln!("  该次请求认证失败。请分别核对登录方式、CLI 来源和后台环境。");
        }
        outln!(
            "  TTL {} 秒   超时 {} 秒   提供方并发上限 {}   单次预留 {} Token",
            r.ttl,
            r.timeout,
            s.limits[&r.provider],
            s.reservation(r)
        );
    }
    if enabled == 0 {
        outln!("未启用自动模型，仅使用本地研究规则。");
    }
    outln!(
        "依据磁盘配置和当日账本。文件存在不代表授权与网络正常，正在运行的服务可能仍使用旧配置。"
    );
    Ok(())
}

#[test]
fn budget_reasons_are_specific() {
    let mut s: Settings = toml::from_str(include_str!("../../agents.example.toml")).unwrap();
    let r = s.agents["market"].clone();
    let mut state = json!({"calls":1,"tokens":5,"reserved":20});
    assert!(denied(&s, &r, &state).is_none());
    s.daily_tokens = Some(5);
    assert_eq!(denied(&s, &r, &state), Some("已报 Token 达到上限"));
    s.daily_tokens = Some(45);
    s.reserve_tokens = 21;
    assert_eq!(denied(&s, &r, &state), Some("剩余额度不足以预留下次调用"));
    s.daily_cost_units = Some(2);
    assert_eq!(denied(&s, &r, &state), Some("当日存在未计价调用"));
    state["priced"] = json!(1);
    state["cost"] = json!(2);
    s.cost_per_call.insert("codex".into(), 1);
    assert_eq!(denied(&s, &r, &state), Some("费用单位余额不足"));
    s.daily_calls = 1;
    assert_eq!(denied(&s, &r, &state), Some("当日调用次数已用完"));
}

#[test]
fn failures_are_separated_by_day_role_and_route() {
    let mut s: Settings = toml::from_str(include_str!("../../agents.example.toml")).unwrap();
    let t: Time = "2026-12-25T10:00:00+08:00".parse().unwrap();
    let mut route = s.agents["market"].clone();
    let case = |role: &str, provider: &str, ok: bool| {
        json!({"role":role,"result":{
        "at":t.timestamp()-1,"ok":ok,"provider":provider,"model":"","thinking":"low"}})
    };
    let mut ledger = json!({"history":[case("market","codex",false),case("sentiment","codex",true),
        case("market","agy",true),case("market","codex",false)]});
    assert!(failure_pause("market", &route, &ledger, t).is_none());
    route.failure_cooldown = Some(FailureCooldown {
        after: 2,
        seconds: 7200,
    });
    assert!(failure_pause("market", &route, &ledger, t).is_some());
    assert!(failure_pause("market", &route, &ledger, t + Duration::seconds(7199)).is_none());
    assert!(failure_pause("market", &route, &ledger, t + Duration::days(1)).is_none());
    assert!(failure_pause("heat", &route, &ledger, t).is_none());
    route.model = "new".into();
    assert!(failure_pause("market", &route, &ledger, t).is_none());
    route.model.clear();
    ledger["history"][1] = case("market", "codex", true);
    assert!(failure_pause("market", &route, &ledger, t).is_none());
    for (after, seconds) in [(0, 7200), (2, 1), (501, 7200), (2, 86401)] {
        s.agents.get_mut("market").unwrap().failure_cooldown =
            Some(FailureCooldown { after, seconds });
        assert!(validate(&s).is_err());
    }
}
