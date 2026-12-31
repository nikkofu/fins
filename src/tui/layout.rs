use super::*;
fn pad(s: &str, w: usize) -> String {
    let v = wrap(s, w).into_iter().next().unwrap_or_default();
    let spaces = w.saturating_sub(v.width());
    format!("{v}{}", " ".repeat(spaces))
}
impl App {
    fn frame(&mut self, cols: u16, lines: u16) -> Vec<Line> {
        let w = usize::from(cols.saturating_sub(2)).max(1);
        let h = usize::from(lines);
        let mut frame = Vec::<Line>::new();
        let compact = w < 66 || h < 17;
        let split =
            (!compact && w >= 108 && !self.help && self.tab != 6).then_some(match self.tab {
                1 => 62,
                0 => w.saturating_sub(54).clamp(54, 100),
                4 => 54,
                2 => 39,
                _ => w / 2,
            });
        let detail_width = split.map_or(w, |n| w - n - 3);
        let initial_index = self.index;
        let mut page = self.page(detail_width, initial_index);
        let connection = if self.demo_time.is_some() {
            if self.paused {
                "演示 · 已暂停"
            } else {
                "演示 · 合成数据"
            }
        } else if self.paused {
            "已暂停"
        } else if !self.connected && self.fast.available() {
            "独立行情 · 后台未连接"
        } else if !self.connected {
            if self.data["quotes"]["item"].is_array() {
                "离线 · 查看上次行情"
            } else {
                "未连接 · 暂无行情"
            }
        } else if self.data["due"]
            .as_i64()
            .is_some_and(|ms| now().timestamp_millis() > ms.saturating_add(120000))
        {
            "更新延迟"
        } else {
            match self.data["status"].as_str() {
                Some(s) if s.starts_with("采集失败") => "更新失败，显示上次行情",
                Some(s) if s.starts_with("启动中") => "正在加载行情",
                Some(s) => s,
                None => "已连接",
            }
        };
        frame.push(vec![(
            if connection == "已同步" {
                TEAL
            } else {
                GOLD
            },
            if compact {
                format!(" FINS / {}  {}", TABS[self.tab], connection)
            } else {
                format!(
                    " F I N S   /   {}    {}   {}   上海时间{}",
                    TABS[self.tab],
                    connection,
                    self.checked,
                    if self.connected && w >= 80 && !self.paused {
                        format!("    下次更新 {}", when(&self.data["due"]))
                    } else {
                        String::new()
                    }
                )
            },
        )]);
        if compact {
            frame.push(vec![(
                TEAL,
                format!(" {}/{}   ← → 翻页   ? 帮助", self.tab + 1, TABS.len()),
            )]);
            if self.tab == 1 && self.week.is_none() && !self.help && self.err.is_empty() {
                let u = &self.usage;
                let a = &self.data["agents"];
                page.head = vec![
                    (TEAL, format!("AI 用量  {}  [ ] 换日   w 七日", self.day)),
                    (
                        BASE,
                        format!(
                            "调用 {}   用量未知 {}",
                            val(&u["calls"]),
                            val(&u["unknown_receipts"])
                        ),
                    ),
                    (
                        BASE,
                        format!(
                            "已知 {}   预留 {}",
                            val(&u["recorded_tokens"]),
                            if self.connected
                                && self.day == date(now())
                                && u["saved_reservation"].is_null()
                            {
                                val(&a["reserved"])
                            } else {
                                val(&u["saved_reservation"])
                            }
                        ),
                    ),
                    (DIM, "角色        工具         调用   Token".into()),
                ];
                if let Some(warning) = audit::warning(u) {
                    page.head.insert(
                        1,
                        (
                            if u["integrity"]["state"] == "partial" {
                                GOLD
                            } else {
                                RED
                            },
                            warning.into(),
                        ),
                    );
                }
                for (x, (_, label)) in rows(&u["groups"]).iter().zip(&mut page.list) {
                    *label = format!(
                        "{:<10} {:<9} {:>4} {:>8}",
                        val(&x["role"]),
                        val(&x["provider"]),
                        val(&x["usage"]["attempts"]),
                        val(&x["usage"]["reported_total"])
                    );
                }
            }
            if self.tab == 0 && !self.help {
                page.head.clear();
                page.head.push((
                    TEAL,
                    format!(
                        "自选报价 {}   {}",
                        when(&self.data["quotes"]["timestamp"]),
                        clean(&self.data["plan"]["phase"])
                    ),
                ));
            }
        } else {
            let mut tabs = Vec::new();
            for (i, tab) in TABS.iter().enumerate() {
                let n = i + 1;
                let name = if w >= 80 {
                    format!("{n} {tab}")
                } else {
                    format!("{n}{tab}")
                };
                let gap = if w >= 98 {
                    "  "
                } else if w >= 80 {
                    " "
                } else {
                    ""
                };
                let gap = if i + 1 == TABS.len() { "" } else { gap };
                tabs.push(if self.tab == i {
                    (TEAL, format!("[{name}]{gap}"))
                } else {
                    (DIM, format!(" {name} {gap}"))
                });
            }
            frame.push(tabs);
        }
        if self.tab == 0 && !self.help {
            let width = split.unwrap_or(w);
            let dir = if self.sort_key == 0 {
                ""
            } else if self.ascending {
                "↑"
            } else {
                "↓"
            };
            page.head.truncate(1);
            let fast = if self.tdx.enabled {
                format!(
                    " T 分笔 / 历史 / 板块 / 资金   V 回测   {}",
                    self.fast.label()
                )
            } else {
                self.fast.label()
            };
            if !fast.is_empty() && h >= 17 {
                page.head.push((DIM, fast));
            }
            if self.radar.engine.invalid {
                page.head
                    .push((RED, "提醒已暂停，请检查 alerts.toml".into()))
            } else if !self.paused
                && let Some(a) = self.radar.engine.latest(None, self.reference_time())
            {
                page.head.push((GOLD, format!("异动  {}", a.line())));
            }
            if h >= 18
                && let Some(leaders) = self.watch_leaders()
            {
                page.head.push((GOLD, leaders));
            }
            let action = if w >= 46 && self.demo_time.is_none() && !self.offline {
                "   g 问 AI   d 五档  B 板块"
            } else {
                ""
            };
            page.head.push((
                TEAL,
                format!(
                    " p 自选对比  n 加自选  s {}{dir}  S 反向{action}",
                    watch::SORT[self.sort_key]
                ),
            ));
            page.head.push((
                DIM,
                format!("  {}", watch::table(&self.data, None, width, self.sort_key)),
            ));
            for (q, (_, label)) in rows(&self.data["quotes"]["item"])
                .iter()
                .zip(&mut page.list)
            {
                *label = watch::table(&self.data, Some(q), width, self.sort_key);
            }
        }
        let total = page.list.len();
        if !self.help {
            let query = self.query.to_lowercase();
            let mut matches: Vec<_> = page
                .list
                .iter()
                .enumerate()
                .filter_map(|(i, (_, v))| {
                    let row_match = v.to_lowercase().contains(&query)
                        || (self.tab == 0
                            && clean(&self.data["quotes"]["item"][i]["name"])
                                .to_lowercase()
                                .contains(&query));
                    let model_match = self.tab == 1
                        && clean(&self.week.as_ref().unwrap_or(&self.usage)["groups"][i]["model"])
                            .to_lowercase()
                            .contains(&query);
                    (row_match || model_match).then_some(i)
                })
                .collect();
            self.index = self.index.min(matches.len().saturating_sub(1));
            if self.tab == 0 {
                watch::order(&self.data, &mut matches, self.sort_key, self.ascending);
                if let Some(sym) = &self.focused_symbol
                    && let Some(pos) = matches
                        .iter()
                        .position(|&idx| self.data["quotes"]["item"][idx]["thscode"] == *sym)
                {
                    self.index = pos;
                }
                self.focused_symbol = matches
                    .get(self.index)
                    .and_then(|&idx| self.data["quotes"]["item"][idx]["thscode"].as_str())
                    .map(str::to_owned);
            }
            if let Some(&chosen) = matches.get(self.index) {
                if chosen != initial_index {
                    page.detail = self.page(detail_width, chosen).detail;
                }
                page.list = matches.iter().map(|&i| page.list[i].clone()).collect();
            } else if !query.is_empty() {
                page.list.clear();
                page.detail = vec!["没有匹配项，Esc 清除筛选".to_owned()];
            }
        }
        frame.push(vec![(DIM, "─".repeat(w))]);
        if !self.help && (self.editing || !self.query.is_empty()) {
            frame.push(vec![(
                GOLD,
                format!(
                    " / {}{}    {} / {}   Enter 确认 · Esc 清除",
                    self.query,
                    if self.editing { "▏" } else { "" },
                    page.list.len(),
                    total
                ),
            )])
        }
        for (color, s) in page.head {
            frame.extend(wrap(&s, w).into_iter().map(|x| vec![(color, x)]))
        }
        let space = h.saturating_sub(frame.len() + 1);
        let pane = split.filter(|_| !page.list.is_empty() && !page.detail.is_empty());
        let window = if pane.is_some() { space } else { space / 2 }
            .max(1)
            .min(page.list.len());
        let first = self
            .index
            .saturating_sub(window / 2)
            .min(page.list.len().saturating_sub(window));
        if let Some(left) = pane {
            let detail: Vec<_> = page
                .detail
                .iter()
                .flat_map(|s| wrap(s, detail_width))
                .collect();
            let lines = space.saturating_sub(1);
            self.scroll = self.scroll.min(detail.len().saturating_sub(lines));
            let extras = self.market_extras(left, space.saturating_sub(page.list.len()));
            for offset in 0..space {
                let i = first + offset;
                let (color, label) = match page.list.get(i) {
                    Some((c, v)) if self.index == i => {
                        (if self.tab == 0 { *c } else { GOLD }, format!("▸ {v}"))
                    }
                    Some((color, v)) => (*color, format!("  {v}")),
                    None => extras
                        .get(i - page.list.len())
                        .cloned()
                        .unwrap_or((BASE, String::new())),
                };
                let value = if offset == 0 {
                    format!(
                        "详情   {} / {}{}",
                        self.index + 1,
                        page.list.len(),
                        if detail.len() > lines {
                            "   PgUp/Dn"
                        } else {
                            ""
                        }
                    )
                } else {
                    detail
                        .get(offset - 1 + self.scroll)
                        .cloned()
                        .unwrap_or_default()
                };
                let ink = if offset == 0 || self.depth && value.starts_with('卖') {
                    TEAL
                } else if self.depth && value.starts_with('买') {
                    RED
                } else if self.tab == 0
                    && (value.starts_with("市场风险  ·") || value.starts_with("区间  低"))
                {
                    GOLD
                } else {
                    BASE
                };
                frame.push(vec![
                    (color, pad(&label, left)),
                    (DIM, " │ ".into()),
                    (ink, value),
                ]);
            }
        } else {
            for (i, (color, line)) in page.list.iter().enumerate().skip(first).take(window) {
                let focus = i == self.index;
                frame.push(vec![(
                    if focus && self.tab != 0 { GOLD } else { *color },
                    format!("{} {line}", if focus { "▸" } else { " " }),
                )])
            }
            if page.list.is_empty() && page.detail.is_empty() {
                frame.push(vec![(DIM, "暂无记录".into())])
            }
            if !page.detail.is_empty() {
                frame.push(vec![(DIM, "─".repeat(w))]);
                let detail: Vec<_> = page.detail.iter().flat_map(|s| wrap(s, w)).collect();
                self.scroll = self.scroll.min(
                    detail
                        .len()
                        .saturating_sub(h.saturating_sub(frame.len() + 1)),
                );
                let shown = h.saturating_sub(frame.len() + 1);
                if shown < detail.len() && shown > 0 {
                    let pos = frame.len() - 1;
                    frame[pos][0].1 = format!(
                        "──  详情 {}–{} / {}   PgUp PgDn",
                        self.scroll + 1,
                        (self.scroll + shown).min(detail.len()),
                        detail.len()
                    )
                }
                frame.extend(
                    detail
                        .into_iter()
                        .skip(self.scroll)
                        .map(|s| vec![(BASE, s)]),
                );
            }
        }
        frame.truncate(h.saturating_sub(1));
        frame.resize(h.saturating_sub(1), vec![]);
        frame.push(vec![(
            TEAL,
            if w >= 76 {
                "← → 切页  ↑ ↓ 选择  / 搜索  @ 对话  空格 暂停  r 刷新  ? 帮助  q 退出".into()
            } else {
                "Tab 切页  / 搜索  ? 帮助  q 退出".into()
            },
        )]);
        if w < 34 || h < 11 {
            frame.clear();
            frame.push(vec![(
                GOLD,
                if self.demo_time.is_some() {
                    "演示 · 窗口过小"
                } else {
                    "窗口过小"
                }
                .into(),
            )]);
            frame.push(vec![(BASE, "至少 36 × 11".into())]);
            frame.push(vec![(TEAL, "q 退出".into())]);
            frame.truncate(h)
        }
        frame
    }
    pub(super) fn draw(&mut self) -> Result<()> {
        let (cols, lines) = terminal::size()?;
        let size = (cols.min(512), lines.min(200));
        let w = usize::from(size.0.saturating_sub(2)).max(1);
        let mut frame: Vec<Line> = if self.conversation.open() {
            self.conversation.frame(w, usize::from(size.1))
        } else if self.tdx.open {
            self.tdx.frame(w, usize::from(size.1))
        } else if self.sectors.open {
            self.sector_frame(w, usize::from(size.1))
        } else if self.radar.open {
            self.radar_frame(w, usize::from(size.1))
        } else if self.sources.is_some() && !self.help {
            self.source_frame(w, usize::from(size.1))
        } else if let Some(chart) = self.chart.as_ref().filter(|_| !self.help) {
            chart.render(self, w, usize::from(size.1))
        } else {
            self.frame(size.0, size.1)
        };
        if self.preference_error
            && let Some(row) = frame.last_mut()
        {
            *row = vec![(
                GOLD,
                " 无法读写本机偏好设置，请检查 state/tui-preferences.json".into(),
            )];
        }
        let add_cursor = self.quick_add.render(&mut frame, w);
        let mut buf = Vec::new();
        if size != self.size {
            self.previous.clear();
            self.size = size;
            queue!(buf, Clear(ClearType::All))?
        }
        for (i, line) in frame.iter().enumerate() {
            if self.previous.get(i) == Some(line) {
                continue;
            }
            queue!(buf, MoveTo(0, i as u16), Clear(ClearType::CurrentLine))?;
            let mut remaining = w;
            for (color, span) in line {
                if remaining == 0 {
                    break;
                }
                let text = wrap(span, remaining).into_iter().next().unwrap_or_default();
                remaining = remaining.saturating_sub(text.width());
                use chat::markdown::{CODE, EMPHASIS, STRONG, TITLE};
                use crossterm::style::{Attribute, SetAttribute, SetBackgroundColor};
                match *color {
                    TITLE | STRONG => queue!(buf, SetAttribute(Attribute::Bold))?,
                    EMPHASIS => queue!(buf, SetAttribute(Attribute::Italic))?,
                    CODE => queue!(
                        buf,
                        SetBackgroundColor(Color::Rgb {
                            r: 41,
                            g: 44,
                            b: 53
                        })
                    )?,
                    _ => (),
                }
                queue!(buf, Ink(*color), Print(text))?;
                if matches!(*color, TITLE | STRONG | EMPHASIS | CODE) {
                    queue!(buf, SetAttribute(Attribute::Reset))?;
                }
            }
        }
        if let Some((x, y)) = add_cursor.or_else(|| self.conversation.cursor()) {
            queue!(buf, MoveTo(x, y), Show)?;
        } else if !buf.is_empty() {
            queue!(buf, Hide)?;
        }
        self.previous = frame;
        let mut out = stdout().lock();
        out.write_all(&buf)?;
        out.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filtering_selects_correct_detail() {
        let mut app = App {
            tab: 2,
            connected: true,
            data: json!({"agents":{"items":[
           {"name":"first","provider":"agy","note":"wrong row"},
           {"name":"second","provider":"codex","note":"right row"}]}}),
            query: "CODEX".into(),
            ..Default::default()
        };
        for w in [56, 84, 136] {
            let frame = app.frame(w, 25);
            assert!(frame.iter().flatten().any(|(_, s)| s.contains("right row")));
            assert!(!frame.iter().flatten().any(|(_, s)| s.contains("wrong row")));
        }
        app.query = "empty search".into();
        assert!(
            app.frame(120, 22)
                .iter()
                .flatten()
                .any(|(_, s)| s.contains("没有匹配项"))
        );
    }
    #[test]
    fn name_filter_and_depth_follow_the_same_stock() {
        let mut app = App {
            query: "平安".into(),
            depth: true,
            window: 30,
            data: json!({"quotes":{"item":[{"thscode":"600000.SH","name":"浦发银行"},{"thscode":"000001.SZ","name":"平安银行","bids":[[12.1,20]],"asks":[[12.2,30]]}]}}),
            ..Default::default()
        };
        for width in [40, 80, 152] {
            let text = app
                .frame(width, 36)
                .into_iter()
                .flatten()
                .map(|(_, s)| s)
                .collect::<String>();
            assert!(
                text.contains("平安银行")
                    && text.contains("买1")
                    && text.contains("12.20")
                    && !text.contains("浦发银行")
            );
            assert_eq!(app.focused_symbol.as_deref(), Some("000001.SZ"));
        }
    }
    #[test]
    fn sorted_focus_follows_symbol() {
        let t = showcase::time();
        let mut app = App {
            demo_time: Some(t),
            window: 30,
            ..Default::default()
        };
        app.install_demo(t).unwrap();
        app.frame(120, 25);
        let initial = app.focused_symbol.clone();
        app.sort_key = 6;
        let view = app.frame(120, 25);
        assert_eq!(app.index, 2);
        assert_eq!(initial, app.focused_symbol);
        assert!(view.iter().flatten().any(|(_, s)| s.contains("日K趋势")));
        app.query = "SIM.C".into();
        app.frame(80, 24);
        assert_eq!(app.focused_symbol.as_deref(), Some("SIM.C"));
    }
    #[test]
    fn display_width_handles_cjk() {
        assert_eq!(pad("沪深ABC", 5), "沪深A");
        assert_eq!(pad("净额", 6), "净额  ")
    }

    #[test]
    fn overview_adapts_without_losing_tabs_or_selected_evidence() {
        let t = showcase::time();
        let mut app = App {
            window: 30,
            demo_time: Some(t),
            ..Default::default()
        };
        app.install_demo(t).unwrap();
        for cols in [68, 78, 80, 81, 82, 96, 110, 124] {
            let frame = app.frame(cols, 25);
            let labels = frame[1].iter().map(|(_, s)| s.as_str()).collect::<String>();
            assert!(labels.width() <= usize::from(cols) - 2);
            assert!(TABS.iter().all(|tab| labels.contains(tab)));
            assert!(frame.iter().flatten().any(|(_, s)| s.contains("90.0%")));
            assert_eq!(
                frame
                    .iter()
                    .flatten()
                    .any(|(_, s)| s.contains("AI 研究进度")),
                cols >= 110
            );
        }
        app.query = "SIM.B".into();
        let frame = app.frame(142, 25);
        assert!(frame.iter().flatten().any(|(_, s)| s.contains("82.0%")));
        assert!(
            !frame
                .iter()
                .flatten()
                .any(|(_, s)| s.contains("快讯与热度"))
        );
        let frame = app.frame(38, 14);
        assert!(
            frame
                .iter()
                .flatten()
                .any(|(_, s)| s.contains("报价 06-12 15:10"))
        );
    }
}
