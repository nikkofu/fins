use super::*;

pub fn parse(provider: &str, raw: &str) -> Result<(String, V)> {
    let mut answer = String::new();
    let mut totals = [0_u64; 4];
    let mut known = false;
    let mut complete = true;
    let mut cache_known = true;
    let events: Vec<V> = if provider == "agy" {
        vec![serde_json::from_str(raw)?]
    } else {
        raw.lines()
            .map(serde_json::from_str)
            .collect::<std::result::Result<_, _>>()?
    };
    for v in events {
        let u = &v["usage"];
        let p = &v["part"];
        let tokens = &p["tokens"];
        let (input, output, cache, total) = match provider {
            "agy" => {
                if v["status"] == "SUCCESS" {
                    answer = clean_text(&v["response"])
                }
                // AGY reports its own total. Input and output are insufficient
                // to infer it when the final receipt is missing or malformed.
                complete &= u["total_tokens"].is_u64();
                (
                    &u["input_tokens"],
                    &u["output_tokens"],
                    &u["cache_read_tokens"],
                    u["total_tokens"].as_u64(),
                )
            }
            "codex" if v["type"] == "turn.completed" => (
                &u["input_tokens"],
                &u["output_tokens"],
                &u["cached_input_tokens"],
                None,
            ),
            "opencode" if v["type"] == "response_delta" => {
                answer.push_str(p["text"].as_str().unwrap_or_default());
                continue;
            }
            "opencode" if v["type"] == "text" => {
                answer.push_str(&clean_text(&p["text"]));
                continue;
            }
            "opencode" if v["type"] == "step_finish" => {
                // Absent optional counters and explicitly invalid counters
                // have different meanings. A single bad step taints the sum.
                complete &= tokens.get("reasoning").is_none_or(V::is_u64)
                    && tokens.get("cache").is_none_or(|cache| {
                        cache.is_object()
                            && ["read", "write"]
                                .into_iter()
                                .all(|k| cache.get(k).is_none_or(V::is_u64))
                    });
                let total = ["input", "output", "reasoning"]
                    .iter()
                    .map(|k| tokens[*k].as_u64().unwrap_or(0))
                    .chain(
                        ["read", "write"]
                            .iter()
                            .map(|k| tokens["cache"][*k].as_u64().unwrap_or(0)),
                    )
                    .try_fold(0u64, u64::checked_add)
                    .ok_or("用量溢出")?;
                (
                    &tokens["input"],
                    &tokens["output"],
                    &tokens["cache"]["read"],
                    Some(total),
                )
            }
            _ => continue,
        };
        if let (Some(i), Some(o)) = (input.as_u64(), output.as_u64()) {
            known = true;
            cache_known &= cache.is_u64();
            let minimum = i.checked_add(o).ok_or("用量溢出")?;
            if total.is_some_and(|n| n < minimum) {
                complete = false
            }
            for (sum, n) in
                totals
                    .iter_mut()
                    .zip([i, o, cache.as_u64().unwrap_or(0), total.unwrap_or(minimum)])
            {
                *sum = sum.checked_add(n).ok_or("用量溢出")?
            }
        } else {
            complete = false;
        }
    }
    Ok((
        answer,
        if known && complete {
            json!({"input":totals[0],"output":totals[1],"cached":cache_known.then_some(totals[2]),"total":totals[3]})
        } else {
            V::Null
        },
    ))
}
fn clean_text(v: &V) -> String {
    v.as_str().unwrap_or("").trim().chars().take(650).collect()
}
#[test]
fn receipts() {
    let (_,u)=parse("codex",r#"{"type":"turn.completed","usage":{"input_tokens":20,"output_tokens":3,"cached_input_tokens":10}}"#).unwrap();
    assert_eq!(u["total"], 23);
    let (a, u) = parse("agy", r#"{"status":"SUCCESS","response":"OK"}"#).unwrap();
    assert_eq!(a, "OK");
    assert!(u.is_null());
    let (_,u)=parse("opencode",r#"{"type":"step_finish","part":{"tokens":{"input":3,"output":1,"reasoning":2,"cache":{"read":4}}}}"#).unwrap();
    assert_eq!(u["total"], 10);
}

#[test]
fn incomplete_receipt() {
    let (_, u) = parse(
        "codex",
        r#"{"type":"turn.completed","usage":{"input_tokens":10,"output_tokens":1}}"#,
    )
    .unwrap();
    assert!(u["cached"].is_null());
    let (_, u) = parse(
        "opencode",
        r#"{"type":"step_finish","part":{"tokens":{"input":1,"output":2}}}
{"type":"step_finish","part":{}}"#,
    )
    .unwrap();
    assert!(u.is_null());
}

#[test]
fn inconsistent_and_extreme_usage() {
    let (_, u) = parse(
        "agy",
        r#"{"status":"SUCCESS","usage":{"input_tokens":15,"output_tokens":3,"total_tokens":1}}"#,
    )
    .unwrap();
    assert!(u.is_null());
    assert!(parse("codex",r#"{"type":"turn.completed","usage":{"input_tokens":18446744073709551615,"output_tokens":1}}"#).is_err());
}

#[test]
fn invalid_billable_fields_do_not_settle_reservations() {
    for broken in [V::Null, json!("unknown"), json!(-1), json!(1.5)] {
        let usage = json!({"input_tokens":10,"output_tokens":1,"total_tokens":broken});
        let raw = json!({"status":"SUCCESS","response":"ok","usage":usage});
        let (text, receipt) = parse("agy", &raw.to_string()).unwrap();
        assert_eq!(text, "ok");
        assert!(
            receipt.is_null(),
            "invalid AGY total was silently estimated"
        );
        for path in ["/reasoning", "/cache", "/cache/read", "/cache/write"] {
            let mut tokens =
                json!({"input":2,"output":1,"reasoning":2,"cache":{"read":1,"write":2}});
            *tokens.pointer_mut(path).unwrap() = broken.clone();
            let valid = json!({"type":"step_finish","part":{"tokens":{"input":12,"output":2}}});
            let step = json!({"type":"step_finish","part":{"tokens":tokens}});
            let (_, receipt) = parse("opencode", &format!("{valid}\n{step}")).unwrap();
            assert!(
                receipt.is_null(),
                "invalid OpenCode {path} was treated as zero"
            );
        }
    }
    let (_, missing) = parse(
        "agy",
        r#"{"status":"SUCCESS","usage":{"input_tokens":5,"output_tokens":1}}"#,
    )
    .unwrap();
    assert!(missing.is_null());
    let (_, zero) = parse(
        "agy",
        r#"{"status":"FAILED","usage":{"input_tokens":0,"output_tokens":0,"total_tokens":0}}"#,
    )
    .unwrap();
    assert_eq!(zero["total"], 0);
}
