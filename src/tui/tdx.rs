//! Only explicit TDX mode queries the SDK. No data from here is written to the daily ledger.
use super::*;
use std::sync::mpsc;
type Reply = std::result::Result<V, &'static str>;

pub(super) fn query(symbol: &str, kind: &str) -> Reply {
    if !valid_symbol(symbol) {
        return Err("股票代码无效");
    }
    let python = env::var_os("FINS_TDX_PYTHON").unwrap_or_else(|| "python3".into());
    let out = Command::new(python)
        .args(["-I", "scripts/tdx_query.py", kind, symbol])
        .env_clear()
        .env("PATH", "/usr/local/bin:/opt/homebrew/bin:/usr/bin:/bin")
        .output()
        .map_err(|_| "无法启动行情查询")?;
    if !out.status.success() || out.stdout.len() > if kind == "study" { 524288 } else { 131072 } {
        return Err("通达信查询失败，请稍后再试");
    }
    let data: V = serde_json::from_slice(&out.stdout).map_err(|_| "未取得有效数据")?;
    if kind == "profile" && data.is_object() {
        return Ok(data);
    }
    if rows(&data).is_empty() {
        return Err("暂无可用记录");
    }
    if kind == "study" {
        return chart::study::summarize(&data);
    }
    Ok(data)
}

#[derive(Default)]
pub(super) struct Detail {
    pub enabled: bool,
    pub open: bool,
    symbol: String,
    day: String,
    pub(super) kind: usize,
    scroll: usize,
    cache: [Option<(Reply, Instant)>; 6],
    pending: Option<(usize, mpsc::Receiver<Reply>)>,
}
impl Detail {
    pub fn busy(&self) -> bool {
        self.open && self.pending.is_some()
    }
    pub fn poll(&mut self, t: Time) {
        if !self.open {
            return;
        }
        if self.day != date(t) {
            self.day = date(t);
            self.cache = Default::default();
            self.pending = None;
            self.scroll = 0;
        }
        if let Some((i, rx)) = &self.pending {
            match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return,
                result => {
                    self.cache[*i] = Some((result.unwrap_or(Err("请求中断")), Instant::now()))
                }
            }
            self.pending = None;
        }
        let interval = if self.kind == 0 && session::trading(t) {
            10
        } else {
            300
        };
        if self.cache[self.kind]
            .as_ref()
            .is_some_and(|(v, at)| at.elapsed().as_secs() < if v.is_err() { 60 } else { interval })
        {
            return;
        }
        let (tx, rx) = mpsc::sync_channel(1);
        self.pending = Some((self.kind, rx));
        let code = self.symbol.clone();
        let kind = ["ticks", "day", "groups", "flows", "dated", "study"][self.kind];
        thread::spawn(move || {
            let _ = tx.send(query(&code, kind));
        });
    }
    pub(super) fn study_preview(&self) -> Option<(&str, &str)> {
        if !self.open || self.kind != 5 || self.day != date(now()) {
            return None;
        }
        let (Ok(data), loaded) = self.cache[5].as_ref()? else {
            return None;
        };
        if loaded.elapsed().as_secs() >= 300 {
            return None;
        }
        Some((&self.symbol, data["review"].as_str()?))
    }
    pub fn frame(&mut self, w: usize, h: usize) -> Vec<Line> {
        let mut out = vec![vec![(
            TEAL,
            format!(
                " 通达信  /  {}   {}   {}",
                self.symbol,
                [
                    "分笔成交",
                    "历史日线",
                    "所属板块",
                    "资金分布",
                    "日资金",
                    "开盘突破回测"
                ][self.kind],
                if self.kind == 0 {
                    self.cache[0]
                        .as_ref()
                        .and_then(|(v, _)| v.as_ref().ok())
                        .and_then(|data| data[0][3].as_str())
                        .unwrap_or("查询中")
                } else if self.kind == 3 {
                    "日期未确认"
                } else if self.kind == 4 {
                    "单位 · 万元"
                } else {
                    &self.day
                }
            ),
        )]];
        let title = match self.kind {
            0 => " 时间          价格       成交量(手) · 最近 200 条",
            1 => " 日期          开      高      低      收       成交量(股) · 不复权",
            2 => " 分类        板块名称",
            5 => " 本地模拟 · 已结束交易日   g 请 AI 复核   PgDn 逐日结果",
            4 => " 日期 / 档位     买入(万)      卖出(万)      净额(万)",
            _ => " 档位       买入占比    卖出占比    差值(百分点)",
        };
        out.push(vec![(DIM, title.into())]);
        let mut entries = vec![];
        match &self.cache[self.kind] {
            None => entries.push(" 正在查询…".into()),
            Some((Err(why), _)) => entries.push(format!(" {why}")),
            Some((Ok(data), _)) => {
                let data = if self.kind == 5 { &data["lines"] } else { data };
                for n in 0..rows(data).len() {
                    let x = &data[if self.kind == 1 {
                        rows(data).len() - 1 - n
                    } else {
                        n
                    }];
                    if self.kind == 5 {
                        entries.extend(wrap(x.as_str().unwrap_or_default(), w.max(1)));
                        continue;
                    }
                    if self.kind == 4 {
                        let summary = format!(
                            " {}   特大单和大单合计净额 {:+.2} 万元",
                            clean(&x["day"]),
                            x["large_net"].as_f64().unwrap_or_default()
                        );
                        entries.extend(wrap(&summary, w.max(1)));
                        for (label, r) in ["特大单", "大单  ", "中单  ", "小单  "]
                            .iter()
                            .zip(rows(&x["levels"]))
                        {
                            let s = format!(
                                "  {label}     {:>11}   {:>11}   {:>11}",
                                val(&r[0]),
                                val(&r[1]),
                                val(&r[2])
                            );
                            entries.extend(wrap(&s, w.max(1)));
                        }
                        entries.push(String::new());
                        continue;
                    }
                    let line = match self.kind {
                        0 => format!(" {}  {:>9}   {:>12}", clean(&x[0]), val(&x[1]), val(&x[2])),
                        1 => format!(
                            " {}  {:>7} {:>7} {:>7} {:>7} {:>12}",
                            stamp(&x[0]).map(date).unwrap_or_default(),
                            val(&x[1]),
                            val(&x[2]),
                            val(&x[3]),
                            val(&x[4]),
                            x[5].as_f64().map(|v| format!("{v:.0}")).unwrap_or_default()
                        ),
                        2 => format!(" {}        {}", clean(&x[0]), clean(&x[1])),
                        _ => {
                            let buy = x[2].as_f64().unwrap_or_default();
                            let sell = x[3].as_f64().unwrap_or_default();
                            format!(
                                " {:<4}   {buy:>8.2}%    {sell:>8.2}%      {:+.2}",
                                clean(&x[1]),
                                buy - sell
                            )
                        }
                    };
                    entries.extend(wrap(&line, w.max(1)));
                }
            }
        }
        if self.kind == 3
            && let Some((Ok(data), _)) = &self.cache[3]
        {
            entries.push(String::new());
            for line in [
                format!(" 开盘累计至 {} · 来源未提供日期", clean(&data[0][0])),
                " 各档分别占买入或卖出总额的比例。".into(),
                " 差值为买入占比减卖出占比，不是净流入金额。".into(),
                " 仅供查看，不参与策略筛选或 AI 分析。".into(),
            ] {
                entries.extend(wrap(&line, w.max(1)));
            }
        }
        let usable = h.saturating_sub(3);
        self.scroll = self.scroll.min(entries.len().saturating_sub(usable));
        out.extend(
            entries
                .into_iter()
                .skip(self.scroll)
                .take(usable)
                .map(|s| vec![(BASE, s)]),
        );
        out.resize(h.saturating_sub(1), vec![]);
        out.push(vec![(
            TEAL,
            " Tab 切换分笔 / 日线 / 板块 / 占比 / 日资金 / 回测   ↑↓ 翻阅   T 或 Esc 返回".into(),
        )]);
        out
    }
}
impl App {
    pub(super) fn tdx_key(&mut self, key: Key) -> bool {
        if !self.tdx.enabled {
            return false;
        }
        if !self.tdx.open {
            if !matches!(key, Key::Char('T' | 'V'))
                || self.tab != 0
                || self.help
                || self.sources.is_some()
                || self.sectors.open
                || self.radar.open
            {
                return false;
            }
            let Some(symbol) = self
                .chart
                .as_ref()
                .map(|c| &c.symbol)
                .or(self.focused_symbol.as_ref())
            else {
                return false;
            };
            if symbol != &self.tdx.symbol {
                self.tdx = Detail {
                    symbol: symbol.clone(),
                    kind: self.tdx.kind,
                    enabled: true,
                    ..Default::default()
                };
            }
            if key == Key::Char('V') {
                self.tdx.kind = 5;
                self.tdx.scroll = 0;
            } else {
                self.tdx.scroll = 0;
            }
            self.tdx.open = true;
            return true;
        }
        if key == Key::Char('g') && self.tdx.kind == 5 {
            self.suggest_study();
            return true;
        }
        let v = &mut self.tdx;
        match key {
            Key::Char('T') | Key::Esc => v.open = false,
            Key::Tab | Key::Right | Key::Left | Key::BackTab => {
                v.kind = (v.kind
                    + if matches!(key, Key::Left | Key::BackTab) {
                        5
                    } else {
                        1
                    })
                    % 6;
                v.scroll = 0
            }
            Key::Up | Key::Char('k') => v.scroll = v.scroll.saturating_sub(1),
            Key::Down | Key::Char('j') => v.scroll += 1,
            Key::Home => v.scroll = 0,
            Key::PageUp => v.scroll = v.scroll.saturating_sub(8),
            Key::PageDown => v.scroll += 8,
            Key::Char('q') => return false,
            _ => (),
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn navigation_does_not_run_queries_in_demo_or_offline() {
        let mut app = App {
            focused_symbol: Some("600000.SH".into()),
            ..Default::default()
        };
        assert!(!app.tdx_key(Key::Char('T')));
        app.tdx.enabled = true;
        assert!(app.tdx_key(Key::Char('T')));
        assert_eq!(app.tdx.symbol, "600000.SH");
        app.tdx.cache[0] = Some((Ok(json!([["10:01:00", 11.2, 23]])), Instant::now()));
        let lines = app.tdx.frame(90, 20);
        assert!(lines.iter().flatten().any(|(_, s)| s.contains("11.20")));
        assert!(app.tdx_key(Key::Tab));
        assert_eq!(app.tdx.kind, 1);
        assert!(app.tdx_key(Key::Tab));
        assert_eq!(app.tdx.kind, 2);
        assert!(app.tdx_key(Key::Tab));
        assert_eq!(app.tdx.kind, 3);
        assert!(app.tdx_key(Key::Tab));
        assert_eq!(app.tdx.kind, 4);
        assert!(app.tdx_key(Key::Left));
        assert!(app.tdx_key(Key::Left));
        assert_eq!(app.tdx.kind, 2);
        assert!(app.tdx_key(Key::Esc));
        assert!(!app.tdx.open);
    }
}
