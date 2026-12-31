//! Loopback-only status checks. Never export quote rows, settings values or keys.
use super::*;
use std::fs::TryLockError;
use std::path::Path;

pub fn busy(path: &str) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(m) if !m.is_file() => return Ok(false),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
        _ => (),
    }
    let f = match fs::File::open(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        other => other?,
    };
    match f.try_lock() {
        Ok(()) => Ok(false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(e)) => Err(e.into()),
    }
}
pub(crate) fn recognized(feed: &V) -> bool {
    feed["status"].is_string()
        && feed["due"].as_i64().is_some()
        && feed["build"].as_str().is_some_and(|s| {
            s == "unverified" || (s.len() == 12 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        })
        && feed["flows"].is_array()
        && feed["notes"].is_object()
        && feed["study"].is_object()
}
fn same_snapshot(data: &V, saved: &V) -> bool {
    data["captured"].is_string()
        && data["captured"] == saved["captured"]
        && data["plan"].is_object()
        && data["plan"] == saved["plan"]
        && data["quotes"]["item"].is_array()
        && data["quotes"] == saved["inputs"]["quotes"]
}

pub(crate) fn matches_local(data: &V) -> bool {
    let Some(at) = data["captured"]
        .as_str()
        .and_then(|s| s.parse::<Time>().ok())
    else {
        return false;
    };
    let day = date(at.with_timezone(now().offset()));
    if data["plan"]["day"] != day || !busy("state/writer.lock").unwrap_or(false) {
        return false;
    }
    let path = format!("state/{day}.json");
    provider::read_limited(Path::new(&path), 4_194_304)
        .ok()
        .and_then(|s| serde_json::from_str::<V>(&s).ok())
        .is_some_and(|v| same_snapshot(data, &v))
}
fn fetch() -> Result<V> {
    let mut tag = String::new();
    let data = tui::feed_at(&mut tag, live::HOST.parse()?)?.ok_or("没有可用的服务清单")?;
    if tag.is_empty() || !recognized(&data) {
        return Err("端口未返回 Fins 研究台数据".into());
    }
    Ok(data)
}
pub fn attach() -> Result<()> {
    if !busy("state/writer.lock")? {
        // Used only by the launcher to distinguish a cold start from a broken service.
        std::process::exit(75)
    }
    let view =
        fetch().map_err(|_| "已有采集进程，但研究台不可用。请运行 ./start.sh doctor 检查")?;
    if !matches_local(&view) {
        return Err("服务与本目录的快照不一致，请检查是否在更新或打开了其他项目".into());
    }
    outln!("复用已有 Fins 服务  http://{}/", live::HOST);
    if env::var_os("FINS_HEADLESS").is_none()
        && !Command::new("/usr/bin/open")
            .env_remove("FUYAO_API_KEY")
            .arg(format!("http://{}/", live::HOST))
            .status()?
            .success()
    {
        return Err("浏览器未能打开，请使用上方地址".into());
    }
    Ok(())
}
pub fn doctor() -> Result<()> {
    let args = env::args().skip(2).collect::<Vec<_>>();
    if args == ["--models"] {
        return agents::health::doctor();
    }
    if !args.is_empty() {
        return Err("doctor [--models]".into());
    }
    let writer = busy("state/writer.lock")?;
    let sampler = busy("state/soak.lock")?;
    let owner = busy("state/session.pid")?;
    let settings = if config().is_ok() {
        "可读取"
    } else {
        "缺失或无效"
    };
    let has_file = Path::new(".env").is_file();
    outln!("FINS  /  本机诊断   客户端 {}", env!("FINS_BUILD"));
    outln!(
        "配置 {settings}   .env {}（不检查内容或钥匙串）",
        if has_file { "存在" } else { "未发现" }
    );
    let state = |on| if on { "运行中" } else { "未运行" };
    outln!(
        "托管 {}   采集 {}   采样 {}",
        state(owner),
        state(writer),
        state(sampler)
    );
    if !writer {
        outln!(
            "未检测到本目录采集锁。启动研究台请执行 ./start.sh，离线查看请执行 ./start.sh tui --offline"
        );
        return Ok(());
    }
    let view = fetch()
        .map_err(|_| "本目录有写入者，但研究台未就绪。请检查是否使用 run 或 once，或稍后重试")?;
    let agent = view["build"].as_str().unwrap_or_default();
    let next = stamp(&view["due"]).ok_or("调度时间无效")?;
    let capture = view["captured"]
        .as_str()
        .and_then(|x| x.parse::<Time>().ok());
    let matches = matches_local(&view);
    let fresh = next + Duration::minutes(2) > now();
    let status = match view["status"].as_str() {
        Some("已同步") => "已同步",
        Some(s) if s.starts_with("启动中") => "启动中",
        _ => "数据降级或采集失败",
    };
    outln!(
        "服务 {agent}   {status}   快照匹配 {}   下轮 {}",
        if matches { "是" } else { "否" },
        next.format("%m-%d %H:%M:%S")
    );
    if let Some(at) = capture {
        outln!("最近采集 {}", at.format("%Y-%m-%d %H:%M:%S %:z"))
    }
    if agent != env!("FINS_BUILD") {
        outln!("客户端与服务版本不同。固定版本验收期间无需替换服务。")
    }
    if !matches || !fresh {
        return Err("请检查当前目录、服务截止时间和 state/session.log".into());
    }
    Ok(())
}

#[test]
fn valid_shape() {
    assert!(!recognized(&json!({"status":"ok","due":1})));
    let mut f =
        json!({"status":"ok","due":1,"build":"ab123456abcd","study":{},"flows":[],"notes":{}});
    assert!(recognized(&f));
    f["build"] = json!("\x1b[31m");
    assert!(!recognized(&f));
}

fn service_status(feed: &V, t: Time) -> Vec<String> {
    let Some(due) = stamp(&feed["due"]) else {
        return vec!["服务未提供下一轮时间，请运行 ./start.sh doctor".into()];
    };
    let captured = feed["captured"]
        .as_str()
        .and_then(|s| s.parse::<Time>().ok())
        .map(|v| v.with_timezone(t.offset()));
    let healthy = feed["status"] == "已同步";
    let overdue = due + Duration::minutes(2) < t;
    let phase = feed["plan"]["phase"]
        .as_str()
        .filter(|p| {
            [
                "上午盘",
                "下午盘",
                "盘前",
                "收盘核验",
                "盘后",
                "休市",
                "夜间",
                "午休",
            ]
            .contains(p)
        })
        .unwrap_or("时段未知");
    let mode = if overdue {
        "采集超期，请检查服务"
    } else if !healthy {
        // Only use locally defined labels. A failed request can include an
        // arbitrary error message, which must not appear in a status report.
        match feed["status"].as_str() {
            Some("盘前等待有效报价 · 保留资讯") => "盘前等待有效报价，已保留资讯",
            Some("日历未确认 · 暂停价格推理") => "日历未确认，暂停价格推理",
            Some("日线更新失败 · 使用缓存") => "日线更新失败，沿用缓存",
            Some("资讯或热榜缺失 · 数据不完整") => "资讯或热榜缺失",
            Some("市场统计失败 · 保留缓存") => "市场统计失败，沿用缓存",
            Some(s) if s.starts_with("采集失败 · 没有有效行情 ·") => {
                "本轮没有有效行情，仅显示缓存"
            }
            Some(s) if s.starts_with("采集失败 · 日额度耗尽 ·") => {
                "日额度耗尽，仅显示缓存"
            }
            Some(s) if s.starts_with("采集失败 · 行情来源限流") => {
                "来源限流，仅显示缓存"
            }
            Some(s) if s.starts_with("采集失败 · 行情密钥缺失或无效") => {
                "行情认证失败，仅显示缓存"
            }
            Some(s) if s.starts_with("采集失败") => "本轮采集失败，仅显示缓存",
            Some(s) if s.starts_with("启动中") => "正在核验缓存",
            _ => "数据降级或启动中",
        }
    } else if t >= due {
        "已到采集时间，等待本轮结果"
    } else {
        "已同步"
    };
    let mut lines = vec![
        format!("服务   {mode} · 快照时段 {phase}"),
        format!(
            "行情   最近采集 {}    下轮预计 {}",
            captured
                .map(|at| at.format("%m-%d %H:%M:%S").to_string())
                .unwrap_or("未知".into()),
            due.format("%m-%d %H:%M:%S")
        ),
    ];
    let a = &feed["agents"];
    if !overdue
        && t < due
        && !a["error"].is_string()
        && a["captured"] == feed["captured"]
        && captured.is_some()
        && let Some(running) = a["running"].as_u64()
        && let Some(items) = a["items"].as_array()
    {
        let queued = items.iter().filter(|row| row["status"] == "排队").count();
        lines.push(format!(
            "研究   {} 个角色   模型运行 {running}   排队 {queued}",
            items.len()
        ));
        if let Some(usage) = agents::health::activity(a) {
            lines.push(format!("预算   {usage}"));
        }
    } else {
        lines.push("研究   暂无可核对的本轮模型状态".into());
    }
    lines
}

/// A single noninteractive read. Never start or stop services from this path.
pub fn status() -> Result<()> {
    if env::args().len() != 2 {
        return Err("用法：./start.sh status".into());
    }
    let t = now();
    let writer = busy("state/writer.lock")?;
    let sampler = busy("state/soak.lock")?;
    outln!(
        "FINS  /  后台状态   上海时间 {}",
        t.format("%m-%d %H:%M:%S")
    );
    let mut build = None;
    if !writer {
        outln!("服务   本目录未检测到采集进程");
    } else if let Ok(view) = fetch() {
        if matches_local(&view) {
            for line in service_status(&view, t) {
                outln!("{line}");
            }
            build = Some(clean(&view["build"]));
        } else {
            outln!("服务   正在启动或本机快照不匹配，请运行 ./start.sh doctor");
        }
    } else {
        outln!("服务   采集锁已占用，研究台未响应，请运行 ./start.sh doctor");
    }
    let state = if sampler { "运行中" } else { "未运行" };
    outln!("采样   {state}");
    let details = tui::active_window(build.as_deref());
    for line in details.iter().take(6) {
        outln!("       {line}");
    }
    if details.len() > 1 {
        outln!("详情   ./start.sh tui health    整窗核对   ./start.sh acceptance");
    }
    Ok(())
}

#[test]
fn status_separates_idle_closed_and_stale() {
    let t = now();
    let mut v = json!({"due":(t+Duration::minutes(20)).timestamp_millis(),
        "captured":t.to_rfc3339(),"status":"已同步","plan":{"phase":"休市"},
        "agents":{"captured":t.to_rfc3339(),"items":[{"status":"排队","note":"PRIVATE"}],"running":0}});
    let result = service_status(&v, t).join(" ");
    assert!(result.contains("休市") && result.contains("模型运行 0") && result.contains("排队 1"));
    assert!(!result.contains("PRIVATE"));
    let expired = service_status(&v, t + Duration::minutes(23)).join(" ");
    assert!(expired.contains("采集超期") && !expired.contains("模型运行"));
    v["agents"]["captured"] = json!("previous");
    assert!(service_status(&v, t).join(" ").contains("暂无可核对"));
    v["status"] = json!("日历未确认 · 暂停价格推理");
    assert!(service_status(&v, t).join(" ").contains("日历未确认"));
    v["status"] = json!("采集失败 · PRIVATE");
    let failed = service_status(&v, t).join(" ");
    assert!(failed.contains("仅显示缓存") && !failed.contains("PRIVATE"));
    v["status"] = json!("采集失败 · 没有有效行情 · 仅显示缓存");
    let empty = service_status(&v, t).join(" ");
    assert!(empty.contains("没有有效行情") && empty.contains("快照时段 休市"));
}

#[test]
fn same_timestamp_does_not_prove_workspace_ownership() {
    let local = json!({"captured":"now","inputs":{"quotes":{"item":[{"price":10}]}},"plan":{"day":"20261227"}});
    let mut view =
        json!({"captured":"now","quotes":local["inputs"]["quotes"],"plan":local["plan"]});
    assert!(same_snapshot(&view, &local));
    view["plan"]["day"] = json!("20261228");
    assert!(!same_snapshot(&view, &local));
    view["plan"] = local["plan"].clone();
    view["quotes"]["item"][0]["price"] = json!(11);
    assert!(!same_snapshot(&view, &local));
    assert!(!same_snapshot(&V::Null, &V::Null));
}
