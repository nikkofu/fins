//! Per-stock draft. Byte offsets for edits, graphemes for movement, cells for layout.
use super::*;
use unicode_segmentation::UnicodeSegmentation;

const LIMIT: usize = 600;
const COMMANDS: &[(&str, &str)] = &[
    ("/models", "选择服务和模型"),
    ("/level", "选择分析深度"),
    ("/role", "切换研究角色"),
    ("/tools", "展开或收起工具详情"),
    ("/model", "轮换已配置模型"),
    ("/acp", "连接本机 AI 服务"),
    ("/data", "查看资料覆盖"),
    ("/refresh", "补齐本股资料"),
    ("/context", "查看发送给 AI 的资料"),
    ("/compare ", "比较多只股票"),
    ("/compare-flow ", "比较股票并包含资金"),
    ("/send", "确认预览或准备问题"),
    ("/quote", "查询行情"),
    ("/valuation", "查询估值"),
    ("/quant", "历史验证"),
    ("/history", "日线记录"),
    ("/team ", "多角色会审"),
    ("/session", "查看会话"),
    ("/stock ", "切换股票"),
    ("/watch", "查看自选"),
    ("/add ", "添加自选"),
    ("/remove ", "移除自选"),
    ("/move ", "移动自选"),
    ("/apply", "确认自选变更"),
    ("/cancel", "放弃预览或自选变更"),
    ("/save", "保存对话"),
    ("/resume", "恢复对话"),
    ("/reset", "重新开始模型会话"),
    ("/pin ", "修改备注"),
    ("/unpin", "删除备注"),
    ("/clear", "清空对话"),
    ("/new", "新建对话"),
    ("/help", "查看帮助"),
];
#[derive(Default)]
pub(super) struct Editor {
    text: String,
    pos: usize,
    goal: Option<usize>,
    recall: usize,
    draft: Option<(String, usize)>,
    limited: bool,
    selected: Option<usize>,
}
#[derive(Default)]
struct Row {
    text: String,
    stops: Vec<(usize, usize)>,
}
impl Editor {
    fn layout(&self, w: usize) -> (Vec<Row>, usize, usize) {
        let mut rows = vec![];
        let mut row = Row::default();
        let mut x = 0;
        let mut cursor = (0, 0);
        for (byte, g) in self
            .text
            .grapheme_indices(true)
            .chain(std::iter::once((self.text.len(), "")))
        {
            let size = g.width();
            if x > 0 && (x + size > w || x == w && g.is_empty()) {
                rows.push(row);
                row = Row::default();
                x = 0;
            }
            if byte == self.pos {
                cursor = (rows.len(), x)
            }
            row.stops.push((byte, x));
            if g == "\n" {
                rows.push(row);
                row = Row::default();
                x = 0
            } else {
                row.text.push_str(g);
                x += size;
            }
        }
        rows.push(row);
        (rows, cursor.0, cursor.1)
    }
    fn before(&self) -> usize {
        self.text[..self.pos]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |v| v.0)
    }
    fn after(&self) -> usize {
        self.pos
            + self.text[self.pos..]
                .graphemes(true)
                .next()
                .map_or(0, str::len)
    }
    fn suggestions(&self) -> Vec<(&'static str, &'static str)> {
        if !self.text.starts_with('/')
            || self.text.contains(char::is_whitespace)
            || self.pos != self.text.len()
        {
            return vec![];
        }
        let mut options: Vec<_> = COMMANDS
            .iter()
            .copied()
            .filter(|(cmd, _)| cmd.starts_with(&self.text))
            .collect();
        options.sort_by_key(|(cmd, _)| cmd.trim() != self.text);
        options
    }
    pub fn menu(&self, limit: usize) -> Vec<Line> {
        let choices = self.suggestions();
        let selected = self
            .selected
            .unwrap_or(0)
            .min(choices.len().saturating_sub(1));
        let start = selected
            .saturating_sub(limit / 2)
            .min(choices.len().saturating_sub(limit));
        choices
            .into_iter()
            .enumerate()
            .skip(start)
            .take(limit)
            .map(|(i, (cmd, name))| {
                let on = i == selected;
                vec![
                    (
                        if on { TEAL } else { DIM },
                        format!(" {} {:<15} ", if on { "›" } else { " " }, cmd),
                    ),
                    (if on { BASE } else { DIM }, name.into()),
                ]
            })
            .collect()
    }
    pub fn menu_key(&mut self, key: Key) -> bool {
        let choices = self.suggestions();
        if choices.is_empty() {
            return false;
        }
        let n = choices.len();
        let i = self.selected.unwrap_or(0).min(n - 1);
        match key {
            Key::Down => self.selected = Some((i + 1) % n),
            Key::Up => self.selected = Some((i + n - 1) % n),
            Key::Esc => {
                self.take();
            }
            Key::Tab | Key::Enter => {
                let cmd = choices[i].0;
                if key == Key::Enter && self.text == "/pin" && self.selected.is_none() {
                    return false;
                }
                if key == Key::Enter
                    && self.selected.is_none()
                    && self.text != "/"
                    && self.text != cmd.trim()
                {
                    return false;
                }
                self.text = cmd.into();
                self.pos = self.text.len();
                self.edited();
                return key == Key::Tab || cmd.ends_with(' ');
            }
            _ => return false,
        }
        true
    }
    fn edited(&mut self) {
        self.selected = None;
        self.goal = None;
        self.recall = 0;
        self.draft = None;
        self.limited = false;
        self.pos = self
            .text
            .grapheme_indices(true)
            .map(|v| v.0)
            .find(|&i| i >= self.pos)
            .unwrap_or(self.text.len());
    }
    pub fn insert(&mut self, s: &str) {
        let filtered: String = s
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .replace('\t', "    ")
            .chars()
            .filter(|&c| {
                c == '\n'
                    || (!c.is_control()
                        && !matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
            })
            .collect();
        if self.text.chars().count() + filtered.chars().count() > LIMIT {
            self.limited = true;
            return;
        }
        self.text.insert_str(self.pos, &filtered);
        self.pos += filtered.len();
        self.edited();
    }
    pub fn command(&self) -> bool {
        self.text.starts_with('/')
    }
    pub fn empty(&self) -> bool {
        self.text.is_empty()
    }
    pub fn take(&mut self) -> String {
        std::mem::take(self).text
    }
    fn recall(&mut self, history: &[(String, String)], back: bool) {
        let questions: Vec<_> = history.iter().rev().filter(|(r, _)| r == "user").collect();
        if back {
            if self.recall >= questions.len() {
                return;
            }
            if self.recall == 0 {
                self.draft = Some((self.text.clone(), self.pos));
            }
            self.recall += 1;
        } else if self.recall > 0 {
            self.recall -= 1;
            if self.recall == 0 {
                if let Some((text, pos)) = self.draft.take() {
                    self.text = text;
                    self.pos = pos;
                }
                return;
            }
        } else {
            return;
        }
        self.text = questions[self.recall - 1].1.clone();
        self.pos = self.text.len();
    }
    pub fn key(&mut self, key: Key, m: KeyModifiers, w: usize, history: &[(String, String)]) {
        let ctrl = m.contains(KeyModifiers::CONTROL);
        if !matches!(key, Key::Up | Key::Down) {
            self.goal = None
        }
        self.limited = false;
        match key {
            Key::Left => self.pos = self.before(),
            Key::Right => self.pos = self.after(),
            Key::Home | Key::Char('a') if ctrl => self.pos = 0,
            Key::End | Key::Char('e') if ctrl => self.pos = self.text.len(),
            Key::Home => self.pos = self.text[..self.pos].rfind('\n').map_or(0, |i| i + 1),
            Key::End => {
                self.pos += self.text[self.pos..]
                    .find('\n')
                    .unwrap_or(self.text.len() - self.pos)
            }
            Key::Backspace => {
                let prev = self.before();
                self.text.drain(prev..self.pos);
                self.pos = prev;
                self.edited();
            }
            Key::Delete => {
                let next = self.after();
                self.text.drain(self.pos..next);
                self.edited();
            }
            Key::Up | Key::Down => {
                let (rows, y, x) = self.layout(w);
                let prev = key == Key::Up;
                if (prev && y == 0) || (!prev && y + 1 == rows.len()) {
                    self.goal = None;
                    self.recall(history, prev);
                    return;
                }
                let goal = *self.goal.get_or_insert(x);
                let line = &rows[if prev { y - 1 } else { y + 1 }];
                self.pos = line
                    .stops
                    .iter()
                    .min_by_key(|(_, col)| col.abs_diff(goal))
                    .unwrap()
                    .0;
            }
            Key::Char('p' | 'n') if ctrl => self.recall(history, key == Key::Char('p')),
            Key::Char('u') if ctrl => {
                self.text.drain(..self.pos);
                self.pos = 0;
                self.edited();
            }
            Key::Char('k') if ctrl => {
                self.text.truncate(self.pos);
                self.edited();
            }
            Key::Char('j') if ctrl => self.insert("\n"),
            Key::Enter if m.intersects(KeyModifiers::ALT | KeyModifiers::SHIFT) => {
                self.insert("\n")
            }
            Key::Tab => {
                self.menu_key(key);
            }
            Key::Char(c) if !ctrl && !c.is_control() => self.insert(&c.to_string()),
            _ => (),
        }
    }
    pub fn draw(&self, w: usize, max: usize, sym: &str) -> (Vec<Line>, usize, usize, String) {
        let (rows, y, x) = self.layout(w);
        let start = (y + 1).saturating_sub(max);
        let mut lines = vec![];
        for (i, row) in rows.iter().enumerate().skip(start).take(max) {
            let prefix = if i == 0 {
                " › "
            } else if i == y {
                " ▸ "
            } else {
                " │ "
            };
            let body = if self.text.is_empty() {
                (
                    DIM,
                    format!("问问 {sym} 的走势、估值与风险…   按回车打开菜单"),
                )
            } else {
                (BASE, row.text.clone())
            };
            lines.push(vec![(if i == y { TEAL } else { DIM }, prefix.into()), body]);
        }
        let hint = if self.limited {
            "超过 600 字，未插入，请缩短内容".to_string()
        } else if self.text.starts_with('/') && !self.text.contains(' ') {
            if self.suggestions().is_empty() {
                "未知命令 · /help".into()
            } else {
                "↑↓ 选择  Enter 确认  Tab 补全  Esc 取消".into()
            }
        } else {
            format!(
                "{} / 600   第 {} / {} 行   ↑↓ 移动或历史",
                self.text.chars().count(),
                y + 1,
                rows.len()
            )
        };
        (lines, x + 3, y - start, hint)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keyboard_menu_needs_no_function_keys() {
        let mut e = Editor::default();
        e.insert("/");
        assert!(e.menu_key(Key::Down));
        assert!(!e.menu_key(Key::Enter));
        assert_eq!(e.take(), "/level");
        e.insert("/model");
        assert!(!e.menu_key(Key::Enter));
        assert_eq!(e.take(), "/model");
        e.insert("/pin");
        assert!(!e.menu_key(Key::Enter));
        assert_eq!(e.take(), "/pin");
        e.insert("/stock");
        assert!(e.menu_key(Key::Enter));
        assert_eq!(e.take(), "/stock ");
        e.insert("/");
        assert!(e.menu_key(Key::Esc));
        assert!(e.empty());
    }
    #[test]
    fn grapheme_cursor_and_recall() {
        let mut e = Editor::default();
        let h = vec![("user".into(), "旧问题".into())];
        e.insert("中👩‍💻e\u{301}");
        e.key(Key::Left, KeyModifiers::NONE, 12, &h);
        e.key(Key::Backspace, KeyModifiers::NONE, 12, &h);
        assert_eq!(e.text, "中e\u{301}");
        e.key(Key::Up, KeyModifiers::NONE, 12, &h);
        assert_eq!(e.text, "旧问题");
        e.key(Key::Down, KeyModifiers::NONE, 12, &h);
        e.insert("A");
        assert_eq!(e.text, "中Ae\u{301}");
        e.key(Key::Delete, KeyModifiers::NONE, 12, &h);
        assert_eq!(e.text, "中A");
    }
    #[test]
    fn wrapped_lines_and_paste() {
        let mut e = Editor::default();
        e.insert("中ABC\r\n甲乙");
        assert_eq!(e.text, "中ABC\n甲乙");
        e.key(Key::Up, KeyModifiers::NONE, 10, &[]);
        e.insert("!");
        assert_eq!(e.text, "中AB!C\n甲乙");
        e.insert(&"x".repeat(601));
        assert!(e.limited);
        assert_eq!(e.draw(4, 2, "S").0.len(), 2);
    }
}
