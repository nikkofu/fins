//! Sector totals cover only the selected watchlist. Concept memberships overlap.
use super::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::mpsc,
};
type Groups = BTreeMap<(String, String, String), BTreeSet<String>>;
type Reply = std::result::Result<Groups, &'static str>;
fn groups(data: &V, pool: &[String]) -> Groups {
    let mut out = Groups::new();
    for row in rows(&data["item"]) {
        let symbol = clean(&row["thscode"]);
        if !pool.contains(&symbol) {
            continue;
        }
        for item in rows(&row["index_list"]) {
            let kind = match item["type"].as_str() {
                Some("industry") => "行业",
                Some("cn_concept") => "概念",
                _ => continue,
            };
            let id = clean(&item["thscode"]);
            let name = clean(&item["name"]);
            if id.is_empty() || name.is_empty() {
                continue;
            }
            out.entry((kind.into(), id, name))
                .or_default()
                .insert(symbol.clone());
        }
    }
    out
}
#[derive(Default)]
pub(super) struct Sectors {
    pub open: bool,
    pub(super) concept: bool,
    index: usize,
    pool: Vec<String>,
    data: Groups,
    pending: Option<mpsc::Receiver<Reply>>,
    error: Option<&'static str>,
    selected: Option<String>,
    loaded: Option<Time>,
}
impl Sectors {
    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }
    fn load(&mut self, pool: Vec<String>, demo: bool, offline: bool, t: Time) {
        if self.pool != pool {
            self.data.clear();
            self.loaded = None;
            self.pending = None;
            self.selected = None;
            self.index = 0;
        }
        self.pool = pool;
        if self.busy()
            || self.loaded.is_some_and(|at| {
                date(at) == date(t)
                    && (t - at).num_seconds() < if self.error.is_some() { 120 } else { 3600 }
            })
        {
            return;
        }
        self.error = None;
        self.loaded = Some(t);
        if demo {
            let first = self.pool.iter().take(2).cloned().collect::<BTreeSet<_>>();
            self.data
                .insert(("行业".into(), "demo".into(), "示例行业".into()), first);
            self.data.insert(
                ("概念".into(), "demo2".into(), "示例概念".into()),
                self.pool.iter().cloned().collect(),
            );
            return;
        }
        if offline || self.pool.is_empty() {
            self.error = Some("需要联网查询板块归属");
            return;
        }
        let codes = self.pool.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        self.pending = Some(rx);
        thread::spawn(move || {
            let ans = market_api::sector_map(&codes)
                .map(|d| groups(&d, &codes))
                .map_err(|e| e.message());
            let _ = tx.send(ans);
        });
    }
    pub fn poll(&mut self) {
        let Some(rx) = &self.pending else { return };
        match rx.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return,
            Ok(Ok(data)) => {
                self.data = data;
                self.error = None;
            }
            Ok(Err(why)) => self.error = Some(why),
            _ => self.error = Some("板块查询中断"),
        }
        self.pending = None;
    }
}
struct Group<'a> {
    name: &'a str,
    id: &'a str,
    n: usize,
    valid: usize,
    up: usize,
    avg: f64,
    turnover: f64,
    amounts: usize,
    members: String,
}
fn ranked<'a>(map: &'a Groups, kind: &str, d: &V, at: Time, demo: bool) -> Vec<Group<'a>> {
    let mut result = vec![];
    for ((k, id, name), members) in map {
        if k != kind {
            continue;
        }
        let mut g = Group {
            name,
            id,
            n: members.len(),
            valid: 0,
            up: 0,
            avg: 0.,
            turnover: 0.,
            amounts: 0,
            members: members.iter().cloned().collect::<Vec<_>>().join("  "),
        };
        for q in rows(&d["quotes"]["item"]) {
            if !members.contains(&clean(&q["thscode"]))
                || (!demo
                    && !sources::intraday(d, q, at)
                    && !(d["plan"]["confirmed"] == true && sources::validity(d, q, at).0 == TEAL))
            {
                continue;
            }
            if let Some((_, gain, _, _, _)) = screen::valid_bar(q) {
                g.valid += 1;
                g.avg += gain;
                g.up += usize::from(gain > 0.);
                if let Some(n) = q["turnover"].as_f64().filter(|n| *n > 0.) {
                    g.turnover += n;
                    g.amounts += 1;
                }
            }
        }
        g.avg /= g.valid.max(1) as f64;
        result.push(g);
    }
    result.sort_by(|a, b| {
        b.turnover
            .total_cmp(&a.turnover)
            .then_with(|| b.valid.cmp(&a.valid))
            .then_with(|| a.name.cmp(b.name))
    });
    result
}
impl App {
    pub(super) fn sector_key(&mut self, key: Key) -> bool {
        if !self.sectors.open {
            if key != Key::Char('B')
                || self.tab != 0
                || self.chart.is_some()
                || self.radar.open
                || self.help
                || self.sources.is_some()
            {
                return false;
            }
            self.sectors.open = true;
            return true;
        }
        let s = &mut self.sectors;
        match key {
            Key::Char('B') | Key::Esc => s.open = false,
            Key::Tab | Key::Left | Key::Right => {
                s.concept = !s.concept;
                s.index = 0;
                s.selected = None;
            }
            Key::Up | Key::Char('k') => {
                s.index = s.index.saturating_sub(1);
                s.selected = None;
            }
            Key::Down | Key::Char('j') => {
                s.index += 1;
                s.selected = None;
            }
            Key::Char('q' | ' ' | 'r') => return false,
            _ => (),
        }
        true
    }
    pub(super) fn sector_frame(&mut self, w: usize, h: usize) -> Vec<Line> {
        let t = self.reference_time();
        let demo = self.demo_time.is_some();
        let s = &mut self.sectors;
        let pool = rows(&self.data["quotes"]["item"])
            .iter()
            .map(|q| clean(&q["thscode"]))
            .collect();
        s.load(pool, demo, self.offline || self.paused, t);
        s.poll();
        let kind = if s.concept { "概念" } else { "行业" };
        let list = ranked(&s.data, kind, &self.data, t, demo);
        s.index = list
            .iter()
            .position(|g| Some(g.id) == s.selected.as_deref())
            .unwrap_or(s.index)
            .min(list.len().saturating_sub(1));
        s.selected = list.get(s.index).map(|g| g.id.to_owned());
        let source = if demo { "演示" } else { "同花顺" };
        let mut out = vec![];
        let mut add = |c, text: String| out.push(vec![(c, text)]);
        add(
            TEAL,
            format!(
                " FINS  /  自选{kind}   {source}   {}   Tab 切换行业与概念",
                if self.paused {
                    "已暂停"
                } else {
                    "按成交额排序"
                }
            ),
        );
        add(
            DIM,
            " 只统计自选股，概念可重叠。成交额反映活跃度，不代表资金净流入。".into(),
        );
        if s.busy() {
            add(GOLD, " 正在查询板块归属…".into());
        }
        if let Some(why) = s.error {
            add(GOLD, format!(" {why} · 暂无新分类"))
        }
        if list.is_empty() && !s.busy() {
            add(BASE, " 暂无板块数据".into())
        }
        add(
            BASE,
            "    板块名称            成交额     平均涨跌    上涨/有效    金额覆盖".into(),
        );
        let height = h.saturating_sub(9).max(1);
        let start = s
            .index
            .saturating_sub(height / 2)
            .min(list.len().saturating_sub(height));
        for (i, g) in list.iter().enumerate().skip(start).take(height) {
            let label = wrap(g.name, 16).into_iter().next().unwrap_or_default();
            let total = if g.amounts == 0 {
                "—".into()
            } else {
                watch::amount(&json!(g.turnover))
            };
            let avg = if g.valid == 0 {
                "—".into()
            } else {
                format!("{:+.2}%", g.avg)
            };
            add(
                if i == s.index { GOLD } else { BASE },
                format!(
                    " {}  {label}{}{}{}  {avg:>9}      {}/{}         {}/{}",
                    if i == s.index { "›" } else { " " },
                    " ".repeat(16 - label.width()),
                    " ".repeat(12 - total.width().min(12)),
                    total,
                    g.up,
                    g.valid,
                    g.amounts,
                    g.n
                ),
            );
        }
        if let Some(g) = list.get(s.index) {
            add(DIM, "─".repeat(w));
            for l in wrap(
                &format!(" {} · {} 只自选  {}", g.name, g.n, g.members),
                w.max(1),
            )
            .into_iter()
            .take(3)
            {
                add(TEAL, l)
            }
            add(
                DIM,
                format!(
                    " 分类查询 {}  ·  按 i 可在个股页查看报价时间",
                    s.loaded
                        .map(|v| v.format("%m-%d %H:%M").to_string())
                        .unwrap_or_default()
                ),
            );
        }
        out.resize(h.saturating_sub(1), vec![]);
        out.push(vec![(TEAL, " ↑↓ 选择   Tab 切换   B / Esc 返回".into())]);
        out
    }
}
#[test]
fn membership_duplicates_do_not_double_count_turnover() {
    let m = json!({"thscode":"A","index_list":[{"name":"银行","thscode":"X","type":"industry"},{"name":"价值","thscode":"Y","type":"cn_concept"}]});
    let map = groups(&json!({"item":[m,m]}), &["A".into()]);
    assert_eq!(map.len(), 2);
    let d = json!({"quotes":{"item":[{"thscode":"A","volume":10,"turnover":500,"last_price":9,"low_price":8,"high_price":10,"price_change_ratio_pct":-1}]}});
    let r = ranked(&map, "行业", &d, now(), true);
    assert_eq!(r[0].turnover, 500.);
    assert_eq!(r[0].up, 0);
    assert_eq!(ranked(&map, "概念", &d, now(), false)[0].amounts, 0);
}
