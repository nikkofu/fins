//! Read-only, seven Shanghai launch dates. Only reconciled ledgers may
//! contribute counts. Never keep a week's prompts or replies in memory.
use super::*;
use chrono::NaiveDate;

#[derive(Default)]
struct Statistics {
    usage: Group,
    usable: u64,
    timeouts: u64,
    zeros: u64,
    usable_billed: u64,
    usable_peak: Option<u64>,
}
impl Statistics {
    fn add(&mut self, entry: &V, pending: bool) -> Result<()> {
        self.usage.add(entry, pending)?;
        if pending {
            return Ok(());
        }
        let total = entry["usage"]["total"].as_u64();
        self.zeros += u64::from(total == Some(0));
        self.timeouts += u64::from(entry["ok"] == false && entry["failure"] == "timeout");
        if entry["ok"] == true
            && entry["superseded"] != true
            && entry["failure"].is_null()
            && entry["answer"]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty())
        {
            self.usable += 1;
            if let Some(n) = total {
                self.usable_billed += 1;
                self.usable_peak = Some(self.usable_peak.unwrap_or_default().max(n));
            }
        }
        Ok(())
    }
    fn summary(&self) -> V {
        let mut data = self.usage.summary();
        data["usable"] = json!(self.usable);
        data["timeouts"] = json!(self.timeouts);
        data["zero_receipts"] = json!(self.zeros);
        data["usable_receipts"] = json!(self.usable_billed);
        data["usable_peak"] = json!(self.usable_peak);
        data
    }
}

#[derive(Ord, PartialOrd, Eq, PartialEq)]
struct Key {
    role: String,
    provider: String,
    model: String,
    thinking: Option<String>,
}
impl Key {
    fn from_row(role: &str, value: &V) -> Option<Self> {
        let provider = value["provider"].as_str()?;
        let model = value["model"].as_str()?;
        let thinking = value["thinking"].as_str();
        if !agents::ROLES.contains(&role)
            || !matches!(provider, "codex" | "agy" | "opencode")
            || model.len() > 256
            || model
                .chars()
                .any(|ch| ch.is_control() || ch.is_whitespace())
            || (value.get("thinking").is_some()
                && !matches!(
                    thinking,
                    Some("" | "low" | "medium" | "high" | "xhigh" | "max")
                ))
        {
            return None;
        }
        Some(Self {
            role: role.into(),
            provider: provider.into(),
            model: model.into(),
            thinking: thinking.map(str::to_owned),
        })
    }
}

pub(crate) fn report(end: NaiveDate, demo: Option<(&str, &V)>) -> Result<V> {
    let start = end
        .checked_sub_signed(Duration::days(6))
        .ok_or("无效日期范围")?;
    let mut groups = BTreeMap::<Key, Statistics>::new();
    let mut total = Statistics::default();
    let mut days = Vec::with_capacity(7);
    let mut included = 0;
    let mut invalid = 0;
    let mut ungrouped = 0;
    for n in 0..7 {
        let day = (start + Duration::days(n)).format("%Y%m%d").to_string();
        let loaded = if let Some((label, data)) = demo {
            Ok((day == label).then(|| data.clone()))
        } else {
            load_ledger(&day)
        };
        let (status, data) = match loaded {
            Ok(Some(v)) => match summarize(&day, &v) {
                Ok(proof) if proof["integrity"]["state"] == "matched" => ("matched", Some(v)),
                Ok(proof) if proof["integrity"]["state"] == "partial" => ("partial", None),
                Ok(_) => ("conflict", None),
                Err(_) => ("invalid", None),
            },
            Ok(None) => ("absent", None),
            Err(_) => ("invalid", None),
        };
        days.push(json!({"day":day,"state":status}));
        invalid += u64::from(matches!(status, "conflict" | "invalid"));
        let Some(data) = data else { continue };
        included += 1;
        let mut add = |role: &str, row: &V, pending: bool| -> Result<()> {
            total.add(row, pending)?;
            if let Some(key) = Key::from_row(role, row) {
                groups.entry(key).or_default().add(row, pending)?;
            } else {
                ungrouped += 1
            }
            Ok(())
        };
        for entry in rows(&data["history"]) {
            add(
                entry["role"].as_str().unwrap_or_default(),
                &entry["result"],
                false,
            )?;
        }
        for entry in data["pending"]
            .as_object()
            .into_iter()
            .flat_map(|m| m.values())
        {
            add(entry["role"].as_str().unwrap_or_default(), entry, true)?;
        }
    }
    let rows = groups
        .into_iter()
        .map(|(k, g)| {
            json!({"role":k.role,"provider":k.provider,
        "model":k.model,"thinking":k.thinking,"usage":g.summary()})
        })
        .collect::<Vec<_>>();
    Ok(
        json!({"scope":"seven_shanghai_launch_days","start":start.format("%Y%m%d").to_string(),
        "end":end.format("%Y%m%d").to_string(),"days":days,"matched_days":included,
        "invalid_days":invalid,"ungrouped":ungrouped,"groups":rows,
        "details":(included>0).then(||total.summary()),"read_only":true}),
    )
}

pub fn run(end: NaiveDate) -> Result<()> {
    let report = report(end, None)?;
    outln!("{}", serde_json::to_string_pretty(&report)?);
    if report["invalid_days"] != 0 {
        return Err("已排除异常日账本，请逐日核对".into());
    }
    Ok(())
}
