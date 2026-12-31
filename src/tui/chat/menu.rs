//! Keyboard-first chat navigation. Menu actions leave the editor untouched.
use super::*;

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum Page {
    #[default]
    Main,
    Role,
    Routes,
    Stocks,
    Research,
    Session,
}
#[derive(Default)]
pub(super) struct Menu {
    page: Page,
    cursor: usize,
    parent: usize,
    codes: Vec<String>,
    names: Vec<String>,
}
pub(super) enum Action {
    Nothing,
    Command(&'static str),
    Stock(String),
    Draft(&'static str),
    Service(bool),
    Close,
}
impl Menu {
    pub(super) fn new(data: &V) -> Self {
        Self {
            names: rows(&data["quotes"]["item"])
                .iter()
                .map(|q| clean(&q["name"]))
                .collect(),
            codes: rows(&data["quotes"]["item"])
                .iter()
                .map(|q| clean(&q["thscode"]))
                .collect(),
            ..Default::default()
        }
    }
    fn options(&self, c: &Chat) -> Vec<(String, String, bool)> {
        let has_preview = c
            .active
            .as_ref()
            .and_then(|s| c.rooms.get(s))
            .is_some_and(|r| r.preview.is_some());
        let mut items = Vec::new();
        match self.page {
            Page::Main => {
                let active = c.routes.get(c.model);
                let current = active
                    .map(|r| r.0.as_str())
                    .unwrap_or_else(|| c.missing_label());
                let level = active
                    .map(|r| r.selected().2)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("默认");
                for (title, sub) in [
                    ("服务与模型", current),
                    ("分析深度", level),
                    ("研究角色", ROLES[c.role].0),
                    ("切换股票", c.active.as_deref().unwrap_or("未选择")),
                    ("行情与研究", "行情 · 估值 · 历史 · 多股对比"),
                    (
                        "工具详情",
                        if c.details {
                            "已展开，按回车收起"
                        } else {
                            "已收起，按回车展开"
                        },
                    ),
                    ("会话管理", "保存 · 恢复 · 查看状态"),
                    ("已配置的模型", "切换回 CLI 或已选的服务"),
                    ("查看全部操作", "命令列表与说明"),
                ] {
                    items.push((title.into(), sub.into(), false))
                }
                if has_preview {
                    items.push((
                        "检查待发送的预览".into(),
                        "返回对话，确认后才会发送".into(),
                        false,
                    ))
                }
            }
            Page::Role => {
                for (i, (name, note)) in ROLES.iter().enumerate() {
                    items.push((name.to_string(), note.to_string(), i == c.role))
                }
            }
            Page::Routes => {
                for (i, r) in c.routes.iter().enumerate() {
                    items.push((
                        r.0.clone(),
                        if r.selected().0.is_empty() {
                            "CLI"
                        } else {
                            "服务"
                        }
                        .into(),
                        i == c.model,
                    ))
                }
            }
            Page::Stocks => {
                for (i, code) in self.codes.iter().enumerate() {
                    items.push((
                        format!("{} {}", code, self.names[i]),
                        "打开独立对话".into(),
                        c.active.as_ref() == Some(code),
                    ))
                }
            }
            Page::Research => {
                for (title, desc) in [
                    ("查看本股资料", "检查日线、分钟和分笔覆盖"),
                    ("刷新本股资料", "请求行情数据，可能消耗额度"),
                    ("查询最新行情", "向同花顺发起一次查询"),
                    ("查询估值", "向同花顺发起一次查询"),
                    ("历史日线", "最近 90 根"),
                    ("策略表现", "查看历史验证"),
                    ("多股对比", "填入股票代码，先预览"),
                    (
                        "量价辩论 Team",
                        "数据审计、多空反方、交易风控和 Chief，当前四轮",
                    ),
                    ("查看 AI 资料", "核对当前股票上下文"),
                ] {
                    items.push((title.into(), desc.into(), false))
                }
            }
            Page::Session => {
                for (title, desc) in [
                    ("会话状态", "查看本股会话与模型"),
                    ("保存对话", "确认后覆盖本股历史文件"),
                    ("恢复对话", "确认后读取上次保存的对话"),
                    ("重新开始", "解除当前模型的会话绑定"),
                    ("本股备注", "查看长期备注"),
                    ("清空输入历史", "回车确认后清空本股上下键记录，保留对话"),
                ] {
                    items.push((title.into(), desc.into(), false))
                }
            }
        }
        items
    }
    pub(super) fn frame(&self, c: &Chat, w: usize, h: usize) -> Vec<Line> {
        let title = match self.page {
            Page::Main => "对话菜单",
            Page::Role => "研究角色",
            Page::Routes => "已配置的模型",
            Page::Stocks => "切换股票",
            Page::Research => "行情与研究",
            Page::Session => "会话管理",
        };
        let items = self.options(c);
        let mut out = vec![
            vec![(
                TEAL,
                clip(
                    &format!(" FINS  /  {title}   {}", c.active.as_deref().unwrap_or("")),
                    w,
                ),
            )],
            vec![],
        ];
        let visible = h.saturating_sub(6).max(1);
        let start = self
            .cursor
            .saturating_sub(visible / 2)
            .min(items.len().saturating_sub(visible));
        for (i, (name, note, current)) in items.iter().enumerate().skip(start).take(visible) {
            let focus = i == self.cursor;
            let prefix = if focus { " › " } else { "   " };
            let label = format!("{prefix}{}{name}", if *current { "✓ " } else { "" });
            let gap = 24usize.saturating_sub(label.width()).max(2);
            let mut line = vec![(
                if focus {
                    GOLD
                } else if *current {
                    TEAL
                } else {
                    BASE
                },
                clip(&label, w),
            )];
            if w > label.width() + gap + 5 {
                line.push((
                    DIM,
                    format!("{}{}", " ".repeat(gap), clip(note, w - label.width() - gap)),
                ));
            }
            out.push(line);
        }
        if items.is_empty() {
            out.push(vec![(GOLD, " 暂无可用选项".into())]);
        }
        out.resize(h.saturating_sub(3), vec![]);
        if let Some((_, note, _)) = items.get(self.cursor) {
            out.push(vec![(TEAL, clip(&format!(" {note}"), w))]);
        }
        out.push(vec![]);
        out.push(vec![(
            DIM,
            clip(" ↑↓ 或 Tab 选择   Enter 确认   ← / Esc 返回", w),
        )]);
        out.truncate(h);
        out
    }
    pub(super) fn key(&mut self, c: &mut Chat, key: Key) -> Action {
        let count = self.options(c).len();
        match key {
            Key::Esc | Key::Left | Key::Backspace => {
                if self.page == Page::Main {
                    return Action::Close;
                }
                self.page = Page::Main;
                self.cursor = self.parent;
            }
            Key::Up | Key::BackTab | Key::Char('k') if count > 0 => {
                self.cursor = (self.cursor + count - 1) % count
            }
            Key::Down | Key::Tab | Key::Char('j') if count > 0 => {
                self.cursor = (self.cursor + 1) % count
            }
            Key::Enter | Key::Right if self.cursor < count => {
                let i = self.cursor;
                return match self.page {
                    Page::Main => match i {
                        0 | 1 => Action::Service(i == 1),
                        5 => {
                            c.details = !c.details;
                            Action::Close
                        }
                        8 => Action::Command("/help"),
                        9 => Action::Draft("/send"),
                        _ => {
                            self.parent = i;
                            (self.page, self.cursor) = match i {
                                2 => (Page::Role, c.role),
                                3 => (
                                    Page::Stocks,
                                    self.codes
                                        .iter()
                                        .position(|s| Some(s) == c.active.as_ref())
                                        .unwrap_or(0),
                                ),
                                4 => (Page::Research, 0),
                                6 => (Page::Session, 0),
                                _ => (Page::Routes, c.model.min(c.routes.len().saturating_sub(1))),
                            };
                            Action::Nothing
                        }
                    },
                    Page::Role => {
                        c.role = i;
                        Action::Close
                    }
                    Page::Routes => {
                        c.select(i);
                        Action::Close
                    }
                    Page::Stocks => Action::Stock(self.codes[i].clone()),
                    Page::Research => match i {
                        6 => Action::Draft("/compare "),
                        7 => Action::Draft(
                            "/team 请启动量价辩论 Team。先审计数据时间、成交量、换手和量价关系，再让多头与空头互相反驳，最后给出条件化的 T+1 持有、观察或退出计划，列出证据、失效条件和不可判断之处。",
                        ),
                        _ => Action::Command(
                            [
                                "/data",
                                "/refresh",
                                "/quote",
                                "/valuation",
                                "/history",
                                "/quant",
                                "",
                                "",
                                "/context",
                            ][i],
                        ),
                    },
                    Page::Session => match i {
                        0 => Action::Command("/session"),
                        4 => Action::Command("/pin"),
                        5 => Action::Draft("/forget"),
                        _ => Action::Draft(["", "/save", "/resume", "/reset"][i]),
                    },
                };
            }
            _ => (),
        }
        Action::Nothing
    }
}
