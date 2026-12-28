use super::*;
use std::{collections::BTreeSet, io::BufRead};

fn history_time(v: &V) -> String {
    v.as_str()
        .and_then(|s| s.parse::<Time>().ok())
        .map(|t| {
            t.with_timezone(now().offset())
                .format("%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|| "—".into())
}
fn read_history(day: &str) -> Result<Vec<V>> {
    let mut events = vec![];
    for (kind, path) in [
        ("chief", format!("state/{day}-chief.jsonl")),
        ("采集", format!("state/{day}.jsonl")),
    ] {
        let file = match fs::File::open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        };
        for line in std::io::BufReader::new(file).lines() {
            let mut event: V = serde_json::from_str(&line?)?;
            if kind == "采集" {
                let plan = &event["plan"];
                event = json!({"at":event["time"],"phase":plan["phase"],"next":plan["next"],
                    "confirmed":plan["confirmed"],"plans":plan["plans"],"reasons":plan["reasons"],
                    "screens":plan["screens"],"tracking":event["tracking"]});
            }
            event["type"] = json!(kind);
            events.push(event);
        }
    }
    let path = format!("state/{day}-agents.json");
    if std::path::Path::new(&path).is_file() {
        let ledger: V = serde_json::from_str(&fs::read_to_string(path)?)?;
        for entry in rows(&ledger["history"]) {
            let v = &entry["result"];
            let at = v["at"]
                .as_i64()
                .and_then(|s| stamp(&json!(s.saturating_mul(1000))))
                .map(|t| t.to_rfc3339());
            events.push(
                json!({"type":"模型","at":at,"role":entry["role"],"provider":v["provider"],
             "ok":v["ok"],"event":v["event"],"input":v["input"],"answer":v["answer"],
             "tokens":v["usage"]["total"],"superseded":v["superseded"]}),
            );
        }
    }
    events.sort_by_cached_key(|v| {
        std::cmp::Reverse(v["at"].as_str().and_then(|s| s.parse::<Time>().ok()))
    });
    Ok(events)
}
fn describe_window(name: &str, file: &str) -> Vec<String> {
    if !fs::symlink_metadata(file).is_ok_and(|m| m.is_file() && m.len() <= 32 * 1024 * 1024) {
        return vec![];
    }
    let Ok(src) = fs::File::open(file) else {
        return vec![];
    };
    let mut first = None;
    let mut last = None;
    let mut available = BTreeSet::new();
    let mut bad = 0;
    let mut offline = 0;
    let mut overdue = 0;
    let mut invalid = 0;
    let mut mock = BTreeSet::new();
    let mut chrome = BTreeSet::new();
    let mut interval = 0.;
    let mut not_ready = 0;
    let mut reversals = 0;
    let mut probes = 0u64;
    let mut observed = 0u64;
    let mut sampler_peak = None::<u64>;
    let mut browser_peak = None::<u64>;
    let mut browser_measured = BTreeSet::new();
    let mut power = (0, 0, 0);
    let mut named = false;
    for raw in std::io::BufReader::new(src).lines() {
        let Some(point) = raw.ok().and_then(|s| serde_json::from_str::<V>(&s).ok()) else {
            invalid += 1;
            continue;
        };
        let Some(at) = point["at"]
            .as_f64()
            .filter(|x| *x >= 0. && point["online"].is_boolean())
        else {
            invalid += 1;
            continue;
        };
        probes += 1;
        named |= point.get("expected").is_some();
        let start = *first.get_or_insert(at);
        let elapsed = at - start;
        if let Some(time) = last {
            if at < time {
                reversals += 1;
            }
            interval = f64::max(interval, at - time)
        }
        last = Some(at);
        if (0.0..86400.).contains(&elapsed) {
            available.insert((elapsed / 60.) as u64);
            if point["mock_ok"] == true {
                mock.insert((elapsed / 3600.) as u64);
            }
            if point["browser_ok"] == true {
                let slot = (elapsed / 3600.) as u64;
                chrome.insert(slot);
                if let Some(rss) = point["browser_kib"].as_u64().filter(|v| *v > 0) {
                    browser_measured.insert(slot);
                    browser_peak = Some(browser_peak.unwrap_or(0).max(rss));
                }
            }
        }
        if point["online"] == false {
            offline += 1
        } else if point["ready"] == false {
            not_ready += 1;
        }
        if point["sampler_pid"].as_u64().is_some_and(|n| n > 0)
            && let Some(rss) = point["sampler_kib"].as_u64().filter(|n| *n > 0)
        {
            observed += 1;
            sampler_peak = Some(sampler_peak.unwrap_or(0).max(rss));
        }
        match point["power"].as_str() {
            Some("ac") => {
                power.0 += 1;
                if point["ac_guard"] == true {
                    power.2 += 1;
                }
            }
            Some("battery") => power.1 += 1,
            _ => (),
        }
        if point["late"] == true {
            overdue += 1
        }
        if point["browser_ok"] == false || point["mock_ok"] == false {
            bad += 1
        }
        if elapsed >= 86400. {
            break;
        }
    }
    let (Some(first), Some(last)) = (first, last) else {
        return vec![format!("{name}  暂无可核对的样本")];
    };
    let elapsed = ((last - first) / 60.).floor().clamp(0., 1440.) as u64;
    let expected = (elapsed + 1).min(1440);
    let missing = expected.saturating_sub(available.len() as u64);
    let clock = now().timestamp_millis() as f64 / 1000.;
    let state = if last > clock + 10. || reversals > 0 {
        "样本时间异常"
    } else if elapsed == 1440 {
        "窗口结束，需复核"
    } else if clock - last > 120. {
        "采样超期"
    } else {
        "采样中"
    };
    let mut lines = vec![
        format!(
            "{name}   {state}    最近 {}",
            when(&json!((last * 1000.) as i64))
        ),
        format!(
            "分钟 {}   应采 {expected}   缺口 {missing}   最长间隔 {interval:.0}s",
            meter(available.len() as u64, Some(1440))
        ),
        format!(
            "Chrome {}/24h   调度 {}/24h   回归失败 {bad}   离线 {offline}   迟到 {overdue}   无效 {invalid}",
            chrome.len(),
            mock.len()
        ),
    ];
    if named {
        let mib = |value: Option<u64>| {
            value
                .map(|x| format!("{:.1} MiB", x as f64 / 1024.))
                .unwrap_or("未测".into())
        };
        let minutes = ((first + 86400. - clock) / 60.).ceil().clamp(0., 1440.) as u64;
        let eta = if elapsed == 1440 {
            "已到窗口结束点".to_owned()
        } else if minutes == 0 {
            "已到预计终点，缺少结束样本".to_owned()
        } else {
            format!("距窗口结束约 {} 小时 {} 分", minutes / 60, minutes % 60)
        };
        lines.insert(
            1,
            format!("实测覆盖 {:.1}%   {eta}", available.len() as f64 / 14.4),
        );
        lines.extend([
            records::window_cycles(first, last)
                .unwrap_or_else(|_| "真实采集  记录异常，无法核对".to_owned()),
            format!(
                "起点 {}   预计结束 {}   未同步 {not_ready}   回拨 {reversals}",
                when(&json!((first * 1000.) as i64)),
                when(&json!(((first + 86400.) * 1000.) as i64))
            ),
            format!(
                "采样器峰值 {}   内存缺测 {} 条   浏览器峰值 {}   已测 {}/{} 小时桶",
                mib(sampler_peak),
                probes - observed,
                mib(browser_peak),
                browser_measured.len(),
                chrome.len()
            ),
            format!(
                "电源采样   外接 {}   电池 {}   外接且断言进程存活 {}",
                power.0, power.1, power.2
            ),
        ]);
    }
    lines
}

fn session_info() -> V {
    provider::read_limited(std::path::Path::new("state/session-info.json"), 65536)
        .ok()
        .and_then(|s| serde_json::from_str::<V>(&s).ok())
        .unwrap_or_default()
}
fn window_id(value: &V) -> Option<&str> {
    value
        .as_str()
        .filter(|v| !v.is_empty() && v.len() <= 30 && v.bytes().all(|b| b.is_ascii_alphanumeric()))
}
pub(crate) fn active_window(service: Option<&str>) -> Vec<String> {
    let info = session_info();
    if info["service_only"] == true {
        return vec!["最近托管模式 · 仅服务，不启动长测、报告同步或电源断言".into()];
    }
    let Some(id) = window_id(&info["window"]) else {
        return vec![];
    };
    let pin = info["pin"]
        .as_str()
        .filter(|s| s.len() == 12 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .unwrap_or("未知");
    let status = match service {
        Some(b) if b == pin => "与服务一致",
        Some(_) => "与服务不同",
        None => "服务版本未知",
    };
    let mut lines = vec![format!("记录的固定版本 {pin}  {status}")];
    let records = describe_window(id, &format!("state/window-{id}.jsonl"));
    if records.is_empty() {
        lines.push(format!("{id}  暂无可读样本"));
    } else {
        lines.extend(records);
    }
    lines
}

impl App {
    pub(super) fn reload_windows(&mut self) {
        self.health = records::health().unwrap_or_default();
        self.coverage.clear();
        self.coverage
            .extend(active_window(self.data["build"].as_str()));
        let info = session_info();
        if info["window"].is_null()
            && let Some(previous) = window_id(&info["last_window"])
        {
            self.coverage
                .push("── 历史窗口 · 不计入本次服务运行".into());
            self.coverage.extend(describe_window(
                previous,
                &format!("state/window-{previous}.jsonl"),
            ));
        }
        for (name, path) in [
            ("连续性", "state/soak.jsonl"),
            ("版本", "state/release-soak.jsonl"),
        ] {
            self.coverage.extend(describe_window(name, path));
        }
    }
    pub(super) fn reload_local(&mut self) {
        if self.show_brief {
            self.brief = if self.demo_time.is_some() {
                if self.tab == 7 && self.day != date(self.reference_time()) {
                    V::Null
                } else {
                    brief::example(&self.data)
                }
            } else {
                brief::load((self.tab == 7).then_some(self.day.as_str()))
                    .unwrap_or_else(|_| json!({"error":"invalid"}))
            };
            return;
        }
        if self.demo_time.is_some() {
            return;
        }
        match self.tab {
            4 => self.reload_flows(),
            5 if self.expanded => {
                self.experiment = crate::validation::current()
                    .unwrap_or_else(|_| json!({"error":"报告与归档无法核对，已隐藏结果"}));
                if self.experiment["verified"] == true {
                    self.experiment["matches"] = json!(
                        config()
                            .ok()
                            .map(|c| crate::validation::matches_settings(&self.experiment, &c))
                    );
                }
            }
            6 => self.reload_windows(),
            7 => {
                self.history = read_history(&self.day).unwrap_or_else(|_| {
                    vec![json!({"type":"异常","error":"本地记录读取失败，请核验采集日志"})]
                });
                self.closing = records::close(Some(&self.day)).unwrap_or_default();
                if !self.closing.is_null() {
                    let mut item = followup::from_close(&self.closing, now())
                        .unwrap_or_else(|_| json!({"phase":"跟踪证据不完整"}));
                    item["type"] = json!("隔日复核");
                    item["at"] = self.closing["captured"].clone();
                    self.history.insert(0, item);
                }
            }
            8 => {
                self.account =
                    paper::account().unwrap_or_else(|_| json!({"error":"账本损坏，不展示模拟金额"}))
            }
            _ => (),
        }
    }
    pub(super) fn history_page(&self, selected: usize) -> Page {
        let mut p = Page::default();
        p.head.push((
            TEAL,
            format!(
                "研究档案   {}   [ ] 换日   t 今天   b 简报   / 搜索",
                self.day
            ),
        ));
        if !self.closing.is_null() {
            p.head.push((
                GOLD,
                format!(
                    "收盘证据 {}   {}   下一交易日 {}   候选 {}",
                    history_time(&self.closing["captured"]),
                    clean(&self.closing["origin"]),
                    val(&self.closing["plan"]["next"]),
                    rows(&self.closing["plan"]["plans"]).len()
                ),
            ));
        }
        for (i, e) in self.history.iter().enumerate() {
            let kind = clean(&e["type"]);
            let mut lines = vec![];
            let (label, color) = match kind.as_str() {
                "隔日复核" => {
                    lines.push(format!(
                        "目标 {} · {} · 需核对 {} 项",
                        val(&e["target_day"]),
                        val(&e["phase"]),
                        val(&e["discrepancies"])
                    ));
                    for row in rows(&e["outcomes"]) {
                        lines.push(format!(
                            "{}   轮询 {} · 日线 {}   采样 {} 次",
                            clean(&row["symbol"]),
                            clean(&row["observed"]),
                            clean(&row["daily"]),
                            val(&row["samples"])
                        ));
                        if let Some(reason) = row["reason"].as_str() {
                            lines.push(format!("证据异常 · {reason}"));
                        }
                        if row["conflict"] == true {
                            lines.push("证据冲突 · 请查原始快照和价格口径".into())
                        }
                        if row["sampling_gap"] == true {
                            lines.push("日线越界，轮询可能漏采".into())
                        }
                    }
                    lines.push("仅核验观察记录，不能据此确定成交或双向越界先后。".into());
                    (
                        format!("{}  {}", val(&e["target_day"]), val(&e["phase"])),
                        TEAL,
                    )
                }
                "采集" => {
                    lines.extend(rows(&e["reasons"]).iter().map(val));
                    for row in rows(&e["screens"]) {
                        lines.push(format!("{}  {}", val(&row["symbol"]), val(&row["reason"])))
                    }
                    for x in rows(&e["plans"]) {
                        lines.push(format!(
                            "候选 {}  突破 {}  失效 {}",
                            val(&x["symbol"]),
                            val(&x["trigger"]),
                            val(&x["invalidate"])
                        ))
                    }
                    for x in rows(&e["tracking"]) {
                        lines.push(format!(
                            "跟踪 {}  {}",
                            val(&x["symbol"]),
                            x["status"].as_str().unwrap_or("等待")
                        ))
                    }
                    if lines.is_empty() {
                        lines.push("此记录没有逐股原因或跟踪结果".to_owned());
                    }
                    (
                        format!(
                            "{}  {}  候选 {}",
                            val(&e["phase"]),
                            if e["confirmed"] == true {
                                "已确认"
                            } else {
                                "观察"
                            },
                            rows(&e["plans"]).len()
                        ),
                        BASE,
                    )
                }
                "模型" => {
                    lines.push(format!(
                        "事件 {}   Token {}",
                        val(&e["event"]),
                        val(&e["tokens"])
                    ));
                    lines.push(format!("当时依据  {}", val(&e["input"])));
                    lines.push(format!("当时结论  {}", val(&e["answer"])));
                    if e["superseded"] == true {
                        lines.push("输出到达时快照已失效".into())
                    }
                    (
                        format!(
                            "{} / {}   {}",
                            val(&e["role"]),
                            val(&e["provider"]),
                            if e["ok"] == true { "完成" } else { "失败" }
                        ),
                        if e["ok"] == true { TEAL } else { RED },
                    )
                }
                "chief" => {
                    lines.push(format!("事件 {}", val(&e["id"])));
                    lines.push(val(&e["context"]));
                    lines.push(val(&e["counter"]));
                    (
                        format!("P{}  {}", val(&e["priority"]), val(&e["event"])),
                        GOLD,
                    )
                }
                _ => (val(&e["error"]), RED),
            };
            p.list.push((
                color,
                format!("{}  {}  {}", history_time(&e["at"]), kind, label),
            ));
            if selected == i {
                p.detail = lines;
            }
        }
        p
    }
    pub(super) fn portfolio_page(&self, selected: usize) -> Page {
        let mut p = Page::default();
        let a = &self.account;
        p.head
            .push((TEAL, "模拟账户  ·  只读  ·  不计费用与滑点".into()));
        if let Some(error) = a["error"].as_str() {
            p.head.push((RED, error.into()));
            return p;
        }
        let cash = a["cash_cents"]
            .as_i64()
            .map(|v| format!("{:.2}", v as f64 / 100.))
            .unwrap_or_else(|| "—".into());
        p.head.push((
            BASE,
            format!(
                "现金 {cash} 元    累计模拟成交 {} 笔    Enter 查看记录",
                rows(&a["fills"]).len()
            ),
        ));
        if self.expanded {
            for (i, x) in rows(&a["fills"]).iter().rev().enumerate() {
                let price = x["price_cents"].as_i64().unwrap_or_default() as f64 / 100.;
                let qty = val(&x["qty"]);
                let side = match x["side"].as_str() {
                    Some("buy") => "买入",
                    Some("sell") => "卖出",
                    _ => "未知",
                };
                p.list.push((
                    if side == "买入" { RED } else { TEAL },
                    format!(
                        "{}  {}  {side} {qty} 股",
                        history_time(&x["time"]),
                        val(&x["symbol"])
                    ),
                ));
                if i == selected {
                    p.detail.push(format!(
                        "{}   单价 {price:.2} 元   {qty} 股",
                        val(&x["time"])
                    ));
                    let proof = &x["evidence"];
                    if self.demo_time.is_some() {
                        p.detail.push("演示记录 · 不进入模拟账本".into());
                    } else if proof.is_object() {
                        p.detail.push(format!(
                            "扶摇 · 逐股 {}   整批 {}",
                            when(&proof["quote"]["asof"]),
                            when(&proof["batch"])
                        ));
                        p.detail.push(format!(
                            "采集 {}   记账版本 {}",
                            val(&proof["captured"]),
                            val(&proof["build"])
                        ));
                    } else {
                        p.detail.push("旧记录无报价依据 · 只核对现金与持仓".into());
                    }
                }
            }
        } else {
            for (symbol, position) in a["positions"].as_object().into_iter().flatten() {
                let qty = position["qty"].as_i64().unwrap_or(0);
                if qty == 0 {
                    continue;
                }
                let locked = if position["day"] == date(self.reference_time()) {
                    position["locked"].as_i64().unwrap_or(qty)
                } else {
                    0
                };
                p.list.push((
                    BASE,
                    format!("{symbol}     {qty} 股     今日锁定 {locked} 股"),
                ));
                if selected + 1 == p.list.len() {
                    p.detail.push(format!(
                        "隔日规则下未锁定 {} 股，实际模拟操作仍需核验日历和价格",
                        qty.saturating_sub(locked)
                    ));
                    if let Some(x) = rows(&self.data["quotes"]["item"])
                        .iter()
                        .find(|q| q["thscode"] == *symbol)
                        && let Some(last) = x["last_price"].as_f64()
                    {
                        p.detail.push(format!(
                            "最近报价 {last:.2} 元   参考市值 {:.2} 元   逐股时间 {}",
                            last * qty as f64,
                            when(&x["asof"])
                        ))
                    } else {
                        p.detail.push("缺少价格，暂不估值".into())
                    }
                }
            }
            if p.list.is_empty() {
                p.detail.push("当前空仓。此页不会发出任何交易请求。".into());
            }
        }
        p
    }
}
