//! Derive the watch-list overview from the same published snapshot. No I/O.
use super::*;
type TextRow = (Color, String);

fn section(title: &str, width: usize) -> TextRow {
    let heading = format!("──  {title}  ");
    (
        TEAL,
        format!(
            "{heading}{}",
            "─".repeat(width.saturating_sub(heading.width()))
        ),
    )
}

fn quote_summary(quote_rows: &[V]) -> String {
    let (mut up, mut flat, mut down) = (0, 0, 0);
    for q in quote_rows {
        if let Some((_, gain, _, _, _)) = screen::valid_bar(q)
            && stamp(&q["asof"]).is_some()
        {
            if gain > 0. {
                up += 1
            } else if gain < 0. {
                down += 1
            } else {
                flat += 1
            }
        }
    }
    let total = quote_rows.len();
    format!(
        "  有报价 {}/{}    涨 {up}   平 {flat}   跌 {down}",
        up + flat + down,
        total
    )
}

fn band(q: &V, width: usize) -> Option<String> {
    let (p, _, h, l, _) = screen::valid_bar(q)?;
    let pos = screen::position(p, h, l)?;
    let cells = width.saturating_sub(22).clamp(6, 32);
    let at = (pos * (cells - 1) as f64).round() as usize;
    Some(format!(
        "区间  低 {}●{} 高  {:.1}%",
        "━".repeat(at),
        "─".repeat(cells - at - 1),
        pos * 100.
    ))
}

impl App {
    fn current_board(&self) -> Option<&V> {
        let d = &self.data;
        let a = &d["agents"];
        let now = self.reference_time();
        if self.paused
            || a["error"].is_string()
            || !a["items"].is_array()
            || a["captured"]
                .as_str()
                .and_then(|v| v.parse::<Time>().ok())
                .is_none_or(|at| at > now || date(at.with_timezone(now.offset())) != date(now))
            || a["captured"] != d["captured"]
            || d["plan"]["day"] != date(now)
        {
            return None;
        }
        if self.demo_time.is_none()
            && (!self.connected
                || d["status"] != "已同步"
                || stamp(&d["due"]).is_none_or(|at| at <= now))
        {
            return None;
        }
        Some(a)
    }

    pub(super) fn market_extras(&self, width: usize, free: usize) -> Vec<TextRow> {
        if self.tab != 0 || self.help || self.editing || !self.query.is_empty() || free < 3 {
            return vec![];
        }
        let d = &self.data;
        let mut extra = vec![
            (DIM, String::new()),
            (DIM, quote_summary(rows(&d["quotes"]["item"]))),
        ];
        if free >= 6 {
            extra.push((DIM, String::new()));
            extra.push(section("AI 研究进度", width));
            if let Some(board) = self.current_board() {
                let items = rows(&board["items"]);
                let queued = items.iter().filter(|row| row["status"] == "排队").count();
                extra.push((
                    BASE,
                    format!("  关注重点  ·  {}", clean(&board["chief"]["event"])),
                ));
                extra.push((
                    BASE,
                    format!(
                        "  研究任务 {}   分析中 {}   排队 {queued}   今日调用 {}/{}",
                        items.len(),
                        val(&board["running"]),
                        val(&board["calls"]),
                        val(&board["budget"])
                    ),
                ));
            } else {
                extra.push((
                    GOLD,
                    if self.paused {
                        "  刷新已暂停，任务状态待核对"
                    } else if !self.connected {
                        "  离线回看，任务状态未知"
                    } else {
                        "  暂无最新分析，按 3 查看研究进度"
                    }
                    .into(),
                ));
            }
        }
        if free >= extra.len() + 4 {
            extra.push((DIM, String::new()));
            extra.push(section("快讯与热度", width));
            let local_day = date(self.reference_time());
            let label = |v: &V| {
                stamp(v)
                    .map(|t| {
                        if date(t) == local_day {
                            t.format("%H:%M").to_string()
                        } else {
                            t.format("%m-%d %H:%M").to_string()
                        }
                    })
                    .unwrap_or("—".into())
            };
            let hot = rows(&d["hot"])
                .iter()
                .take(3)
                .enumerate()
                .map(|(i, v)| format!("{} {}", i + 1, clean(v)))
                .collect::<Vec<_>>()
                .join("  ");
            if !hot.is_empty() {
                extra.push((GOLD, format!("  {}   {hot}", label(&d["heatTime"]))));
            }
            for item in rows(&d["news"]).iter().take(4) {
                let title = clean(&item[1]);
                if title.trim().is_empty() {
                    continue;
                }
                let time = label(&item[0]);
                let prefix = format!("  {time}   ");
                let available = width.saturating_sub(prefix.width()).max(4);
                let parts = wrap(&title, available);
                let n = parts.len().min(2).min(free.saturating_sub(extra.len()));
                for (index, line) in parts.iter().take(n).enumerate() {
                    let mut part = line.to_owned();
                    if index + 1 == n && parts.len() > n {
                        while part.width() >= available {
                            part.pop();
                        }
                        part.push('…');
                    }
                    let pad = if index == 0 {
                        prefix.clone()
                    } else {
                        " ".repeat(prefix.width())
                    };
                    extra.push((if index == 0 { BASE } else { DIM }, format!("{pad}{part}")));
                }
                if extra.len() >= free {
                    break;
                }
            }
            if rows(&d["news"]).is_empty() {
                extra.push((DIM, "  暂无新消息".into()));
            }
        }
        extra.truncate(free);
        extra
    }

    pub(super) fn market_evidence(&self, q: &V, width: usize) -> Vec<String> {
        let t = self.reference_time();
        let p = &self.data["plan"];
        let (_, why) = sources::validity(&self.data, q, t);
        let mut out = vec![];
        if self.paused {
            out.push("刷新已暂停，按空格继续".into());
        } else if self.offline
            || (!self.connected
                && self.demo_time.is_none()
                && q["bridge"].is_null()
                && q["fast_source"].is_null())
        {
            out.push("正在查看上次保存的行情".into());
        } else if why != sources::RECENT {
            out.push(why.into());
        }
        let Some((price, gain, hi, lo, _)) = screen::valid_bar(q) else {
            return out;
        };
        if !self.paused
            && let Some(a) = self.radar.engine.latest(q["thscode"].as_str(), t)
        {
            out.push(format!("观察重点 · {}", a.interpretation()));
        }
        if let Some(line) = band(q, width) {
            out.push(line);
        }
        if let Some(pick) = rows(&p["plans"])
            .iter()
            .find(|x| x["symbol"] == q["thscode"] && q["bridge"].is_null())
        {
            out.push(format!(
                "{} 观察 · 突破 {}，先跌破 {} 则取消",
                val(&p["next"]),
                val(&pick["trigger"]),
                val(&pick["invalidate"])
            ));
        } else if !self.paused
            && !self.offline
            && sources::intraday(&self.data, q, t)
            && (self.connected || q["bridge"].is_string() || q["fast_source"].is_string())
        {
            if let Some((_, reason)) = screen_hint(q, &p["rules"]) {
                out.push(reason);
            }
        } else if let Some(x) = rows(&p["screens"])
            .iter()
            .find(|x| x["symbol"] == q["thscode"] && q["bridge"].is_null())
        {
            out.push(format!("当时的筛选结果 · {}", clean(&x["reason"])));
        }
        if price < hi && hi > lo {
            out.push(format!(
                "较日高回落 {:.2}%   当日涨跌 {gain:+.2}%",
                (hi - price) * 100. / hi
            ));
        } else if price == hi && hi > lo {
            out.push("现价为当日最高价".into());
        }
        let original = rows(&p["rules"]["symbols"]);
        if !original.is_empty() && !original.contains(&q["thscode"]) {
            out.push("本股未参与这份次日计划的筛选".into());
        } else if q["bridge"].is_string() {
            out.push("尚未列入次日观察计划".into());
        }
        if self.demo_time.is_none() && !self.offline {
            out.push("g 请 AI 分析走势和风险   i 查看来源".into());
        }
        if q["bridge"].is_null()
            && let Some(board) = self.current_board()
            && let Some(counter) = board["chief"]["counter"].as_str()
        {
            out.push(format!("市场风险  ·  {counter}"));
        }
        out
    }

    pub(super) fn watch_leaders(&self) -> Option<String> {
        if (!self.connected && !self.fast.available())
            || self.paused
            || self.offline
            || self.demo_time.is_some()
        {
            return None;
        }
        let d = &self.data;
        let t = self.reference_time();
        let mut names = vec![];
        for q in rows(&d["quotes"]["item"]) {
            if sources::intraday(d, q, t)
                && screen_hint(q, &d["plan"]["rules"]).is_some_and(|x| x.0)
            {
                names.push(clean(&q["thscode"]));
            }
        }
        if names.is_empty() {
            return None;
        }
        let count = names.len();
        names.truncate(3);
        Some(format!(
            "盘中符合个股条件 {count} 只 · {} · 待收盘确认",
            names.join("  ")
        ))
    }
}

fn screen_hint(q: &V, rules: &V) -> Option<(bool, String)> {
    let (price, gain, hi, lo, _) = screen::valid_bar(q)?;
    let (min, max, limit) = (
        rules["min_gain"].as_f64()?,
        rules["max_gain"].as_f64()?,
        rules["min_position"].as_f64()?,
    );
    if gain < min {
        return Some((
            false,
            format!("涨幅还差 {:.2} 个百分点才到 {min:.2}%", min - gain),
        ));
    }
    if gain > max {
        return Some((false, format!("涨幅超过选股上限 {max:.2}%")));
    }
    let Some(pos) = screen::position(price, hi, lo) else {
        return Some((false, "今天还没有高低价差，暂不筛选".into()));
    };
    if pos < limit {
        return Some((
            false,
            format!(
                "涨幅达标，按当前高低价还需涨到 {:.2} 元",
                ((lo + limit * (hi - lo)) * 100. - 1e-8).ceil() / 100.
            ),
        ));
    }
    Some((true, "涨幅和价格位置符合条件，待收盘确认".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fresh_watchlist_analysis_explains_both_sides() {
        let t: Time = "2026-12-30T10:00:00+08:00".parse().unwrap();
        let d = json!({"plan":{"open":true,"day":date(t)}});
        let rules = json!({"min_gain":0.5,"max_gain":4.0,"min_position":0.75});
        let mut q = json!({"bridge":"补取","asof":t.timestamp_millis(),"thscode":"X","last_price":11,"high_price":12,"low_price":10,"volume":3,"price_change_ratio_pct":2});
        assert!(sources::intraday(&d, &q, t));
        assert!(!sources::intraday(&d, &q, t + Duration::minutes(5)));
        assert!(screen_hint(&q, &rules).unwrap().1.contains("11.50"));
        q["last_price"] = json!(11.5);
        assert!(screen_hint(&q, &rules).unwrap().0);
        q["price_change_ratio_pct"] = json!(6);
        assert!(!screen_hint(&q, &rules).unwrap().0);
        q["volume"] = json!(0);
        assert!(screen_hint(&q, &rules).is_none());
    }
    #[test]
    fn range_validity_and_unavailable_agent_states() {
        let t = showcase::time();
        let mut app = App {
            demo_time: Some(t),
            ..Default::default()
        };
        app.install_demo(t).unwrap();
        let mut quote = app.data["quotes"]["item"][0].clone();
        for (price, expected) in [(10., "0.0%"), (10.5, "50.0%"), (11., "100.0%")] {
            quote["last_price"] = json!(price);
            let line = band(&quote, 46).unwrap();
            assert!(line.ends_with(expected) && line.width() <= 46);
            assert_eq!(line.matches('●').count(), 1);
        }
        quote["volume"] = json!(0);
        assert!(band(&quote, 46).is_none());
        assert!(app.current_board().is_some());
        app.paused = true;
        assert!(app.current_board().is_none());
        app.paused = false;
        app.data["agents"]["captured"] = json!("old");
        assert!(app.current_board().is_none());
        assert!(
            !app.market_extras(54, 20)
                .iter()
                .any(|(_, s)| s.contains("分析中"))
        );
        app.data["agents"]["captured"] = app.data["captured"].clone();
        app.demo_time = None;
        app.data["plan"]["day"] = json!(date(now()));
        app.data["status"] = json!("已同步");
        app.data["due"] = json!((now() + Duration::minutes(1)).timestamp_millis());
        assert!(app.current_board().is_none());
        app.connected = true;
        app.data["captured"] = json!(now().to_rfc3339());
        app.data["agents"]["captured"] = app.data["captured"].clone();
        assert!(app.current_board().is_some());
        app.data["due"] = json!(0);
        assert!(app.current_board().is_none());
    }
}
