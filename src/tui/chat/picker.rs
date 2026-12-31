use super::*;
use std::process::Stdio;
const SERVICES: [(&str, &str); 4] = [
    ("opencode", "OpenCode · ACP"),
    ("agy", "Antigravity · ACP"),
    ("codex", "Codex · App Server"),
    ("codex-acp", "Codex · ACP 适配器"),
];
#[derive(Default)]
pub(super) struct Picker {
    service: String,
    model: String,
    query: String,
    items: Vec<String>,
    index: usize,
    pending: Option<mpsc::Receiver<Vec<String>>>,
    error: bool,
    current: [String; 3],
}
impl Picker {
    fn new() -> Self {
        Self {
            items: SERVICES.iter().map(|(_, x)| x.to_string()).collect(),
            ..Default::default()
        }
    }
    fn discover(&mut self) {
        self.index = 0;
        self.query.clear();
        self.items.clear();
        self.error = false;
        let name = self.service.clone();
        let model = self.model.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        self.pending = Some(rx);
        thread::spawn(move || {
            let values = agents::service_cmd(&name)
                .ok()
                .and_then(|mut cmd| {
                    cmd.args(if model.is_empty() {
                        ["?", "", ""]
                    } else {
                        [&model, "?", ""]
                    })
                    .stdin(Stdio::null())
                    .stderr(Stdio::null())
                    .output()
                    .ok()
                })
                .filter(|o| o.status.success() && o.stdout.len() < 262144)
                .and_then(|out| serde_json::from_slice::<Vec<String>>(&out.stdout).ok());
            if let Some(mut list) = values {
                list.retain(|s| {
                    !s.is_empty()
                        && s.len() <= 180
                        && s.bytes().all(|b| b.is_ascii_graphic())
                        && s != "?"
                });
                if model.is_empty() {
                    list.sort_by_key(|x| !x.ends_with("-free"));
                } else if list.is_empty() {
                    list.push("默认".into());
                }
                let _ = tx.send(list);
            }
        });
    }
    fn filtered(&self) -> Vec<&String> {
        self.items
            .iter()
            .filter(|v| v.to_lowercase().contains(&self.query.to_lowercase()))
            .collect()
    }
    pub fn frame(&mut self, w: usize, h: usize) -> Vec<Line> {
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(items) => {
                    self.items = items;
                    let n = if self.model.is_empty() { 1 } else { 2 };
                    if self.query.is_empty() && self.current[0] == self.service {
                        self.index = self
                            .items
                            .iter()
                            .position(|s| s == &self.current[n])
                            .unwrap_or(0);
                    }
                    self.pending = None;
                    self.error = self.items.is_empty();
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.pending = None;
                    self.error = true;
                }
                _ => (),
            }
        }
        let mut out = vec![];
        let heading = if self.service.is_empty() {
            "选择 AI 服务"
        } else if self.model.is_empty() {
            "选择模型"
        } else {
            "选择分析深度"
        };
        out.push(vec![(
            TEAL,
            clip(
                &format!(" FINS  /  {heading}   {}  {}", self.service, self.model),
                w,
            ),
        )]);
        let list = self.filtered();
        out.push(vec![(
            DIM,
            if self.service.is_empty() {
                " 只读研究 · 选择服务不会发送问题".into()
            } else {
                format!(" 搜索  {}▏  {} 项", self.query, list.len())
            },
        )]);
        if self.pending.is_some() {
            out.push(vec![(GOLD, " 正在读取服务支持的选项…".into())]);
        } else if self.error {
            out.push(vec![(
                RED,
                if self.service == "codex-acp" {
                    " 适配器不可用，请返回选择 Codex App Server"
                } else {
                    " 连接失败，请检查 CLI 登录状态与服务版本"
                }
                .into(),
            )]);
        } else if list.is_empty() {
            out.push(vec![(DIM, " 没有匹配项".into())]);
        }
        let visible = h.saturating_sub(5).max(1);
        let start = self
            .index
            .saturating_sub(visible / 2)
            .min(list.len().saturating_sub(visible));
        for (i, x) in list.into_iter().enumerate().skip(start).take(visible) {
            let focus = i == self.index;
            let active = if self.service.is_empty() {
                SERVICES[i].0 == self.current[0]
            } else if self.model.is_empty() {
                self.service == self.current[0] && x == &self.current[1]
            } else {
                self.service == self.current[0]
                    && self.model == self.current[1]
                    && x == &self.current[2]
            };
            let mark = if active { "✓ " } else { "" };
            let hint = if self.model.is_empty() {
                ""
            } else {
                match x.as_str() {
                    "low" => " · 快速",
                    "medium" => " · 均衡",
                    "high" => " · 深入",
                    "xhigh" => " · 更深入",
                    "max" => " · 最大",
                    "default" => " · 模型默认",
                    _ => "",
                }
            };
            out.push(vec![(
                if focus { GOLD } else { BASE },
                clip(
                    &format!(" {} {mark}{x}{hint}", if focus { "›" } else { " " }),
                    w,
                ),
            )]);
        }
        out.resize(h.saturating_sub(2), vec![]);
        out.push(vec![(
            DIM,
            " 模型可能计费 · 不自动重发 · /model 可切回 CLI".into(),
        )]);
        out.push(vec![(
            TEAL,
            " ↑↓ 选择   Enter 确认   ← 返回上级   Esc 取消".into(),
        )]);
        out.truncate(h);
        out
    }
}
impl Chat {
    pub(in crate::tui) fn choosing(&self) -> bool {
        self.picker.is_some()
    }
    pub(super) fn picker_key(&mut self, key: Key) {
        let p = self.picker.as_mut().unwrap();
        match key {
            Key::Esc => self.picker = None,
            Key::Left if p.pending.is_none() => {
                if p.model.is_empty() {
                    let current = p.current.clone();
                    *p = Picker::new();
                    p.current = current;
                } else {
                    p.model.clear();
                    p.discover()
                }
            }
            Key::Up | Key::BackTab => p.index = p.index.saturating_sub(1),
            Key::Down | Key::Tab => {
                p.index = (p.index + 1).min(p.filtered().len().saturating_sub(1))
            }
            Key::Char(c)
                if !p.service.is_empty() && c.is_ascii_graphic() && p.query.len() < 100 =>
            {
                p.query.push(c);
                p.index = 0;
            }
            Key::Backspace => {
                p.query.pop();
                p.index = 0;
            }
            Key::Enter if p.pending.is_none() => {
                let Some(value) = p.filtered().get(p.index).map(|x| x.to_string()) else {
                    return;
                };
                if p.service.is_empty() {
                    p.service = SERVICES[p.index].0.into();
                    p.discover();
                    return;
                }
                if p.model.is_empty() {
                    p.model = value;
                    p.discover();
                    return;
                }
                let provider = if p.service == "codex-acp" {
                    "codex"
                } else {
                    &p.service
                };
                let Some(base) = self
                    .routes
                    .iter()
                    .find(|r| r.provider() == provider)
                    .or_else(|| self.routes.first())
                else {
                    self.picker = None;
                    return;
                };
                let route = base.service(
                    &p.service,
                    &p.model,
                    if value == "默认" { "" } else { &value },
                );
                let label = route.0.clone();
                let index = self
                    .routes
                    .iter()
                    .position(|r| r.selected() == route.selected())
                    .unwrap_or_else(|| {
                        self.routes.push(route);
                        self.routes.len() - 1
                    });
                self.select(index);
                if let Some(room) = self.active.as_ref().and_then(|s| self.rooms.get_mut(s)) {
                    room.push(format!("已选择 {label}"));
                }
                self.picker = None;
            }
            _ => (),
        }
    }
    pub(super) fn choose(&mut self, level: bool) {
        if self.busy() || self.routes.is_empty() {
            return;
        }
        let mut p = Picker::new();
        let (service, model, depth) = self
            .routes
            .get(self.model)
            .map(|r| r.selected())
            .unwrap_or_default();
        p.current = [service.into(), model.into(), depth.into()];
        p.index = SERVICES
            .iter()
            .position(|(name, _)| *name == service)
            .unwrap_or(0);
        if level {
            let (service, model, _) = self
                .routes
                .get(self.model)
                .map(|r| r.selected())
                .unwrap_or_default();
            if !model.is_empty() && !service.is_empty() {
                p.service = service.into();
                p.model = model.into();
                p.discover();
            }
        }
        self.picker = Some(p);
    }
}
