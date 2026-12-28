//! Offline-only import of authorized tier snapshots. No remote calls or credentials.
use super::*;
use std::collections::BTreeSet;

pub(super) const FILE: &str = "state/local-tier-snapshots.json";
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Export {
    source: String,
    snapshots: Vec<Snapshot>,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    thscode: String,
    data: Data,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Data {
    timestamp: Option<i64>,
    super_large: TierAmount,
    large: TierAmount,
    medium: TierAmount,
    small: TierAmount,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct TierAmount {
    inflow_amount: Option<f64>,
    outflow_amount: Option<f64>,
    net_amount: Option<f64>,
}

pub(super) fn parse_json(raw: &[u8], c: &Config, t: Time) -> Result<(Vec<V>, V)> {
    let file: Export = serde_json::from_slice(raw).map_err(|_| "快照 JSON 字段或类型无效")?;
    if file.snapshots.is_empty()
        || file.snapshots.len() > c.symbols.len()
        || file.source.trim() != file.source
        || file.source.is_empty()
        || file.source.chars().count() > 64
        || file.source.chars().any(char::is_control)
    {
        return Err("来源或快照数量无效".into());
    }
    let mut seen = BTreeSet::new();
    let mut batches = BTreeMap::<i64, Vec<(&str, &Data)>>::new();
    let mut undated = 0;
    let mut empty = 0;
    for row in &file.snapshots {
        if !seen.insert(row.thscode.as_str()) {
            return Err("快照代码重复".into());
        }
        if !c.symbols.contains(&row.thscode) {
            return Err("快照与当前自选不匹配".into());
        }
        let Some(ms) = row.data.timestamp else {
            if row.data.parts().iter().any(|p| p.has_value()) {
                return Err("有金额但缺少时间的快照不能导入".into());
            }
            undated += 1;
            continue;
        };
        if !(1_000_000_000_000..10_000_000_000_000).contains(&ms) {
            return Err("快照时间应为毫秒".into());
        }
        let at = stamp(&json!(ms)).ok_or("快照时间无效")?;
        if at > t + Duration::seconds(10) {
            return Err("资金时间超前".into());
        }
        if !row.data.parts().iter().any(|p| p.has_value()) {
            empty += 1;
            continue;
        }
        batches
            .entry(ms)
            .or_default()
            .push((&row.thscode, &row.data));
    }
    let mut groups = vec![];
    for (ms, items) in batches.into_iter().rev() {
        let time = stamp(&json!(ms)).ok_or("无效时间")?.to_rfc3339();
        let mut writer = csv::Writer::from_writer(vec![]);
        writer.write_record(
            include_str!("../../examples/flow_levels.csv")
                .trim()
                .split(','),
        )?;
        for (code, data) in items {
            for ((tier, _), v) in TIERS.into_iter().zip(data.parts()) {
                writer.serialize((
                    &file.source,
                    code,
                    &time,
                    tier,
                    v.inflow_amount,
                    v.outflow_amount,
                    v.net_amount,
                ))?;
            }
        }
        let mut group = parse_tiers(&writer.into_inner()?, c, t)?;
        group["kind"] = json!("本地分时快照");
        group["timestamp"] = json!(ms);
        // One code belongs to at most one timestamp. Avoid multiplying the
        // watchlist or repeating another symbol's timestamp on the dashboard.
        let symbols: Vec<_> = group["levels"]
            .as_object()
            .ok_or("分档错误")?
            .keys()
            .cloned()
            .collect();
        group["values"]
            .as_object_mut()
            .ok_or("缺少代码")?
            .retain(|k, _| symbols.contains(k));
        groups.push(group);
    }
    let summary = json!({"total":c.symbols.len(),"provided":seen.len(),"groups":groups.len(),
        "undated":undated,"empty":empty,"usable":seen.len()-undated-empty,
        "covered_fields_by_time":groups.iter().map(|g|json!({"asof":g["asof"],"covered":g["covered"],"coverage":g["coverage"]})).collect::<Vec<_>>()});
    Ok((groups, summary))
}

impl Data {
    fn parts(&self) -> [&TierAmount; 4] {
        [&self.super_large, &self.large, &self.medium, &self.small]
    }
}
impl TierAmount {
    fn has_value(&self) -> bool {
        self.inflow_amount.is_some() || self.outflow_amount.is_some() || self.net_amount.is_some()
    }
}

pub(super) fn command(path: &str, c: &Config, import: bool) -> Result<()> {
    let raw = read(path)?;
    let (groups, mut report) = parse_json(&raw, c, now())?;
    if import {
        if groups.is_empty() {
            return Err("无有效时点和金额，未更改快照".into());
        }
        fs::create_dir_all("state")?;
        save(FILE, std::str::from_utf8(&raw)?)?;
    }
    report["imported"] = json!(import);
    report["authorization_verified"] = json!(false);
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}
