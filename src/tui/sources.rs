//! Read-only evidence inspector. No provider connection or model interaction.
use super::*;

pub(super) fn backup_dates(route: &V) -> Option<String> {
    let end = route["backup_day"].as_str()?;
    let coverage = match route["matched_day"].as_str() {
        Some(day) if day == end => "最新一天四价已核对".to_owned(),
        Some(day) => format!("最近四价一致 {day} · 最新一天未核对"),
        None => "最新一天未核对".into(),
    };
    Some(format!("备用截至 {end} · {coverage}"))
}

fn age(value: &V, now: Time) -> String {
    let Some(at) = stamp(value) else {
        return "时间未知".into();
    };
    let elapsed = (now - at).num_seconds();
    if elapsed < -10 {
        return "时间超前".into();
    }
    let distance = match elapsed.max(0) {
        v @ 0..60 => format!("{v} 秒"),
        v @ 60..3600 => format!("{} 分", v / 60),
        v @ 3600..86400 => format!("{} 小时", v / 3600),
        v => format!("{} 天", v / 86400),
    };
    format!("{} · {distance}前", at.format("%m-%d %H:%M:%S"))
}

pub(super) const RECENT: &str = "盘中报价，最近 5 分钟内更新";

pub(super) fn intraday(d: &V, q: &V, t: Time) -> bool {
    let plan = &d["plan"];
    let extra = q["bridge"].is_string() || q["fast_source"].is_string();
    t.hour() < 15
        && plan["open"] == true
        && plan["day"] == date(t)
        && screen::valid_bar(q).is_some()
        && stamp(&q["asof"]).is_some_and(|at| session::fresh(t, at))
        && (extra
            || (plan["quote_state"] != "awaiting_open"
                && d["status"] == "已同步"
                && stamp(&d["due"]).is_some_and(|due| due > t)))
}

pub(super) fn validity(snapshot: &V, row: &V, t: Time) -> (Color, &'static str) {
    let extra = row["bridge"].is_string() || row["fast_source"].is_string();
    if row["daily_only"] == true {
        return (GOLD, "历史日线收盘价，非实时行情");
    }
    if row["conflict"] == true {
        return (RED, "同一秒报价不一致，暂停该股提醒");
    }
    if extra && row["last_price"].is_null() {
        return (
            GOLD,
            match row["bridge"].as_str() {
                Some("待取价") => "正在获取报价…",
                Some("日额度耗尽") => "今天的行情查询次数已用完",
                Some("行情密钥缺失或无效") => "无法查询行情，请检查行情服务的 API 密钥",
                Some("当前接口权限不足") => "当前账号无权查看这只股票的行情",
                Some("来源数据尚未就绪") => "还没有有效报价，稍后自动重试",
                _ => "暂时无法获取报价，稍后自动重试",
            },
        );
    }
    let p = &snapshot["plan"];
    let Some(at) = stamp(&row["asof"]) else {
        return (GOLD, "报价时间未知");
    };
    if at > t + Duration::seconds(10) {
        return (RED, "报价时间异常");
    }
    if !extra && p["quote_state"] == "awaiting_open" {
        return (GOLD, "等待开盘报价");
    }
    if screen::valid_bar(row).is_none() {
        return (GOLD, "价格或成交量无效");
    }
    if date(at) != date(t) {
        return (GOLD, "历史报价，不能视为今日行情");
    }
    if p["day"] != date(t) {
        return (GOLD, "今天的交易日历尚未确认");
    }
    if p["open"] != true {
        return (
            GOLD,
            if p["phase"] == "休市" {
                "休市 · 报价只供回看"
            } else {
                "交易日未确认"
            },
        );
    }
    if !extra
        && (snapshot["status"]
            .as_str()
            .is_some_and(|s| s.starts_with("采集失败"))
            || stamp(&snapshot["due"]).is_some_and(|due| due <= t))
    {
        return (GOLD, "行情更新延迟，请留意报价时间");
    }
    if !extra && p["confirmed"] == true && at.hour() >= 15 && t.hour() >= 15 {
        return (TEAL, "收盘价已确认");
    }
    if !session::trading(t) {
        return (GOLD, "当前非交易时段");
    }
    if !session::fresh(t, at) {
        return (GOLD, "报价已过期或不在交易时段");
    }
    (TEAL, RECENT)
}

impl App {
    pub(super) fn source_key(&mut self, key: Key) -> bool {
        if self.tab != 0 {
            return false;
        }
        if self.sources.is_some() {
            match key {
                Key::Char('i') | Key::Enter | Key::Esc => self.sources = None,
                Key::Up | Key::Char('k') => {
                    self.source_scroll = self.source_scroll.saturating_sub(1)
                }
                Key::Down | Key::Char('j') => {
                    self.source_scroll = self.source_scroll.saturating_add(1)
                }
                Key::Home => self.source_scroll = 0,
                Key::End => self.source_scroll = usize::MAX,
                Key::PageDown => self.source_scroll = self.source_scroll.saturating_add(6),
                Key::PageUp => self.source_scroll = self.source_scroll.saturating_sub(6),
                Key::Char('1'..='9')
                | Key::Tab
                | Key::BackTab
                | Key::Char('q' | 'r' | ' ' | '?') => return false,
                _ => (),
            }
            return true;
        }
        if key != Key::Char('i') {
            return false;
        }
        self.sources = self
            .chart
            .as_ref()
            .map(|c| c.symbol.clone())
            .or_else(|| self.focused_symbol.clone());
        self.source_scroll = 0;
        if self.sources.is_some() && self.demo_time.is_none() {
            self.reload_flows();
        }
        true
    }

    fn evidence_lines(&self, symbol: &str) -> Vec<(Color, String)> {
        let t = self.reference_time();
        let data = &self.data;
        let source = if self.demo_time.is_some() {
            "演示"
        } else {
            "扶摇"
        };
        let quotes = rows(&data["quotes"]["item"]);
        let q = quotes
            .iter()
            .find(|x| x["thscode"] == symbol)
            .unwrap_or(&V::Null);
        let quote_source = q["fast_source"].as_str().unwrap_or(source);
        let (color, why) = validity(data, q, t);
        let valid = quotes
            .iter()
            .filter(|x| screen::valid_bar(x).is_some() && stamp(&x["asof"]).is_some())
            .count();
        let captured = data["captured"]
            .as_str()
            .and_then(|s| s.parse::<Time>().ok())
            .map(|at| {
                at.with_timezone(t.offset())
                    .format("%Y-%m-%d %H:%M:%S")
                    .to_string()
            })
            .unwrap_or("未知".into());
        let mut lines = vec![
            (color, format!("01  自选行情  /  {quote_source}   {why}")),
            (
                BASE,
                format!(
                    "本股更新 {}   价格与时间齐全 {valid}/{}",
                    age(&q["asof"], t),
                    quotes.len()
                ),
            ),
            (
                BASE,
                format!(
                    "自选最早报价 {}   本机更新 {captured}",
                    when(&data["quotes"]["timestamp"])
                ),
            ),
            (DIM, "报价时间与最后成交时间可能不同。".into()),
        ];
        let stats = self.fast.quality(symbol);
        if !stats.is_empty() {
            lines.push((TEAL, "本次盯盘 · 本股行情质量".into()));
            lines.extend(stats.into_iter().map(|s| (BASE, s)));
        }
        let route = &data["dailySources"][symbol];
        let bars = rows(&data["bars"][symbol]);
        let end = bars
            .last()
            .and_then(|v| v[0].as_f64())
            .and_then(|ms| stamp(&json!(ms as i64)));
        lines.push((
            TEAL,
            format!(
                "02  不复权日线  /  {}",
                route["label"].as_str().unwrap_or("本机缓存")
            ),
        ));
        lines.push((
            BASE,
            format!(
                "历史 {} 根   截至 {}",
                bars.len(),
                end.map(|v| v.date_naive().to_string())
                    .unwrap_or("未知".into())
            ),
        ));
        if let Some(provider) = route["provider"].as_str() {
            lines.push((
                BASE,
                format!(
                    "备用 {provider} · 开高低收核对 {} 日 · {}",
                    val(&route["overlap"]),
                    val(&route["reason"])
                ),
            ));
            if let Some(dates) = backup_dates(route) {
                lines.push((BASE, dates));
            }
            lines.push((
                DIM,
                format!("上次检查 {} · 日线可能延迟", val(&route["checked"])),
            ));
        }
        if let Some(reason) = route["refresh"].as_str() {
            lines.push((GOLD, format!("{reason} · {}", val(&route["attempt"]))));
        }
        let market = &data["breadth"];
        let included = ["up", "down", "flat"]
            .iter()
            .try_fold(0_u64, |a, key| a.checked_add(market[key].as_u64()?));
        let up = quotes
            .iter()
            .filter(|q| q["price_change_ratio_pct"].as_f64().is_some_and(|v| v > 0.))
            .count();
        lines.push((TEAL, format!("03  全市场涨跌  /  {source}")));
        lines.push((
            BASE,
            format!(
                "{}   纳入 {}/{}   排除 {}",
                age(&market["timestamp"], t),
                val(&json!(included)),
                val(&market["total"]),
                val(&market["excluded"])
            ),
        ));
        lines.push((
            DIM,
            format!(
                "对照自选报价时间 · {}",
                breadth::context(data, up, quotes.len())
            ),
        ));
        let latest = rows(&data["news"])
            .iter()
            .filter_map(|n| n[0].as_i64())
            .max();
        lines.push((TEAL, format!("04  快讯与热榜  /  {source} · 仅作背景")));
        lines.push((
            BASE,
            format!(
                "展示 {} 条快讯   最新发布 {}",
                rows(&data["news"]).len(),
                age(&json!(latest), t)
            ),
        ));
        lines.push((
            BASE,
            format!(
                "展示 {} 条热榜   归属时点 {}",
                rows(&data["hot"]).len(),
                age(&data["heatTime"], t)
            ),
        ));
        lines.push((TEAL, "05  资金流  /  单独展示，AI 不会自动使用".into()));
        if rows(&data["flows"]).is_empty() {
            lines.push((DIM, "无可用资金数据。成交额不能替代净流入。".into()));
        }
        for f in rows(&data["flows"]) {
            if let Some(note) = f["notice"].as_str() {
                lines.push((GOLD, note.into()));
                continue;
            }
            if f["timestamp"].is_i64() && f["values"].get(symbol).is_none() {
                continue;
            }
            if let Some(error) = f["error"].as_str() {
                lines.push((GOLD, error.to_owned()));
                continue;
            }
            let present = f["values"][symbol].is_number() || f["levels"][symbol].is_object();
            let lag = if f["age_seconds"].is_u64() {
                format!("时差 {} 秒", val(&f["age_seconds"]))
            } else {
                "日级，实际延迟未知".into()
            };
            lines.push((
                if present { BASE } else { GOLD },
                format!(
                    "{}   {}   {}/{}   本标的{}",
                    val(&f["kind"]),
                    val(&f["source"]),
                    val(&f["covered"]),
                    val(&f["total"]),
                    if present { "有记录" } else { "缺失" }
                ),
            ));
            lines.push((DIM, format!("观察 {} · {lag}", val(&f["asof"]))));
            if let Some(message) = f["refresh"].as_str() {
                lines.push((GOLD, message.into()));
            }
        }
        lines
    }

    pub(super) fn source_frame(&mut self, w: usize, h: usize) -> Vec<Line> {
        let symbol = self.sources.as_deref().unwrap_or_default();
        let status = if self.demo_time.is_some() {
            "演示"
        } else if self.connected {
            "本机"
        } else {
            "离线"
        };
        let mut frame = vec![vec![(
            TEAL,
            format!(
                " FINS / {status} 来源  {symbol}{}",
                if self.paused { " · 已暂停" } else { "" }
            ),
        )]];
        let available = h.saturating_sub(2);
        let content: Vec<_> = self
            .evidence_lines(symbol)
            .into_iter()
            .flat_map(|(c, s)| wrap(&s, w).into_iter().map(move |v| vec![(c, v)]))
            .collect();
        self.source_scroll = self
            .source_scroll
            .min(content.len().saturating_sub(available));
        let end = (self.source_scroll + available).min(content.len());
        frame.extend(content[self.source_scroll..end].iter().cloned());
        frame.resize(h.saturating_sub(1), Vec::new());
        frame.push(vec![(
            TEAL,
            format!("↑ ↓ 滚动   i / Esc 返回   {end}/{}", content.len()),
        )]);
        frame.truncate(h);
        frame
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stale_time_and_no_calendar_are_separate() {
        let t: Time = "2026-12-25T10:00:00+08:00".parse().unwrap();
        let snapshot = json!({"plan":{"open":true,"day":date(t)}});
        let mut row = json!({"last_price":10,"low_price":9,"high_price":11,"volume":1,
          "asof":t.timestamp_millis(),"price_change_ratio_pct":1});
        assert_eq!(validity(&snapshot, &row, t).0, TEAL);
        assert!(
            validity(&snapshot, &row, t + Duration::minutes(5))
                .1
                .contains("过期")
        );
        assert!(
            validity(&snapshot, &row, t + Duration::days(1))
                .1
                .contains("历史")
        );
        let closed = json!({"plan":{"day":date(t),"open":false,"phase":"休市"}});
        assert!(validity(&closed, &row, t).1.contains("休市"));
        row["asof"] = json!((t + Duration::seconds(11)).timestamp_millis());
        assert_eq!(validity(&snapshot, &row, t).0, RED);
        row["asof"] = V::Null;
        assert!(validity(&snapshot, &row, t).1.contains("未知"));
    }
    #[test]
    fn demo_stays_isolated_and_restores_selection() {
        let t = showcase::time();
        let mut app = App {
            demo_time: Some(t),
            focused_symbol: Some("SIM.C".into()),
            window: 30,
            query: "SIM.C".into(),
            ..Default::default()
        };
        app.install_demo(t).unwrap();
        assert!(app.chart_key(Key::Enter));
        assert!(app.source_key(Key::Char('i')));
        let frame = app.source_frame(122, 35);
        let text = frame
            .into_iter()
            .flatten()
            .map(|x| x.1)
            .collect::<Vec<_>>()
            .join(" ");
        for marker in [
            "演示 来源  SIM.C",
            "价格与时间齐全 3/3",
            "本标的缺失",
            "日级，实际延迟未知",
            "纳入 280/284",
        ] {
            assert!(text.contains(marker), "{marker}");
        }
        assert!(app.source_key(Key::End));
        assert_eq!(app.source_frame(34, 11).len(), 11);
        assert!(app.source_scroll > 0);
        assert!(app.source_key(Key::Esc));
        assert!(app.chart.is_some());
        assert_eq!(app.query, "SIM.C");
        assert!(app.chart_key(Key::Enter));
        app.focused_symbol = None;
        app.source_key(Key::Char('i'));
        assert!(app.sources.is_none());
    }
}
