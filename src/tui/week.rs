//! Weekly usage is an explicit snapshot. Background redraws do not re-read seven ledgers.
use super::*;

impl App {
    pub(super) fn reload_week(&mut self) {
        let end = self
            .selected_day
            .unwrap_or_else(|| self.reference_time().date_naive());
        let result = if let Some(t) = self.demo_time {
            audit::week::report(end, Some((&date(t), &showcase::ledger(t))))
        } else {
            audit::week::report(end, None)
        };
        self.week = Some(result.unwrap_or_else(|_| json!({"error":true})));
    }
    pub(super) fn switch_period(&mut self) {
        self.query.clear();
        self.expanded = false;
        self.index = 0;
        self.scroll = 0;
        self.weekly = self.week.is_none();
        if self.week.take().is_none() {
            self.reload_week()
        } else {
            self.reload_day()
        }
    }
}

pub(super) fn page(report: &V, selected: usize) -> Page {
    let mut p = Page::default();
    if report["error"] == true {
        p.head.push((RED, "无法汇总七日账本，按 w 返回单日".into()));
        return p;
    }
    let total = &report["details"];
    p.head.push((
        TEAL,
        format!(
            "七日用量   {} → {}   w 单日   r 重读",
            val(&report["start"]),
            val(&report["end"])
        ),
    ));
    p.head.push((
        if report["matched_days"] == 7 {
            BASE
        } else {
            GOLD
        },
        format!(
            "可核对 {}/7 天   调用 {}   可用 {}   未知用量 {}",
            val(&report["matched_days"]),
            val(&total["attempts"]),
            val(&total["usable"]),
            val(&total["unknown"])
        ),
    ));
    if report["invalid_days"] != 0 || report["ungrouped"] != 0 {
        p.head.push((
            RED,
            format!(
                "异常账本 {} 天   未分组调用 {}",
                val(&report["invalid_days"]),
                val(&report["ungrouped"])
            ),
        ));
    }
    p.head.push((
        DIM,
        "角色        工具       分析深度    调用   可用   已统计".into(),
    ));
    for (index, row) in rows(&report["groups"]).iter().enumerate() {
        let g = &row["usage"];
        let effort = match row["thinking"].as_str() {
            None => "未记录",
            Some("") => "默认",
            Some(s) => s,
        };
        let model = row["model"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("默认模型");
        p.list.push((
            if g["unknown"] == 0 && g["failed"] == 0 {
                BASE
            } else {
                GOLD
            },
            format!(
                "{:<11} {:<10} {:<9} {:>5} {:>6} {:>6}",
                val(&row["role"]),
                val(&row["provider"]),
                effort,
                val(&g["attempts"]),
                val(&g["usable"]),
                val(&g["receipts"])
            ),
        ));
        if index != selected {
            continue;
        }
        p.detail.extend([
            format!(
                "{} / {} · {model} · {effort}",
                val(&row["role"]),
                val(&row["provider"])
            ),
            format!(
                "已报 {} Token   其中报告用量为零 {} 笔",
                val(&g["reported_total"]),
                val(&g["zero_receipts"])
            ),
            format!(
                "可用回答 {}   其中用量已知 {}   单次峰值 {}",
                val(&g["usable"]),
                val(&g["usable_receipts"]),
                val(&g["usable_peak"])
            ),
            format!(
                "失败 {}   其中超时 {}   已失效 {}   未结算 {}",
                val(&g["failed"]),
                val(&g["timeouts"]),
                val(&g["superseded"]),
                val(&g["unfinished"])
            ),
            format!(
                "全部记录中的用量峰值 {}   未知用量 {} 笔",
                val(&g["peak_tokens"]),
                val(&g["unknown"])
            ),
            format!(
                "超预留 {}/{} 笔   最大差额 {} Token",
                val(&g["above_reserve"]),
                val(&g["comparable"]),
                val(&g["largest_excess"])
            ),
        ]);
    }
    if p.list.is_empty() {
        p.detail.push("没有可分组的调用记录。".into());
    }
    p.detail
        .push("按上海启动日统计，含后续结算。缺少用量记录时不按零计算。".into());
    for day in rows(&report["days"]) {
        let label = match day["state"].as_str() {
            Some("absent") => "无账本",
            Some("partial") => "旧账本或明细不足，已排除",
            Some("conflict") => "对账冲突，已排除",
            Some("matched") => continue,
            _ => "账本不可读，已排除",
        };
        p.detail.push(format!("{}   {label}", val(&day["day"])));
    }
    p
}
