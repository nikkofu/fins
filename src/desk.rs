use super::*;
pub fn history(c: &Config) -> Result<()> {
    let t = now();
    let key = api_key(t)?;
    let end = t.timestamp_millis();
    let start = (t - Duration::days(400)).timestamp_millis();
    let mut data = json!({});
    for (i, s) in c.symbols.iter().enumerate() {
        if i > 0 {
            pause(2)
        }
        let d = fetch(
            &format!(
                "a-share/prices/historical?thscode={s}&interval=1d&start={start}&end={end}&adjust=none"
            ),
            &key,
        )?;
        let bars = compact(&d);
        println!("{s}  {} 根日线", bars.len());
        if bars.is_empty() {
            return Err("日线为空，保留原缓存".into());
        }
        data[s] = json!(bars);
    }
    save("state/history.json", &data.to_string())
}
pub fn compact(d: &V) -> Vec<[f64; 6]> {
    let mut bars: Vec<_> = rows(&d["item"])
        .iter()
        .filter_map(|x| {
            let b = [
                x["date_ms"].as_i64()? as f64,
                x["open_price"].as_f64()?,
                x["high_price"].as_f64()?,
                x["low_price"].as_f64()?,
                x["close_price"].as_f64()?,
                x["volume"].as_f64()?,
            ];
            let [t, o, h, l, c, v] = b;
            (t > 0. && t < 1e14 && l > 0. && l <= o.min(c) && h >= o.max(c) && v >= 0.).then_some(b)
        })
        .collect();
    bars.sort_by(|a, b| a[0].total_cmp(&b[0]));
    bars.dedup_by(|a, b| a[0] == b[0]);
    bars
}
fn escape(data: &V) -> String {
    data.to_string().replace('<', "\\u003c")
}
pub fn payload() -> Result<V> {
    let path = fs::read_dir("state")?
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|s| {
            s.len() == 13 && s.ends_with(".json") && s.bytes().take(8).all(|b| b.is_ascii_digit())
        })
        .max()
        .ok_or("请先运行 ./start.sh once")?;
    let d: V = serde_json::from_str(&fs::read_to_string(format!("state/{path}"))?)?;
    let bars: V = serde_json::from_str(
        &fs::read_to_string("state/history.json").unwrap_or_else(|_| "{}".into()),
    )?;
    let inputs = &d["inputs"];
    let news: Vec<_> = rows(&inputs["news"]["items"])
        .iter()
        .take(8)
        .map(|x| json!([x["create_time_ms"], clean(&x["title"])]))
        .collect();
    let hot: Vec<_> = rows(&inputs["hot"]["item"])
        .iter()
        .take(8)
        .map(|x| clean(&x["name"]))
        .collect();
    let mut payload =
        json!({"bars":bars,"quotes":inputs["quotes"],"plan":d["plan"],"news":news,"hot":hot});
    payload["captured"] = d["captured"].clone();
    if let Some(day) = d["plan"]["day"]
        .as_str()
        .filter(|v| v.len() == 8 && v.bytes().all(|b| b.is_ascii_digit()))
        && let Ok(raw) = fs::read_to_string(format!("state/{day}-tracking.json"))
        && let Ok(track) = serde_json::from_str::<V>(&raw)
    {
        payload["tracking"] = track["plans"].clone();
    }

    payload["heatTime"] = inputs["hot"]["timestamp"].clone();
    Ok(payload)
}
pub fn render() -> Result<()> {
    let payload = payload()?;
    save(
        "state/desk.html",
        &include_str!("../web/desk.html").replacen("/*DATA*/", &escape(&payload), 1),
    )?;
    println!("已生成本地快照 state/desk.html");
    Ok(())
}
#[test]
fn safe_embed() {
    assert!(!escape(&json!("</script>")).contains('<'))
}

#[test]
fn bars_reject_invalid_ranges_and_sort_unique_dates() {
    let row = |t, h| json!({"date_ms":t,"open_price":5,"high_price":h,"low_price":4,"close_price":6,"volume":1});
    let bars = compact(&json!({"item":[row(3,7),row(1,6),row(1,6),row(2,5)]}));
    assert_eq!(bars.iter().map(|b| b[0]).collect::<Vec<_>>(), vec![1., 3.]);
}

fn last_date(series: &V) -> Option<Time> {
    let ms = rows(series).last()?[0].as_f64()?;
    stamp(&json!(ms as i64))
}

// Route entire unadjusted series, never splice prices from different providers.
pub fn supplement(data: &mut V, c: &Config) {
    let extra: V = fs::read_to_string("state/supplement-daily.json")
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    for s in &c.symbols {
        let alt = &extra["data"][s];
        let primary = &data["bars"][s];
        let mut source = if last_date(primary).is_some() {
            "扶摇"
        } else {
            "日线缺失"
        }
        .to_string();
        let now = now();
        let verified = data["plan"]["confirmed"] == true
            && data["plan"]["day"] == date(now)
            && extra["checked"]
                .as_str()
                .and_then(|x| x.parse::<Time>().ok())
                .is_some_and(|x| {
                    let local = x.with_timezone(now.offset());
                    date(local) == date(now) && local.hour() >= 15 && local <= now
                });
        if use_backup(primary, alt, now, verified) {
            data["bars"][s] = alt["bars"].clone();
            source = format!(
                "{} · 备用日线",
                if alt["source"] == "tencent" {
                    "腾讯"
                } else {
                    "BaoStock"
                }
            );
        }
        data["dailySources"][s] =
            json!({"label":source,"overlap":alt["overlap"],"checked":extra["checked"]});
    }
}
fn use_backup(primary: &V, alt: &V, t: Time, verified: bool) -> bool {
    let Some(end) = last_date(&alt["bars"]) else {
        return false;
    };
    if !matches!(alt["source"].as_str(), Some("tencent" | "baostock"))
        || alt["mismatches"] != 0
        || end.date_naive() > t.date_naive()
        || (end.date_naive() == t.date_naive() && (!verified || t.hour() < 15))
        || end < t - Duration::days(11)
        || last_date(primary).is_some_and(|d| d >= end)
    {
        return false;
    }
    let mut previous = 0.;
    for row in rows(&alt["bars"]) {
        let Ok([ts, o, h, l, p, v]) = serde_json::from_value::<[f64; 6]>(row.clone()) else {
            return false;
        };
        if ts <= previous || l <= 0. || o.min(p) < l || o.max(p) > h || v <= 0. {
            return false;
        }
        previous = ts;
    }
    true
}
#[test]
fn routes() {
    let t: Time = "2026-12-25T10:00:00+08:00".parse().unwrap();
    let mut alt = json!({"source":"tencent","mismatches":0,"bars":[[(t-Duration::days(1)).timestamp_millis(),1,3,1,2,10]]});
    assert!(use_backup(&V::Null, &alt, t, false));
    assert!(!use_backup(&alt["bars"], &alt, t, false));
    assert!(!use_backup(&V::Null, &alt, t + Duration::days(12), false));
    alt["mismatches"] = json!(1);
    assert!(!use_backup(&V::Null, &alt, t, false));
}

#[test]
fn backup_requires_evidence_for_current_date() {
    let t: Time = "2026-12-25T15:05:00+08:00".parse().unwrap();
    let mut alt =
        json!({"source":"tencent","mismatches":0,"bars":[[t.timestamp_millis(),1,3,1,2,10]]});
    assert!(use_backup(&V::Null, &alt, t, true));
    assert!(!use_backup(&V::Null, &alt, t, false));
    assert!(!use_backup(&V::Null, &alt, t - Duration::minutes(10), true));
    alt["bars"][0][0] = json!((t + Duration::days(1)).timestamp_millis());
    assert!(!use_backup(&V::Null, &alt, t, true));
}
