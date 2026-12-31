//! Inspect the last persisted experiment. No data refresh or model work happens here.
use super::*;

fn percentage(n: &V) -> String {
    n.as_f64()
        .map(|x| format!("{x:+.3}%"))
        .unwrap_or_else(|| "—".into())
}
fn reason(v: &V) -> &'static str {
    match v.as_str() {
        Some("entry_missing") => "买入日行情缺失或无成交",
        Some("entry_flat") => "买入日无波幅",
        Some("open_below_or_equal_trigger") => "开盘未越过触发价",
        Some("exit_missing") => "卖出日行情缺失或无成交",
        Some("exit_flat") => "卖出日无波幅",
        Some("baseline_incomplete") => "同日基准不完整",
        _ => "未分类",
    }
}
impl App {
    pub(super) fn load_forward(&mut self) {
        let report = if self.demo_time.is_some() {
            json!({"experiment":"合成演示","frozen_day":"20260610","recorded":1,"missing":0,
              "excluded":0,"no_candidates":0,"matched":0,"candidates":2,"review":0,"waiting":1,
              "coverage":"演示只使用合成收盘记录。","limitations":"不表示成交或收益。",
              "days":[{"day":"20260612","target":"20260615","state":"waiting"}]})
        } else {
            crate::validation::forward::report(None)
                .unwrap_or_else(|_|json!({"error":"无法核验实验归档。请用 ./start.sh validate --check 核对原始输入和日期。"}))
        };
        self.forward = Some(report);
    }
    pub(super) fn show_experiment(&self, selected: usize) -> Page {
        let r = &self.experiment;
        let mut p = Page::default();
        let (label, block) = if self.train {
            ("训练期", &r["train"])
        } else {
            ("样本外验证期", &r["holdout"])
        };
        p.head.push((
            TEAL,
            format!("历史验证 · {label}    v 切换区间    f 后续表现    Enter 返回"),
        ));
        if let Some(error) = r["error"].as_str() {
            p.head.push((RED, error.into()));
            return p;
        }
        if !block.is_object() {
            p.head.push((
                GOLD,
                "无可读报告。使用 ./start.sh validate 生成本地验证。".into(),
            ));
            return p;
        }
        p.head.push((
            BASE,
            format!(
                "{} – {}   信号 {}   未买入 {}   结果未知 {}   完成模拟 {}",
                val(&block["first"]),
                val(&block["last"]),
                val(&block["signals"]),
                val(&block["no_entry"]),
                val(&block["unresolved"]),
                val(&block["matched"])
            ),
        ));
        p.head.push((
            BASE,
            format!(
                "单笔均值   扣费后 {}   基准 {}   差值 {} 个百分点",
                percentage(&block["net_pct"]),
                percentage(&block["baseline_pct"]),
                block["excess_pct"]
                    .as_f64()
                    .map(|v| format!("{v:+.3}"))
                    .unwrap_or_else(|| "—".into())
            ),
        ));
        p.head.push((
            DIM,
            format!(
                "单边费用 {} 基点   滑点 {} 基点   样本缺失 {} 个窗口",
                val(&r["fee_bps"]),
                val(&r["slippage_bps"]),
                val(&block["missing"])
            ),
        ));
        if r["verified"] == true {
            let message = match r["matches"].as_bool() {
                Some(true) => "归档重算一致 · 当前配置匹配",
                Some(false) => "归档重算一致 · 与当前配置不同，不供本轮引用",
                None => "归档重算一致 · 无法核对当前配置",
            };
            p.head.push((
                if r["matches"] == true { TEAL } else { GOLD },
                message.into(),
            ));
        } else if self.demo_time.is_none() {
            p.head.push((GOLD, "旧报告未核对归档，仅供查阅".into()));
        }
        if block["excluded"].is_null() {
            p.head
                .push((GOLD, "旧版报告未保存排除明细，仅能核对已配对样本。".into()));
        }
        let mut events: Vec<_> = rows(&block["audit"])
            .iter()
            .chain(rows(&block["excluded"]))
            .collect();
        events.sort_by(|a, b| b["signal"].as_str().cmp(&a["signal"].as_str()));
        for (i, item) in events.into_iter().enumerate() {
            let symbol = clean(&item["symbol"]);
            let result = item["net"].as_f64();
            let text = result
                .map(|x| format!("模拟配对 {:+.3}%", x * 100.))
                .unwrap_or_else(|| reason(&item["reason"]).to_string());
            p.list.push((
                if result.is_some() { TEAL } else { DIM },
                format!("{}  {symbol}   {text}", val(&item["signal"])),
            ));
            if i == selected {
                p.detail.push(format!("{symbol} · {text}"));
                p.detail.push(format!(
                    "信号 {}  观察开盘 {}  隔日开盘 {}",
                    val(&item["signal"]),
                    val(&item["entry"]),
                    val(&item["exit"])
                ));
                if let Some(value) = result {
                    p.detail.push(format!(
                        "模拟买入 {} 元   模拟卖出 {} 元",
                        val(&item["buy"]),
                        val(&item["sell"])
                    ));
                    if let Some(base) = item["baseline"].as_f64() {
                        p.detail.push(format!(
                            "扣费后 {:+.3}%   同期基准 {:+.3}%",
                            value * 100.,
                            base * 100.
                        ))
                    }
                }
            }
        }
        if r["verified"] == true || self.demo_time.is_some() {
            let summary = crate::validation::by_session(block);
            let pp = |n: &V| n.as_f64().map(|v| format!("{v:+.3}")).unwrap_or("—".into());
            p.detail.push(format!(
                "{} 笔分布在 {} 个入场日 · 按日等权差值 {} 个百分点",
                val(&summary["matched"]),
                val(&summary["days"]),
                pp(&summary["excess_pct"])
            ));
            if summary["days"].as_u64().unwrap_or_default() > 1 {
                p.detail.push(format!(
                    "逐次剔除一个入场日 · 剩余均值 {} 至 {} 个百分点",
                    pp(&summary["leave_one_out_min_pct"]),
                    pp(&summary["leave_one_out_max_pct"])
                ));
            } else {
                p.detail.push("不同入场日不足两个，无法逐日剔除".into());
            }
        }
        p.detail.push(format!(
            "历史参数 · 涨幅 {}% 至 {}%   最低上涨比例 {:.1}%",
            val(&r["min_gain"]),
            val(&r["max_gain"]),
            r["min_breadth"].as_f64().unwrap_or_default() * 100.
        ));
        if let Some(id) = r["experiment"].as_str() {
            p.detail.push(format!("实验编号 {id}"))
        }
        if !self.train && (r["verified"] == true || self.demo_time.is_some()) {
            p.detail
                .push("样本外验证期 · 按入场月核对（日等权）".into());
            for m in crate::validation::months(block).iter().rev() {
                p.detail.push(format!(
                    "{}   {} 笔 / {} 天   相对基准 {:+.3} 个百分点",
                    val(&m["month"]),
                    val(&m["matched"]),
                    val(&m["days"]),
                    m["excess_pct"].as_f64().unwrap()
                ));
            }
        }
        p.detail
            .push("模拟开盘成交。日线无法验证排队与流动性，不能据此推算实际账户收益。".into());
        p
    }
}
#[test]
fn excludes_are_not_returns() {
    let mut app = App {
        tab: 5,
        expanded: true,
        experiment: json!({"holdout":{"audit":[{"symbol":"A","signal":"20250301","net":0.01}],"excluded":[{"symbol":"B","signal":"20250302","reason":"entry_missing"}]}}),
        ..App::default()
    };
    let page = app.show_experiment(0);
    assert!(page.list[0].1.contains("买入日行情缺失"));
    assert!(page.detail[0].contains("B"));
    assert!(!page.detail.iter().any(|s| s.contains("模拟买入")));
    assert!(app.show_experiment(1).detail[0].contains("+1.000%"));
    app.train = true;
    assert!(app.show_experiment(1).list.is_empty())
}
