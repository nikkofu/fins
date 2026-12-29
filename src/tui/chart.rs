//! Keyboard inspection of a single cached unadjusted series. The latest tick
//! stays separate, including when a new quote arrives under a pinned cursor.
use super::*;
use chrono::NaiveDate;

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
        let back = "m 指标   i 来源   Enter / Esc 返回   q 退出";
        if w < 34 || h < 14 {
            out.push(simple(GOLD, "日 K 窗口至少 36 × 14"));
            return finish(out, h, back);
        }
        let Some(bars) = candles(&data["bars"][symbol]) else {
            out.push(simple(GOLD, "日线缺失或日期、价格、成交量无效"));
            return finish(out, h, back);
        };
        let Some(idx) = self.index(&bars) else {
            out.push(simple(GOLD, "定位日不在当前序列，按 End 恢复跟随"));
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
            "快照 {}  {}",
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
        let volume_rows = if h >= 24 { 3 } else { 1 };
        let height = h - out.len() - volume_rows - 3;
        out.extend(plot(visible, idx - start, width, height, volume_rows));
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
            if w >= 72 {
                "← → 逐日  Home 最早  End 跟随  +/- 缩放  m 指标  i 来源  Esc 返回  q 退出"
            } else {
                "← → 逐日  m 指标  Esc 返回"
            },
        )
    }
}

impl App {
    pub(super) fn chart_key(&mut self, key: Key) -> bool {
        if self.tab != 0 {
            return false;
        }
        if let Some(chart) = &mut self.chart {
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
            self.chart = Some(Inspection { symbol, day: None });
            return true;
        }
        false
    }
}

fn plot(bars: &[Candle], focus: usize, w: usize, h: usize, volume: usize) -> Vec<Line> {
    let mut high = bars
        .iter()
        .map(|b| b.high)
        .fold(f64::NEG_INFINITY, f64::max);
    let mut low = bars.iter().map(|b| b.low).fold(f64::INFINITY, f64::min);
    let max_vol = bars.iter().map(|b| b.volume).fold(0.0, f64::max);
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
}
