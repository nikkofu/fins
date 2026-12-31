//! Keyboard inspection of a single cached unadjusted series. The latest tick
//! stays separate, including when a new quote arrives under a pinned cursor.
use super::*;
use chrono::NaiveDate;
pub(super) mod minute;
mod opening;
pub(super) mod study;

pub(super) struct Inspection {
    pub(super) symbol: String,
    day: Option<NaiveDate>,
}

#[derive(Clone, Copy)]
struct Candle {
    day: NaiveDate,
    open: f64,
    high: f64,
    low: f64,
    close: f64,
    volume: f64,
}

fn candles(series: &V) -> Option<Vec<Candle>> {
    let mut bars = Vec::<Candle>::new();
    for b in series.as_array()? {
        let ms = b[0].as_f64()?;
        if !(1.0..1e14).contains(&ms) || ms.fract() != 0. {
            return None;
        }
        let day = stamp(&json!(ms as i64))?.date_naive();
        let bar = Candle {
            day,
            open: b[1].as_f64()?,
            high: b[2].as_f64()?,
            low: b[3].as_f64()?,
            close: b[4].as_f64()?,
            volume: b[5].as_f64()?,
        };
        if bar.low <= 0.
            || bar.high < bar.open.max(bar.close)
            || bar.low > bar.open.min(bar.close)
            || bar.volume < 0.
            || bars.last().is_some_and(|prev| prev.day >= day)
        {
            return None;
        }
        bars.push(bar);
    }
    (!bars.is_empty()).then_some(bars)
}

fn mean(bars: &[Candle], n: usize) -> String {
    let Some(first) = bars.len().checked_sub(n) else {
        return "—".into();
    };
    let avg = bars[first..]
        .iter()
        .map(|b| b.close / n as f64)
        .sum::<f64>();
    format!("{avg:.2}")
}
fn indicators(bars: &[Candle]) -> String {
    let mut out = String::from("RSI14 —");
    if bars.len() >= 15 {
        let (mut up, mut down) = (0., 0.);
        for (i, pair) in bars.windows(2).enumerate() {
            let delta = pair[1].close - pair[0].close;
            let gain = delta.max(0.);
            let loss = (-delta).max(0.);
            if i < 14 {
                up += gain / 14.;
                down += loss / 14.;
            } else {
                up = (13. * up + gain) / 14.;
                down = (13. * down + loss) / 14.;
            }
        }
        let rsi = if up + down == 0. {
            50.
        } else {
            100. * up / (up + down)
        };
        out = format!("RSI14 {rsi:.1}");
    }
    if bars.len() >= 20 {
        let last = &bars[bars.len() - 20..];
        let avg = last.iter().map(|x| x.close).sum::<f64>() / 20.;
        let sigma = (last.iter().map(|x| (x.close - avg).powi(2)).sum::<f64>() / 20.).sqrt();
        out += &format!(
            "   BOLL20 下 {:.2} 中 {avg:.2} 上 {:.2}",
            avg - 2. * sigma,
            avg + 2. * sigma
        );
    } else {
        out += "   BOLL20 —"
    }
    out
}
pub(super) const PANELS: [&str; 5] = ["关闭", "MACD", "KDJ9", "RSI14", "ATR14"];
const LABELS: [&str; 12] = [
    "MA5", "MA20", "EMA12", "EMA26", "BOLL↑", "BOLL↓", "DIF", "DEA", "柱", "RSI14", "ATR14", "",
];
const BLUE: Color = Color::Rgb {
    r: 105,
    g: 184,
    b: 237,
};
const PINK: Color = Color::Rgb {
    r: 235,
    g: 146,
    b: 242,
};
const PURPLE: Color = Color::Rgb {
    r: 171,
    g: 155,
    b: 255,
};
type Study = [Option<f64>; 14];
fn studies(bars: &[Candle]) -> Vec<Study> {
    let mut out = Vec::with_capacity(bars.len());
    let (mut fast, mut slow, mut dea, mut up, mut down, mut atr, mut k, mut d) =
        (0., 0., 0., 0., 0., 0., 50., 50.);
    for (i, b) in bars.iter().enumerate() {
        let mut row = [None; 14];
        let c = b.close;
        if i == 0 {
            fast = c;
            slow = c;
        } else {
            fast += (c - fast) * 2. / 13.;
            slow += (c - slow) * 2. / 27.;
        }
        let dif = fast - slow;
        dea += (dif - dea) * 0.2;
        row[2] = Some(fast);
        row[3] = Some(slow);
        row[6] = Some(dif);
        row[7] = Some(dea);
        row[8] = Some(2. * (dif - dea));
        if i >= 4 {
            row[0] = Some(bars[i - 4..=i].iter().map(|x| x.close).sum::<f64>() / 5.);
        }
        if i >= 19 {
            let win = &bars[i - 19..=i];
            let avg = win.iter().map(|x| x.close).sum::<f64>() / 20.;
            let span = 2. * (win.iter().map(|x| (x.close - avg).powi(2)).sum::<f64>() / 20.).sqrt();
            row[1] = Some(avg);
            row[4] = Some(avg + span);
            row[5] = Some(avg - span);
        }
        if i >= 8 {
            let win = &bars[i - 8..=i];
            let hi = win.iter().map(|x| x.high).fold(b.high, f64::max);
            let lo = win.iter().map(|x| x.low).fold(b.low, f64::min);
            let rsv = if hi == lo {
                50.
            } else {
                100. * (c - lo) / (hi - lo)
            };
            k = (2. * k + rsv) / 3.;
            d = (2. * d + k) / 3.;
            row[11] = Some(k);
            row[12] = Some(d);
            row[13] = Some(3. * k - 2. * d);
        }
        let prev = bars[i.saturating_sub(1)].close;
        let tr = b.high.max(prev) - b.low.min(prev);
        atr = if i < 14 {
            atr + tr / 14.
        } else {
            (atr * 13. + tr) / 14.
        };
        if i >= 13 {
            row[10] = Some(atr);
        }
        let change = c - prev;
        if i > 14 {
            up *= 13. / 14.;
            down *= 13. / 14.;
        }
        up += change.max(0.) / 14.;
        down += (-change).max(0.) / 14.;
        if i >= 14 {
            row[9] = Some(if up + down == 0. {
                50.
            } else {
                100. * up / (up + down)
            });
        }
        out.push(row);
    }
    out
}
fn fields(panel: usize) -> &'static [usize] {
    match panel {
        1 => &[6, 7, 8],
        2 => &[11, 12, 13],
        3 => &[9],
        4 => &[10],
        _ => &[],
    }
}
fn ink(field: usize) -> Color {
    match field {
        0 | 6 | 11 => GOLD,
        1 | 7 | 12 => PURPLE,
        2 | 9 | 10 => BLUE,
        3 | 13 => PINK,
        _ => TEAL,
    }
}
fn legend(row: &Study, keys: &[usize]) -> Line {
    keys.iter()
        .map(|&i| {
            let name = match i {
                11 => "K",
                12 => "D",
                13 => "J",
                _ => LABELS[i],
            };
            (
                ink(i),
                format!(
                    "{name} {}  ",
                    row[i]
                        .map(|v| format!("{v:.2}"))
                        .unwrap_or_else(|| "—".into())
                ),
            )
        })
        .collect()
}
pub(super) fn overview(app: &App, series: &V) -> Vec<String> {
    if app.overlays == 0 && app.oscillator == 0 {
        return vec![];
    }
    let Some(bars) = candles(series) else {
        return vec![];
    };
    let studies = studies(&bars);
    let Some(row) = studies.last() else {
        return vec![];
    };
    let mut lines = vec![];
    for keys in [
        overlay_keys(app.overlays).as_slice(),
        fields(app.oscillator),
    ] {
        if !keys.is_empty() {
            lines.push(legend(row, keys).into_iter().map(|(_, s)| s).collect())
        }
    }
    lines
}
fn overlay_keys(mask: u8) -> Vec<usize> {
    (0..6)
        .filter(|i| mask & (1 << (i / 2)) != 0 || (*i == 1 && mask & 4 != 0))
        .collect()
}
fn layer(
    cells: &mut [(Color, char)],
    values: &[Study],
    keys: &[usize],
    row: usize,
    y: impl Fn(f64) -> usize,
) {
    let w = cells.len();
    for &key in keys {
        let mut last = None;
        for (i, s) in values.iter().enumerate() {
            let Some(value) = s[key] else {
                last = None;
                continue;
            };
            let x = if values.len() == 1 {
                w / 2
            } else {
                i * (w - 1) / (values.len() - 1)
            };
            if key == 8 {
                if (y(0.).min(y(value))..=y(0.).max(y(value))).contains(&row) {
                    cells[x] = (if value >= 0. { RED } else { TEAL }, '▮');
                }
            } else {
                let (px, pv) = last.unwrap_or((x, value));
                for (j, cell) in cells.iter_mut().enumerate().take(x + 1).skip(px) {
                    let v = pv + (value - pv) * (j - px) as f64 / (x - px).max(1) as f64;
                    if y(v) == row {
                        *cell = (ink(key), if j == x { '●' } else { '·' });
                    }
                }
            }
            last = Some((x, value));
        }
    }
}
fn panel(values: &[Study], focus: usize, w: usize, h: usize, kind: usize) -> Vec<Line> {
    let keys = fields(kind);
    let mut head = simple(TEAL, format!("{:<10} ", PANELS[kind]));
    head.extend(legend(&values[focus], keys));
    let mut result = vec![head];
    let mut high = if matches!(kind, 2 | 3) { 100_f64 } else { 0. };
    let mut low = 0_f64;
    for v in values
        .iter()
        .flat_map(|s| keys.iter().filter_map(|&i| s[i]))
    {
        high = high.max(v);
        low = low.min(v);
    }
    let y = |v: f64| {
        (((high - v) / (high - low).max(1e-10) * (h - 1) as f64).round() as usize).min(h - 1)
    };
    for r in 0..h {
        let mut cells = vec![(DIM, if r == y(0.) { '┄' } else { ' ' }); w];
        let x = if values.len() == 1 {
            w / 2
        } else {
            focus * (w - 1) / (values.len() - 1)
        };
        cells[x] = (GOLD, '┊');
        layer(&mut cells, values, keys, r, y);
        result.push(line(
            format!("{:>9.2} ┤", high - (high - low) * r as f64 / (h - 1) as f64),
            &cells,
        ));
    }
    result
}
fn simple(color: Color, text: impl Into<String>) -> Line {
    vec![(color, text.into())]
}
fn finish(mut screen: Vec<Line>, height: usize, help: &str) -> Vec<Line> {
    screen.resize(height.saturating_sub(1), Vec::new());
    screen.push(simple(TEAL, help));
    screen.truncate(height);
    screen
}
fn line(label: String, cells: &[(Color, char)]) -> Line {
    let mut spans = simple(DIM, label);
    for &(color, ch) in cells {
        if let Some((prev, text)) = spans.last_mut()
            && *prev == color
        {
            text.push(ch);
        } else {
            spans.push((color, ch.to_string()));
        }
    }
    spans
}

impl Inspection {
    fn index(&self, bars: &[Candle]) -> Option<usize> {
        match self.day {
            None => bars.len().checked_sub(1),
            Some(day) => bars.binary_search_by_key(&day, |bar| bar.day).ok(),
        }
    }
    fn shift(&mut self, series: &V, key: Key) {
        if key == Key::End {
            self.day = None;
            return;
        }
        let Some(bars) = candles(series) else { return };
        let i = self.index(&bars).unwrap_or(bars.len() - 1);
        let target = match key {
            Key::Home => 0,
            Key::Left | Key::Char('h') => i.saturating_sub(1),
            _ => (i + 1).min(bars.len() - 1),
        };
        self.day = Some(bars[target].day)
    }

    pub(super) fn render(&self, app: &App, w: usize, h: usize) -> Vec<Line> {
        if app.minute.active() {
            return app.minute.render(app, w, h);
        }
        let symbol = &self.symbol;
        let data = &app.data;
        let mode = if app.demo_time.is_some() {
            "演示"
        } else if !app.connected {
            "离线"
        } else if data["due"]
            .as_i64()
            .is_some_and(|v| now().timestamp_millis() > v.saturating_add(120000))
        {
            "超期"
        } else {
            "本机"
        };
        let mut out = vec![simple(
            TEAL,
            format!(
                " FINS / {mode} 日 K   {symbol}{}",
                if app.paused { " · 暂停" } else { "" }
            ),
        )];
        if !app.paused
            && let Some(a) = app.radar.engine.latest(Some(symbol), app.reference_time())
        {
            out[0] = simple(GOLD, format!(" 异动  {}", a.line()));
        }
        let back = "[ ] 周期  p 对比  m 指标   g 问 AI   i 来源   Enter / Esc 返回   q 退出";
        if w < 34 || h < 14 {
            out.push(simple(GOLD, "日 K 窗口至少 36 × 14"));
            return finish(out, h, back);
        }
        let Some(bars) = candles(&data["bars"][symbol]) else {
            out.push(simple(
                GOLD,
                "暂无可用日 K · 按 Esc 返回行情，按 i 查看原因",
            ));
            return finish(out, h, back);
        };
        let Some(idx) = self.index(&bars) else {
            out.push(simple(GOLD, "找不到选中的交易日，按 End 回到最新一天"));
            return finish(out, h, back);
        };
        let quote = rows(&data["quotes"]["item"])
            .iter()
            .find(|q| q["thscode"] == *symbol)
            .unwrap_or(&V::Null);
        let quote = display_quote(data, quote);
        let label = data["dailySources"][symbol]["label"]
            .as_str()
            .unwrap_or("本机缓存");
        let at = bars[idx];
        let axis = 11;
        let width = w - axis;
        let n = app.window.max(1).min(bars.len()).min(width);
        let start = idx.saturating_sub(n / 2).min(bars.len() - n);
        let visible = &bars[start..start + n];
        let fixed = if self.day.is_some() {
            "定位"
        } else {
            "跟随"
        };
        let source = format!("{label} · 不复权 · {n} 根 · {fixed}");
        let snapshot = format!(
            "报价 {}  {}",
            val(&quote["last_price"]),
            when(&quote["asof"])
        );
        let ohlc = format!(
            "{}  开 {:.2}   高 {:.2}   低 {:.2}   收 {:.2}   量 {:.0}",
            at.day, at.open, at.high, at.low, at.close, at.volume
        );
        let ma = format!(
            "MA5 {}    MA20 {}",
            mean(&bars[..=idx], 5),
            mean(&bars[..=idx], 20)
        );
        if w >= 80 && ohlc.width() <= w && source.width() + snapshot.width() + 6 <= w {
            out.push(vec![(DIM, source), (BASE, format!("      {snapshot}"))]);
            out.push(simple(GOLD, ohlc));
            let change = if idx > 0 {
                let ratio = (at.close / bars[idx - 1].close - 1.) * 100.;
                format!("较前收 {ratio:+.2}%")
            } else {
                "无前收".into()
            };
            out.push(vec![
                (BASE, ma),
                (DIM, format!("    {change}    ")),
                (
                    at.color(),
                    if at.close > at.open {
                        "收高于开"
                    } else if at.close < at.open {
                        "收低于开"
                    } else {
                        "开收持平"
                    }
                    .into(),
                ),
            ]);
        } else {
            out.push(simple(DIM, source));
            out.push(simple(BASE, snapshot));
            out.push(simple(
                GOLD,
                format!("{} 开{:.2} 高{:.2}", at.day, at.open, at.high),
            ));
            out.push(simple(
                GOLD,
                format!("低{:.2} 收{:.2} 量{:.0}", at.low, at.close, at.volume),
            ));
            out.push(simple(BASE, ma));
        }
        if app.indicators {
            let text = indicators(&bars[..=idx]);
            for line in wrap(&text, w)
                .into_iter()
                .take(h.saturating_sub(out.len() + 6))
            {
                out.push(simple(TEAL, line));
            }
        }
        let all = studies(&bars);
        let study = &all[start..start + n];
        let keys = overlay_keys(app.overlays);
        if !keys.is_empty() && h >= out.len() + 8 {
            let mut current = Line::new();
            let mut used = 0;
            for (color, text) in legend(&all[idx], &keys) {
                if used + text.width() > w && !current.is_empty() {
                    out.push(std::mem::take(&mut current));
                    used = 0;
                }
                used += text.width();
                current.push((color, text));
            }
            if !current.is_empty() {
                out.push(current);
            }
        }
        let volume_rows = if h >= 24 { 3 } else { 1 };
        out.truncate(h.saturating_sub(volume_rows + 6));
        let mut height = h - out.len() - volume_rows - 3;
        let sub = if app.oscillator == 0 {
            0
        } else {
            height.saturating_sub(4).min(7)
        };
        if sub >= 3 {
            height -= sub;
        } else if app.oscillator != 0 && height > 2 {
            out.push(simple(
                GOLD,
                format!("{} · 加高窗口看副图", PANELS[app.oscillator]),
            ));
            height -= 1;
        }
        out.extend(plot(
            visible,
            idx - start,
            width,
            height,
            volume_rows,
            study,
            &keys,
        ));
        if sub >= 3 {
            out.extend(panel(study, idx - start, width, sub - 1, app.oscillator));
        }
        let first = visible[0].day.format("%m-%d");
        let last = visible[n - 1].day.format("%m-%d");
        let axis = if n == 1 {
            format!("           {first}")
        } else {
            format!("           {first}{}{last}", " ".repeat(width - 10))
        };
        out.push(simple(DIM, axis));
        finish(
            out,
            h,
            if w >= 86 {
                "[ ] 周期  a 均线 e EMA b 布林 v 副图 p 对比 @ 对话 i 来源 ← → 回看 Esc 返回"
            } else {
                "[ ] 周期  v 副图  Esc 返回"
            },
        )
    }
}

impl App {
    pub(super) fn chart_key(&mut self, key: Key) -> bool {
        if self.tab != 0 {
            return false;
        }
        match key {
            Key::Char('a') => self.overlays ^= 1,
            Key::Char('e') => self.overlays ^= 2,
            Key::Char('b') => self.overlays ^= 4,
            Key::Char('v') => self.oscillator = (self.oscillator + 1) % PANELS.len(),
            Key::Char('c') => {
                self.overlays = 0;
                self.oscillator = 0;
                self.indicators = false;
            }
            _ => return self.navigate_chart(key),
        }
        self.scroll = 0;
        true
    }
    fn navigate_chart(&mut self, key: Key) -> bool {
        let time = self.reference_time();
        if let Some(chart) = &mut self.chart {
            if self.minute.active() && key == Key::Char('R') {
                self.minute.review = !self.minute.review;
                return true;
            }
            if matches!(key, Key::Char('[' | ']')) {
                self.minute.cycle(key == Key::Char('['));
                return true;
            }
            if self.minute.active()
                && matches!(
                    key,
                    Key::Home | Key::End | Key::Left | Key::Right | Key::Char('h' | 'l')
                )
            {
                self.minute.shift(key, time);
                return true;
            }
            match key {
                Key::Char('m') => self.indicators = !self.indicators,
                Key::Enter | Key::Esc => self.chart = None,
                Key::Left | Key::Right | Key::Char('h' | 'l') | Key::Home | Key::End => {
                    chart.shift(&self.data["bars"][&chart.symbol], key);
                }
                Key::Char('/')
                | Key::Up
                | Key::Down
                | Key::Char('j' | 'k')
                | Key::PageUp
                | Key::PageDown => (),
                _ => return false,
            }
            return true;
        }
        if key == Key::Enter
            && let Some(symbol) = self.focused_symbol.clone()
        {
            self.minute.reset();
            self.chart = Some(Inspection { symbol, day: None });
            return true;
        }
        false
    }
}

fn plot(
    bars: &[Candle],
    focus: usize,
    w: usize,
    h: usize,
    volume: usize,
    study: &[Study],
    keys: &[usize],
) -> Vec<Line> {
    let mut high = bars
        .iter()
        .map(|b| b.high)
        .fold(f64::NEG_INFINITY, f64::max);
    let mut low = bars.iter().map(|b| b.low).fold(f64::INFINITY, f64::min);
    let max_vol = bars.iter().map(|b| b.volume).fold(0.0, f64::max);
    for v in study
        .iter()
        .flat_map(|s| keys.iter().filter_map(|&key| s[key]))
    {
        high = high.max(v);
        low = low.min(v);
    }
    if high == low {
        let pad = (high * 0.01).max(0.01);
        high += pad;
        low -= pad;
    }
    let range = high - low;
    let y = |price: f64| (((high - price) / range * (h - 1) as f64).round() as usize).min(h - 1);
    let x = |i: usize| {
        if bars.len() == 1 {
            w / 2
        } else {
            i * (w - 1) / (bars.len() - 1)
        }
    };
    let thick = w >= bars.len() * 4;
    let focus = x(focus);
    let mut price = Vec::with_capacity(h + volume + 1);
    for r in 0..h {
        let grid = r == 0 || r == h / 2 || r == h - 1;
        let horizontal = if grid { '┄' } else { ' ' };
        let mut cells = vec![(DIM, horizontal); w];
        cells[focus] = (GOLD, '┊');
        for (i, b) in bars.iter().enumerate() {
            let center = x(i);
            if r < y(b.high) || r > y(b.low) {
                continue;
            }
            let color = b.color();
            let a = y(b.open);
            let z = y(b.close);
            if (a.min(z)..=a.max(z)).contains(&r) {
                let body = if a == z { '━' } else { '█' };
                let extent = usize::from(thick);
                cells[center.saturating_sub(extent)..=(center + extent).min(w - 1)]
                    .fill((color, body));
            } else {
                cells[center] = (color, '│');
            }
        }
        if !keys.is_empty() {
            let mut overlay = vec![(DIM, ' '); w];
            layer(&mut overlay, study, keys, r, y);
            for (col, (color, mark)) in overlay.into_iter().enumerate() {
                if mark != ' ' && !matches!(cells[col].1, '█' | '━') {
                    cells[col] = (color, mark);
                }
            }
        }
        let tick = if grid {
            format!("{:>9.2} ┤", high - range * (r as f64 / (h - 1) as f64))
        } else {
            "          │".into()
        };
        price.push(line(tick, &cells));
    }
    let mut cursor = vec![(DIM, '─'); w];
    cursor[focus] = (GOLD, '▲');
    price.push(line("       量 ┤".into(), &cursor));
    let blocks = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    for r in (0..volume).rev() {
        let mut cells = vec![(DIM, ' '); w];
        for (i, b) in bars.iter().enumerate() {
            let n = if b.volume > 0.0 {
                ((b.volume / max_vol * (8 * volume) as f64).round() as usize).max(1)
            } else {
                0
            };
            let level = n.saturating_sub(r * 8).min(8);
            let center = x(i);
            let extent = usize::from(thick);
            cells[center.saturating_sub(extent)..=(center + extent).min(w - 1)]
                .fill((b.color(), blocks[level]));
        }
        price.push(line("          │".into(), &cells));
    }
    price
}
impl Candle {
    fn color(&self) -> Color {
        if self.close > self.open {
            RED
        } else if self.close < self.open {
            TEAL
        } else {
            BASE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> V {
        let start = showcase::time();
        let series = (0..30)
            .map(|offset| {
                let low = 20. + offset as f64;
                json!([
                    (start - Duration::days(30 - offset)).timestamp_millis() as f64,
                    low,
                    low + 3.,
                    low,
                    low + 1.,
                    500
                ])
            })
            .collect::<Vec<_>>();
        V::Array(series)
    }
    #[test]
    fn selection_is_by_day_even_when_the_cache_rolls() {
        let mut raw = sample();
        let mut view = Inspection {
            symbol: "SIM.B".into(),
            day: None,
        };
        view.shift(&raw, Key::Left);
        let day = view.day.unwrap();
        assert_eq!(view.index(&candles(&raw).unwrap()), Some(28));
        raw.as_array_mut().unwrap().remove(0);
        let revised = candles(&raw).unwrap();
        assert_eq!(view.index(&revised), Some(27));
        assert_eq!(view.day, Some(day));
        view.shift(&raw, Key::Home);
        assert_eq!(view.index(&revised), Some(0));
        assert!(view.index(&revised[1..]).is_none());
        view.shift(&raw, Key::End);
        assert!(view.day.is_none());
        assert_eq!(view.index(&revised), Some(28));
        assert_eq!(mean(&revised[..4], 5), "—");
        assert_eq!(mean(&revised[..5], 5), "24.00");
        assert_eq!(mean(&revised[..20], 20), "31.50");
    }
    #[test]
    fn invalid_dates_ranges_and_duplicates_do_not_form_a_chart() {
        for index in 0..6 {
            let mut raw = sample();
            raw[2][index] = json!(-1);
            assert!(candles(&raw).is_none());
        }
        let mut raw = sample();
        raw[2][0] = raw[1][0].clone();
        assert!(candles(&raw).is_none());
        assert!(candles(&json!([])).is_none());
    }
    #[test]
    fn flat_or_short_charts_fit_and_have_no_invented_volume() {
        let t = showcase::time();
        let raw = json!([[t.timestamp_millis(), 10, 10, 10, 10, 0]]);
        let app = App {
            data: json!({"bars":{"SIM.A":raw}}),
            window: 90,
            ..Default::default()
        };
        let chart = Inspection {
            symbol: "SIM.A".to_owned(),
            day: None,
        };
        for (w, h) in [(34, 14), (40, 15), (94, 24), (128, 33)] {
            let screen = chart.render(&app, w, h);
            let row = |i: usize| {
                screen[i]
                    .iter()
                    .map(|(_, s)| s.as_str())
                    .collect::<String>()
            };
            assert_eq!(screen.len(), h);
            assert!(row(h - 3).trim_end().ends_with('│'));
            assert!((0..h).all(|i| row(i).width() <= w));
            assert!((0..h).any(|i| row(i).contains("MA20 —")));
        }
        assert_eq!(chart.render(&app, 12, 3).len(), 3);
    }
}

#[test]
fn momentum_and_bands_follow_the_cursor() {
    let data = json!(
        (1..=21)
            .map(|i| json!([1700000000000_i64 + i * 86400000_i64, 1, 30, 1, i, 1]))
            .collect::<Vec<_>>()
    );
    let bars = candles(&data).unwrap();
    assert_eq!(indicators(&bars[..14]), "RSI14 —   BOLL20 —");
    assert_eq!(
        indicators(&bars[..20]),
        "RSI14 100.0   BOLL20 下 -1.03 中 10.50 上 22.03"
    );
    assert!(indicators(&bars).contains("中 11.50"));
    let data = studies(&bars);
    assert_eq!(studies(&bars[..15]), data[..15]);
    assert_eq!(data[14][9], Some(100.));
    assert_eq!(data[0][6], Some(0.));
    assert!(data[7][11].is_none() && data[8][11].is_some());
    assert!((data[13][10].unwrap() - 29.).abs() < 1e-8);
    assert_eq!(overlay_keys(7), vec![0, 1, 2, 3, 4, 5]);
}

pub(super) fn valid_daily(series: &V, t: Time) -> bool {
    candles(series).is_some_and(|bars| {
        bars.len() <= 300 && bars.last().is_some_and(|b| b.day <= t.date_naive())
    })
}
pub(super) fn signals(series: &V) -> V {
    let Some(bars) = candles(series) else {
        return V::Null;
    };
    let values = studies(&bars);
    let v = values.last().unwrap();
    json!({"day":bars.last().unwrap().day.to_string(),"ma5":v[0],"ma20":v[1],"ema12":v[2],"ema26":v[3],"boll_upper":v[4],"boll_lower":v[5],"dif":v[6],"dea":v[7],"macd":v[8],"rsi14":v[9],"atr14":v[10],"k":v[11],"d":v[12],"j":v[13]})
}
