//! Counts of completed provider requests. Only fixed categories can be
//! serialized, never a URL, instrument, provider payload or arbitrary message.
use super::*;
use std::{cell::RefCell, collections::BTreeMap};

#[derive(Clone, Copy, Ord, PartialOrd, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum Source {
    Calendar,
    Quotes,
    Headlines,
    Heat,
    History,
    Breadth,
    Other,
}
impl Source {
    fn classify(path: &str) -> Self {
        match path.split('?').next().unwrap_or_default() {
            "a-share/calendar/trading-days" => Self::Calendar,
            "news/flash/list" => Self::Headlines,
            "a-share/special-data/hot-stock-list" => Self::Heat,
            "a-share/prices/historical" => Self::History,
            "a-share/prices/snapshot" if path.contains("snapshot?limit=") => Self::Breadth,
            "a-share/prices/snapshot" => Self::Quotes,
            _ => Self::Other,
        }
    }
}

#[derive(
    Clone, Copy, Ord, PartialOrd, Eq, PartialEq, Debug, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Issue {
    Client,
    Dns,
    Connect,
    Timeout,
    Tls,
    Transport,
    Size,
    Payload,
    Quota,
    Provider,
    Network,
}
impl Issue {
    pub fn curl(code: Option<i32>) -> Self {
        match code {
            Some(5 | 6) => Self::Dns,
            Some(7) => Self::Connect,
            Some(28) => Self::Timeout,
            Some(35 | 51 | 60 | 77) => Self::Tls,
            Some(18 | 52 | 55 | 56) => Self::Transport,
            Some(63) => Self::Size,
            _ => Self::Network,
        }
    }
    pub fn message(self) -> &'static str {
        match self {
            Self::Dns => "域名解析失败",
            Self::Connect => "连接未建立",
            Self::Timeout => "请求超时",
            Self::Tls => "安全连接或证书校验失败",
            Self::Transport => "连接中断或响应不完整",
            Self::Size => "响应过大",
            Self::Client => "本机请求进程异常",
            Self::Payload => "响应格式异常",
            Self::Quota => "日额度耗尽",
            Self::Provider => "接口返回异常",
            Self::Network => "网络请求失败",
        }
    }
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Counts {
    attempts: u64,
    success: u64,
    failures: BTreeMap<Issue, u64>,
}
type Batch = BTreeMap<Source, Counts>;
thread_local! {
    static COUNTS:RefCell<Batch>=const{RefCell::new(BTreeMap::new())};
}

pub(crate) fn record(path: &str, error: Option<Issue>) {
    COUNTS.with_borrow_mut(|entries| {
        let row = entries.entry(Source::classify(path)).or_default();
        row.attempts += 1;
        if let Some(reason) = error {
            *row.failures.entry(reason).or_default() += 1;
        } else {
            row.success += 1;
        }
    });
}

pub(super) fn take() -> V {
    COUNTS.with_borrow_mut(|rows| json!(std::mem::take(rows)))
}

#[derive(Default, serde::Serialize)]
struct Totals {
    #[serde(flatten)]
    counts: Counts,
    failed_cycles: u64,
    recovered_cycles: u64,
    last_failed: bool,
}

fn valid(batch: &Batch, total: &V) -> bool {
    let mut observed = 0u64;
    for value in batch.values() {
        let actual = value
            .failures
            .values()
            .try_fold(value.success, |n, v| n.checked_add(*v));
        if value.attempts == 0
            || actual != Some(value.attempts)
            || value.failures.values().any(|v| *v == 0)
        {
            return false;
        }
        let Some(next) = observed.checked_add(value.attempts) else {
            return false;
        };
        observed = next;
    }
    observed <= 1000 && total.as_u64() == Some(observed)
}

pub(super) fn summary(rows: &[V]) -> V {
    let mut result = BTreeMap::<Source, Totals>::new();
    let mut legacy = 0;
    let mut invalid = 0;
    for sample in rows {
        let Some(value) = sample.get("by_source") else {
            legacy += 1;
            continue;
        };
        let Ok(batch) = serde_json::from_value::<Batch>(value.clone()) else {
            invalid += 1;
            continue;
        };
        if !valid(&batch, &sample["requests"]) {
            invalid += 1;
            continue;
        }
        for (source, counts) in batch {
            let row = result.entry(source).or_default();
            row.counts.attempts += counts.attempts;
            row.counts.success += counts.success;
            let failed = !counts.failures.is_empty();
            row.failed_cycles += u64::from(failed);
            row.recovered_cycles += u64::from(row.last_failed && !failed);
            row.last_failed = failed;
            for (reason, n) in counts.failures {
                *row.counts.failures.entry(reason).or_default() += n;
            }
        }
    }
    json!({"sources":result,"legacy_cycles":legacy,"invalid_cycles":invalid,"measured_cycles":rows.len()-legacy-invalid})
}

pub(crate) fn lines(health: &V) -> Vec<String> {
    let summary = &health["request_summary"];
    let Some(sources) = summary["sources"].as_object() else {
        return Vec::new();
    };
    let mut out = vec![format!(
        "请求明细 · 已测 {} 轮   旧版未测 {}   异常记录 {}",
        summary["measured_cycles"], summary["legacy_cycles"], summary["invalid_cycles"]
    )];
    for (name, counts) in sources {
        let title = match name.as_str() {
            "calendar" => "日历",
            "quotes" => "自选",
            "headlines" => "快讯",
            "heat" => "热榜",
            "history" => "日线",
            "breadth" => "市场扫描",
            _ => "其他",
        };
        let mut detail = format!(
            "{title}  请求成功 {}/{}   异常 {} 轮   恢复 {} 次",
            counts["success"],
            counts["attempts"],
            counts["failed_cycles"],
            counts["recovered_cycles"]
        );
        if counts["last_failed"] == true {
            detail.push_str(" · 最近一次有失败");
        }
        out.push(detail);
        for (key, n) in counts["failures"].as_object().into_iter().flatten() {
            if let Ok(code) = serde_json::from_value::<Issue>(json!(key)) {
                out.push(format!("  {} {n} 次", code.message()));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn anonymizes_request_and_tracks_recovery() {
        take();
        record(
            "a-share/prices/snapshot?thscodes=PRIVATE",
            Some(Issue::curl(Some(28))),
        );
        record("a-share/prices/snapshot?thscodes=ALSO_PRIVATE", None);
        record("a-share/prices/snapshot?limit=1000&offset=0", None);
        let first = take();
        assert_eq!(first["quotes"]["failures"]["timeout"], 1);
        assert_eq!(first["breadth"]["success"], 1);
        assert_eq!(take(), json!({}));
        record("a-share/prices/snapshot?thscodes=PRIVATE", None);
        let result = summary(&[
            json!({"requests":3,"by_source":first}),
            json!({"requests":4}),
            json!({"requests":1,"by_source":take()}),
            json!({"requests":2,"by_source":first}),
            json!({"requests":1,"by_source":{"PRIVATE":{}}}),
        ]);
        assert!(!result.to_string().contains("PRIVATE"));
        assert_eq!(result["sources"]["quotes"]["attempts"], 3);
        assert_eq!(result["sources"]["quotes"]["success"], 2);
        assert_eq!(result["sources"]["quotes"]["recovered_cycles"], 1);
        assert_eq!(result["sources"]["quotes"]["last_failed"], false);
        assert_eq!(result["legacy_cycles"], 1);
        assert_eq!(result["invalid_cycles"], 2);
    }
    #[test]
    fn stable_classifications() {
        for (code, kind) in [
            (6, Issue::Dns),
            (7, Issue::Connect),
            (28, Issue::Timeout),
            (35, Issue::Tls),
            (56, Issue::Transport),
            (63, Issue::Size),
        ] {
            assert_eq!(Issue::curl(Some(code)), kind);
        }
    }
}
