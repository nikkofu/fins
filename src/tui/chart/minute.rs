//! Intraday inspection is read-only and never writes the daily strategy series.
use super::*;
use std::{collections::BTreeMap, sync::mpsc};
pub(in crate::tui) const PERIODS: [usize; 7] = [0, 1, 5, 15, 30, 60, 240];
#[derive(Clone, Copy)]
pub(super) struct Point {
    pub(super) end: usize,
    pub(super) provisional: bool,
    pub(super) bar: Candle,
}
type Reply = std::result::Result<Vec<Point>, &'static str>;
pub(super) fn clock(n: usize) -> String {
    format!("{:02}:{:02}", n / 60, n % 60)
}
fn minute(t: Time) -> usize {
    (t.hour() * 60 + t.minute()) as usize
}
// Request each market minute once, leaving five seconds for publication.
// One extra check after each session covers a late closing candle.
fn refresh_slot(t: Time) -> usize {
    let n = minute(t);
    if n < 570 {
        return 0;
    }
    let target = n - usize::from(t.second() < 5);
    match n {
        570..=779 => target.clamp(569, 691),
        _ => target.clamp(779, 901),
    }
}
fn session_start(n: usize) -> Option<usize> {
    match n {
        571..=690 => Some(570),
        781..=900 => Some(780),
        _ => None,
    }
}
fn parse(symbol: &str, kind: usize, raw: &V, t: Time) -> Option<Vec<Point>> {
    let mut v = Vec::new();
    let mut last = 0;
    let mut cumulative = 0.;
    let key = fast::ticker(symbol)?;
    let data = match kind {
        0 => {
            let body = &raw["data"][&key]["data"];
            if body["date"] != date(t) {
                return None;
            }
            &body["data"]
        }
        1 => {
            if raw["data"]["code"] != symbol[..6] {
                return None;
            }
            &raw["data"]["trends"]
        }
        _ => raw,
    };
    for x in data.as_array()? {
        let (end, o, h, l, c, volume) = match kind {
            0 => {
                let mut words = x.as_str()?.split_whitespace();
                let hm = chrono::NaiveTime::parse_from_str(words.next()?, "%H%M").ok()?;
                let end = (hm.hour() * 60 + hm.minute()) as usize;
                let price = words.next()?.parse::<f64>().ok()?;
                let total = words.next()?.parse::<f64>().ok()? * 100.;
                let vol = total - cumulative;
                cumulative = total;
                (end, price, price, price, price, vol)
            }
            1 => {
                let mut fields = x.as_str()?.split(',');
                let dt =
                    chrono::NaiveDateTime::parse_from_str(fields.next()?, "%Y-%m-%d %H:%M").ok()?;
                if dt.date() != t.date_naive() {
                    continue;
                }
                let mut number = || fields.next()?.parse::<f64>().ok();
                let o = number()?;
                let c = number()?;
                (
                    (dt.hour() * 60 + dt.minute()) as usize,
                    o,
                    number()?,
                    number()?,
                    c,
                    number()? * 100.,
                )
            }
            _ => {
                let dt =
                    chrono::NaiveDateTime::parse_from_str(x["day"].as_str()?, "%Y-%m-%d %H:%M:%S")
                        .ok()?;
                if dt.date() != t.date_naive() {
                    continue;
                }
                let n = |k: &str| x[k].as_str()?.parse::<f64>().ok();
                (
                    (dt.hour() * 60 + dt.minute()) as usize,
                    n("open")?,
                    n("high")?,
                    n("low")?,
                    n("close")?,
                    n("volume")?,
                )
            }
        };
        if kind != 0 && matches!(end, 570 | 780) {
            continue;
        }
        if !(kind == 0 && matches!(end, 570 | 780)) && session_start(end).is_none() {
            return None;
        }
        if end <= last
            || end > minute(t) + kind.max(1)
            || !end.is_multiple_of(kind.max(1))
            || ![o, h, l, c, volume].iter().all(|x| x.is_finite())
            || l <= 0.
            || volume < 0.
            || h < o.max(c)
            || l > o.min(c)
        {
            return None;
        }
        last = end;
        v.push(Point {
            end,
            provisional: end > minute(t),
            bar: Candle {
                day: t.date_naive(),
                open: o,
                high: h,
                low: l,
                close: c,
                volume,
            },
        });
    }
    (!v.is_empty() && v.len() <= 242).then_some(v)
}
fn aggregate(data: &[Point], base: usize, period: usize, t: Time) -> Vec<Point> {
    if period == 0 {
        return data.to_vec();
    }
    let mut result = Vec::new();
    let mut group = None;
    for x in data {
        let Some(start) = session_start(x.end) else {
            continue;
        };
        let boundary = start + ((x.end - start - 1) / period) * period;
        if x.end == boundary + base {
            group = Some(*x);
        } else if let Some(g) = group.as_mut().filter(|g| g.end + base == x.end) {
            g.end = x.end;
            g.provisional |= x.provisional;
            g.bar.close = x.bar.close;
            g.bar.high = g.bar.high.max(x.bar.high);
            g.bar.low = g.bar.low.min(x.bar.low);
            g.bar.volume += x.bar.volume;
        } else {
            group = None;
        }
        if let Some(mut g) = group
            && (x.end == boundary + period
                || x.provisional
                || (Some(x.end) == data.last().map(|p| p.end) && boundary + period > minute(t)))
        {
            g.provisional |= g.end < boundary + period;
            g.end = boundary + period;
            result.push(g);
            group = None
        }
    }
    result
}
fn tdx_points(code: &str, t: Time) -> Reply {
    let data = tdx::query(code, "minute")?;
    let mut points = Vec::new();
    for v in rows(&data) {
        let at = stamp(&v[0]).ok_or("分钟时间未知")?;
        let end = minute(at);
        let prior = at.date_naive() < t.date_naive();
        if at.date_naive() > t.date_naive()
            || prior && (minute(t) >= 570 || (t - at).num_days() > 14)
            || session_start(end).is_none()
            || !prior && end > minute(t) + 1
            || points
                .last()
                .is_some_and(|p: &Point| p.end >= end || p.bar.day != at.date_naive())
        {
            return Err("分钟时间异常");
        }
        let num = |i: usize| v[i].as_f64().ok_or("分钟行情不完整");
        let bar = Candle {
            day: at.date_naive(),
            open: num(1)?,
            high: num(2)?,
            low: num(3)?,
            close: num(4)?,
            volume: num(5)?,
        };
        points.push(Point {
            end,
            bar,
            provisional: !prior && end > minute(t),
        });
    }
    Ok(points)
}
fn load(symbol: &str, kind: usize, t: Time) -> Reply {
    let id = fast::ticker(symbol).ok_or("代码无效")?;
    let market = if symbol.ends_with(".SH") { 1 } else { 0 };
    let url = match kind {
        0 => format!("https://web.ifzq.gtimg.cn/appstock/app/minute/query?code={id}"),
        1 => format!(
            "https://push2his.eastmoney.com/api/qt/stock/trends2/get?secid={market}.{}&fields1=f1,f2,f3,f4,f5,f6,f7,f8,f9,f10,f11&fields2=f51,f52,f53,f54,f55,f56,f57,f58&ndays=1&iscr=0",
            &symbol[..6]
        ),
        _ => format!(
            "https://money.finance.sina.com.cn/quotes_service/api/json_v2.php/CN_MarketData.getKLineData?symbol={id}&scale=5&ma=no&datalen=48"
        ),
    };
    let raw = fast::request(&url)?;
    let d = serde_json::from_slice::<V>(&raw).map_err(|_| "行情格式异常")?;
    parse(symbol, kind, &d, t).ok_or("暂无今日有效数据")
}
pub(in crate::tui) struct View {
    symbol: String,
    day: String,
    pub(in crate::tui) period: usize,
    tdx: bool,
    pub(in crate::tui) review: bool,
    pin: Option<usize>,
    entries: BTreeMap<usize, (Vec<Point>, usize)>,
    errors: BTreeMap<usize, (&'static str, Instant)>,
    pending: Option<(usize, usize, mpsc::Receiver<Reply>)>,
}
impl Default for View {
    fn default() -> Self {
        Self {
            symbol: String::new(),
            day: String::new(),
            period: 240,
            tdx: false,
            review: false,
            pin: None,
            entries: BTreeMap::new(),
            errors: BTreeMap::new(),
            pending: None,
        }
    }
}
impl View {
    fn base(&self) -> usize {
        if self.tdx { 1 } else { self.period.min(5) }
    }
    pub(in crate::tui) fn busy(&self) -> bool {
        self.active() && self.pending.is_some()
    }
    pub(in crate::tui) fn active(&self) -> bool {
        self.period != 240
    }
    pub(super) fn reset(&mut self) {
        *self = Self {
            period: self.period,
            review: self.review,
            ..Default::default()
        };
    }
    pub(super) fn cycle(&mut self, reverse: bool) {
        let at = PERIODS.iter().position(|n| *n == self.period).unwrap_or(6);
        self.period = PERIODS[(at + if reverse { 6 } else { 1 }) % 7];
    }
    fn points(&self, t: Time) -> Vec<Point> {
        self.entries
            .get(&self.base())
            .map(|(data, _)| aggregate(data, self.base(), self.period, t))
            .unwrap_or_default()
    }
    fn index(&self, v: &[Point]) -> usize {
        self.pin.map_or(v.len() - 1, |n| {
            v.partition_point(|x| x.end < n).min(v.len() - 1)
        })
    }
    pub(super) fn shift(&mut self, key: Key, t: Time) {
        if key == Key::End {
            self.pin = None;
            return;
        }
        let v = self.points(t);
        if v.is_empty() {
            return;
        }
        let i = self.index(&v);
        self.pin = Some(
            v[match key {
                Key::Home => 0,
                Key::Left | Key::Char('h') => i.saturating_sub(1),
                _ => (i + 1).min(v.len() - 1),
            }]
            .end,
        );
    }
    pub(in crate::tui) fn poll(
        &mut self,
        symbol: &str,
        t: Time,
        demo: bool,
        offline: bool,
        tdx: bool,
    ) {
        if !self.active() {
            return;
        }
        if self.symbol != symbol || self.day != date(t) {
            *self = Self {
                symbol: symbol.to_owned(),
                tdx,
                day: date(t),
                period: self.period,
                review: self.review,
                ..Self::default()
            };
        }
        if let Some((k, slot, rx)) = &self.pending {
            match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return,
                Ok(Ok(points)) => {
                    let old = self.entries.get(k).and_then(|(v, _)| v.last());
                    if points.last().is_none_or(|x| {
                        old.is_some_and(|prev| (x.bar.day, x.end) < (prev.bar.day, prev.end))
                    }) {
                        self.errors.insert(*k, ("数据早于上次更新", Instant::now()));
                    } else {
                        self.entries.insert(*k, (points, *slot));
                        self.errors.remove(k);
                    }
                }
                other => {
                    self.errors.insert(
                        *k,
                        (
                            other.ok().and_then(|x| x.err()).unwrap_or("请求中断"),
                            Instant::now(),
                        ),
                    );
                }
            }
            self.pending = None;
        }
        let k = self.base();
        let slot = refresh_slot(t);
        if self
            .errors
            .get(&k)
            .is_some_and(|(err, time)| err.contains("无权限") || time.elapsed().as_secs() < 120)
            || self
                .entries
                .get(&k)
                .is_some_and(|(_, last)| demo || *last >= slot)
        {
            return;
        }
        if demo {
            let points = (571..=900)
                .filter(|&n| session_start(n).is_some() && n % k.max(1) == 0)
                .map(|end| {
                    let p = 10. + (end as f64 * 0.17).sin() * 0.3;
                    Point {
                        end,
                        provisional: false,
                        bar: Candle {
                            day: t.date_naive(),
                            open: p,
                            close: p + 0.04,
                            high: p + 0.08,
                            low: p - 0.1,
                            volume: (100 + end % 20) as f64 * 100.,
                        },
                    }
                })
                .collect();
            self.entries.insert(k, (points, slot));
            return;
        }
        if offline || !valid_symbol(symbol) {
            return;
        }
        let (tx, rx) = mpsc::sync_channel(1);
        self.pending = Some((k, slot, rx));
        let code = symbol.to_owned();
        thread::spawn(move || {
            let _ = tx.send(if tdx {
                tdx_points(&code, t)
            } else {
                load(&code, k, t)
            });
        });
    }
    pub(in crate::tui) fn signal(&self, d: &V, t: Time) -> Option<(bool, pulse::Alert)> {
        if !self.tdx
            || !self.active()
            || self.review
            || self.pin.is_some()
            || self.errors.contains_key(&1)
            || d["plan"]["day"] != date(t)
            || d["plan"]["open"] != true
        {
            return None;
        }
        let q = rows(&d["quotes"]["item"])
            .iter()
            .find(|q| q["thscode"] == self.symbol)?;
        if !sources::intraday(d, q, t)
            || stamp(&q["asof"]).is_none_or(|at| at > t || minute(at) < minute(t))
        {
            return None;
        }
        super::opening::live(&self.entries.get(&1)?.0, t, &self.symbol)
    }
    pub(in crate::tui) fn replay(&self, code: &str, t: Time) -> Result<String> {
        if !self.active() || self.symbol != code || self.day != date(t) {
            return Err("请先打开当日分钟图".into());
        }
        let (data, _) = self
            .entries
            .get(&1)
            .ok_or("需要完整的 1 分钟 K 线，按 [ ] 切到 1 分钟图".to_string())?;
        let end = if data.last().is_some_and(|p| p.bar.day < t.date_naive()) {
            900
        } else {
            minute(t)
        };
        let cutoff = self.pin.unwrap_or(end).min(end);
        let caution = if self.errors.contains_key(&1) {
            " · 刷新失败，仅回看缓存"
        } else {
            ""
        };
        let source = if self.symbol.starts_with("SIM.") {
            "演示"
        } else if self.tdx {
            "通达信"
        } else {
            "东财"
        };
        Ok(format!(
            "{} · {} · 开盘区间回放{caution}\n{}",
            code,
            source,
            super::opening::report(data, cutoff)?
        ))
    }
    pub(super) fn render(&self, app: &App, w: usize, h: usize) -> Vec<Line> {
        let t = app.reference_time();
        let pts = self.points(t);
        let title = if self.period == 0 {
            "分时".into()
        } else {
            format!("{} 分钟 K", self.period)
        };
        let source = if self.tdx {
            "通达信"
        } else if app.demo_time.is_some() {
            "演示"
        } else {
            match self.base() {
                0 => "腾讯",
                1 => "东财",
                _ => "新浪",
            }
        };
        let mut out = vec![simple(
            TEAL,
            format!(
                " FINS / {title}   {}   {source}   {}",
                self.symbol,
                pts.last()
                    .filter(|p| p.bar.day < t.date_naive())
                    .map(|p| format!("历史 {}", p.bar.day))
                    .unwrap_or_else(|| self.day.clone())
            ),
        )];
        let help = if w >= 46 {
            " [ ] 周期  R 开盘回放  ← → 回看  End 跟随  Esc 返回"
        } else {
            "[ ] 周期  R 回放  ← → 回看"
        };
        if w < 34 || h < 14 {
            out.push(simple(GOLD, "请放大终端"));
            return finish(out, h, help);
        }
        if self.review {
            let message = self
                .replay(&self.symbol, t)
                .unwrap_or_else(|e| e.to_string());
            for part in message.lines() {
                for x in wrap(part, w.max(1)) {
                    out.push(simple(BASE, x));
                }
            }
            return finish(
                out,
                h,
                if app.offline || app.demo_time.is_some() {
                    " ← → 回看   End 跟随   R 返回图表"
                } else {
                    " ← → 回看   End 跟随   g 请 AI 复核   R 返回图表"
                },
            );
        }
        if self.pin.is_none()
            && !app.paused
            && let Some(a) = app.radar.engine.latest(Some(&self.symbol), t)
        {
            out.push(simple(GOLD, format!(" {}   g 复核", a.line())));
        }
        if let Some((err, _)) = self.errors.get(&self.base()) {
            out.push(simple(GOLD, format!("更新失败 · {err}  [ ] 切换周期")))
        }
        if pts.is_empty() {
            if !self.errors.contains_key(&self.base()) {
                out.push(simple(
                    GOLD,
                    if app.offline {
                        "离线模式无分钟行情"
                    } else if self.busy() {
                        "正在查询…"
                    } else {
                        "等待完整数据"
                    },
                ))
            }
            return finish(out, h, help);
        }
        let i = self.index(&pts);
        let x = pts[i];
        let b = x.bar;
        let status = if x.provisional && (app.paused || minute(t) >= x.end) {
            "未确认"
        } else if app.paused {
            "暂停"
        } else if x.provisional {
            "形成中"
        } else if self.pin.is_some() {
            "定位"
        } else {
            "跟随"
        };
        out.push(simple(
            GOLD,
            format!(
                " {} {status}  {:.2} 元   {} 股",
                clock(x.end),
                b.close,
                b.volume
            ),
        ));
        if self.period != 0 {
            out.push(simple(
                BASE,
                format!(
                    " 开 {:.2} 高 {:.2} 低 {:.2} 收 {:.2}",
                    b.open, b.high, b.low, b.close
                ),
            ))
        }
        let width = w - 11;
        let n = pts.len().min(width).min(if self.period == 0 {
            width
        } else {
            app.window.max(1)
        });
        let start = i.saturating_sub(n / 2).min(pts.len() - n);
        let view = &pts[start..start + n];
        let bars = view.iter().map(|p| p.bar).collect::<Vec<_>>();
        let height = h - out.len() - 6;
        let mut graph = plot(&bars, i - start, width, height, 2, &[], &[]);
        if self.period == 0 {
            let lo = bars.iter().map(|b| b.close).fold(f64::INFINITY, f64::min);
            let hi = bars.iter().map(|b| b.close).fold(0., f64::max);
            for (r, row) in graph.iter_mut().take(height).enumerate() {
                let mut cells = vec![(DIM, ' '); width];
                let level = |p: f64| {
                    if hi == lo {
                        height / 2
                    } else {
                        ((hi - p) / (hi - lo) * (height - 1) as f64).round() as usize
                    }
                };
                for (j, x) in view.iter().enumerate() {
                    let col = if n == 1 {
                        width / 2
                    } else {
                        j * (width - 1) / (n - 1)
                    };
                    let y = level(x.bar.close);
                    if j > 0 && view[j - 1].end + 1 == x.end {
                        let prev = level(view[j - 1].bar.close);
                        if (prev.min(y)..=prev.max(y)).contains(&r) {
                            cells[col] = (TEAL, '│')
                        }
                    }
                    if r == y {
                        cells[col] = if start + j == i {
                            (GOLD, '●')
                        } else {
                            (TEAL, '•')
                        }
                    }
                }
                let label = if r == 0 || r == height - 1 || r == height / 2 {
                    format!("{:>9.2} ┤", hi - (hi - lo) * r as f64 / (height - 1) as f64)
                } else {
                    "          │".into()
                };
                *row = line(label, &cells);
            }
        }
        out.extend(graph);
        out.push(simple(
            DIM,
            format!(
                "           {}{}{}",
                clock(view[0].end),
                " ".repeat(width - 10),
                clock(view[n - 1].end)
            ),
        ));
        finish(out, h, help)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refresh_is_aligned_and_stops_after_final_check() {
        let slot = |time: &str| refresh_slot(format!("2026-12-30T{time}+08:00").parse().unwrap());
        assert_eq!(slot("10:00:59"), slot("10:01:04"));
        assert_eq!(slot("10:01:05"), 601);
        assert_eq!(slot("10:01:59"), 601);
        assert_eq!(slot("11:30:05"), 690);
        assert_eq!(slot("11:31:05"), 691);
        assert_eq!(slot("12:59:59"), 691);
        assert_eq!(slot("13:01:05"), 781);
        assert_eq!(slot("15:00:04"), 899);
        assert_eq!(slot("15:00:05"), 900);
        assert_eq!(slot("23:59:59"), 901);
    }
    #[test]
    fn minute_replay_respects_quote_time_and_cursor() {
        let t: Time = "2026-12-30T10:01:20+08:00".parse().unwrap();
        let mut v = View::default();
        v.cycle(false);
        v.poll("600000.SH", t, true, false, false);
        let mut data = v.entries.remove(&0).unwrap().0;
        data[30].bar.close = 12.;
        data[30].bar.high = 12.;
        v.tdx = true;
        v.entries.insert(1, (data, 601));
        let mut d = json!({"plan":{"day":date(t),"open":true},"quotes":{"item":[{"thscode":"600000.SH","fast_source":"通达信","asof":t.timestamp_millis(),"last_price":12,"low_price":9,"high_price":12,"volume":100,"price_change_ratio_pct":2}]}});
        assert!(v.signal(&d, t).is_some());
        v.pin = Some(600);
        assert!(v.signal(&d, t).is_none());
        v.pin = None;
        v.review = true;
        assert!(v.signal(&d, t).is_none());
        v.review = false;
        for delta in [-21, 1] {
            d["quotes"]["item"][0]["asof"] =
                json!((t + Duration::seconds(delta)).timestamp_millis());
            assert!(v.signal(&d, t).is_none());
        }
    }
    #[test]
    #[ignore = "authorized TDX after-close replay using the first local watchlist symbol"]
    fn replay_tdx_minutes_after_close() {
        let t = now();
        assert!(t.hour() >= 15, "请在当天收盘后检查");
        let code = config().expect("自选配置无效").symbols.remove(0);
        let raw = tdx_points(&code, t).expect("没有取得通达信当日分钟数据");
        assert_eq!(raw.len(), 240);
        let mut events = 0;
        let mut returns = 0;
        for (index, p) in raw.iter().enumerate() {
            let check = t
                .with_hour((p.end / 60) as u32)
                .unwrap()
                .with_minute((p.end % 60) as u32)
                .unwrap()
                .with_second(10)
                .unwrap();
            let signal = super::super::opening::live(&raw, check, &code);
            let prefix = super::super::opening::live(&raw[..=index], check, &code);
            assert_eq!(
                signal.as_ref().map(|x| (x.0, x.1.at)),
                prefix.as_ref().map(|x| (x.0, x.1.at))
            );
            if let Some((back, a)) = signal {
                assert!((601..=897).contains(&p.end));
                assert_eq!(a.price, p.bar.close);
                if back { returns += 1 } else { events += 1 }
            }
        }
        assert!(returns <= events && events <= 1);
        eprintln!("240 个历史截止点与截断输入结果一致");
    }
    #[test]
    fn lunch_and_gaps() {
        let t: Time = "2026-12-30T15:10:00+08:00".parse().unwrap();
        let mut view = View::default();
        view.reset();
        view.cycle(false);
        view.poll("SIM.A", t, true, false, false);
        for (period, count) in [(0, 240), (1, 240), (5, 48), (15, 16), (30, 8), (60, 4)] {
            assert_eq!(view.period, period);
            view.poll("SIM.A", t, true, false, false);
            let v = view.points(t);
            assert_eq!(v.len(), count);
            assert_eq!(v[count / 2 - 1].end, 690);
            assert_eq!(v[count / 2].end, 780 + period.max(1));
            view.cycle(false);
        }
        let mut data = view.entries[&5].0.clone();
        data.remove(1);
        let v = aggregate(&data, 5, 15, t);
        assert_eq!(v.len(), 15);
        assert_eq!(v[0].end, 600);
        assert_eq!(
            v[0].bar.volume,
            data[2..5].iter().map(|p| p.bar.volume).sum::<f64>()
        );
    }
    #[test]
    fn cached_partial_candle_stays_unconfirmed_after_boundary() {
        let t: Time = "2026-12-30T10:04:00+08:00".parse().unwrap();
        let raw = json!([{"day":"2026-12-30 10:05:00","open":"10","high":"11","low":"9","close":"10","volume":"100"}]);
        let data = parse("600000.SH", 5, &raw, t).unwrap();
        let later = t + Duration::minutes(20);
        assert!(aggregate(&data, 5, 5, later)[0].provisional);
        assert!(aggregate(&data, 5, 15, later)[0].provisional);
        assert!(!parse("600000.SH", 5, &raw, later).unwrap()[0].provisional);
    }
    #[test]
    fn normalize_minutes() {
        let t: Time = "2026-12-30T10:00:00+08:00".parse().unwrap();
        let raw = json!({"data":{"sh600000":{"data":{"date":"20261230","data":["0930 10.1 100","0931 10.3 121"]}}}});
        assert_eq!(parse("600000.SH", 0, &raw, t).unwrap()[1].bar.volume, 2100.);
        let raw =
            json!({"data":{"code":"600000","trends":["2026-12-30 09:31,10,10.3,11,9,6,0,0"]}});
        let x = parse("600000.SH", 1, &raw, t).unwrap()[0];
        assert_eq!(x.bar.volume, 600.);
        assert_eq!(x.bar.close, 10.3);
        assert!(parse("000001.SZ", 1, &raw, t).is_none());
        let bad = json!([{"day":"2026-12-30 09:35:00","open":"10","close":"11","low":"9","high":"9","volume":"100"}]);
        assert!(parse("600000.SH", 5, &bad, t).is_none());
    }
}
