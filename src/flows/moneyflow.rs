//! Local, user-authorized Tushare moneyflow CSV exports only. No remote API.
use super::*;
use std::{collections::BTreeSet, io::Read, path::Path};

pub(super) const FILE: &str = "state/local-moneyflow.csv";
pub(super) const SOURCE: &str = "Tushare / moneyflow";
const FIELDS: [(&str, &str); 4] = [
    ("sm", "small"),
    ("md", "medium"),
    ("lg", "large"),
    ("elg", "super_large"),
];
const MAX_SIZE: u64 = 32 * 1024 * 1024;

fn day(value: &str) -> Result<NaiveDate> {
    if value.len() != 8 || !value.bytes().all(|c| c.is_ascii_digit()) {
        return Err("交易日须为 YYYYMMDD".into());
    }
    NaiveDate::parse_from_str(value, "%Y%m%d").map_err(|_| "无效的交易日".into())
}

// One 万元 is one million fen. Avoid floating point rounding during conversion.
fn to_yuan(value: &str) -> Result<String> {
    if value.is_empty() || value.eq_ignore_ascii_case("null") || value.eq_ignore_ascii_case("nan") {
        return Ok(String::new());
    }
    let (integer, decimals) = value.split_once('.').unwrap_or((value, ""));
    if integer.is_empty()
        || !integer
            .bytes()
            .chain(decimals.bytes())
            .all(|b| b.is_ascii_digit())
        || decimals.trim_end_matches('0').len() > 6
    {
        return Err("只接受非负十进制万元金额，精度不能细于分".into());
    }
    let units = integer.parse::<u64>().map_err(|_| "金额过大")?;
    let fraction = format!("{:0<6}", decimals.trim_end_matches('0')).parse::<u64>()?;
    let cents = units
        .checked_mul(1_000_000)
        .and_then(|x| x.checked_add(fraction))
        .filter(|x| *x <= 100_000_000_000_000_000)
        .ok_or("金额过大")?;
    Ok(format!("{}.{:02}", cents / 100, cents % 100))
}

fn convert(input: impl Read, c: &Config, t: Time, selected: Option<&str>) -> Result<Vec<u8>> {
    let requested = selected.map(day).transpose()?;
    if requested.is_some_and(|value| value > t.date_naive()) {
        return Err("日期超前".into());
    }
    let mut rdr = csv::ReaderBuilder::new()
        .trim(csv::Trim::All)
        .from_reader(input);
    let cols = rdr.headers()?.clone();
    let find = |name: &str| -> Result<usize> {
        let indices: Vec<_> = cols
            .iter()
            .enumerate()
            .filter_map(|(i, v)| (v == name).then_some(i))
            .collect();
        if indices.len() != 1 {
            return Err(format!("缺少或重复列 {name}").into());
        }
        Ok(indices[0])
    };
    let symbol = find("ts_code")?;
    let date_col = find("trade_date")?;
    let mut keys = vec![];
    for (field, kind) in FIELDS {
        keys.push((
            find(&format!("buy_{field}_amount"))?,
            find(&format!("sell_{field}_amount"))?,
            kind,
        ))
    }
    let mut output = csv::Writer::from_writer(vec![]);
    output.write_record(
        include_str!("../../examples/flow_levels.csv")
            .trim()
            .split(','),
    )?;
    let mut seen = BTreeSet::new();
    let mut session = None;
    for (n, record) in rdr.records().enumerate() {
        let row = record.map_err(|_| format!("moneyflow 第 {} 条格式错误", n + 1))?;
        let id = &row[symbol];
        if !c.symbols.iter().any(|s| s == id) {
            continue;
        }
        let date = day(&row[date_col])?;
        if requested.is_some_and(|v| v != date) {
            continue;
        }
        if date > t.date_naive() {
            return Err("日期超前".into());
        }
        if session.is_some_and(|v| v != date) {
            return Err("包含多个交易日，请明确指定 YYYYMMDD".into());
        }
        session = Some(date);
        if !seen.insert(id.to_owned()) {
            return Err("同交易日自选记录重复".into());
        }
        let asof = date.to_string();
        for &(buy, sell, tier) in &keys {
            let inflow = to_yuan(&row[buy])?;
            let outflow = to_yuan(&row[sell])?;
            // The vendor's L2 net metric has a separate definition. Do not derive it.
            output.write_record([SOURCE, id, &asof, tier, &inflow, &outflow, ""])?;
        }
    }
    if seen.is_empty() {
        return Err("未找到所选交易日的自选记录".into());
    }
    Ok(output.into_inner()?)
}

pub(super) fn normalized(
    c: &Config,
    path: &str,
    selected: Option<&str>,
    t: Time,
) -> Result<Vec<u8>> {
    let path = Path::new(path);
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || meta.len() > MAX_SIZE {
        return Err("仅接受 32 MiB 内普通 CSV 文件".into());
    }
    let mut input = fs::File::open(path)?.take(MAX_SIZE + 1);
    let bytes = convert(&mut input, c, t, selected)?;
    if input.limit() == 0 {
        return Err("导出文件过大".into());
    }
    Ok(bytes)
}

pub(super) fn run(c: &Config, path: &str, selected: Option<&str>, import: bool) -> Result<()> {
    let t = now();
    let bytes = normalized(c, path, selected, t)?;
    let parsed = parse_tiers(&bytes, c, t)?;
    if import {
        save(FILE, std::str::from_utf8(&bytes)?)?
    }
    println!(
        "{}",
        json!({"asof":parsed["asof"],"covered":parsed["covered"],"total":parsed["total"],
        "coverage":parsed["coverage"],"imported":import,"age_seconds":null,"unit":"CNY",
        "basis":"按主动买卖额分档，未推算主力净额"})
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn amount_precision() {
        for (x, y) in [
            ("0", "0.00"),
            ("1.23", "12300.00"),
            ("0.000001", "0.01"),
            ("2.0000000", "20000.00"),
            ("", ""),
            ("null", ""),
        ] {
            assert_eq!(to_yuan(x).unwrap(), y);
        }
        for bad in ["-1", "1e9", "0.0000001", "=1+1", "100000000001", "∞"] {
            assert!(to_yuan(bad).is_err())
        }
    }
    #[test]
    fn contract() {
        let c: Config = toml::from_str(include_str!("../../fins.example.toml")).unwrap();
        let t: Time = "2026-12-25T16:00:00+08:00".parse().unwrap();
        let heading = include_str!("../../examples/moneyflow.csv").trim();
        let row = "601398.SH,20261224,0,1.25,2.0,2.01,0.000001,,50,20,99999";
        let other = row.replace("20261224", "20261223");
        let input = format!("{heading},net_mf_amount\n{row}\n{other}\n");
        assert!(convert(input.as_bytes(), &c, t, None).is_err());
        let output = convert(input.as_bytes(), &c, t, Some("20261224")).unwrap();
        let d = parse_tiers(&output, &c, t).unwrap();
        assert_eq!(d["covered"], 1);
        assert_eq!(d["coverage"]["inflow"], 4);
        assert_eq!(d["coverage"]["outflow"], 3);
        assert_eq!(d["coverage"]["net"], 0);
        assert_eq!(d["levels"]["601398.SH"]["large"]["inflow"], 0.01);
        assert_eq!(d["levels"]["601398.SH"]["small"]["outflow"], 12500.);
        assert!(d["levels"]["601398.SH"]["super_large"]["net"].is_null());
        assert!(d["values"]["601398.SH"].is_null());
        let duplicate = input.replace("20261223", "20261224");
        assert!(convert(duplicate.as_bytes(), &c, t, None).is_err());
        assert!(
            convert(
                input.replace("buy_sm_amount", "buy_sm_vol").as_bytes(),
                &c,
                t,
                None
            )
            .is_err()
        );
        assert!(convert(input.as_bytes(), &c, t, Some("20270101")).is_err());
    }
}
