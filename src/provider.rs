//! Provider-specific diagnostics are reduced to allowlisted labels in memory.
//! Neither source stream is returned to the caller on a failed attempt.
use super::*;
use std::io::Read;
use std::path::Path;

pub const MAX_EVENTS: u64 = 2_000_000;
pub const MAX_ERROR: u64 = 128_000;
pub const MAX_ANSWER: u64 = 128_000;

pub fn read_limited(path: &Path, cap: u64) -> Result<String> {
    if !path.symlink_metadata()?.is_file() {
        return Err("模型返回文件异常".into());
    }
    let mut data = Vec::new();
    fs::File::open(path)?.take(cap + 1).read_to_end(&mut data)?;
    if data.len() as u64 > cap {
        return Err("模型输出过大".into());
    }
    Ok(String::from_utf8_lossy(&data).into_owned())
}

pub fn describe(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "quota" => "模型额度不足，请核对订阅和预算",
        "rate" => "模型服务限流，等待冷却",
        "auth" => "CLI 未授权或登录已失效",
        "model" => "模型或推理档位不可用，请检查配置",
        "network" => "网络连接失败，请核对服务端点",
        "permission" => "操作被权限策略阻止",
        "timeout" => "调用超时",
        "oversize" => "模型输出过大",
        "startup" => "CLI 启动失败，请检查路径和执行权限",
        "format" => "模型回执格式异常",
        "empty" => "模型未返回正文",
        "exit" => "CLI 异常退出，原因未知",
        "worker" => "本机任务执行失败",
        _ => return None,
    })
}
fn classify(raw: &str) -> &'static str {
    let text = raw.to_ascii_lowercase();
    let found = |parts: &[&str]| parts.iter().any(|p| text.contains(p));
    if found(&[
        "insufficient_quota",
        "quota exceeded",
        "usage limit",
        "out of credits",
        "额度不足",
    ]) {
        "quota"
    } else if found(&[
        "rate_limit",
        "rate limit",
        "too many requests",
        "status 429",
        "http 429",
        "限流",
    ]) {
        "rate"
    } else if found(&[
        "unauthorized",
        "unauthenticated",
        "status 401",
        "http 401",
        "token expired",
        "not logged in",
        "invalid_api_key",
        "login required",
    ]) {
        "auth"
    } else if found(&[
        "model_not_found",
        "unsupported model",
        "model does not exist",
        "unsupported value",
        "invalid reasoning",
        "model is not supported",
        "unknown model",
        "unknown option",
    ]) {
        "model"
    } else if found(&[
        "permission denied",
        "sandbox denied",
        "operation not permitted",
        "permission rejected",
    ]) {
        "permission"
    } else if found(&["timed out", "timeout"]) {
        "timeout"
    } else if found(&[
        "network error",
        "connection refused",
        "connection reset",
        "dns error",
        "error sending request",
        "failed to connect",
        "stream disconnected",
    ]) {
        "network"
    } else {
        "exit"
    }
}

#[derive(Debug)]
pub struct Reply {
    pub answer: String,
    pub usage: V,
    pub failure: Option<&'static str>,
}
impl Reply {
    pub fn failure(kind: &'static str, usage: V) -> Self {
        Self {
            answer: describe(kind).unwrap_or("调用失败").to_string(),
            usage,
            failure: Some(kind),
        }
    }
    pub fn from_error(e: &str) -> Self {
        let kind = match e {
            "调用超时" => "timeout",
            "模型输出过大" => "oversize",
            "CLI 启动失败" => "startup",
            _ => "worker",
        };
        Self::failure(kind, V::Null)
    }
}

/// The CLI exit code and the presence of billable usage are independent.
pub fn decode(
    provider: &str,
    success: bool,
    events: &str,
    diagnostic: &str,
    answer: Option<String>,
) -> Reply {
    let parsed = usage::parse(provider, events);
    let malformed = parsed.is_err();
    let (text, usage) = parsed.unwrap_or_else(|_| (String::new(), V::Null));
    let mut failure = None;
    let messages = if provider == "agy" {
        vec![events]
    } else {
        events.lines().collect()
    };
    for line in messages {
        let Ok(v) = serde_json::from_str::<V>(line) else {
            continue;
        };
        if (provider == "agy" && v["status"] != "SUCCESS")
            || v["type"] == "turn.failed"
            || (provider == "opencode" && v["type"] == "error")
        {
            failure = Some(classify(&format!(
                "{} {} {}",
                v["error"], v["message"], v["status"]
            )))
        }
    }
    if !success || failure.is_some() {
        let signal = failure
            .filter(|kind| *kind != "exit")
            .unwrap_or_else(|| classify(diagnostic));
        return Reply::failure(signal, usage);
    }
    if malformed {
        return Reply::failure("format", usage);
    }
    let text = answer.unwrap_or(text);
    let text: String = text
        .trim()
        .chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .take(650)
        .collect();
    if text.is_empty() {
        return Reply::failure("empty", usage);
    }
    Reply {
        answer: text,
        usage,
        failure: None,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failures_are_private_and_billable() {
        let r = decode(
            "agy",
            false,
            r#"{"status":"FAILED","message":"401 unauthorized PRIVATE","usage":{"input_tokens":4,"output_tokens":1,"total_tokens":5}}"#,
            "UNSAFE",
            None,
        );
        assert_eq!(r.failure, Some("auth"));
        assert_eq!(r.usage["total"], 5);
        assert!(!r.answer.contains("PRIVATE"));
        let r = decode(
            "codex",
            false,
            r#"{"type":"turn.failed","error":{"message":"Rate limit exceeded"}}"#,
            "",
            Some("PRIVATE".into()),
        );
        assert_eq!(r.failure, Some("rate"));
        assert!(!r.answer.contains("PRIVATE"));
        assert!(r.usage.is_null());
        let r = decode(
            "opencode",
            true,
            r#"{"type":"error","error":"model_not_found"}"#,
            "",
            None,
        );
        assert_eq!(r.failure, Some("model"));
        assert!(describe("arbitrary string").is_none());
    }
    #[test]
    fn successful_response_ignores_warnings() {
        let r = decode(
            "codex",
            true,
            r#"{"type":"turn.completed","usage":{"input_tokens":12,"output_tokens":2}}"#,
            "error sending request",
            Some("ok".into()),
        );
        assert_eq!(r.failure, None);
        assert_eq!(r.usage["total"], 14);
        let r = decode("codex", true, "bad json", "", Some("ok".into()));
        assert_eq!(r.failure, Some("format"));
    }
}
