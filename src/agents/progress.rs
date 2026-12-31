//! Read the CLI's append-only stdout independently of final receipt decoding.
//! Only completed JSON lines enter the live UI. No stderr, prompts or tool payloads.
use super::*;
use std::io::Read;

#[derive(Clone, Default, PartialEq, Debug)]
pub(crate) struct Activity {
    pub label: &'static str,
    pub text: String,
    pub tool: String,
}
#[derive(Default)]
pub(super) struct Tail {
    pending: Vec<u8>,
    discard: bool,
    bytes: u64,
    state: Activity,
    last_tool: String,
    part: String,
}
fn display(s: &str) -> String {
    let text = s
        .chars()
        .filter(|c| !c.is_control() || c.is_whitespace())
        .filter(|c| !matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        .map(|c| {
            if c.is_whitespace() && c != '\n' {
                ' '
            } else {
                c
            }
        })
        .collect::<String>();
    let lower = text.to_ascii_lowercase();
    if [
        "sk-",
        "tdx-",
        "ghp_",
        "github_pat_",
        "bearer ",
        "api_key",
        "authorization:",
        "<think",
        "</think",
        "<reasoning",
        "</reasoning",
    ]
    .iter()
    .any(|s| lower.contains(s))
    {
        return "已隐藏敏感片段".into();
    }
    let start = text.char_indices().rev().nth(767).map_or(0, |(i, _)| i);
    text[start..].to_owned()
}
fn tool_name(name: &str) -> &'static str {
    match name {
        "history" | "get_a_share_prices_historical" => "历史行情",
        "quant" => "策略表现",
        "quote" | "get_a_share_prices_snapshot" => "个股行情",
        "valuation" | "get_a_share_valuations_snapshot" => "估值",
        "webSearch" | "web_search" | "websearch" | "search_web" => "网页搜索",
        "commandExecution" | "shell" | "command_execution" | "bash" | "run_command" => "终端命令",
        "read" | "read_file" | "view_file" => "读取文件",
        "grep" | "glob" | "search" => "搜索资料",
        "todowrite" | "todo_list" => "更新计划",
        "sub_agent_activity" | "collab_tool_call" | "task" => "协作分析",
        _ => "外部工具",
    }
}
impl Tail {
    fn message(&mut self, kind: &'static str, text: &str, append: bool) {
        if text.is_empty() {
            return;
        }
        if matches!(text.trim(), "/history" | "/quant") {
            self.state.label = "工具请求";
            self.state.text = tool_name(text.trim().trim_start_matches('/')).to_string();
            return;
        }
        if !append || self.state.label != kind {
            self.state.text.clear();
        }
        self.state.label = kind;
        if self.state.text == "已隐藏敏感片段" {
            return;
        }
        self.state.text.push_str(text);
        self.state.text = display(&self.state.text);
    }
    fn tool(&mut self, id: &str, name: &str, status: &str) {
        let finished = matches!(
            status,
            "completed" | "DONE" | "failed" | "declined" | "error"
        );
        if finished && !id.is_empty() && !self.last_tool.is_empty() && self.last_tool != id {
            return;
        }
        self.last_tool = id.to_owned();
        let action = match status {
            "completed" | "DONE" => "✓ 已完成",
            "failed" | "error" => "× 失败",
            "declined" => "× 已拒绝",
            _ => "正在调用",
        };
        self.state.tool = format!("{action} · {}", tool_name(name));
        if self.state.text.is_empty() {
            self.state.label = "工作中";
        }
    }
    fn update(&mut self, provider: &str, v: &V) {
        let s = |key: &str| v.pointer(key).and_then(V::as_str).unwrap_or_default();
        match provider {
            "codex" => match s("/type") {
                "thread.started" | "turn.started" => self.state.label = "已连接，等待模型响应",
                kind @ ("item.started" | "item.updated" | "item.completed") => {
                    let item = s("/item/type");
                    match item {
                        "reasoning" => self.message("推理摘要", s("/item/text"), false),
                        "agent_message" => self.message(
                            if s("/item/phase") == "commentary" {
                                "工作进度"
                            } else {
                                "正在回答"
                            },
                            s("/item/text"),
                            false,
                        ),
                        "command_execution" | "mcp_tool_call" | "tool_call" | "web_search"
                        | "collab_tool_call" | "sub_agent_activity" | "todo_list" => {
                            let status = match s("/item/status") {
                                "" if kind == "item.completed" => "completed",
                                x => x,
                            };
                            let name = if s("/item/tool").is_empty() {
                                item
                            } else {
                                s("/item/tool")
                            };
                            self.tool(s("/item/id"), name, status);
                        }
                        _ => (),
                    }
                }
                _ => (),
            },
            "opencode" => match s("/type") {
                "service_connecting" => self.state.label = "正在连接 Codex",
                "service_connected" => self.state.label = "正在准备会话",
                "thread_ready" => self.state.label = "正在发送问题",
                "turn_accepted" if self.state.label == "正在发送问题" => {
                    self.state.label = "Codex 已接收，等待回复"
                }
                "commentary_delta" => self.message("工作进度", s("/part/text"), true),
                "response_delta" => self.message("正在回答", s("/part/text"), true),
                "summary_delta" => self.message("推理摘要", s("/part/text"), true),
                "step_start" => self.state.label = "模型已开始处理",
                "reasoning" => {
                    let summary = s("/part/summary");
                    if summary.is_empty() {
                        self.state.label = "正在推理";
                        self.state.text.clear()
                    } else {
                        self.message("推理摘要", summary, false)
                    }
                }
                "text" => {
                    let id = s("/part/id");
                    let append = self.part != id || id.is_empty();
                    self.part = id.to_owned();
                    self.message("正在回答", s("/part/text"), append);
                }
                "tool_use" | "tool_call" => {
                    self.tool(s("/part/callID"), s("/part/tool"), s("/part/state/status"))
                }
                _ => (),
            },
            "agy" => match s("/event") {
                "init" => self.state.label = "已连接，等待模型响应",
                "step_update" => match s("/step_update/step_type") {
                    "tool" => self.tool(
                        &v["step_update"]["step_index"].to_string(),
                        s("/step_update/tool_name"),
                        s("/step_update/state"),
                    ),
                    "agent_response" => {
                        self.message("正在回答", s("/step_update/text_delta"), true)
                    }
                    "checkpoint" if self.state.text.is_empty() => {
                        self.state.label = "已保存当前进度"
                    }
                    _ => (),
                },
                _ => (),
            },
            _ => (),
        }
    }
    pub(super) fn read(&mut self, provider: &str, reader: &mut impl Read) -> Option<Activity> {
        let before = self.state.clone();
        let mut buf = [0; 8192];
        while self.bytes < provider::MAX_EVENTS {
            let count = reader.read(&mut buf).ok()?;
            if count == 0 {
                break;
            }
            self.bytes += count as u64;
            for &b in &buf[..count] {
                if b == b'\n' {
                    if !self.discard
                        && let Ok(v) = serde_json::from_slice::<V>(&self.pending)
                    {
                        self.update(provider, &v);
                    }
                    self.discard = false;
                    self.pending.clear();
                } else if self.pending.len() < 65536 {
                    self.pending.push(b)
                } else {
                    self.discard = true
                }
            }
        }
        (before != self.state).then(|| self.state.clone())
    }
}

pub(super) fn agy_receipt(raw: &str) -> Result<String> {
    if let Ok(v) = serde_json::from_str::<V>(raw)
        && v["status"].is_string()
    {
        return Ok(raw.to_owned());
    }
    let mut id = None;
    let mut result = None;
    for line in raw.lines().filter(|s| !s.trim().is_empty()) {
        let v: V = serde_json::from_str(line)?;
        if result.is_some() {
            return Err("模型回执格式异常".into());
        }
        for field in [
            "/conversation_id",
            "/step_update/conversation_id",
            "/result/conversation_id",
        ] {
            if let Some(value) = v.pointer(field).and_then(V::as_str) {
                if id.as_deref().is_some_and(|s| s != value) {
                    return Err("会话返回编号不符".into());
                }
                id = Some(value.to_owned());
            }
        }
        if v["event"] == "result" && v["result"]["status"].is_string() {
            result = Some(v["result"].to_string())
        }
    }
    result.ok_or_else(|| "模型回执格式异常".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn event(tail: &mut Tail, provider: &str, v: V) -> Option<Activity> {
        let line = format!("{v}\n");
        tail.read(provider, &mut line.as_bytes())
    }
    #[test]
    fn split_utf8_lines_summary_and_tool_lifecycle() {
        let mut tail = Tail::default();
        let mut line=json!({"type":"item.completed","item":{"type":"reasoning","text":"复核今日量价","raw_content":"PRIVATE"}}).to_string();
        line.push('\n');
        let cut = line.find('量').unwrap() + 1;
        assert!(tail.read("codex", &mut &line.as_bytes()[..cut]).is_none());
        assert_eq!(
            tail.read("codex", &mut &line.as_bytes()[cut..])
                .unwrap()
                .text,
            "复核今日量价"
        );
        for (id, kind) in [("a", "command_execution"), ("b", "web_search")] {
            event(
                &mut tail,
                "codex",
                json!({"type":"item.started","item":{"type":kind,"id":id,"command":"PRIVATE"}}),
            );
        }
        assert!(event(&mut tail,"codex",json!({"type":"item.completed","item":{"type":"command_execution","id":"a","aggregated_output":"PRIVATE"}})).is_none());
        assert!(tail.state.tool.contains("网页搜索"));
        let done = event(
            &mut tail,
            "codex",
            json!({"type":"item.completed","item":{"type":"web_search","id":"b"}}),
        )
        .unwrap();
        assert!(done.tool.contains("已完成") && !format!("{done:?}").contains("PRIVATE"));
    }
    #[test]
    fn ignore_private_reasoning_and_sanitize_progress() {
        let mut t = Tail::default();
        let v = event(
            &mut t,
            "opencode",
            json!({"type":"reasoning","part":{"text":"PRIVATE"}}),
        )
        .unwrap();
        assert_eq!(v.label, "正在推理");
        assert!(v.text.is_empty());
        let a = event(
            &mut t,
            "opencode",
            json!({"type":"text","part":{"text":"已完成\n第一项\u{1b}"}}),
        )
        .unwrap();
        assert_eq!(a.text, "已完成\n第一项");
        let v=event(&mut t,"opencode",json!({"type":"tool_use","part":{"tool":"bash","state":{"status":"running","input":{"command":"PRIVATE"}}}})).unwrap();
        assert!(!format!("{v:?}").contains("PRIVATE"));
        let v = event(
            &mut t,
            "opencode",
            json!({"type":"text","part":{"text":"sk-PRIVATE"}}),
        )
        .unwrap();
        assert_eq!(v.text, "已隐藏敏感片段");
        let mut huge = vec![b'x'; 70000];
        huge.push(b'\n');
        assert!(t.read("opencode", &mut huge.as_slice()).is_none());
        assert!(t.pending.capacity() <= 65536);
    }
    #[test]
    fn agy_partial_and_final_use_separate_paths() {
        let mut t = Tail::default();
        for part in ["等待", "确认"] {
            event(
                &mut t,
                "agy",
                json!({"event":"step_update","step_update":{"step_type":"agent_response","text_delta":part}}),
            );
        }
        assert_eq!(t.state.text, "等待确认");
        let result = json!({"event":"result","result":{"status":"SUCCESS","response":"完成","usage":{"input_tokens":1,"output_tokens":2,"total_tokens":3},"conversation_id":"abc"}});
        let raw = format!(
            "{}\n{result}\n",
            json!({"event":"init","conversation_id":"abc"})
        );
        let reply = provider::decode("agy", true, &agy_receipt(&raw).unwrap(), "", None);
        assert_eq!(reply.answer, "完成");
        assert_eq!(reply.usage["total"], 3);
        assert!(agy_receipt(&raw.replace("abc\"", "bad\"").replacen("bad", "abc", 1)).is_err());
        assert!(agy_receipt(&format!("{raw}{result}")).is_err());
    }
}
