//! Loopback-only status checks. Never export quote rows, settings values or keys.
use super::*;
use std::fs::TryLockError;
use std::path::Path;

pub fn busy(path: &str) -> Result<bool> {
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
fn recognized(feed: &V) -> bool {
    feed["status"].is_string()
        && feed["due"].as_i64().is_some()
        && feed["build"].as_str().is_some_and(|s| {
            s == "unverified" || (s.len() == 12 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        })
        && feed["flows"].is_array()
        && feed["notes"].is_object()
        && feed["study"].is_object()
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
    if !busy("state/writer.lock")? {
        return Err("服务已退出，请重试".into());
    }
    if let Some(capture) = view["captured"].as_str() {
        let snapshot = desk::payload()?;
        if snapshot["captured"] != capture {
            return Err(
                "本机服务与当前目录的快照时间不同，请检查是否在更新或打开了其他项目".into(),
            );
        }
    }
    println!("复用已有 Fins 服务  http://{}/", live::HOST);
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
    let writer = busy("state/writer.lock")?;
    let sampler = busy("state/soak.lock")?;
    let owner = busy("state/session.pid")?;
    let settings = if config().is_ok() {
        "可读取"
    } else {
        "缺失或无效"
    };
    let has_file = Path::new(".env").is_file();
    println!("FINS  /  本机诊断   客户端 {}", env!("FINS_BUILD"));
    println!(
        "配置 {settings}   .env {}（不检查内容或钥匙串）",
        if has_file { "存在" } else { "未发现" }
    );
    let state = |on| if on { "运行中" } else { "未运行" };
    println!(
        "托管 {}   采集 {}   采样 {}",
        state(owner),
        state(writer),
        state(sampler)
    );
    if !writer {
        println!(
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
    let matches = desk::payload().is_ok_and(|local| local["captured"] == view["captured"]);
    let fresh = next + Duration::minutes(2) > now();
    let status = match view["status"].as_str() {
        Some("已同步") => "已同步",
        Some(s) if s.starts_with("启动中") => "启动中",
        _ => "数据降级或采集失败",
    };
    println!(
        "服务 {agent}   {status}   快照匹配 {}   下轮 {}",
        if matches { "是" } else { "否" },
        next.format("%m-%d %H:%M:%S")
    );
    if let Some(at) = capture {
        println!("最近采集 {}", at.format("%Y-%m-%d %H:%M:%S %:z"))
    }
    if agent != env!("FINS_BUILD") {
        println!("客户端与服务版本不同。固定版本验收期间无需替换服务。")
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
