//! Optional local data. Never include these records in model input or trading rules.
use super::*;
use chrono::NaiveDate;
use std::collections::BTreeMap;
const LOCAL: &str = "state/local-flows.csv";
const ONLINE: &str = "state/supplement-flows.csv";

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
    let mut values = BTreeMap::new();
    let mut meta = None;
    let mut saved = 0;
    for (i, row) in csv.deserialize::<Row>().enumerate() {
        let r = row.map_err(|_| format!("CSV 第 {} 条记录格式错误", i + 1))?;
        if r.source.is_empty()
            || r.source.chars().count() > 64
            || r.source.chars().any(char::is_control)
            || !c.symbols.contains(&r.thscode)
        {
            return Err(format!("第 {} 条来源或自选代码无效", i + 1).into());
        }
        let asof = if r.asof.len() == 10 {
            let day = NaiveDate::parse_from_str(&r.asof, "%Y-%m-%d")?;
            if day > t.date_naive() {
                return Err("资金日期超前".into());
            }
            (day.to_string(), None)
        } else {
            let at = Time::parse_from_rfc3339(&r.asof)?.with_timezone(t.offset());
            if at > t + Duration::seconds(10) {
                return Err("资金时间超前".into());
            }
            (at.to_rfc3339(), Some((t - at).num_seconds().max(0)))
        };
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
    let f = fs::File::open(path)?;
    if !f.metadata()?.is_file() || f.metadata()?.len() > 65536 {
        return Err("只允许 64 KiB 以内的普通 CSV 文件".into());
    }
    Ok(fs::read(path)?)
}
pub fn snapshot(c: &Config) -> V {
    let t = now();
    let mut groups = vec![];
    for (label, path) in [("本地授权", LOCAL), ("补充来源", ONLINE)] {
        if !std::path::Path::new(path).exists() {
            continue;
        }
        let mut item = match read(path).and_then(|raw| parse(&raw, c, t)) {
            Ok(data) => data,
            Err(_) => json!({"error":"文件与当前自选不匹配或格式异常"}),
        };
        item["kind"] = json!(label);
        groups.push(item)
    }
    json!(groups)
}
pub fn cli(c: &Config) -> Result<()> {
    let args = env::args().skip(2).collect::<Vec<_>>();
    match args.as_slice() {
        [] => (),
        [verb, path] if verb == "import" => {
            let raw = read(path)?;
            parse(&raw, c, now())?;
            save(LOCAL, std::str::from_utf8(&raw)?)?;
        }
        _ => return Err("flows [import 文件路径]".into()),
    }
    println!("{}", serde_json::to_string_pretty(&snapshot(c))?);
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
