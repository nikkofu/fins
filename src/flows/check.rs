//! Read-only inventory. Keep amounts out of diagnostics and distinguish
//! fields missing in a file from those not part of its measurement.
use super::*;
use std::path::Path;

const ARGS: &str = "flows check [--snapshots 文件 | --main 文件 | --levels 文件 | --moneyflow 文件 [YYYYMMDD]] [--details] [--json]";

#[derive(Clone, Copy, PartialEq)]
enum Format {
    Main,
    Levels,
    Money,
    Supplement,
}

fn preview(c: &Config, t: Time, kind: Format, path: &str, day: Option<&str>) -> Result<V> {
    match kind {
        Format::Main => parse(&read(path)?, c, t),
        Format::Levels => parse_tiers(&read(path)?, c, t),
        Format::Money => parse_tiers(&moneyflow::normalized(c, path, day, t)?, c, t),
        Format::Supplement => Err(ARGS.into()),
    }
}

fn inventory(c: &Config, group: &V, kind: Format, label: &str, details: bool) -> V {
    let main = kind == Format::Main || kind == Format::Supplement;
    let tiers = kind != Format::Main;
    let dimensions = &[("inflow", "流入"), ("outflow", "流出"), ("net", "净额")];
    let mut fields = Vec::new();
    let mut gaps = Vec::new();
    let mut complete = true;
    if main {
        let missing: Vec<_> = c
            .symbols
            .iter()
            .filter(|s| !group["values"][*s].is_number())
            .collect();
        fields.push(json!({"key":"main","name":"主力净额","present":c.symbols.len()-missing.len(),"expected":c.symbols.len()}));
        complete &= missing.is_empty();
        if details {
            gaps.extend(
                missing
                    .into_iter()
                    .map(|s| json!({"symbol":s,"field":"主力净额"})),
            );
        }
    }
    if tiers {
        for (key, standard) in dimensions {
            let title = match (kind, *key) {
                (Format::Money, "net") => continue,
                (Format::Money, "inflow") => "主动买入",
                (Format::Money, "outflow") => "主动卖出",
                (Format::Supplement, "inflow" | "outflow") => continue,
                _ => *standard,
            };
            let mut present = 0;
            for s in &c.symbols {
                for (tier, name) in TIERS {
                    if group["levels"][s][tier][key].is_number() {
                        present += 1;
                    } else if details {
                        gaps.push(json!({"symbol":s,"field":title,"tier":name}));
                    }
                }
            }
            let expected = c.symbols.len() * TIERS.len();
            complete &= present == expected;
            fields.push(json!({"key":key,"name":title,"present":present,"expected":expected}));
        }
    }
    let note = match kind {
        Format::Main => "仅主力净额",
        Format::Money => "四档主动买卖额，未推导主力净额",
        Format::Levels => "四档流入、流出与净额，各列独立核对",
        Format::Supplement => "东方财富日级主力及分档净额，无分档流入、流出",
    };
    let mut line = json!({"kind":label,"state":if complete{"complete"}else{"partial"},
        "basis":note,"asof":group["asof"],"age_seconds":group["age_seconds"],"fields":fields,
        "unit":"CNY","refresh":group["refresh"],"retry_after":group["retry_after"]});
    if kind == Format::Supplement {
        line["backoff_level"] = group["backoff_level"].clone();
    }
    if details {
        line["gaps"] = json!(gaps);
        line["source"] = group["source"].clone();
    }
    line
}

fn failed(label: &str, reason: &str) -> V {
    json!({"kind":label,"state":"invalid","reason":reason})
}
fn diagnosis(reason: &str) -> &'static str {
    if reason.contains("多个交易日") {
        "含多个交易日，请用 --moneyflow 文件 YYYYMMDD 选择"
    } else if reason.contains("重复") {
        "发现重复代码、档位或列名"
    } else if reason.contains("超前") {
        "观察时间超前"
    } else if reason.contains("金额") || reason.contains("流入减流出") {
        "金额缺失、格式或收支核对失败"
    } else if reason.contains("普通") || reason.contains("过大") {
        "文件类型或大小不符"
    } else if reason.contains("自选") {
        "文件与当前自选不匹配"
    } else if reason.contains("表头") || reason.contains("列") {
        "字段不符合模板"
    } else {
        "文件不可读或记录无效，请使用相应 verify 命令复核"
    }
}

fn inspect(
    c: &Config,
    kind: Format,
    path: &str,
    day: Option<&str>,
    optional: bool,
    details: bool,
) -> V {
    let label = match kind {
        Format::Main => "主力净额文件",
        Format::Levels => "四档资金文件",
        Format::Money => "Tushare 导出",
        Format::Supplement => "补充数据",
    };
    if optional
        && fs::symlink_metadata(Path::new(path))
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    {
        return json!({"kind":label,"state":"absent","expected_path":path});
    }
    match preview(c, now(), kind, path, day) {
        Ok(v) => inventory(c, &v, kind, label, details),
        Err(e) => failed(label, diagnosis(&e.to_string())),
    }
}

fn snapshots(c: &Config, path: &str, details: bool) -> Vec<V> {
    let result = read(path).and_then(|b| export::parse_json(&b, c, now()));
    match result {
        Err(e) => vec![failed("逐股快照文件", diagnosis(&e.to_string()))],
        Ok((groups, summary)) => {
            let mut previews = groups
                .iter()
                .map(|g| inventory(c, g, Format::Levels, "逐股快照文件", details))
                .collect::<Vec<_>>();
            if summary["undated"] != 0 || summary["empty"] != 0 {
                previews.push(json!({"kind":"逐股快照文件","state":"partial","reason":format!(
                    "空时间且无金额 {} 份，有时间但无金额 {} 份",summary["undated"],summary["empty"])}));
            }
            previews
        }
    }
}

fn list(c: &Config, args: &[String], details: bool) -> Result<Vec<V>> {
    if let [flag, path, rest @ ..] = args {
        if flag == "--snapshots" && rest.is_empty() {
            return Ok(snapshots(c, path, details));
        }
        let kind = match flag.as_str() {
            "--main" if rest.is_empty() => Format::Main,
            "--levels" if rest.is_empty() => Format::Levels,
            "--moneyflow" if rest.len() <= 1 => Format::Money,
            _ => return Err(ARGS.into()),
        };
        return Ok(vec![inspect(
            c,
            kind,
            path,
            rest.first().map(String::as_str),
            false,
            details,
        )]);
    }
    if !args.is_empty() {
        return Err(ARGS.into());
    }
    let mut entries = vec![];
    for (kind, path) in [
        (Format::Main, "state/input.csv"),
        (Format::Levels, "state/levels.csv"),
        (Format::Money, "state/moneyflow.csv"),
    ] {
        entries.push(inspect(c, kind, path, None, true, details));
    }
    if fs::symlink_metadata("state/snapshots.json").is_ok() {
        entries.extend(snapshots(c, "state/snapshots.json", details));
    }
    let groups = snapshot(c);
    for g in rows(&groups) {
        let label = clean(&g["kind"]);
        if let Some(msg) = g["notice"].as_str() {
            entries.push(json!({"kind":label,"state":"partial","reason":msg}));
            continue;
        }
        if let Some(error) = g["error"].as_str() {
            entries.push(failed(&label, error));
            continue;
        }
        if label == "本地分时快照" {
            entries.push(inventory(c, g, Format::Levels, "已导入逐股快照", details));
        } else if label == "补充来源" {
            entries.push(inventory(c, g, Format::Supplement, &label, details));
        } else if g["basis"].is_string() {
            entries.push(inventory(c, g, Format::Money, "已导入 Tushare", details));
        } else {
            if g["values"]
                .as_object()
                .is_some_and(|m| m.values().any(V::is_number))
            {
                entries.push(inventory(c, g, Format::Main, "已导入主力净额", details));
            }
            if g["levels"].is_object() {
                entries.push(inventory(c, g, Format::Levels, "已导入四档资金", details));
            }
        }
    }
    Ok(entries)
}

pub(crate) fn run(c: &Config) -> Result<()> {
    let mut flags = env::args().skip(3).collect::<Vec<_>>();
    let json_output = flags.iter().any(|v| v == "--json");
    let details = flags.iter().any(|v| v == "--details");
    flags.retain(|s| !matches!(s.as_str(), "--json" | "--details"));
    let files = list(c, &flags, details)?;
    let failures = files.iter().filter(|v| v["state"] == "invalid").count();
    if json_output {
        outln!(
            "{}",
            serde_json::to_string_pretty(&json!({"read_only":true,"authorization_verified":false,
            "invalid":failures,"sources":files}))?
        );
    } else {
        outln!("FINS  /  资金预检   只读 · 未核实授权 · 无金额输出");
        for f in &files {
            let state = match f["state"].as_str() {
                Some("invalid") => "异常",
                Some("absent") => "待提供",
                Some("partial") => "部分",
                _ => "字段齐全",
            };
            out_text!("[{state}] {}", clean(&f["kind"]));
            if f["expected_path"].is_string() {
                outln!("   {}", clean(&f["expected_path"]));
                continue;
            }
            if f["reason"].is_string() {
                outln!("   {}", clean(&f["reason"]));
                continue;
            }
            let latency = f["age_seconds"]
                .as_i64()
                .map(|a| format!("时间差 {a} 秒"))
                .unwrap_or("日级 · 延迟未知".into());
            outln!("   {}   {latency}", clean(&f["asof"]));
            outln!("       {}", clean(&f["basis"]));
            let counts = rows(&f["fields"])
                .iter()
                .map(|v| format!("{} {}/{}", clean(&v["name"]), v["present"], v["expected"]))
                .collect::<Vec<_>>();
            outln!("       {}", counts.join("   "));
            if let Some(msg) = f["refresh"].as_str() {
                outln!("       {msg}");
            }
            if details {
                for gap in rows(&f["gaps"]) {
                    outln!(
                        "       {}   {}{}缺失",
                        clean(&gap["symbol"]),
                        clean(&gap["tier"]),
                        clean(&gap["field"])
                    );
                }
            }
        }
        outln!("只有明确执行 import 系列命令才写入。零值计入覆盖，空值保留未知。");
    }
    if failures > 0 {
        return Err("存在未通过预检的文件，原始资料未改动".into());
    }
    Ok(())
}
