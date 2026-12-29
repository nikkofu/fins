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
        "  量价齐全 {}/{}    涨 {up}   平 {flat}   跌 {down}",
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
            extra.push(section("3  研究任务", width));
            if let Some(board) = self.current_board() {
                let items = rows(&board["items"]);
                let queued = items.iter().filter(|row| row["status"] == "排队").count();
                extra.push((
                    BASE,
                    format!("  Chief  ·  {}", clean(&board["chief"]["event"])),
                ));
                extra.push((
                    BASE,
                    format!(
                        "  角色 {}   推理中 {}   排队 {queued}   日调用 {}/{}",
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
                        "  未取得同批有效任务，按 7 查看运行情况"
                    }
                    .into(),
                ));
            }
        }
        if free >= extra.len() + 4 {
            extra.push((DIM, String::new()));
            extra.push(section("4  快讯与热度", width));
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
                extra.push((DIM, "  本批无快讯".into()));
            }
        }
        extra.truncate(free);
        extra
    }

    pub(super) fn market_evidence(&self, q: &V, width: usize) -> Vec<String> {
        let d = &self.data;
        let p = &d["plan"];
        let mut out = vec![];
        let (_, why) = sources::validity(d, q, self.reference_time());
        let mode = if self.demo_time.is_some() {
            "演示"
        } else if !self.connected {
            "离线"
        } else {
            "扶摇"
        };
        out.push(format!("{mode} · {why}"));
        if let Some(line) = band(q, width) {
            out.push(line);
        }
        if let Some(screen) = rows(&p["screens"])
            .iter()
            .find(|row| row["symbol"] == q["thscode"])
        {
            let mode = if p["recomputed"] == true {
                "按当前参数重算"
            } else {
                "采集时筛选"
            };
            out.push(format!("{mode}  ·  {}", clean(&screen["reason"])));
        }
        if let Some(board) = self.current_board() {
            let chief = &board["chief"];
            if let Some(counter) = chief["counter"].as_str() {
                out.push(format!("反例  ·  {counter}"));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
                .any(|(_, s)| s.contains("推理中"))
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
