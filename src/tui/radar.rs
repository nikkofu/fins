//! A sortable research shortlist, not a forecast or a trading instruction.
use super::*;
#[derive(Default)]
pub(super) struct Radar {
    pub open: bool,
    pub index: usize,
    symbol: Option<String>,
    scroll: usize,
    pub engine: pulse::Pulse,
}
struct Candidate {
    code: String,
    price: f64,
    gain: f64,
    position: Option<f64>,
    drop: f64,
    score: u8,
    why: String,
    at: Time,
}
fn compare(d: &V, t: Time, demo: bool) -> Vec<Candidate> {
    let rules = &d["plan"]["rules"];
    let mut result = vec![];
    for q in rows(&d["quotes"]["item"]) {
        if !demo && !sources::intraday(d, q, t) {
            continue;
        }
        let Some((price, gain, hi, lo, _)) = screen::valid_bar(q) else {
            continue;
        };
        let Some(at) = stamp(&q["asof"]) else {
            continue;
        };
        result.push(Candidate {
            code: clean(&q["thscode"]),
            price,
            gain,
            position: screen::position(price, hi, lo),
            drop: (hi - price) / hi * 100.,
            score: 0,
            why: String::new(),
            at,
        });
    }
    if result.is_empty() {
        return result;
    }
    let avg = result.iter().map(|r| r.gain).sum::<f64>() / result.len() as f64;
    for r in &mut result {
        let mut matches = vec![];
        if let (Some(min), Some(max)) = (rules["min_gain"].as_f64(), rules["max_gain"].as_f64())
            && (min..=max).contains(&r.gain)
        {
            matches.push("涨幅达标")
        }
        if r.position
            .zip(rules["min_position"].as_f64())
            .is_some_and(|(p, min)| p >= min)
        {
            matches.push("接近日高")
        }
        if r.gain > avg {
            matches.push("强于自选均值")
        }
        r.score = matches.len() as u8;
        r.why = if matches.is_empty() {
            "暂无符合项".into()
        } else {
            matches.join(" · ")
        };
    }
    result.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.drop.total_cmp(&b.drop))
            .then_with(|| a.code.cmp(&b.code))
    });
    result
}
impl App {
    pub(super) fn radar_key(&mut self, key: Key) -> bool {
        if !self.radar.open {
            if self.tab != 0 || self.help || self.sources.is_some() || key != Key::Char('p') {
                return false;
            }
            self.radar.open = true;
            self.radar.index = 0;
            self.radar.symbol = None;
            self.radar.scroll = 0;
            return true;
        }
        let r = &mut self.radar;
        match key {
            Key::Esc | Key::Char('p') => r.open = false,
            Key::Up | Key::Char('k') => {
                r.index = r.index.saturating_sub(1);
                r.symbol = None;
            }
            Key::Down | Key::Char('j') => {
                r.index += 1;
                r.symbol = None;
            }
            Key::PageUp => r.scroll = r.scroll.saturating_sub(3),
            Key::PageDown => r.scroll = r.scroll.saturating_add(3),
            Key::Enter | Key::Char('g' | '@') => {
                if let Some(sym) = r.symbol.clone() {
                    r.open = false;
                    self.chart = None;
                    self.query.clear();
                    self.scroll = 0;
                    self.focused_symbol = Some(sym);
                    if key == Key::Char('g') && !self.offline && self.demo_time.is_none() {
                        self.suggest_analysis()
                    } else if key == Key::Char('@') {
                        self.open_chat()
                    }
                }
            }
            Key::Char('q' | ' ' | 'r') => return false,
            _ => (),
        }
        true
    }
    pub(super) fn radar_frame(&mut self, w: usize, h: usize) -> Vec<Line> {
        let demo = self.demo_time.is_some();
        let t = self.reference_time();
        let ranked = if self.offline
            || self.paused
            || (!demo && !self.connected && !self.fast.available())
        {
            vec![]
        } else {
            compare(&self.data, t, demo)
        };
        let insight = if !self.paused
            && self.connected
            && self.data["agents"]["captured"] == self.data["captured"]
            && rows(&self.data["alerts"])
                .iter()
                .any(|a| stamp(&a["at"]).is_some_and(|at| session::fresh(t, at)))
            && stamp(&self.data["due"]).is_some_and(|due| due > t)
        {
            rows(&self.data["agents"]["items"]).iter().find(|item| {
                item["name"] == "technical"
                    && item["note"]
                        .as_str()
                        .is_some_and(|s| s.starts_with("盘中异动"))
            })
        } else {
            None
        };
        let fast = self.fast.label();
        let r = &mut self.radar;
        r.index = ranked
            .iter()
            .position(|x| Some(&x.code) == r.symbol.as_ref())
            .unwrap_or(r.index)
            .min(ranked.len().saturating_sub(1));
        r.symbol = ranked.get(r.index).map(|x| x.code.clone());
        let mut lines = Vec::new();
        let mut line = |color, text: String| lines.push(vec![(color, text)]);
        line(
            TEAL,
            format!(
                " FINS   /   自选对比    {}    有效报价 {} / {}",
                if demo {
                    "演示"
                } else if self.paused {
                    "已暂停"
                } else if !session::trading(t) || t.hour() >= 15 {
                    "非交易时段"
                } else {
                    "盘中"
                },
                ranked.len(),
                rows(&self.data["quotes"]["item"]).len()
            ),
        );
        line(
            DIM,
            " 每项 1 分 · 涨幅达标 / 接近日高 / 强于自选平均   同分按回落从小到大".into(),
        );
        line(
            BASE,
            "    代码          涨跌幅     回落     符合    报价时间      原因".into(),
        );
        let visible = (h / 3).max(1).min(ranked.len());
        let first = r
            .index
            .saturating_sub(visible / 2)
            .min(ranked.len().saturating_sub(visible));
        for (i, x) in ranked.iter().enumerate().skip(first).take(visible) {
            line(
                if i == r.index { GOLD } else { BASE },
                format!(
                    " {}  {:<10}  {:>+6.2}%   {:>5.2}%     {}/3    {}      {}",
                    if i == r.index { "›" } else { " " },
                    x.code,
                    x.gain,
                    x.drop,
                    x.score,
                    x.at.format("%H:%M:%S"),
                    x.why
                ),
            );
        }
        if let Some(x) = ranked.get(r.index) {
            line(
                TEAL,
                format!(" {}   {:.2} 元    {}", x.code, x.price, x.why),
            );
            if let Some(a) = r.engine.latest(Some(&x.code), t) {
                line(GOLD, format!(" 观察重点 · {}", a.interpretation()));
            }
            if let Some(l) = r.engine.rules.levels.get(&x.code) {
                line(
                    GOLD,
                    format!(
                        " 设定提醒    上穿 {}    下破 {}",
                        val(&json!(l.above)),
                        val(&json!(l.below))
                    ),
                );
            }
        } else {
            line(
                GOLD,
                if self.paused {
                    " 刷新已暂停，空格恢复"
                } else {
                    " 等待有效盘中行情，休市或过期报价不排名"
                }
                .into(),
            );
        }
        if !fast.is_empty() {
            line(DIM, fast);
        }
        if let Some(x) = insight {
            let answer = if x["last"]["ok"] == true && x["last"]["input"] == x["note"] {
                format!(
                    "AI 解读 · {} ms · {}",
                    val(&x["last"]["ms"]),
                    val(&x["last"]["answer"])
                )
            } else {
                format!("技术分析 · {} · {}", val(&x["status"]), clean(&x["note"]))
            };
            for v in wrap(&answer, w.max(1)).into_iter().take(3) {
                line(TEAL, v)
            }
        }
        if r.engine.invalid {
            line(RED, " 提醒已暂停，请检查 alerts.toml".into())
        }
        line(
            TEAL,
            " 今日异动  /  最近在前     报价到本机的时间差可能包含数据源延迟".into(),
        );
        if r.engine.recent.is_empty() {
            line(DIM, " 暂无异动 · 从打开终端后开始记录".into());
        }
        r.scroll = r.scroll.min(r.engine.recent.len().saturating_sub(1));
        for a in r.engine.recent.iter().skip(r.scroll).take(h) {
            for part in wrap(&format!(" {} · 相差 {} ms", a.line(), a.lag_ms), w.max(1)) {
                line(if a.risk { GOLD } else { BASE }, part)
            }
        }
        lines.truncate(h.saturating_sub(1));
        lines.resize(h.saturating_sub(1), vec![]);
        lines.push(vec![(
            TEAL,
            " ↑↓ 选择  Enter 定位  g 问 AI  PgUp/Dn 记录  p 返回".into(),
        )]);
        lines
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn comparison_excludes_stale_and_explains_ranking() {
        let t: Time = "2026-12-30T10:00:00+08:00".parse().unwrap();
        let q = |sym: &str, p: f64, g: f64, age: i64| json!({"thscode":sym,"last_price":p,"price_change_ratio_pct":g,"low_price":9,"high_price":11,"volume":1,"asof":t.timestamp_millis()-age});
        let d = json!({"status":"已同步","due":t.timestamp_millis()+60000,"plan":{"open":true,"day":date(t),"rules":{"min_gain":1,"max_gain":3,"min_position":0.75}},"quotes":{"item":[q("A",10.,-1.,0),q("B",11.,2.,0),q("C",11.,20.,300000)]}});
        let r = compare(&d, t, false);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].code, "B");
        assert_eq!(r[0].score, 3);
        assert!(r[0].why.contains("强于自选均值"));
    }
}
