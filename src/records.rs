use super::*;
pub(crate) mod requests;
use std::sync::atomic::{AtomicUsize, Ordering};
pub static REQUESTS: AtomicUsize = AtomicUsize::new(0);
static CLI_PEAK: AtomicUsize = AtomicUsize::new(0);
pub fn sample_cli(group: u32) {
    if let Ok(out) = Command::new("/bin/ps")
        .env_remove("FUYAO_API_KEY")
        .args(["-axo", "pgid=,rss="])
        .output()
    {
        let rss = String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|line| {
                let mut parts = line.split_whitespace();
                if parts.next()?.parse::<u32>().ok()? != group {
                    return None;
                }
                parts.next()?.parse::<usize>().ok()
            })
            .sum();
        CLI_PEAK.fetch_max(rss, Ordering::Relaxed);
    }
}
pub fn sample(
    start: std::time::Instant,
    ok: bool,
    degraded: bool,
    requests: usize,
    delay: u64,
) -> Result<()> {
    let rss = Command::new("/bin/ps")
        .env_remove("FUYAO_API_KEY")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .ok()
        .and_then(|x| String::from_utf8(x.stdout).ok()?.trim().parse::<u64>().ok());
    let peak = CLI_PEAK.swap(0, Ordering::Relaxed);
    let line = json!({"by_source":requests::take(),"build":env!("FINS_BUILD"),"next_delay_s":delay,"pid":std::process::id(),"degraded":degraded,"cli_peak_kib":(peak>0).then_some(peak),"history_bytes":fs::metadata("state/history.json").ok().map(|v|v.len()),"at":now().to_rfc3339(),"rss_kib":rss,"requests":REQUESTS.load(Ordering::Relaxed)-requests,"elapsed_ms":start.elapsed().as_millis(),"success":ok});
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(format!("state/{}-health.jsonl", date(now())))?;
    writeln!(f, "{line}")?;
    Ok(())
}
pub fn recent(role: Option<&str>) -> Result<Vec<V>> {
    let mut out = vec![];
    for n in 0..30 {
        let day = date(now() - Duration::days(n));
        let Some(data) = audit::load_ledger(&day)? else {
            continue;
        };
        for item in rows(&data["history"]).iter().rev() {
            if role.is_none_or(|id| item["role"] == id) {
                out.push(item.clone())
            }
            if out.len() == 20 {
                return Ok(out);
            }
        }
    }
    Ok(out)
}
fn visit_health(start: f64, end: f64, mut visit: impl FnMut(f64, V)) -> Result<()> {
    use std::io::BufRead;
    if !(0.0..=86400.0).contains(&(end - start)) {
        return Err("采集窗口时间无效".into());
    }
    let local_day = |at: f64| -> Result<String> {
        let time = DateTime::from_timestamp(at.floor() as i64, 0).ok_or("时间无效")?;
        Ok(date(time.with_timezone(now().offset())))
    };
    let days = std::collections::BTreeSet::from([local_day(start)?, local_day(end)?]);
    for day in days {
        let path = format!("state/{day}-health.jsonl");
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
            Ok(m) if !m.is_file() || m.len() > 32 * 1024 * 1024 => {
                return Err("采集记录异常".into());
            }
            _ => (),
        };
        for line in std::io::BufReader::new(fs::File::open(path)?).lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            let v: V = serde_json::from_str(&line)?;
            let at = v["at"]
                .as_str()
                .and_then(|s| s.parse::<Time>().ok())
                .ok_or("采集时点无效")?
                .timestamp_micros() as f64
                / 1_000_000.;
            if at >= start && at <= end {
                visit(at, v)
            }
        }
    }
    Ok(())
}
pub fn health() -> Result<V> {
    let mut points = vec![];
    let end = now().timestamp_micros() as f64 / 1_000_000.;
    visit_health(end - 86400., end, |_, row| points.push(row))?;
    Ok(health_summary(&points))
}

/// The same observation bounds as the named Python report, including the
/// first endpoint and excluding service activity after the window.
pub(crate) fn window_cycles(start: f64, last: f64) -> Result<String> {
    let (mut count, mut failed, mut degraded, mut incidents) = (0, 0, 0, 0);
    let (mut active, mut incomplete) = (false, false);
    let mut previous = start;
    visit_health(start, last.min(start + 86400.), |stamp, row| {
        let (Some(ok), Some(partial), Some(_)) = (
            row["success"].as_bool(),
            row["degraded"].as_bool(),
            row["requests"].as_u64(),
        ) else {
            incomplete = true;
            return;
        };
        if stamp < previous {
            incomplete = true;
        }
        previous = stamp;
        count += 1;
        failed += i32::from(!ok);
        degraded += i32::from(partial);
        let bad = !ok || partial;
        incidents += i32::from(bad && !active);
        active = bad;
    })?;
    if incomplete {
        return Err("采集记录不完整".into());
    }
    if count == 0 {
        return Ok("真实采集  暂无窗口内的完成记录".into());
    }
    let pending = i32::from(active);
    Ok(format!(
        "真实采集 {count} 轮   失败 {failed}   降级 {degraded}   异常 {incidents} 段   已见恢复 {}   未见恢复 {pending}",
        incidents - pending
    ))
}
fn health_summary(points: &[V]) -> V {
    let rss = || {
        points
            .iter()
            .filter_map(|v| v["rss_kib"].as_u64().filter(|n| *n > 0))
    };
    let cli = || {
        points
            .iter()
            .filter_map(|v| v["cli_peak_kib"].as_u64().filter(|n| *n > 0))
    };
    let mut samples = points
        .iter()
        .filter_map(|v| v["elapsed_ms"].as_u64())
        .collect::<Vec<_>>();
    samples.sort_unstable();
    let p95 = (samples.len() * 95)
        .div_ceil(100)
        .checked_sub(1)
        .and_then(|i| samples.get(i));
    json!({"request_summary":requests::summary(points),"samples":points.len(),"first":points.first().map(|v|&v["at"]),
          "last":points.last().map(|v|&v["at"]),
          "failures":points.iter().filter(|v|v["success"]==false).count(),
          "degraded":points.iter().filter(|v|v["degraded"]==true).count(),
          "requests":points.iter().filter_map(|v|v["requests"].as_u64()).fold(0_u64,u64::saturating_add),
          "min_rss_kib":rss().min(),"max_rss_kib":rss().max(),"missing_rss":points.len()-rss().count(),
          "cli_peak_kib":cli().max(),"cli_measured_cycles":cli().count(),"elapsed_p95_ms":p95})
}

#[test]
fn unmeasured_memory_is_not_zero() {
    let empty = health_summary(&[]);
    assert!(empty["cli_peak_kib"].is_null() && empty["elapsed_p95_ms"].is_null());
    let v = health_summary(&[
        json!({"elapsed_ms":4,"rss_kib":500,"cli_peak_kib":920,"degraded":true}),
        json!({"elapsed_ms":24,"rss_kib":null,"cli_peak_kib":null}),
    ]);
    assert_eq!(v["missing_rss"], 1);
    assert_eq!(v["cli_peak_kib"], 920);
    assert_eq!(v["cli_measured_cycles"], 1);
    assert_eq!(v["degraded"], 1);
    assert_eq!(v["elapsed_p95_ms"], 24);
}

pub(crate) fn verify_close(close: &V, t: Time) -> Result<&'static str> {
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
        retry_transient: false,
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

/// Inspect confirmed closing observations without using today's screening parameters.
pub fn close(requested: Option<&str>) -> Result<V> {
    lookup_close(requested)?.ok_or_else(|| "没有已确认的收盘证据".into())
}
pub fn lookup_close(requested: Option<&str>) -> Result<Option<V>> {
    use std::io::BufRead;
    let mut dates = vec![];
    if let Some(day) = requested {
        if day.len() != 8
            || !day.bytes().all(|b| b.is_ascii_digit())
            || chrono::NaiveDate::parse_from_str(day, "%Y%m%d").is_err()
        {
            return Err("日期应为 YYYYMMDD".into());
        }
        dates.push(day.to_owned())
    } else {
        for file in fs::read_dir("state")? {
            let name = file?.file_name().to_string_lossy().into_owned();
            if let Some(day) = name
                .strip_suffix("-close.json")
                .or_else(|| name.strip_suffix(".jsonl"))
                && day.len() == 8
                && day.bytes().all(|v| v.is_ascii_digit())
                && day <= date(now()).as_str()
            {
                dates.push(day.to_owned());
            }
        }
        dates.sort_unstable_by(|a, b| b.cmp(a));
        dates.dedup();
    }
    for day in dates {
        let valid = |item: &V| {
            item["plan"]["day"] == day
                && item["plan"]["confirmed"] == true
                && item["plan"]["next"].is_string()
        };
        let path = format!("state/{day}-close.json");
        let file = std::path::Path::new(&path);
        if file.is_symlink() || file.try_exists()? {
            let mut snapshot: V = serde_json::from_str(&provider::read_limited(file, 4_194_304)?)?;
            if !valid(&snapshot) {
                return Err("收盘存档异常".into());
            }
            snapshot["origin"] = json!("收盘存档");
            return Ok(Some(snapshot));
        }
        let path = format!("state/{day}.jsonl");
        if std::path::Path::new(&path).try_exists()? {
            if !fs::symlink_metadata(&path)?.is_file() {
                return Err("收盘日志不是普通文件".into());
            }
            let file = fs::File::open(&path)?;
            let mut latest = None;
            for row in std::io::BufReader::new(file).lines() {
                let item: V = serde_json::from_str(&row?)?;
                if valid(&item) {
                    latest = Some(item)
                }
            }
            if let Some(mut record) = latest {
                record["origin"] = json!("采集日志中的最后一次确认");
                record["captured"] = record["time"].take();
                return Ok(Some(record));
            }
        }
    }
    Ok(None)
}
