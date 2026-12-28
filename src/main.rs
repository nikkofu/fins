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
mod paper;
mod provider;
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
fn fetch(path: &str, key: &str) -> Result<V> {
    records::REQUESTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut cause = records::requests::Issue::Client;
    let reply = perform(path, key, &mut cause);
    records::requests::record(path, reply.is_err().then_some(cause));
    reply
}
fn perform(path: &str, key: &str, cause: &mut records::requests::Issue) -> Result<V> {
    use records::requests::Issue;
    let mut child = Command::new("/usr/bin/curl")
        .env_remove("FUYAO_API_KEY")
        .args([
            "-q",
            "-sS",
            "--max-time",
            if path.contains("snapshot?limit=") {
                "45"
            } else {
                "15"
            },
            "--max-filesize",
            "4194304",
            "-H",
            "@-",
            &format!("https://fuyao.aicubes.cn/api/{path}"),
        ])
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    writeln!(child.stdin.take().unwrap(), "X-api-key: {key}")?;
    let out = child.wait_with_output()?;
    if !out.status.success() {
        *cause = Issue::curl(out.status.code());
        return Err(cause.message().into());
    }
    *cause = Issue::Payload;
    let v: V = serde_json::from_slice(&out.stdout).map_err(|_| Issue::Payload.message())?;
    *cause = Issue::Provider;
    match v["code"].as_i64() {
        Some(0) => Ok(v["data"].clone()),
        Some(4001)
            if v["message"]
                .as_str()
                .unwrap_or("")
                .contains("daily_limited") =>
        {
            *cause = Issue::Quota;
            fs::write("state/quota", date(now()))?;
            Err("日额度耗尽".into())
        }
        code => Err(format!("接口错误 {code:?}").into()),
    }
}
fn api_key(t: Time) -> Result<String> {
    let key = env::var("FUYAO_API_KEY").map_err(|_| "请设置 FUYAO_API_KEY")?;
    if key.is_empty() || !key.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("密钥格式错误".into());
    }
    let day = date(t);
    if fs::read_to_string("state/quota").ok() == Some(day.clone()) {
        return Err("日额度耗尽".into());
    }
    Ok(key)
}
fn collect(c: &Config, t: Time) -> Result<V> {
    let key = api_key(t)?;
    let day = date(t);
    let mut data = json!({});
    for (i, (name, path)) in [
        (
            "calendar",
            format!(
                "a-share/calendar/trading-days?start_date={day}&end_date={}",
                date(t + Duration::days(21))
            ),
        ),
        (
            "hot",
            "a-share/special-data/hot-stock-list?period=day".into(),
        ),
        ("news", "news/flash/list?tag_id=21103&seq=0".into()),
    ]
    .into_iter()
    .enumerate()
    {
        if i > 0 {
            pause(2)
        }
        data[name] = match fetch(&path, &key) {
            Ok(v) => v,
            Err(e)
                if name != "quotes"
                    && !e.to_string().contains("额度")
                    && !e.to_string().contains("4001")
                    && !e.to_string().contains("2001") =>
            {
                json!({"error":e.to_string()})
            }
            Err(e) => return Err(e),
        }
    }
    let mut items = vec![];
    let mut timestamps = vec![];
    for symbol in &c.symbols {
        pause(2);
        let snap = fetch(&format!("a-share/prices/snapshot?thscodes={symbol}"), &key)?;
        let mut x = rows(&snap["item"])
            .iter()
            .find(|q| q["thscode"] == *symbol)
            .cloned()
            .unwrap_or_else(|| json!({"thscode":symbol}));
        x["asof"] = snap["timestamp"].clone();
        if let Some(ts) = snap["timestamp"].as_i64() {
            timestamps.push(ts)
        }
        items.push(x);
    }
    data["quotes"] = json!({"timestamp":timestamps.iter().min(),"item":items});
    Ok(data)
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
    if valid.is_empty() {
        return Err("没有有效行情".into());
    }
    let up = valid.iter().filter(|x| x.2 > 0.).count();
    let breadth = up as f64 / valid.len() as f64;
    let open = dates.contains(&day.as_str());
    let (phase, delay) = session::schedule(t, open, next.is_some(), c.interval_seconds);
    let mut reasons = vec![];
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
    if breadth < c.min_breadth {
        reasons.push("上涨比例未达标")
    }
    let ready = reasons.is_empty();
    let mut report = format!(
        "FINS   /   上海时间 {t}\n{}\n行情 {ts}   自选上涨 {up}/{}   有效 {}/{}\n",
        c.goal,
        valid.len(),
        valid.len(),
        c.symbols.len()
    );
    report += &format!(
        "{}  下一交易日 {}  快照时差 {:+} 秒  上涨比例 {:.0}% / 要求 {:.0}%\n",
        phase,
        next.unwrap_or("未知"),
        (ts - t).num_seconds(),
        breadth * 100.,
        c.min_breadth * 100.
    );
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
            report += &format!("仅观察 · {}\n", reasons.join("、"))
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
            report += &format!("{n} 不可用 {}\n", d[n]["error"])
        }
    }
    Ok((
        report,
        json!({"day":day,"next":next,"plans":plans,"screens":screens,"rules":screen::rules(c),"breadth":breadth,"open":open,"confirmed":confirmed,"reasons":reasons,"delay":delay,"phase":phase}),
    ))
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
    report += "快照时间取逐股请求最早值，数据就绪时间不代表最后成交。仅研究，无订单。\n";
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
    let c = config()?;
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
        "live" => live::run(&c)?,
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
                    outln!("旧版记录缺少采集时间，按快照时间重算");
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
                        if !output::write(format_args!("{r}下次采集约 {seconds} 秒后"), true)?
                        {
                            break;
                        }
                        retry.reset();
                        delay = seconds
                    }
                    Err(e) => {
                        eprintln!("{} 采集失败，旧快照已失效 {e}", now());
                        delay = retry.failed(
                            now(),
                            c.interval_seconds,
                            e.to_string().contains("日额度耗尽"),
                        );
                        eprintln!("计划约 {delay} 秒后再核对");
                    }
                }
                session::wait(delay)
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
    fn one_pre_close_quote_blocks_the_whole_batch() {
        let c = Config {
            symbols: vec!["600519.SH".into(), "000001.SZ".into()],
            goal: String::new(),
            min_gain: 0.,
            max_gain: 3.,
            min_breadth: 0.5,
            interval_seconds: 300,
            auto_review: false,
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
