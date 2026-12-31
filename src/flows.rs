//! Optional local data. Never include these records in model input or trading rules.
use super::*;
pub(crate) mod check;
mod export;
mod moneyflow;
use chrono::NaiveDate;
use std::collections::BTreeMap;
const LOCAL: &str = "state/local-flows.csv";
const ONLINE: &str = "state/supplement-flows.csv";
const LOCAL_TIERS: &str = "state/local-flow-levels.csv";
const ONLINE_TIERS: &str = "state/supplement-flow-levels.csv";
pub const TIERS: [(&str, &str); 4] = [
    ("super_large", "超大单"),
    ("large", "大单"),
    ("medium", "中单"),
    ("small", "小单"),
];

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Tier {
    source: String,
    thscode: String,
    asof: String,
    tier: String,
    inflow_yuan: Option<f64>,
    outflow_yuan: Option<f64>,
    net_yuan: Option<f64>,
}

fn identity(
    source: &str,
    symbol: &str,
    asof: &str,
    c: &Config,
    t: Time,
) -> Result<(String, Option<i64>)> {
    if source.is_empty()
        || source.chars().count() > 64
        || source.chars().any(char::is_control)
        || !c.symbols.iter().any(|v| v == symbol)
    {
        return Err("来源或自选代码无效".into());
    }
    if asof.len() == 10 {
        let day = NaiveDate::parse_from_str(asof, "%Y-%m-%d")?;
        if day > t.date_naive() {
            return Err("资金日期超前".into());
        }
        Ok((day.to_string(), None))
    } else {
        let at = Time::parse_from_rfc3339(asof)?.with_timezone(t.offset());
        if at > t + Duration::seconds(10) {
            return Err("资金时间超前".into());
        }
        Ok((at.to_rfc3339(), Some((t - at).num_seconds().max(0))))
    }
}

fn parse_tiers(raw: &[u8], c: &Config, t: Time) -> Result<V> {
    let mut reader = csv::ReaderBuilder::new()
        .trim(csv::Trim::All)
        .from_reader(raw);
    verify_columns(&mut reader, include_str!("../examples/flow_levels.csv"))?;
    let mut meta = None;
    let mut levels = json!({});
    let mut fields = [0; 3];
    let mut rows_with_data = 0;
    for (i, v) in reader.deserialize::<Tier>().enumerate() {
        let row = v.map_err(|_| format!("分档 CSV 第 {} 条格式错误", i + 1))?;
        let key = (
            row.source.clone(),
            identity(&row.source, &row.thscode, &row.asof, c, t)?,
        );
        if meta.as_ref().is_some_and(|v| v != &key) {
            return Err("分档文件中存在多个来源或时点".into());
        }
        meta = Some(key);
        if !TIERS.iter().any(|(id, _)| *id == row.tier) {
            return Err("分档标识无效".into());
        }
        if !levels[&row.thscode][&row.tier].is_null() {
            return Err("代码与档位重复".into());
        }
        let parts = [row.inflow_yuan, row.outflow_yuan, row.net_yuan];
        for (j, value) in parts.into_iter().enumerate() {
            if let Some(n) = value {
                if !n.is_finite() || n.abs() > 1e15 || (j < 2 && n < 0.) {
                    return Err("分档金额无效".into());
                }
                fields[j] += 1;
            }
        }
        if let [Some(input), Some(output), Some(net)] = parts
            && (input - output - net).abs() > 0.010001
        {
            return Err("流入减流出与净额不符".into());
        }
        if parts.iter().any(Option::is_some) {
            rows_with_data += 1
        }
        levels[&row.thscode][&row.tier] =
            json!({"inflow":row.inflow_yuan,"outflow":row.outflow_yuan,"net":row.net_yuan});
    }
    let (source, (asof, age)) = meta.ok_or("分档文件为空")?;
    if rows_with_data == 0 {
        return Err("没有可用分档金额".into());
    }
    let mut values = json!({});
    let mut covered = 0;
    for s in &c.symbols {
        values[s] = V::Null;
        if levels[s].as_object().is_some_and(|tiers| {
            tiers
                .values()
                .any(|v| v.as_object().is_some_and(|m| m.values().any(V::is_number)))
        }) {
            covered += 1
        }
    }
    Ok(
        json!({"source":source,"asof":asof,"age_seconds":age,"covered":covered,"total":c.symbols.len(),
        "values":values,"levels":levels,"coverage":{"inflow":fields[0],"outflow":fields[1],"net":fields[2],"expected":c.symbols.len()*4}}),
    )
}

fn verify_columns(r: &mut csv::Reader<&[u8]>, schema: &str) -> Result<()> {
    let columns = r.headers()?;
    let expected: Vec<_> = schema.trim().split(',').collect();
    if columns.len() != expected.len()
        || expected
            .iter()
            .any(|name| !columns.iter().any(|s| s == *name))
    {
        return Err("CSV 表头不符合模板".into());
    }
    Ok(())
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    source: String,
    thscode: String,
    asof: String,
    main_net_yuan: Option<f64>,
}
fn parse(raw: &[u8], c: &Config, t: Time) -> Result<V> {
    let mut csv = csv::ReaderBuilder::new()
        .trim(csv::Trim::All)
        .from_reader(raw);
    verify_columns(&mut csv, include_str!("../examples/flows.csv"))?;
    let mut values = BTreeMap::new();
    let mut meta = None;
    let mut saved = 0;
    for (i, row) in csv.deserialize::<Row>().enumerate() {
        let r = row.map_err(|_| format!("CSV 第 {} 条记录格式错误", i + 1))?;
        let asof = identity(&r.source, &r.thscode, &r.asof, c, t)?;
        let key = (r.source, asof);
        if meta.as_ref().is_some_and(|m| m != &key) {
            return Err("单个文件必须是同一来源和同一时点".into());
        }
        meta = Some(key);
        if r.main_net_yuan
            .is_some_and(|n| !n.is_finite() || n.abs() > 1e15)
        {
            return Err("金额无效".into());
        }
        if r.main_net_yuan.is_some() {
            saved += 1
        }
        if values.insert(r.thscode, r.main_net_yuan).is_some() {
            return Err("重复标的".into());
        }
    }
    let (source, (asof, age)) = meta.ok_or("资金文件为空")?;
    if saved == 0 {
        return Err("没有有效主力净额".into());
    }
    Ok(
        json!({"source":source,"asof":asof,"age_seconds":age,"covered":saved,"total":c.symbols.len(),"values":values}),
    )
}
fn read(path: &str) -> Result<Vec<u8>> {
    use std::io::Read;
    if !fs::symlink_metadata(path)?.is_file() {
        return Err("仅支持普通 CSV 文件".into());
    }
    let f = fs::File::open(path)?;
    if !f.metadata()?.is_file() || f.metadata()?.len() > 65536 {
        return Err("只允许 64 KiB 以内的普通 CSV 文件".into());
    }
    let mut bytes = Vec::new();
    f.take(65537).read_to_end(&mut bytes)?;
    if bytes.len() > 65536 {
        return Err("CSV 过大".into());
    }
    Ok(bytes)
}
fn pair(c: &Config, t: Time) -> Result<Vec<V>> {
    let raw = read("state/supplement-flow-pair.json")?;
    let doc: V = serde_json::from_slice(&raw)?;
    let mut summary = parse(
        doc["main"].as_str().ok_or("资金流快照无主数据")?.as_bytes(),
        c,
        t,
    )?;
    if !doc["tiers"].is_null() {
        let mut tiers = parse_tiers(
            doc["tiers"].as_str().ok_or("分档格式错误")?.as_bytes(),
            c,
            t,
        )?;
        if tiers["asof"] != summary["asof"] || tiers["source"] != summary["source"] {
            return Err("同批次资金流来源或日期不一致".into());
        }
        attach(&mut summary, &mut tiers, c);
    }
    Ok(vec![summary])
}

fn attach(group: &mut V, item: &mut V, c: &Config) {
    group["coverage"] = item["coverage"].take();
    group["levels"] = item["levels"].take();
    group["level_covered"] = item["covered"].take();
    for s in &c.symbols {
        if group["values"].get(s).is_none() {
            group["values"][s] = V::Null
        }
    }
}
pub fn snapshot(c: &Config) -> V {
    let t = now();
    let mut groups = vec![];
    for (label, main, levels) in [
        ("本地授权", LOCAL, LOCAL_TIERS),
        ("补充来源", ONLINE, ONLINE_TIERS),
    ] {
        if main == ONLINE && std::path::Path::new("state/supplement-flow-pair.json").exists() {
            match pair(c, t) {
                Ok(items) => {
                    for mut item in items {
                        item["kind"] = json!(label);
                        groups.push(item)
                    }
                }
                Err(_) => groups
                    .push(json!({"kind":label,"error":"补充资金快照校验失败，请检查自选与文件"})),
            }
            continue;
        }
        if std::path::Path::new(main).exists() {
            let mut group = read(main)
                .and_then(|b| parse(&b, c, t))
                .unwrap_or_else(|_| json!({"error":"文件与当前自选不匹配或格式异常"}));
            group["kind"] = json!(label);
            groups.push(group)
        }
        if std::path::Path::new(levels).exists() {
            let mut item = read(levels)
                .and_then(|b| parse_tiers(&b, c, t))
                .unwrap_or_else(|_| json!({"error":"分档文件与当前自选不匹配或格式异常"}));
            item["kind"] = json!(label);
            if item["levels"].is_object()
                && let Some(group) = groups.iter_mut().find(|g| {
                    g["source"] == item["source"]
                        && g["kind"] == item["kind"]
                        && g["asof"] == item["asof"]
                })
            {
                attach(group, &mut item, c)
            } else {
                groups.push(item)
            }
        }
    }
    if std::path::Path::new(moneyflow::FILE).exists() {
        let mut data = read(moneyflow::FILE)
            .and_then(|b| parse_tiers(&b, c, t))
            .unwrap_or_default();
        if data["source"] != moneyflow::SOURCE {
            data = json!({"error":"moneyflow 文件与自选或来源不匹配"})
        }
        data["kind"] = json!("本地导出");
        data["basis"] = json!("主动买卖额 · 全部为日级记录，净额未推导");
        groups.push(data);
    }
    if std::path::Path::new(export::FILE).exists() {
        match read(export::FILE).and_then(|b| export::parse_json(&b, c, t)) {
            Ok((items, summary)) => {
                groups.extend(items);
                if let Some(n) = summary["undated"]
                    .as_u64()
                    .zip(summary["empty"].as_u64())
                    .map(|(a, b)| a + b)
                    .filter(|n| *n > 0)
                {
                    groups.push(json!({"kind":"本地分时快照","notice":format!("{n} 份记录无有效时点或数值，已单列"),"values":{},"summary":summary}));
                }
            }
            Err(_) => groups.push(json!({"kind":"本地分时快照","error":"快照文件或自选范围无效"})),
        }
    }
    if let Ok(raw) = read("state/supplement-flow-status.json")
        && let Ok(info) = serde_json::from_slice::<V>(&raw)
    {
        let mut msg = refresh_message(&info).to_owned();
        let (retry, level) = match flow_limit(t) {
            Ok(pair) => pair,
            Err(_) => {
                msg = "冷却记录异常 · 暂停请求".into();
                (None, None)
            }
        };
        if let Some(until) = retry {
            if let Some(n) = level.filter(|n| *n > 0) {
                msg += &format!(" · 限流退避第 {n} 级");
            }
            msg += &format!(" · 冷却至 {}", until.format("%m-%d %H:%M:%S"));
        }
        let requested = info
            .get("last_requested")
            .and_then(V::as_str)
            .and_then(|s| s.parse::<Time>().ok())
            .filter(|x| *x <= t + Duration::seconds(10))
            .map(|x| x.with_timezone(t.offset()).to_rfc3339());
        let mut found = false;
        for group in groups.iter_mut().filter(|g| g["kind"] == "补充来源") {
            group["refresh"] = json!(msg);
            group["checked"] = info["checked"].clone();
            group["last_requested"] = json!(requested);
            group["attempts"] = json!(info["attempts"].as_u64());
            group["retry_after"] = json!(retry.map(|x| x.to_rfc3339()));
            group["backoff_level"] = json!(level);
            found = true
        }
        if !found && !rows(&info["issues"]).is_empty() {
            groups.push(json!({"kind":"补充来源","error":msg}));
        }
    }
    json!(groups)
}
fn flow_limit(t: Time) -> Result<(Option<Time>, Option<u64>)> {
    fn present(path: &str) -> Result<bool> {
        let p = std::path::Path::new(path);
        if p.is_symlink() {
            return Err("冷却记录异常".into());
        }
        Ok(p.try_exists()?)
    }
    let epoch = "state/eastmoney.cooldown";
    let sidecar = "state/eastmoney-backoff.json";
    let mut end = 0.;
    let mut level = None;
    if present(epoch)? {
        let value = provider::read_limited(std::path::Path::new(epoch), 64)?
            .trim()
            .parse::<f64>()?;
        if !value.is_finite() || value < 0. {
            return Err("冷却记录异常".into());
        }
        end = value;
    }
    if present(sidecar)? {
        let raw = provider::read_limited(std::path::Path::new(sidecar), 1024)?;
        let item: V = serde_json::from_str(&raw)?;
        let n = item["backoff_level"].as_u64().ok_or("冷却状态异常")?;
        let until = item["until"].as_f64().ok_or("冷却状态异常")?;
        if n > 6
            || until < 0.
            || (n > 0 && until == 0.)
            || item.as_object().is_none_or(|v| v.len() != 2)
        {
            return Err("冷却状态异常".into());
        }
        end = end.max(until);
        level = Some(n);
    }
    if end >= 253402272000. {
        return Err("冷却时间异常".into());
    }
    Ok((
        stamp(&json!((end * 1000.).ceil() as i64)).filter(|v| *v > t),
        level,
    ))
}

fn refresh_message(info: &V) -> &'static str {
    let issues = rows(&info["issues"]);
    if issues.iter().any(|v| v == "invalid_cooldown") {
        "冷却记录异常 · 暂停请求"
    } else if issues.iter().any(|v| v == "invalid_cache") {
        "缓存校验失败 · 暂停请求"
    } else if issues.iter().any(|v| v == "partial_revision") {
        "分档修订不完整 · 保留原记录"
    } else if issues.iter().any(|v| v == "cooldown") {
        "上次检查处于冷却期 · 零请求"
    } else if issues.iter().any(|v| v == "Push2RateLimitError") {
        if info["result"]["changed"].as_u64().unwrap_or(0) == 0 {
            "资金来源限流 · 暂无新数据"
        } else {
            "资金来源限流 · 部分更新"
        }
    } else if !issues.is_empty() {
        if info["result"]["changed"].as_u64().unwrap_or(0) == 0 {
            "未能刷新 · 仅供回看"
        } else {
            "存在缺失 · 部分更新"
        }
    } else if info["result"]["day"].is_string()
        && info["close_verified"] == true
        && info["result"]["day"] != info["latest_allowed"]
    {
        "未取得当日日级结果"
    } else {
        "日级快照"
    }
}
pub fn cli(c: &Config) -> Result<()> {
    let args = env::args().skip(2).collect::<Vec<_>>();
    if let [verb, path] = args.as_slice()
        && matches!(verb.as_str(), "verify-json" | "import-json")
    {
        return export::command(path, c, verb == "import-json");
    }
    if let [verb, path, rest @ ..] = args.as_slice()
        && matches!(verb.as_str(), "verify-moneyflow" | "import-moneyflow")
    {
        if rest.len() > 1 {
            return Err("只允许指定一个交易日".into());
        }
        return moneyflow::run(
            c,
            path,
            rest.first().map(String::as_str),
            verb == "import-moneyflow",
        );
    }
    match args.as_slice() {
        [] => (),
        [verb, path]
            if matches!(
                verb.as_str(),
                "import" | "verify" | "import-levels" | "verify-levels"
            ) =>
        {
            let raw = read(path)?;
            let levels = verb.ends_with("-levels");
            let mut view = if levels {
                parse_tiers(&raw, c, now())?
            } else {
                parse(&raw, c, now())?
            };
            if verb.starts_with("verify") {
                // Verification reports counts only. No raw amounts or identifiers.
                for field in ["levels", "values", "source"] {
                    view.as_object_mut().unwrap().remove(field);
                }
                outln!("{}", serde_json::to_string_pretty(&view)?);
                return Ok(());
            }
            save(
                if levels { LOCAL_TIERS } else { LOCAL },
                std::str::from_utf8(&raw)?,
            )?;
        }
        _ => return Err("flows [import|verify|import-levels|verify-levels 文件路径]".into()),
    }
    outln!("{}", serde_json::to_string_pretty(&snapshot(c))?);
    Ok(())
}
#[test]
fn contract() {
    let c: Config = toml::from_str(include_str!("../fins.example.toml")).unwrap();
    let t: Time = "2026-12-25T13:00:00+08:00".parse().unwrap();
    let run = |rows: &str| {
        parse(
            format!("{}{rows}", include_str!("../examples/flows.csv")).as_bytes(),
            &c,
            t,
        )
    };
    let ok = run("demo,601398.SH,2026-12-24,0\ndemo,000002.SZ,2026-12-24,").unwrap();
    assert_eq!(ok["covered"], 1);
    assert!(ok["age_seconds"].is_null());
    assert!(ok["values"]["000002.SZ"].is_null());
    assert_eq!(
        run("demo,601398.SH,2026-12-25T04:00:00Z,-1.23").unwrap()["age_seconds"],
        3600
    );
    for extra in [
        "demo,601398.SH,2026-12-24,1",
        "demo,000002.SZ,2026-12-25,2",
        "demo,000002.SZ,2026-12-24,NaN",
        "other,000002.SZ,2026-12-24,1",
        "demo,000002.SZ,2027-01-01,1",
    ] {
        assert!(run(&format!("demo,601398.SH,2026-12-24,0\n{extra}")).is_err())
    }
}

#[test]
fn levels_are_explicit_and_do_not_impute() {
    let c: Config = toml::from_str(include_str!("../fins.example.toml")).unwrap();
    let t: Time = "2026-12-25T13:00:00+08:00".parse().unwrap();
    let run = |r: &str| {
        parse_tiers(
            format!("{}{r}", include_str!("../examples/flow_levels.csv")).as_bytes(),
            &c,
            t,
        )
    };
    let row = "sample,601398.SH,2026-12-24,large,0,9,-9";
    let partial = run(&format!("{row}\nsample,601398.SH,2026-12-24,small,,,0")).unwrap();
    assert_eq!(partial["covered"], 1);
    assert_eq!(partial["coverage"]["net"], 2);
    assert_eq!(partial["coverage"]["expected"], 12);
    assert!(partial["values"]["601398.SH"].is_null());
    assert!(partial["levels"]["601398.SH"]["small"]["inflow"].is_null());
    assert_eq!(partial["levels"]["601398.SH"]["small"]["net"], 0.);
    for bad in [
        row,
        "other,601398.SH,2026-12-24,medium,1,2,-1",
        "sample,601398.SH,2026-12-24,small,1,4,2",
        "sample,601398.SH,2026-12-24,small,-1,4,-5",
        "sample,601398.SH,2026-12-24,invalid,1,2,-1",
        "sample,601398.SH,2026-12-23,medium,,,3",
    ] {
        assert!(run(&format!("{row}\n{bad}")).is_err())
    }
}

#[test]
fn source_messages_do_not_claim_freshness_on_zero_requests() {
    assert!(refresh_message(&json!({"issues":["cooldown"]})).contains("零请求"));
    assert!(refresh_message(&json!({"issues":["invalid_cache"]})).contains("暂停请求"));
    assert!(refresh_message(&json!({"issues":["partial_revision"]})).contains("保留原记录"));
    assert!(
        refresh_message(&json!({"issues":["Push2RateLimitError"],"result":{"changed":0}}))
            .contains("暂无新数据")
    );
}
