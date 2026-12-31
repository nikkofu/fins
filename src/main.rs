#![forbid(unsafe_code)]
#[macro_use]
mod output;
mod agents;
mod audit;
mod breadth;
mod brief;
mod chief;
mod desk;
mod diagnostics;
mod flows;
mod followup;
mod live;
mod market_api;
use market_api::{api_key, collect, fetch};
mod paper;
mod provider;
mod pulse;
mod records;
mod replay;
mod screen;
mod session;
mod tui;
mod usage;
mod validation;
use chrono::{DateTime, Duration, FixedOffset, Timelike, Utc};
use serde_json::{Value as V, json};
use std::{
    env, fs,
    io::Write,
    process::{Command, Stdio},
    thread,
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
type Time = DateTime<FixedOffset>;
fn now() -> Time {
    Utc::now().with_timezone(&FixedOffset::east_opt(28800).unwrap())
}
fn date(t: Time) -> String {
    t.format("%Y%m%d").to_string()
}
fn pause(s: u64) {
    thread::sleep(std::time::Duration::from_secs(s))
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    symbols: Vec<String>,
    goal: String,
    min_gain: f64,
    max_gain: f64,
    min_breadth: f64,
    interval_seconds: u64,
    #[serde(default)]
    auto_review: bool,
    #[serde(default)]
    retry_transient: bool,
}
fn config() -> Result<Config> {
    checked_config(toml::from_str(&fs::read_to_string("fins.toml")?)?)
}
fn valid_symbol(s: &str) -> bool {
    s.len() == 9
        && s.bytes().take(6).all(|b| b.is_ascii_digit())
        && matches!(&s[6..], ".SH" | ".SZ" | ".BJ")
}
fn checked_config(c: Config) -> Result<Config> {
    if !(1..=20).contains(&c.symbols.len())
        || c.symbols
            .iter()
            .enumerate()
            .any(|(i, s)| c.symbols[..i].contains(s) || !valid_symbol(s))
        || !(60..=86400).contains(&c.interval_seconds)
        || !(0.0..=1.).contains(&c.min_breadth)
        || !c.min_gain.is_finite()
        || !c.max_gain.is_finite()
        || c.min_gain >= c.max_gain
    {
        return Err("配置无效".into());
    }
    Ok(c)
}
fn rows(v: &V) -> &[V] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn stamp(v: &V) -> Option<Time> {
    Some(DateTime::from_timestamp_millis(v.as_i64()?)?.with_timezone(&now().timezone()))
}
fn clean(v: &V) -> String {
    v.as_str()
        .unwrap_or("")
        .chars()
        .filter(|x| !x.is_control())
        .take(80)
        .collect()
}
fn analyze(c: &Config, d: &V, t: Time) -> Result<(String, V)> {
    let day = date(t);
    let dates: Vec<_> = rows(&d["calendar"]["item"])
        .iter()
        .filter_map(|x| x["date"].as_str())
        .filter(|s| chrono::NaiveDate::parse_from_str(s, "%Y%m%d").is_ok())
        .collect();
    let next = dates.iter().copied().filter(|s| *s > day.as_str()).min();
    let q = &d["quotes"];
    let ts = stamp(&q["timestamp"]).ok_or("缺少行情时间")?;
    let mut valid = vec![];
    for s in &c.symbols {
        if let Some(x) = rows(&q["item"]).iter().find(|x| x["thscode"] == *s)
            && let Some((p, g, h, l, vol)) = screen::valid_bar(x)
        {
            valid.push((s, p, g, h, l, vol))
        }
    }
    let open = dates.contains(&day.as_str());
    // Before the open the provider can return timestamped, untraded rows.
    // Retain the calendar and independent news, never infer a zero return.
    let items = rows(&q["item"]);
    let awaiting_open = valid.is_empty()
        && open
        && next.is_some()
        && t.hour() * 100 + t.minute() < 930
        && items.len() == c.symbols.len()
        && c.symbols
            .iter()
            .all(|symbol| items.iter().any(|row| row["thscode"] == *symbol))
        && items.iter().all(|row| {
            stamp(&row["asof"]).is_some_and(|at| date(at) == day && at <= t + Duration::seconds(10))
        })
        && items.iter().filter_map(|r| r["asof"].as_i64()).min() == q["timestamp"].as_i64();
    if valid.is_empty() && !awaiting_open {
        return Err("没有有效行情".into());
    }
    let up = valid.iter().filter(|x| x.2 > 0.).count();
    let breadth = match valid.len() {
        0 => None,
        n => Some(up as f64 / n as f64),
    };
    let (phase, delay) = session::schedule(t, open, next.is_some(), c.interval_seconds);
    let mut reasons = vec![];
    if awaiting_open {
        reasons.push("盘前等待有效报价，暂停价格判断");
    }
    if !open {
        reasons.push("日历未确认今日开市")
    }
    if next.is_none() {
        reasons.push("下一交易日未知")
    }
    if date(ts) != day {
        reasons.push("行情非当日")
    }
    if ts > t + Duration::seconds(10) {
        reasons.push("行情超前超过10秒")
    }
    if rows(&q["item"]).iter().any(|x| {
        stamp(&x["asof"]).is_none_or(|at| {
            date(at) != day || at > t + Duration::seconds(10) || (t.hour() >= 15 && at.hour() < 15)
        })
    }) {
        reasons.push("逐股时间未确认")
    }
    if t.hour() < 15 || ts.hour() < 15 {
        reasons.push("等待15:00后收盘快照")
    }
    if valid.len() != c.symbols.len() {
        reasons.push("自选数据不完整")
    }
    let confirmed = reasons.is_empty();
    if breadth.is_some_and(|value| value < c.min_breadth) {
        reasons.push("上涨比例未达标")
    }
    let ready = reasons.is_empty();
    let mut report = format!("FINS   /   上海时间 {t}\n{}\n行情 {ts}   ", c.goal);
    if let Some(value) = breadth {
        report += &format!(
            "自选上涨 {up}/{}   有效 {}/{}\n",
            valid.len(),
            valid.len(),
            c.symbols.len()
        );
        report += &format!(
            "{}  下一交易日 {}  最早报价距现在 {} 秒  上涨比例 {:.0}% / 要求 {:.0}%\n",
            phase,
            next.unwrap_or("未知"),
            (t - ts).num_seconds(),
            value * 100.,
            c.min_breadth * 100.
        );
    } else {
        report += &format!(
            "有效 0/{}   上涨比例未知\n{phase}  下一交易日 {}\n",
            c.symbols.len(),
            next.unwrap_or("未知")
        );
    }
    for symbol in &c.symbols {
        if !valid.iter().any(|x| x.0 == symbol) {
            report += &format!("缺失或无效 {symbol}\n")
        }
    }
    let screens = screen::reasons(c, q);
    let mut plans = vec![];
    for (s, p, g, h, l, v) in valid {
        report += &format!("{s}  {p:9.2}  {g:+6.2}%   成交量 {v:.0}\n");
        if let Some(entry) = screens.iter().find(|v| v["symbol"] == *s) {
            report += &format!("  {}\n", clean(&entry["reason"]));
        }
        if ready && screen::qualifies(c, g, p, h, l) {
            plans.push(json!({"symbol":s,"trigger":h,"invalidate":l,"close":p}));
            report += &format!(
                "  → {} 模拟观察，突破 {h} 记录信号，先跌破 {l} 则取消，收盘失效\n",
                next.unwrap()
            )
        }
    }
    if plans.is_empty() {
        if ready {
            report += "无符合条件的标的\n"
        } else {
            report += &format!(
                "暂不生成次日计划 · {}\n",
                reasons
                    .join("、")
                    .replace("等待15:00后收盘快照", "等待 15:00 后确认收盘价")
                    .replace("逐股时间未确认", "部分股票的报价时间尚未确认")
            )
        }
    }
    report += "\n热榜  ";
    for x in rows(&d["hot"]["item"]).iter().take(5) {
        report += &format!("#{} {}  ", x["rank"], clean(&x["name"]))
    }
    report += "\n快讯\n";
    for x in rows(&d["news"]["items"]).iter().take(5) {
        report += &format!(
            "{} {}\n",
            stamp(&x["create_time_ms"])
                .map(|t| t.format("%m-%d %H:%M").to_string())
                .unwrap_or_default(),
            clean(&x["title"])
        )
    }
    for n in ["calendar", "hot", "news"] {
        if !d[n]["error"].is_null() {
            let name = match n {
                "calendar" => "交易日历",
                "news" => "快讯",
                _ => "热榜",
            };
            report += &format!("{name} 暂不可用 {}\n", d[n]["error"])
        }
    }
    let mut plan = json!({"day":day,"next":next,"plans":plans,"screens":screens,"rules":screen::rules(c),"breadth":breadth,"open":open,"confirmed":confirmed,"reasons":reasons,"delay":delay,"phase":phase});
    if awaiting_open {
        plan["quote_state"] = json!("awaiting_open");
    }
    Ok((report, plan))
}
fn demo(c: &Config, t: Time) -> V {
    let quotes:Vec<_>=c.symbols.iter().enumerate().map(|(i,s)|json!({"thscode":s,"asof":t.timestamp_millis(),"last_price":10.9,"price_change_ratio_pct":if i%3==2{-1.}else{2.},"volume":10000,"low_price":10,"high_price":11})).collect();
    json!({"quotes":{"item":quotes,"timestamp":t.timestamp_millis()},"calendar":{"item":[{"date":date(t)},{"date":date(t+Duration::days(3))}]},"hot":{"item":[{"rank":1,"name":"示例公司"}]},"news":{"items":[{"title":"模拟快讯，非真实市场信息"}]}})
}
fn save(path: &str, data: &str) -> Result<()> {
    let temp = format!("{path}.{}.tmp", std::process::id());
    fs::write(&temp, data)?;
    fs::rename(temp, path)?;
    Ok(())
}
fn cycle(c: &Config) -> Result<(String, session::Timing)> {
    let d = collect(c, now())?;
    process_snapshot(c, d, now())
}
fn process_snapshot(c: &Config, d: V, t: Time) -> Result<(String, session::Timing)> {
    let (mut report, plan) = analyze(c, &d, t)?;
    let day = date(t);
    let mut state: V = match fs::read_to_string("state/signals.json") {
        Ok(s) => serde_json::from_str(&s)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(e) => return Err(e.into()),
    };
    let q = &d["quotes"];
    if screen::observe(&mut state, &d, t)? {
        let target = state["next"].as_str().ok_or("跟踪日期缺失")?;
        save(&format!("state/{target}-tracking.json"), &state.to_string())?;
        save("state/signals.json", &state.to_string())?;
    }
    if state["next"] == day {
        for record in rows(&state["plans"]) {
            report += &format!("跟踪 {record}\n")
        }
    }
    if plan["confirmed"] == true {
        save(&format!("state/{day}-close.json"), &json!({"captured":t.to_rfc3339(),"plan":plan,"quotes":q,"calendar":d["calendar"]["item"],"build":env!("FINS_BUILD")}).to_string())?;
        save("state/signals.json", &plan.to_string())?;
    }
    report += "行情时间取自选股中最早的报价时间，可能与成交时间不同。仅供研究，不会下单。\n";
    save(
        &format!("state/{day}.json"),
        &json!({"captured":t.to_rfc3339(),"inputs":d,"plan":plan,"report":report}).to_string(),
    )?;
    save("state/latest.txt", &report)?;
    let mut journal = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(format!("state/{day}.jsonl"))?;
    writeln!(
        journal,
        "{}",
        json!({"time":t.to_rfc3339(),"plan":plan,"quotes":q,"tracking":if state["next"]==day {&state["plans"]}else{&V::Null}})
    )?;
    let (_, timing) = session::timing(
        t,
        plan["open"] == true,
        plan["next"].is_string(),
        c.interval_seconds,
    );
    Ok((report, timing))
}
fn main() -> Result<()> {
    let mode = env::args().nth(1).unwrap_or("demo".into());
    if mode == "attach" {
        return diagnostics::attach();
    }
    if mode == "status" {
        return diagnostics::status();
    }
    if mode == "doctor" {
        return diagnostics::doctor();
    }
    if mode == "version" {
        outln!("{}", env!("FINS_BUILD"));
        return Ok(());
    }
    if matches!(mode.as_str(), "usage" | "tui") {
        return tui::launch(&mode);
    }
    if mode == "brief" {
        return brief::cli();
    }
    if mode == "followup" {
        return followup::cli();
    }
    if mode == "validate" {
        return validation::run();
    }
    let mut c = config()?;
    if mode == "flows" {
        if env::args().nth(2).as_deref() == Some("check") {
            return flows::check::run(&c);
        }
        if env::args().nth(2).is_some_and(|v| v.starts_with("import")) {
            fs::create_dir_all("state")?;
        }
        return flows::cli(&c);
    }
    if mode == "demo" {
        let t = "2026-06-12T15:10:00+08:00".parse()?;
        outln!("【模拟数据】\n{}", analyze(&c, &demo(&c, t), t)?.0);
        return Ok(());
    }
    fs::create_dir_all("state")?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open("state/writer.lock")?;
    if matches!(
        mode.as_str(),
        "once" | "run" | "history" | "live" | "breadth"
    ) {
        lock.try_lock()
            .map_err(|_| "已有采集进程，请用 show 查看")?;
    }
    match mode.as_str() {
        "chief" => chief::cli()?,
        "paper" => paper::run(&c)?,
        "breadth" => outln!("{}", breadth::scan()?),
        "study" => outln!(
            "{}",
            replay::study(
                &c,
                &serde_json::from_str(&fs::read_to_string("state/history.json")?)?,
                now()
            )
        ),
        "memory" => {
            for entry in records::recent(env::args().nth(2).as_deref())? {
                outln!("{entry}")
            }
        }
        "health" => outln!("{}", records::health()?),
        "close" => {
            let day = env::args().nth(2);
            let r = records::close(day.as_deref())?;
            outln!(
                "收盘证据 · {} · {}",
                clean(&r["plan"]["day"]),
                clean(&r["origin"])
            );
            outln!(
                "采集 {}   次日 {}   候选 {}",
                clean(&r["captured"]),
                clean(&r["plan"]["next"]),
                rows(&r["plan"]["plans"]).len()
            );
            for x in rows(&r["plan"]["screens"]) {
                outln!("{}  {}", clean(&x["symbol"]), clean(&x["reason"]))
            }
            for x in rows(&r["plan"]["plans"]) {
                outln!(
                    "{}  突破 {} · 失效 {}",
                    clean(&x["symbol"]),
                    x["trigger"],
                    x["invalidate"]
                )
            }
            for x in rows(&r["plan"]["reasons"]) {
                outln!("{}", clean(x))
            }
            if r["plan"]["screens"].is_null() {
                outln!("旧记录缺少当时的逐股筛选条件，未按现有配置推算。")
            }
        }
        "live" => live::run(&mut c)?,
        "history" => desk::history(&c)?,
        "desk" => desk::render()?,
        "replay" | "timeline" => {
            let day = env::args().nth(2).unwrap_or_else(|| date(now()));
            if day.len() != 8 || !day.bytes().all(|b| b.is_ascii_digit()) {
                return Err("日期格式 YYYYMMDD".into());
            }
            if mode == "timeline" {
                use std::io::BufRead;
                let file = fs::File::open(format!("state/{day}.jsonl"))?;
                for line in std::io::BufReader::new(file).lines() {
                    let record: V = serde_json::from_str(&line?)?;
                    let plan = &record["plan"];
                    outln!(
                        "{} {}  候选 {}  {}  跟踪 {}",
                        clean(&record["time"]),
                        clean(&plan["phase"]),
                        rows(&plan["plans"]).len(),
                        plan["reasons"],
                        record["tracking"]
                    );
                }
                return Ok(());
            }
            let stored: V =
                serde_json::from_str(&fs::read_to_string(format!("state/{day}.json"))?)?;
            let t = match stored["captured"].as_str() {
                Some(x) => x.parse()?,
                None => {
                    outln!("旧记录缺少更新时间，改用报价时间重算");
                    stamp(&stored["inputs"]["quotes"]["timestamp"]).ok_or("缺少时间")?
                }
            };
            outln!(
                "【离线重算 · 当前配置】\n{}",
                analyze(&c, &stored["inputs"], t)?.0
            );
        }
        "once" => outln!("{}", cycle(&c)?.0),
        "show" => outln!("历史缓存\n{}", fs::read_to_string("state/latest.txt")?),
        "review" => agents::manual_review()?,
        "run" => {
            env::var("FUYAO_API_KEY").map_err(|_| "请设置 FUYAO_API_KEY")?;
            let mut retry = session::Retry::default();
            loop {
                let delay;
                match cycle(&c) {
                    Ok((r, timing)) => {
                        let seconds = timing.delay(0, 0);
                        if std::io::IsTerminal::is_terminal(&std::io::stdout()) {
                            out_text!("\x1b[2J\x1b[H")
                        }
                        if !output::write(format_args!("{r}下次更新约 {seconds} 秒后"), true)?
                        {
                            break;
                        }
                        retry.reset();
                        delay = seconds
                    }
                    Err(e) => {
                        eprintln!("{} 行情更新失败，请勿依赖旧报价 {e}", now());
                        delay = retry.failed(
                            now(),
                            c.interval_seconds,
                            market_api::daily_limit(e.as_ref()),
                        );
                        eprintln!("计划约 {delay} 秒后再核对");
                    }
                }
                session::wait(delay, &mut c)
            }
        }
        _ => {
            return Err(
                "支持 demo | once | run | show | replay | timeline | review | history | desk | live | study | memory | health | breadth | paper | chief | close | brief | followup | validate | flows | usage | tui | status | doctor"
                    .into(),
            );
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timestamped_preopen_rows_can_wait_without_fabricating_market_returns() {
        let c: Config = toml::from_str(include_str!("../fins.example.toml")).unwrap();
        let t: Time = "2026-12-29T09:20:00+08:00".parse().unwrap();
        let mut raw = demo(&c, t);
        for row in raw["quotes"]["item"].as_array_mut().unwrap() {
            row["volume"] = json!(0);
        }
        let (text, plan) = analyze(&c, &raw, t).unwrap();
        assert!(text.contains("上涨比例未知") && text.contains("模拟快讯"));
        assert!(plan["breadth"].is_null());
        assert_eq!(plan["quote_state"], "awaiting_open");
        assert_eq!(plan["delay"], 600);
        assert_eq!(plan["confirmed"], false);
        assert!(rows(&plan["plans"]).is_empty());
        assert!(analyze(&c, &raw, t + Duration::minutes(10)).is_err());
        let mut missing = raw.clone();
        missing["calendar"]["item"] = json!([]);
        assert!(analyze(&c, &missing, t).is_err());
        for invalid in [
            V::Null,
            json!((t + Duration::seconds(20)).timestamp_millis()),
            json!((t - Duration::days(1)).timestamp_millis()),
        ] {
            let mut changed = raw.clone();
            changed["quotes"]["item"][1]["asof"] = invalid;
            assert!(analyze(&c, &changed, t).is_err());
        }
    }
    #[test]
    fn one_pre_close_quote_blocks_the_whole_batch() {
        let c = Config {
            symbols: vec!["600519.SH".into(), "000001.SZ".into()],
            goal: String::new(),
            min_gain: 0.,
            max_gain: 3.,
            min_breadth: 0.5,
            interval_seconds: 300,
            auto_review: false,
            retry_transient: false,
        };
        let captured: Time = "2026-06-12T15:00:01+08:00".parse().unwrap();
        let mut input = demo(&c, captured);
        let early = (captured - Duration::seconds(3)).timestamp_millis();
        input["quotes"]["item"][0]["asof"] = json!(early);
        input["quotes"]["timestamp"] = json!(early);
        let (_, mixed) = analyze(&c, &input, captured).unwrap();
        assert_eq!(mixed["phase"], "收盘核验");
        assert_eq!(mixed["confirmed"], false);
        assert!(rows(&mixed["plans"]).is_empty());
        // Even a later summary timestamp cannot make an early instrument ready.
        input["quotes"]["timestamp"] = json!(captured.timestamp_millis());
        assert_eq!(analyze(&c, &input, captured).unwrap().1["confirmed"], false);
        input["quotes"]["item"][0]["asof"] = json!(captured.timestamp_millis());
        assert_eq!(analyze(&c, &input, captured).unwrap().1["confirmed"], true);
    }

    #[test]
    fn guards() {
        let c = Config {
            symbols: vec!["600519.SH".into()],
            goal: String::new(),
            min_gain: 0.,
            max_gain: 3.,
            min_breadth: 0.5,
            interval_seconds: 300,
            auto_review: false,
            retry_transient: false,
        };
        let t = "2026-06-12T15:10:00+08:00".parse().unwrap();
        let mut d = demo(&c, t);
        let count = |d: &V, t| rows(&analyze(&c, d, t).unwrap().1["plans"]).len();
        assert_eq!(count(&d, t), 1);
        d["quotes"]["item"][0]["asof"] = V::Null;
        assert_eq!(count(&d, t), 0);
        d["quotes"]["item"][0]["asof"] = json!(t.timestamp_millis());
        assert_eq!(count(&d, t + Duration::days(1)), 0);
        assert_eq!(count(&d, t - Duration::hours(1)), 0);
        d["quotes"]["item"][0]["price_change_ratio_pct"] = json!(-1);
        assert_eq!(count(&d, t), 0);
        d["quotes"]["item"][0]["price_change_ratio_pct"] = json!(2);
        d["calendar"]["item"][1] = V::Null;
        assert_eq!(count(&d, t), 0);
        d["quotes"]["item"][0]["volume"] = json!(0);
        assert!(analyze(&c, &d, t).is_err());
    }
}
