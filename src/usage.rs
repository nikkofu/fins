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
                if v["status"] != "SUCCESS" {
                    return Err("AGY 未成功完成".into());
                }
                answer = clean_text(&v["response"]);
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
            "opencode" if v["type"] == "text" => {
                answer.push_str(&clean_text(&p["text"]));
                continue;
            }
            "opencode" if v["type"] == "step_finish" => {
                let total = ["input", "output", "reasoning"]
                    .iter()
                    .map(|k| tokens[*k].as_u64().unwrap_or(0))
                    .sum::<u64>()
                    + tokens["cache"]["read"].as_u64().unwrap_or(0)
                    + tokens["cache"]["write"].as_u64().unwrap_or(0);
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
            totals[0] += i;
            totals[1] += o;
            totals[2] += cache.as_u64().unwrap_or(0);
            totals[3] += total.unwrap_or(i + o);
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
