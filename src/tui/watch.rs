//! Local watchlist edits are staged until the user explicitly applies them.
use super::*;
use std::io::Write;

pub(super) fn symbol(raw: &str) -> Option<String> {
    let s = raw.trim().to_ascii_uppercase();
    if valid_symbol(&s) {
        return Some(s);
    }
    if s.len() != 6 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let exchange = match s.as_bytes()[0] {
        b'0' | b'3' => "SZ",
        b'6' => "SH",
        b'4' | b'8' => "BJ",
        b'9' if s.starts_with("92") => "BJ",
        _ => return None,
    };
    Some(format!("{s}.{exchange}"))
}

pub(super) fn mentions(question: &str) -> Vec<String> {
    let mut found = Vec::new();
    for word in question.split(|c: char| !c.is_ascii_alphanumeric() && c != '.') {
        let token = word.trim_matches('.');
        if let Some(code) = symbol(token)
            && !found.contains(&code)
        {
            found.push(code)
        }
    }
    found
}

#[derive(serde::Deserialize)]
struct List {
    symbols: toml::Spanned<Vec<String>>,
}
pub(super) struct Edit {
    original: String,
    updated: String,
    pub symbols: Vec<String>,
}
impl Edit {
    pub fn prepare(text: String, cmd: &str) -> Result<Self> {
        let parsed: List = toml::from_str(&text)?;
        let range = parsed.symbols.span();
        let mut symbols = parsed.symbols.into_inner();
        let args = cmd.split_whitespace().collect::<Vec<_>>();
        let code = symbol(args.get(1).ok_or("代码缺失")?).ok_or("代码无效")?;
        let index = symbols.iter().position(|x| *x == code);
        match args.as_slice() {
            ["/add", _] if index.is_none() => symbols.push(code),
            ["/remove", _] => {
                symbols.remove(index.ok_or("不在自选")?);
            }
            ["/move", _, position] => {
                let n = position.parse::<usize>()?;
                if !(1..=symbols.len()).contains(&n) {
                    return Err("位置越界".into());
                }
                symbols.remove(index.ok_or("不在自选")?);
                symbols.insert(n - 1, code);
            }
            _ => return Err("重复或命令无效".into()),
        }
        let mut updated = text.clone();
        updated.replace_range(range, &serde_json::to_string(&symbols)?);
        let cfg = checked_config(toml::from_str(&updated)?)?;
        if cfg.symbols != symbols {
            return Err("配置校验失败".into());
        }
        Ok(Self {
            original: text,
            updated,
            symbols,
        })
    }
    pub fn apply(self) -> Result<()> {
        use std::os::unix::fs::OpenOptionsExt;
        let path = std::path::Path::new("fins.toml");
        let tmp = format!(".fins-watch-{}.tmp", std::process::id());
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        let result = (|| -> Result<()> {
            file.write_all(self.updated.as_bytes())?;
            file.sync_all()?;
            if !path.symlink_metadata()?.is_file() || fs::read_to_string(path)? != self.original {
                return Err("配置已变化".into());
            }
            fs::rename(&tmp, path)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result
    }
}

pub(super) const SORT: [&str; 13] = [
    "原序",
    "涨跌幅",
    "最新",
    "成交量",
    "最高",
    "最低",
    "代码",
    "成交额",
    "换手率",
    "量比",
    "振幅",
    "总市值",
    "流通市值",
];
fn metric(q: &V, key: usize) -> Option<f64> {
    q[[
        "",
        "price_change_ratio_pct",
        "last_price",
        "volume",
        "high_price",
        "low_price",
        "",
        "turnover",
        "turnover_pct",
        "volume_ratio",
        "amplitude_pct",
        "total_cap_yi",
        "float_cap_yi",
    ][key]]
        .as_f64()
}
pub(super) fn order(d: &V, ids: &mut [usize], key: usize, asc: bool) {
    if key == 0 {
        return;
    }
    let quotes = rows(&d["quotes"]["item"]);
    ids.sort_by(|&a, &b| {
        let x = display_quote(d, &quotes[a]);
        let y = display_quote(d, &quotes[b]);
        let cmp = if key == 6 {
            x["thscode"].as_str().cmp(&y["thscode"].as_str())
        } else {
            match (metric(&x, key), metric(&y, key)) {
                (Some(a), Some(b)) => a.total_cmp(&b),
                (a, b) => return b.is_some().cmp(&a.is_some()),
            }
        };
        if asc { cmp } else { cmp.reverse() }
    });
}
fn spark(bars: &[V]) -> String {
    let values = bars[bars.len().saturating_sub(8)..]
        .iter()
        .map(|v| v[4].as_f64())
        .collect::<Option<Vec<_>>>();
    let Some(v) = values.filter(|v| v.len() > 1) else {
        return "—".into();
    };
    let lo = v.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    v.iter()
        .map(|p| {
            if lo == hi {
                '─'
            } else {
                ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█']
                    [(((p - lo) / (hi - lo) * 7.).round() as usize).min(7)]
            }
        })
        .collect()
}
pub(super) fn amount(v: &V) -> String {
    v.as_f64()
        .map(|n| {
            if n >= 1e8 {
                format!("{:.2}亿", n / 1e8)
            } else {
                format!("{:.1}万", n / 1e4)
            }
        })
        .unwrap_or_else(|| "—".into())
}
pub(super) fn percent(v: &V) -> String {
    v.as_f64()
        .map(|n| format!("{n:.2}%"))
        .unwrap_or_else(|| "—".into())
}
pub(super) fn table(d: &V, q: Option<&V>, width: usize, sort: usize) -> String {
    let quote = q.map(|v| display_quote(d, v));
    let r = quote.as_deref().unwrap_or(&V::Null);
    let code = clean(&r["thscode"]);
    let gain = r["price_change_ratio_pct"]
        .as_f64()
        .map(|g| {
            format!(
                "{}{g:+.2}%",
                if g > 0. {
                    "↑"
                } else if g < 0. {
                    "↓"
                } else {
                    "·"
                }
            )
        })
        .unwrap_or("—".into());
    let mut fields = vec![
        ("代码", code.clone(), 9),
        (
            "最新",
            if let Some(status) = r["bridge"].as_str().filter(|_| r["last_price"].is_null()) {
                if status == "待取价" {
                    "待取价".into()
                } else {
                    "未取到".into()
                }
            } else {
                val(&r["last_price"])
            },
            9,
        ),
        ("涨跌幅", gain, 10),
        ("成交量(股)", val(&r["volume"]), 12),
        ("日K趋势", spark(rows(&d["bars"][&code])), 8),
        ("最高", val(&r["high_price"]), 9),
        ("最低", val(&r["low_price"]), 9),
        ("今开", val(&r["open_price"]), 9),
        ("昨收", val(&r["prev_price"]), 9),
    ];
    let metrics = [
        ("成交额", amount(&r["turnover"]), 10),
        ("换手率", percent(&r["turnover_pct"]), 8),
        ("量比", val(&r["volume_ratio"]), 6),
        ("振幅", percent(&r["amplitude_pct"]), 8),
        ("总市值(亿)", val(&r["total_cap_yi"]), 10),
        ("流通市值(亿)", val(&r["float_cap_yi"]), 12),
    ];
    if width >= 46
        && rows(&d["quotes"]["item"])
            .iter()
            .any(|v| v["name"].is_string())
    {
        fields.insert(
            1,
            (
                "名称",
                wrap(&clean(&r["name"]), 10)
                    .into_iter()
                    .next()
                    .unwrap_or_default(),
                10,
            ),
        );
        // Keep the existing sparkline visible alongside the most-used liquidity columns.
        let trend = fields.remove(5);
        fields.splice(4..4, metrics);
        fields.insert(6, trend);
    } else if sort >= 7 {
        fields.extend(metrics);
    }
    if sort >= 3
        && sort != 6
        && let Some(index) = fields
            .iter()
            .position(|(name, _, _)| name.starts_with(SORT[sort]))
    {
        let field = fields.remove(index);
        let at = if fields[1].0 == "名称" && width >= 58 {
            4
        } else if fields[1].0 != "名称" && width >= 46 {
            3
        } else {
            1
        };
        fields.insert(at, field);
    }
    let mut line = String::new();
    for (title, value, n) in fields {
        let s = if q.is_some() { value.as_str() } else { title };
        let gap = usize::from(!line.is_empty());
        if line.width() + gap + n > width.saturating_sub(2) {
            break;
        }
        let s = if s.width() > n { "—" } else { s };
        line.push_str(&" ".repeat(gap + n - s.width()));
        line.push_str(s);
    }
    line
}

pub(super) fn depth(q: &V, time: &str, w: usize) -> Vec<String> {
    let mut out = vec![
        format!("{}  {}  买卖五档", clean(&q["thscode"]), clean(&q["name"])),
        format!("报价 {time}   {}", clean(&q["fast_source"])),
    ];
    if let Some(note) = q["check"].as_str() {
        out.push(note.to_owned())
    }
    if rows(&q["asks"]).is_empty() && rows(&q["bids"]).is_empty() {
        out.push(
            if q["fast_source"] == "通达信" {
                "暂无连续竞价盘口，集合竞价时可能缺档"
            } else {
                "暂无有效挂单，盘中可用 tui --fast 查看"
            }
            .into(),
        );
        out.push("按 d 返回个股详情".into());
        return out;
    }
    let max = ["asks", "bids"]
        .iter()
        .flat_map(|k| rows(&q[*k]))
        .filter_map(|v| v[1].as_u64())
        .max()
        .unwrap_or(1)
        .max(1);
    let width = w.saturating_sub(27).min(22);
    out.push("档位       价格    挂单(手)".into());
    for i in 0..10 {
        if i == 5 {
            out.push(format!(
                "── 最新 {}   昨收 {}",
                val(&q["last_price"]),
                val(&q["prev_price"])
            ))
        }
        let (side, label, n) = if i < 5 {
            ("asks", "卖", 4 - i)
        } else {
            ("bids", "买", i - 5)
        };
        let level = &q[side][n];
        let lots = level[1].as_u64().unwrap_or_default();
        let bars = (lots as f64 / max as f64 * width as f64).ceil() as usize;
        out.push(format!(
            "{label}{}  {:>9}  {:>10} {}",
            n + 1,
            val(&level[0]),
            val(&level[1]),
            "━".repeat(bars)
        ));
    }
    out.push("挂单可撤销，不代表已成交。d 返回".into());
    out
}
#[derive(Default)]
pub(super) struct QuickAdd {
    pub added: Option<String>,
    input: Option<String>,
    message: String,
}
impl QuickAdd {
    pub fn open(&mut self, readonly: bool) {
        if readonly {
            self.message = "演示或离线只读，无法添加自选".into();
        } else {
            self.input = Some(String::new());
            self.message.clear();
        }
    }
    pub fn active(&self) -> bool {
        self.input.is_some()
    }
    pub fn paste(&mut self, text: &str) {
        if let Some(input) = &mut self.input {
            input.clear();
            if let Some(code) = symbol(text) {
                *input = code;
                self.message.clear();
            } else {
                self.message = "请粘贴单个股票代码".into();
            }
        }
    }
    pub fn key(&mut self, key: Key, mods: KeyModifiers) {
        let Some(input) = &mut self.input else {
            self.message.clear();
            return;
        };
        self.message.clear();
        if mods.contains(KeyModifiers::CONTROL) {
            match key {
                Key::Char('c') => self.input = None,
                Key::Char('u') => input.clear(),
                _ => (),
            }
            return;
        }
        match key {
            Key::Esc => self.input = None,
            Key::Backspace => {
                input.pop();
            }
            Key::Char(c) if c.is_ascii_alphanumeric() || c == '.' => {
                if input.len() < 10 {
                    input.push(c.to_ascii_uppercase());
                }
            }
            Key::Enter => {
                let Some(code) = symbol(input) else {
                    self.message = "请输入六位代码或完整代码".into();
                    return;
                };
                match add(&code) {
                    Ok(n) => {
                        self.input = None;
                        self.message = format!("已添加 {code} · 自选 {n}/20");
                        self.added = Some(code);
                    }
                    Err(why) => self.message = why.into(),
                }
            }
            _ => (),
        }
    }
    pub fn render(&self, frame: &mut [Line], width: usize) -> Option<(u16, u16)> {
        if frame.len() < 3 || width < 34 {
            return None;
        }
        let y = frame.len() - 2;
        let Some(input) = &self.input else {
            if !self.message.is_empty() {
                frame[y] = vec![(GOLD, self.message.clone())];
            }
            return None;
        };
        let label = format!(" 添加自选  {input}");
        let preview = symbol(input)
            .map(|s| format!("  → {s}"))
            .unwrap_or_default();
        let x = label.width();
        frame[y] = vec![(TEAL, label), (GOLD, preview)];
        frame[y + 1] = vec![(
            DIM,
            if self.message.is_empty() {
                if width >= 60 {
                    " Enter 加入自选  Esc 取消  Ctrl+U 清空  ·  自动刷新"
                } else {
                    " Enter 加入自选  Esc 取消"
                }
                .into()
            } else {
                self.message.clone()
            },
        )];
        Some((x as u16, y as u16))
    }
}
fn add(code: &str) -> std::result::Result<usize, &'static str> {
    let text = fs::read_to_string("fins.toml").map_err(|_| "无法读取 fins.toml")?;
    let current: List = toml::from_str(&text).map_err(|_| "自选配置无效")?;
    if current.symbols.get_ref().iter().any(|s| s == code) {
        return Err("已在自选池中 · Esc 返回");
    }
    if current.symbols.get_ref().len() >= 20 {
        return Err("自选已满 20 只 · Esc 返回");
    }
    let edit = Edit::prepare(text, &format!("/add {code}")).map_err(|_| "配置校验失败")?;
    let n = edit.symbols.len();
    edit.apply().map_err(|_| "保存失败，请核对配置后重试")?;
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn edits_preserve_other_settings() {
        let text = format!(
            "# before\n{}\n# after",
            include_str!("../../fins.example.toml")
        );
        let add = Edit::prepare(text.clone(), "/add 300188").unwrap();
        assert!(add.updated.starts_with("# before") && add.updated.ends_with("# after"));
        assert!(Edit::prepare(add.updated.clone(), "/add 300188").is_err());
        let mv = Edit::prepare(add.updated, "/move 300188 1").unwrap();
        assert_eq!(mv.symbols[0], "300188.SZ");
        assert_eq!(
            Edit::prepare(mv.updated, "/remove 300188").unwrap().symbols,
            toml::from_str::<List>(&text).unwrap().symbols.into_inner()
        );
    }
    #[test]
    fn sorted_metric_visible_and_names_searchable() {
        let d = json!({"quotes":{"item":[{"name":"测试银行","thscode":"600000.SH","volume_ratio":2.35}]}});
        for width in [34, 46, 54, 58, 80, 100] {
            for (sort, title_name) in SORT.iter().enumerate().skip(7) {
                let title = table(&d, None, width, sort);
                assert!(
                    title.contains(*title_name) && title.width() <= width - 2,
                    "{width} {title}"
                );
            }
        }
        let q = &d["quotes"]["item"][0];
        assert!(table(&d, Some(q), 80, 9).contains("测试银行"));
        assert!(depth(q, "10:00", 50).join("").contains("暂无有效挂单"));
    }
    #[test]
    fn codes_and_missing_prices() {
        assert_eq!(mentions("分析300188，300188.sz。"), ["300188.SZ"]);
        assert!(mentions("20261230 1234567 3.000001").is_empty());
        let d = json!({"quotes":{"item":[{},{"last_price":10},{"last_price":2}]}});
        let mut ids = [0, 1, 2];
        order(&d, &mut ids, 2, true);
        assert_eq!(ids, [2, 1, 0]);
        order(&d, &mut ids, 2, false);
        assert_eq!(ids, [1, 2, 0]);
    }
}
