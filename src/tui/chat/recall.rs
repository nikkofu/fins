//! Per-stock input history. Never used to assemble a model request.
use super::*;
use std::{
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};
const LIMIT: usize = 96;
fn path(sym: &str) -> Result<PathBuf> {
    if !valid_symbol(sym) || Path::new("state").is_symlink() {
        return Err("invalid".into());
    }
    Ok(format!("state/questions-{sym}.json").into())
}
fn read(sym: &str) -> Result<Vec<String>> {
    let p = path(sym)?;
    let mut items: Vec<String> = if p.try_exists()? {
        let data: V = serde_json::from_str(&provider::read_limited(&p, 524288)?)?;
        if data["symbol"] != sym {
            return Err("invalid".into());
        }
        serde_json::from_value(data["questions"].clone())?
    } else {
        // Old installations may only have an explicit /save snapshot.
        let old = PathBuf::from(format!("state/chat-{sym}.json"));
        if !old.try_exists()? {
            return Ok(vec![]);
        }
        let data: V = serde_json::from_str(&provider::read_limited(&old, 524288)?)?;
        if data["symbol"] != sym {
            return Err("invalid".into());
        }
        rows(&data["history"])
            .iter()
            .filter(|v| v[0] == "user")
            .filter_map(|v| v[1].as_str().map(str::to_owned))
            .collect()
    };
    items.retain(|s| {
        !s.trim().is_empty()
            && s.chars().count() <= 600
            && (!s.starts_with('/') || s.starts_with("/team "))
            && !s.chars().any(|c| c.is_control() && c != '\n')
    });
    items.drain(..items.len().saturating_sub(LIMIT));
    Ok(items)
}
fn write(sym: &str, items: &[String]) -> Result<()> {
    let p = path(sym)?;
    let tmp = p.with_extension(format!("{}.tmp", std::process::id()));
    let mut f = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&tmp)?;
    let result = (|| {
        serde_json::to_writer(&mut f, &json!({"symbol":sym,"questions":items}))?;
        f.sync_all()?;
        fs::rename(&tmp, p)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}
impl Room {
    pub(super) fn load_questions(&mut self, sym: &str) {
        if self.questions.is_none() {
            self.questions = Some(read(sym).unwrap_or_else(|_| {
                self.questions_read_failed = true;
                self.push("本股输入历史读取失败，原文件保留".into());
                vec![]
            }));
        }
    }
    pub(super) fn remember(&mut self, sym: &str, q: &str) {
        self.load_questions(sym);
        let items = self.questions.as_mut().unwrap();
        if items.last().is_none_or(|last| last != q) {
            items.push(q.into());
            items.drain(..items.len().saturating_sub(LIMIT));
        }
        if self.questions_read_failed || write(sym, items).is_err() {
            self.push("本次提问仅在当前窗口保留，无法写入本机".into());
        }
    }
    pub(super) fn forget(&mut self, sym: &str) {
        // An empty list also prevents fallback to an older /save snapshot.
        if write(sym, &[]).is_ok() {
            self.questions_read_failed = false;
            self.questions = Some(vec![]);
            self.push("本股输入历史已清空，已保存的对话不受影响".into());
        } else {
            self.push("未能清空本股输入历史".into())
        }
    }
}
