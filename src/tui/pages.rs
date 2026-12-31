use super::*;

fn role_label(role: &str) -> &str {
    match role {
        "chief" => "研究主管",
        "market" => "市场行情",
        "news" => "新闻分析",
        "heat" => "市场热度",
        "technical" => "技术分析",
        "sentiment" => "市场情绪",
        "capital" => "成交金额",
        "strategy" => "次日策略",
        "risk" => "风险分析",
        "review" => "跟踪复盘",
        "memory" => "研究档案",
        other => other,
    }
}
fn research_note(x: &V, d: &V) -> Vec<String> {
    let role = x["name"].as_str().unwrap_or_default();
    let note = val(&x["note"]);
    let mut lines = vec![];
    if role == "technical" && note.starts_with('{') {
        if let Some(notes) = d["notes"].as_object() {
            for (symbol, items) in notes {
                let comments = rows(items)
                    .iter()
                    .map(clean)
                    .collect::<Vec<_>>()
                    .join(" · ");
                if !comments.is_empty() {
                    lines.push(format!("{symbol}  {comments}"))
                }
            }
        }
    } else if matches!(role, "risk" | "strategy") && note.contains('[') {
        let plan = &d["plan"];
        for item in rows(&plan["plans"]) {
            lines.push(format!(
                "{}  突破 {} 时关注，先跌破 {} 则取消",
                clean(&item["symbol"]),
                val(&item["trigger"]),
                val(&item["invalidate"])
            ));
        }
        if lines.is_empty() {
            lines.extend(rows(&plan["reasons"]).iter().map(clean));
        }
    } else if !note.is_empty() && note != "—" {
        lines.push(note);
    }
    if lines.is_empty() {
        lines.push("暂无分析结果".into())
    }
    lines
}

fn scope_notice(plan: &V, pool: Option<&[String]>) -> Option<String> {
    if !plan.is_object() {
        return None;
    }
    let Some(pool) = pool else {
        return Some("无法读取当前自选，以下为原计划".into());
    };
    let original = rows(&plan["rules"]["symbols"]);
    if original.is_empty() || original.iter().any(|s| !s.is_string()) {
        return Some("原计划未记录完整自选范围，仅供回看".into());
    }
    let added = pool
        .iter()
        .filter(|s| !original.iter().any(|v| v == *s))
        .collect::<Vec<_>>();
    let removed = original
        .iter()
        .filter(|s| !pool.iter().any(|v| *s == v))
        .count();
    if added.is_empty() && removed == 0 {
        return None;
    }
    let mut message = format!(
        "原计划覆盖 {} 只，当前自选 {} 只",
        original.len(),
        pool.len()
    );
    if !added.is_empty() {
        message += &format!(" · 新增 {} 只未参与筛选", added.len());
        for sym in added.iter().take(3) {
            message += &format!("  {sym}")
        }
    }
    if removed > 0 {
        message += &format!(" · 已移出 {removed} 只")
    }
    Some(message)
}

fn approval_lines(chief: &V) -> Vec<String> {
    let mut lines = Vec::new();
    let scope = &chief["scope"];
    if let Some(reset) = chief["reset"].as_str() {
        lines.push(format!("原审批不沿用 · {reset}"));
    }
    if let Some(reason) = chief["blocked"].as_str() {
        lines.push(reason.to_owned());
    }
    if chief["approval"] != true {
        return lines;
    }
    if scope["schema"] != 1 {
        lines.push("旧服务缺少审批依据，仅供查看".into());
        return lines;
    }
    let state = if stamp(&chief["due"]).is_none_or(|at| now() >= at) || scope["day"] != date(now())
    {
        "研究资料已过期"
    } else {
        match chief["decision"].as_str() {
            Some("approve") => "已批准研究",
            Some("reject") => "已驳回",
            _ => "待人工确认",
        }
    };
    let rules = &scope["rules"];
    lines.push(format!(
        "研究审批 {state}   {} → {}   本轮有效至 {}",
        val(&scope["day"]),
        val(&scope["next"]),
        when(&chief["due"])
    ));
    lines.push(format!("事件 {}   请在终端命令行确认", val(&chief["id"])));
    lines.push(format!(
        "自选 {} 只   涨幅 {}% 至 {}%   上涨比例下限 {:.1}%   日内位置下限 {:.1}%",
        rows(&rules["symbols"]).len(),
        val(&rules["min_gain"]),
        val(&rules["max_gain"]),
        rules["min_breadth"].as_f64().unwrap_or_default() * 100.,
        rules["min_position"].as_f64().unwrap_or_default() * 100.
    ));
    if let Some(id) = scope["validation"]["experiment"].as_str() {
        lines.push(format!(
            "留出实验 {id}   费用 {} bp   滑点 {} bp",
            val(&scope["validation"]["fee"]),
            val(&scope["validation"]["slip"])
        ));
    } else {
        lines.push("无匹配的留出实验编号".into());
    }
    lines
}

impl App {
    pub(super) fn page(&self, w: usize, selected: usize) -> Page {
        let mut p = Page::default();
        let d = &self.data;
        let a = &d["agents"];
        let u = &self.usage;
        if self.help {
            p.head.push((TEAL, "键盘帮助  /  ? 返回".into()));
            p.detail = vec![
                "/ 搜索当前页，Enter 确认，Esc 清除。支持代码、角色、来源和快讯。".into(),
                "1–9 或 Tab、← → 切换页面".into(),
                "↑ ↓ 或 j k 选择记录，Home / End 到首尾".into(),
                "PgUp / PgDn 滚动详情，用量页 Enter 展开逐次调用".into(),
                "用量页 w 七日汇总，r 重读。[ 前一天  ] 后一天  t 今天".into(),
                "策略页 Enter 查看历史验证，v 切换训练期 / 样本外验证期".into(),
                "策略页 f 查看策略确定后的实际表现，r 重读，Esc 返回".into(),
                "策略页按 b 看最近收盘简报，档案页按 b 看所选计划日".into(),
                "模拟页 Enter 切换持仓和已记账明细，只读".into(),
                "Shift+B 自选板块，Tab 切换行业和概念。图内 [ ] 切换分时、分钟和日 K。".into(),
                "行情页 d 切换买卖五档，挂单量单位为手。/ 支持股票名称和代码。".into(),
                "p 自选对比和异动记录，↑↓ 选择，Enter 跳转，PgUp/Dn 查看历史提醒。".into(),
                "行情列表 n 加自选，Enter 保存，Esc 放弃。g 请 AI 分析。@ 或 F2 唤起单股对话。行情与图表 a 均线 e EMA b 布林 v 副图 c 清空。Enter 查看日 K，+ / - 缩放，← → 逐日移动".into(),
                "图内用 Home 看最早记录，End 跟随最新，Esc 返回".into(),
                "行情或日 K 中按 i 查看来源、数据缺口和报价时间，再按 i 返回".into(),
                "空格暂停或恢复本地刷新，r 立即刷新，q 退出".into(),
                "每 3 秒检查行情更新。退出后后台服务继续运行。".into(),
            ];
            return p;
        }
        if let Some(report) = &self.week {
            return week::page(report, selected);
        }
        if let Some(report) = &self.forward {
            p.head.push((
                TEAL,
                "T+1 后续表现   f / Esc 返回   r 重读   PgUp/Dn 滚动".into(),
            ));
            if let Some(why) = report["error"].as_str() {
                p.detail.push(why.into());
            } else {
                p.detail = crate::validation::forward::lines(report);
            }
            return p;
        }
        if self.show_brief {
            p.head
                .push((TEAL, "T+1 收盘简报  ·  PgUp/Dn 滚动   b / Esc 返回".into()));
            p.detail = brief::lines(&self.brief);
            return p;
        }
        match self.tab {
            0 => {
                let b = &d["breadth"];
                p.head.push((
                    TEAL,
                    format!(
                        "{}   自选 {}   全市场 {}   涨 {} 跌 {} 平 {}",
                        clean(&d["plan"]["phase"]),
                        when(&d["quotes"]["timestamp"]),
                        when(&b["timestamp"]),
                        val(&b["up"]),
                        val(&b["down"]),
                        val(&b["flat"])
                    ),
                ));
                p.head.push((
                    DIM,
                    "代码             最新       涨跌幅       成交量（股）    Enter 日 K   i 来源   a/e/b 叠加   v 副图"
                        .into(),
                ));
                for q in rows(&d["quotes"]["item"]) {
                    let quote = display_quote(d, q);
                    let q = quote.as_ref();
                    let s = clean(&q["thscode"]);
                    let g = q["price_change_ratio_pct"].as_f64();
                    let change = g.map(|n| format!("{n:+.2}%")).unwrap_or_else(|| "—".into());
                    p.list.push((
                        match g {
                            Some(n) if n > 0. => RED,
                            Some(n) if n < 0. => TEAL,
                            _ => BASE,
                        },
                        format!(
                            "{s:<11} {:>10} {:>11} {:>16}",
                            val(&q["last_price"]),
                            change,
                            val(&q["volume"])
                        ),
                    ));
                    if p.list.len() - 1 == selected {
                        let time = stamp(&q["asof"])
                            .map(|at| at.format("%m-%d %H:%M:%S").to_string())
                            .unwrap_or_else(|| "—".into());
                        let time = if q["daily_only"] == true {
                            format!("{} 收盘", stamp(&q["asof"]).map(date).unwrap_or_default())
                        } else {
                            time
                        };
                        if self.depth {
                            p.detail.extend(watch::depth(q, &time, w));
                            continue;
                        }
                        if w < 48 {
                            p.detail.push(format!("{s}  报价 {time}"));
                            p.detail.push(format!(
                                "开 {}   昨收 {}",
                                val(&q["open_price"]),
                                val(&q["prev_price"])
                            ));
                            p.detail.push(format!(
                                "高 {}   低 {}",
                                val(&q["high_price"]),
                                val(&q["low_price"])
                            ));
                        } else {
                            p.detail.push(format!(
                                "{s}   最新 {}   报价 {time}",
                                val(&q["last_price"])
                            ));
                            p.detail.push(format!(
                                "开 {}   高 {}   低 {}   昨收 {}",
                                val(&q["open_price"]),
                                val(&q["high_price"]),
                                val(&q["low_price"]),
                                val(&q["prev_price"])
                            ));
                        }
                        if let Some(note) = q["check"].as_str().filter(|_| q["conflict"] != true) {
                            p.detail.push(note.to_owned());
                        }
                        if let Some(source) = q["fast_source"].as_str() {
                            if q["name"].is_string() {
                                p.detail.push(format!(
                                    "{}   成交额 {}   换手 {}",
                                    clean(&q["name"]),
                                    watch::amount(&q["turnover"]),
                                    watch::percent(&q["turnover_pct"])
                                ));
                                p.detail.push(format!(
                                    "量比 {}   振幅 {}   d 买卖五档",
                                    val(&q["volume_ratio"]),
                                    watch::percent(&q["amplitude_pct"])
                                ));
                            }
                            p.detail.push(format!("行情来源 · {source} · 仅供观察"));
                        }
                        if d["profiles"][&s].is_object() || d["loading"][&s].is_string() {
                            p.detail
                                .extend(profile::summary(d, &s).lines().map(str::to_owned));
                        }
                        p.detail.extend(self.market_evidence(q, w));
                        if q["name"].is_string() {
                            p.detail.push(format!(
                                "涨停 {}   跌停 {}",
                                val(&q["limit_up"]),
                                val(&q["limit_down"])
                            ));
                            p.detail.push(format!(
                                "总市值 {} 亿   流通市值 {} 亿",
                                val(&q["total_cap_yi"]),
                                val(&q["float_cap_yi"])
                            ));
                            p.detail.push(format!(
                                "滚动市盈率 {}   静态 {}   市净率 {}",
                                val(&q["pe_ttm"]),
                                val(&q["pe_static"]),
                                val(&q["pb"])
                            ));
                        }
                        if !rows(&d["bars"][&s]).is_empty() {
                            p.detail.push(format!(
                                "日线 {}  {}",
                                rows(&d["bars"][&s])
                                    .len()
                                    .min(self.window)
                                    .min(w.saturating_sub(14)),
                                spark(&d["bars"][&s], self.window.min(w.saturating_sub(14)))
                            ));
                            let series = rows(&d["bars"][&s]);
                            if let Some(ts) = series.last().and_then(|b| b[0].as_f64()) {
                                let asof = stamp(&json!(ts as i64))
                                    .map(|t| t.format("%Y-%m-%d").to_string())
                                    .unwrap_or_default();
                                p.detail.push(format!(
                                    "{} · 日线截至 {}  +/- 切换范围",
                                    d["dailySources"][&s]["label"]
                                        .as_str()
                                        .unwrap_or("历史缓存"),
                                    asof
                                ));
                            }
                            p.detail.extend(chart::overview(self, &d["bars"][&s]));
                        } else {
                            p.detail.push("暂无日 K，按 i 查看数据来源".into());
                        }
                        if q["bridge"].is_null() {
                            p.detail
                                .extend(rows(&d["notes"][&s]).iter().skip(2).map(val));
                        }
                    }
                }
            }
            1 => {
                let t = self.reference_time();
                let live = (self.connected || self.demo_time.is_some())
                    && self.day == date(t)
                    && a["captured"]
                        .as_str()
                        .is_some_and(|s| s.starts_with(&t.format("%Y-%m-%d").to_string()));
                p.head.push((
                    TEAL,
                    format!("AI 用量   {}   [ ] 换日   t 今天   w 七日", self.day),
                ));
                if !self.err.is_empty() {
                    p.head.push((GOLD, self.err.clone()));
                    return p;
                }
                let get = |key: &str| if live { a[key].as_u64() } else { None };
                p.head.push((
                    BASE,
                    format!(
                        "调用  {}   用量未知 {}   未分类 {}",
                        meter(u["calls"].as_u64().unwrap_or(0), get("budget")),
                        val(&u["unknown_receipts"]),
                        val(&u["unassigned_calls"])
                    ),
                ));
                let reserved = u["saved_reservation"].as_u64().or_else(|| get("reserved"));
                p.head.push((
                    BASE,
                    format!(
                        "Token 占用  {}   已知 {}  预留 {}",
                        if u["recorded_tokens"].is_null() && reserved.is_none() {
                            "未知".into()
                        } else {
                            meter(
                                u["recorded_tokens"]
                                    .as_u64()
                                    .unwrap_or(0)
                                    .saturating_add(reserved.unwrap_or(0)),
                                get("tokenLimit"),
                            )
                        },
                        val(&u["recorded_tokens"]),
                        reserved
                            .map(|x| x.to_string())
                            .unwrap_or_else(|| "—".into())
                    ),
                ));
                if let Some(limit) = get("costLimit") {
                    p.head.push((
                        BASE,
                        format!("费用单位  {}", meter(get("cost").unwrap_or(0), Some(limit))),
                    ));
                }
                if let Some(warning) = audit::warning(u) {
                    p.head.push((
                        if u["integrity"]["state"] == "partial" {
                            GOLD
                        } else {
                            RED
                        },
                        warning.into(),
                    ))
                }
                p.head.push((
                    DIM,
                    "角色          工具         调用   已统计  未知   已知 Token".into(),
                ));
                for x in rows(&u["groups"]) {
                    let g = &x["usage"];
                    p.list.push((
                        BASE,
                        format!(
                            "{:<12} {:<10} {:>5} {:>6} {:>6} {:>13}",
                            val(&x["role"]),
                            val(&x["provider"]),
                            val(&g["attempts"]),
                            val(&g["receipts"]),
                            val(&g["unknown"]),
                            val(&g["reported_total"])
                        ),
                    ));
                    if p.list.len() - 1 == selected {
                        p.detail.push(format!(
                            "{}  /  {}  ·  {}",
                            val(&x["role"]),
                            val(&x["provider"]),
                            x["model"]
                                .as_str()
                                .filter(|s| !s.is_empty())
                                .unwrap_or("默认模型")
                        ));
                        if self.expanded {
                            p.detail.push("调用明细 · 新到旧    Enter 返回".into());
                            for item in rows(&u["events"]).iter().filter(|v| {
                                v["role"] == x["role"]
                                    && v["provider"] == x["provider"]
                                    && v["model"] == x["model"]
                            }) {
                                let time = item["time"]
                                    .as_i64()
                                    .and_then(|s| stamp(&json!(s.saturating_mul(1000))))
                                    .map(|t| t.format("%H:%M:%S").to_string())
                                    .unwrap_or_else(|| "--:--:--".into());
                                let kind = if item["pending"] == true {
                                    "未结算"
                                } else if item["ok"] == false {
                                    "失败"
                                } else if item["superseded"] == true {
                                    "已失效"
                                } else if item["ok"] == true {
                                    "完成"
                                } else {
                                    "未知"
                                };
                                p.detail.push(format!(
                                    "{}  {}  {} ms   Token {}   预留 {}",
                                    time,
                                    kind,
                                    val(&item["ms"]),
                                    val(&item["total"]),
                                    val(&item["reserve"])
                                ));
                                if let (Some(total), Some(reserve)) =
                                    (item["total"].as_u64(), item["reserve"].as_u64())
                                    && total > reserve
                                {
                                    p.detail
                                        .push(format!("  ↳ 超出预留 {} Token", total - reserve));
                                }
                                if item["ok"] == false {
                                    p.detail.push(format!(
                                        "  ↳ {}",
                                        item["failure"].as_str().unwrap_or("未记录具体原因")
                                    ));
                                }
                            }
                            continue;
                        }
                        p.detail.push(format!(
                            "输入 {}   缓存读取 {}   输出 {}   已报合计 {}",
                            val(&g["reported_input"]),
                            val(&g["reported_cached"]),
                            val(&g["reported_output"]),
                            val(&g["reported_total"])
                        ));
                        p.detail.push(format!(
                            "失败 {}   未结算 {}   已失效 {}   计费单位 {}",
                            val(&g["failed"]),
                            val(&g["unfinished"]),
                            val(&g["superseded"]),
                            val(&g["cost_units"])
                        ));
                        p.detail.push(format!(
                            "单次峰值 {}   超出预留 {} / {} 笔",
                            val(&g["peak_tokens"]),
                            val(&g["above_reserve"]),
                            val(&g["comparable"])
                        ));
                        if let Some(above) = g["above_reserve"].as_u64().filter(|n| *n > 0) {
                            p.detail.push(format!(
                                "{above} 笔合计超出 {} Token，单笔最多超出 {}",
                                val(&g["excess_tokens"]),
                                val(&g["largest_excess"])
                            ));
                        } else if g["comparable"] == 0 {
                            p.detail.push("暂无可比较的预计用量和实际用量。".into());
                        }
                        p.detail
                            .push("Enter 查看逐次调用。— 表示未知，缓存不重复计入。".into())
                    }
                }
            }
            2 => {
                let chief = &a["chief"];
                p.head.push((
                    TEAL,
                    format!(
                        "{}   正在分析 {} 项   最多同时运行 {} 项",
                        clean(&chief["event"]),
                        val(&a["running"]),
                        val(&a["limit"])
                    ),
                ));
                if let Some(summary) = agents::health::activity(a) {
                    p.head.push((BASE, summary));
                }
                if !self.connected && self.demo_time.is_none() {
                    p.head.push((GOLD, "离线状态无法确认正在运行的任务".into()));
                }
                if !a["items"].is_array() && a["error"].is_null() && self.connected {
                    p.head.push((DIM, "正在等待最新分析".into()))
                }
                if let Some(e) = a["error"].as_str() {
                    p.head.push((RED, e.into()))
                }
                for x in rows(&a["items"]) {
                    p.list.push((
                        BASE,
                        format!(
                            "{:<13} {:<11} {}",
                            role_label(x["name"].as_str().unwrap_or_default()),
                            if x["provider"] == "rust" {
                                "本地规则".into()
                            } else {
                                val(&x["provider"])
                            },
                            val(&x["status"]).replace("推理中", "正在分析")
                        ),
                    ));
                    if p.list.len() - 1 == selected {
                        p.detail.extend(research_note(x, d));
                        if let Some(why) = x["reason"].as_str() {
                            p.detail.push(why.into());
                        }
                        if x["name"] == "chief" {
                            p.detail.push(format!(
                                "{}   事件 {}",
                                val(&chief["goal"]),
                                val(&chief["id"])
                            ));
                            p.detail
                                .push(format!("需要留意  {}", val(&chief["counter"])));
                            p.detail.extend(approval_lines(chief));
                            if !chief["previous"].is_null() {
                                p.detail.push(format!(
                                    "历史 {}  {}",
                                    val(&chief["previous"]["day"]),
                                    val(&chief["previous"]["event"])
                                ))
                            }
                        }
                        if x["provider"] != "rust" {
                            p.detail.push(format!(
                                "{}  ·  {}  ·  结果保留 {} 秒  ·  最长等待 {} 秒",
                                x["model"]
                                    .as_str()
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or("默认模型"),
                                x["thinking"]
                                    .as_str()
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or("默认分析深度"),
                                val(&x["ttl"]),
                                val(&x["timeout"])
                            ));
                            if let Some(reserve) = x["reserve_tokens"].as_u64() {
                                p.detail
                                    .push(format!("单次预留 {reserve} Token · 按启动记录结算"));
                            }
                        }
                        if let Some(answer) = x["last"]["answer"].as_str() {
                            if let Some(ts) = x["last"]["at"].as_i64() {
                                p.detail.push(format!(
                                    "回答时间 {}   行情可能已变化",
                                    when(&json!(ts.saturating_mul(1000)))
                                ))
                            }
                            p.detail.push(format!(
                                "上次复核 · {} ms   {}",
                                val(&x["last"]["ms"]),
                                answer
                            ))
                        }
                    }
                }
            }
            3 => {
                p.head.push((
                    TEAL,
                    format!(
                        "{} {}　{}",
                        if self.demo_time.is_some() {
                            "演示热榜"
                        } else {
                            "同花顺热榜"
                        },
                        when(&d["heatTime"]),
                        rows(&d["hot"])
                            .iter()
                            .take(5)
                            .map(val)
                            .collect::<Vec<_>>()
                            .join(" · ")
                    ),
                ));
                if rows(&d["news"]).is_empty() {
                    p.detail.push("暂无快讯，按 r 检查更新".into());
                }
                for n in rows(&d["news"]) {
                    p.list
                        .push((BASE, format!("{}   {}", when(&n[0]), val(&n[1]))));
                    if p.list.len() - 1 == selected {
                        p.detail.push(val(&n[1]))
                    }
                }
            }
            4 => {
                p.head
                    .push((TEAL, "主力净额  /  元   ·   按日统计，盘中可能延迟".into()));
                for f in rows(&d["flows"]) {
                    if let Some(note) = f["notice"].as_str() {
                        p.head.push((GOLD, note.into()));
                        continue;
                    }
                    if let Some(e) = f["error"].as_str() {
                        p.head.push((GOLD, e.into()));
                        continue;
                    }
                    let mut available: Vec<_> =
                        f["values"].as_object().into_iter().flatten().collect();
                    available
                        .sort_by_key(|(s, amount)| amount.is_null() && f["levels"][*s].is_null());
                    for (s, amount) in available {
                        p.list.push((
                            BASE,
                            format!(
                                "{s:<12} {:>16}   {}   {}",
                                val(amount),
                                val(&f["asof"]),
                                clean(&f["source"])
                            ),
                        ));
                        if p.list.len() - 1 == selected {
                            p.detail.push(format!(
                                "{}  ·  {}   覆盖 {}/{}   {}",
                                clean(&f["kind"]),
                                clean(&f["source"]),
                                val(&f["covered"]),
                                val(&f["total"]),
                                f["age_seconds"]
                                    .as_u64()
                                    .map(|age| format!("数据时差 {age} 秒"))
                                    .unwrap_or_else(|| "日级，延迟未知".into())
                            ));
                            if let Some(basis) = f["basis"].as_str() {
                                p.detail.push(basis.to_owned());
                                p.detail.push(format!(
                                    "买入 {}/{}   卖出 {}/{}",
                                    val(&f["coverage"]["inflow"]),
                                    val(&f["coverage"]["expected"]),
                                    val(&f["coverage"]["outflow"]),
                                    val(&f["coverage"]["expected"])
                                ))
                            }
                            if let Some(note) = f["refresh"].as_str() {
                                p.detail.push(note.to_owned());
                                p.detail.push(format!(
                                    "上次检查 {}   查询时间 {}",
                                    clean(&f["checked"]).chars().take(19).collect::<String>(),
                                    val(&f["attempts"])
                                ));
                                p.detail
                                    .push(format!("最近实际请求 {}", val(&f["last_requested"])));
                            }
                            if f["levels"].is_object() {
                                let count = &f["coverage"];
                                p.detail.push(format!(
                                    "分档净额覆盖 {}/{}  ·  元，— 表示未知",
                                    val(&count["net"]),
                                    val(&count["expected"])
                                ));
                                p.detail.push(
                                    if f["basis"].is_string() {
                                        "档位             买入            卖出            净额"
                                    } else {
                                        "档位             流入            流出            净额"
                                    }
                                    .into(),
                                );
                                for (tier, label) in flows::TIERS {
                                    let part = &f["levels"][s][tier];
                                    if w < 57 {
                                        p.detail.push(format!("{label}  净 {}", val(&part["net"])));
                                        p.detail.push(format!(
                                            "  {} {}  {} {}",
                                            if f["basis"].is_string() { "买" } else { "入" },
                                            val(&part["inflow"]),
                                            if f["basis"].is_string() { "卖" } else { "出" },
                                            val(&part["outflow"])
                                        ))
                                    } else {
                                        p.detail.push(format!(
                                            "{label}{} {:>15} {:>15} {:>15}",
                                            if label == "超大单" { "" } else { "  " },
                                            val(&part["inflow"]),
                                            val(&part["outflow"]),
                                            val(&part["net"])
                                        ))
                                    }
                                }
                            }
                        }
                    }
                }
            }
            5 if self.expanded => return self.show_experiment(selected),
            5 => {
                let plan = &d["plan"];
                let st = &d["study"];
                p.head.push((
                    TEAL,
                    format!(
                        "次日 {}   候选 {}  ·  仅供观察   Enter 查看历史验证   b 简报   f 查看后续表现",
                        val(&plan["next"]),
                        rows(&plan["plans"]).len()
                    ),
                ));
                if self.demo_time.is_none()
                    && let Some(message) = scope_notice(plan, self.configured_pool.as_deref())
                {
                    p.head.push((GOLD, message));
                }
                let decisions = rows(&plan["screens"]);
                let plans = rows(&plan["plans"]);
                if !decisions.is_empty() {
                    p.head.push((
                        DIM,
                        if plan["recomputed"] == true {
                            "原计划 · 个股依据按当前设置重算"
                        } else {
                            "先看收盘和市场条件，再看个股是否入选"
                        }
                        .into(),
                    ));
                }
                for x in if decisions.is_empty() {
                    plans
                } else {
                    decisions
                } {
                    let symbol = val(&x["symbol"]);
                    let target = plans.iter().find(|v| v["symbol"] == x["symbol"]);
                    let status = if target.is_some() {
                        "候选"
                    } else if plan["confirmed"] != true {
                        "观察"
                    } else {
                        "未入选"
                    };
                    p.list.push((
                        if target.is_some() { TEAL } else { BASE },
                        format!("{symbol:<11} {status}  {}", clean(&x["reason"])),
                    ));
                    if p.list.len() - 1 == selected {
                        if let Some(pick) = target {
                            p.detail.push(format!(
                                "{} · 突破 {}   失效 {}   前收 {}",
                                symbol,
                                val(&pick["trigger"]),
                                val(&pick["invalidate"]),
                                val(&pick["close"])
                            ))
                        }
                        if x["reason"].is_string() {
                            p.detail
                                .push(format!("{} · {}", symbol, clean(&x["reason"])))
                        }
                        if let Some(n) = x["position"].as_f64() {
                            p.detail.push(format!(
                                "涨跌幅 {}%   在今日高低价之间的位置 {:.2}%",
                                val(&x["gain"]),
                                n * 100.
                            ))
                        }
                    }
                }
                for x in rows(&d["tracking"]) {
                    let symbol = clean(&x["symbol"]);
                    let status = x["status"].as_str().unwrap_or("等待");
                    p.list.push((GOLD, format!("{symbol:<11} 跟踪   {status}")));
                    if p.list.len() - 1 == selected {
                        p.detail.push(format!(
                            "跟踪 {symbol} · {status}   有效采样 {} 次",
                            val(&x["samples"])
                        ));
                        p.detail.push(format!(
                            "突破 {}   失效 {}   首次 {}   最后 {}",
                            val(&x["trigger"]),
                            val(&x["invalidate"]),
                            when(&x["first_asof"]),
                            when(&x["last_asof"])
                        ));
                    }
                }
                p.detail.extend(rows(&plan["reasons"]).iter().map(val));
                if let Some(counter) = a["chief"]["counter"].as_str() {
                    p.detail.push(counter.to_owned());
                }
                p.detail.extend(approval_lines(&a["chief"]));
                p.detail.push(format!(
                    "历史信号 {}   仅突破 {}   仅失效 {}   双触及 {}   未触及 {}",
                    val(&st["signals"]),
                    val(&st["breakout"]),
                    val(&st["invalid"]),
                    val(&st["both"]),
                    val(&st["neither"])
                ));
            }
            7 => return self.history_page(selected),
            8 => return self.portfolio_page(selected),
            _ => {
                let h = &self.health;
                p.head.push((TEAL, "运行监控  /  近 24 小时".into()));
                p.detail = vec![
                    format!("终端版本 {}   检查间隔 3 秒", env!("FINS_BUILD")),
                    format!("服务 {}   编译版本 {}", val(&d["status"]), val(&d["build"])),
                    format!(
                        "开始记录 {}   最近更新 {}",
                        val(&h["first"]),
                        val(&h["last"])
                    ),
                    format!(
                        "采集 {}  请求 {}  失败 {}",
                        val(&h["samples"]),
                        val(&h["requests"]),
                        val(&h["failures"])
                    ),
                    format!(
                        "父进程 RSS {} – {} KiB",
                        val(&h["min_rss_kib"]),
                        val(&h["max_rss_kib"])
                    ),
                    format!(
                        "近 24 小时 · 模型工具内存峰值 {} KiB   已测 {} 轮   95% 的更新耗时不超过 {} 毫秒   数据不完整 {} 轮",
                        val(&h["cli_peak_kib"]),
                        val(&h["cli_measured_cycles"]),
                        val(&h["elapsed_p95_ms"]),
                        val(&h["degraded"])
                    ),
                    format!("预计下次更新 {}", when(&d["due"])),
                    "── 独立采样窗口 · 与滚动统计分开核对".into(),
                ];
                p.detail.extend(self.coverage.clone());
                p.detail.extend(records::requests::lines(h));
                p.detail.push(
                    "运行时长不能说明数据完整。用 ./start.sh acceptance 查看中断记录。".into(),
                );
            }
        }
        p
    }
}

#[test]
fn approval_scope_and_expiry_are_visible() {
    let mut chief = json!({"approval":true,"id":"case","reset":"自选已变化","decision":"reject"});
    assert!(approval_lines(&chief).join(" ").contains("旧服务"));
    chief["scope"] = json!({"schema":1,"day":date(now()),"next":"20261228","validation":{"experiment":"study-1"},
       "rules":{"min_breadth":0.4,"min_position":0.75,"symbols":["X"]}});
    chief["due"] = json!((now() + Duration::minutes(10)).timestamp_millis());
    let lines = approval_lines(&chief).join(" ");
    for label in ["已驳回", "自选已变化", "study-1", "40.0%", "20261228"] {
        assert!(lines.contains(label));
    }
    chief["due"] = json!(now().timestamp_millis());
    assert!(approval_lines(&chief).join(" ").contains("已过期"));
}

#[test]
fn plan_coverage_ignores_order_but_reports_changes() {
    let plan = json!({"rules":{"symbols":["A","B"]}});
    assert!(scope_notice(&plan, Some(&["B".into(), "A".into()])).is_none());
    let notice = scope_notice(&plan, Some(&["C".into(), "A".into()])).unwrap();
    assert!(notice.contains("未参与筛选  C") && notice.contains("已移出 1 只"));
    assert!(
        scope_notice(&json!({}), Some(&["C".into()]))
            .unwrap()
            .contains("未记录")
    );
    assert!(scope_notice(&plan, None).unwrap().contains("无法读取"));
}
