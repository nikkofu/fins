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
        outln!("{s}  {} 根日线", bars.len());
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
    let mut payload = json!({"quotes":inputs["quotes"],"plan":d["plan"],"news":news,"hot":hot});
    payload["bars"] = bars;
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
    outln!("已生成本地快照 state/desk.html");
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

// Route entire unadjusted series. A backup must agree with the current
// primary history, even when the latter changed after the original check.
fn local_json(path: &str) -> V {
    provider::read_limited(std::path::Path::new(path), 4_194_304)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

// A degraded later refresh may replace the live plan. Only a self-contained
// same-day receipt can still authorize a same-day supplemental series.
fn verified_close(receipt: &V, c: &Config, t: Time) -> bool {
    let day = date(t);
    let Some(at) = receipt["captured"]
        .as_str()
        .and_then(|x| x.parse::<Time>().ok())
        .map(|v| v.with_timezone(t.offset()))
    else {
        return false;
    };
    if at > t || at.hour() < 15 || date(at) != day {
        return false;
    }
    let inputs = if receipt["inputs"].is_object() {
        &receipt["inputs"]
    } else {
        receipt
    };
    let calendar = &inputs["calendar"];
    let dates = if calendar.is_array() {
        rows(calendar)
    } else {
        rows(&calendar["item"])
    };
    let next = dates
        .iter()
        .filter_map(|x| x["date"].as_str())
        .filter(|x| *x > day.as_str())
        .min();
    if dates.iter().any(|x| {
        x["date"]
            .as_str()
            .is_none_or(|d| d.len() != 8 || chrono::NaiveDate::parse_from_str(d, "%Y%m%d").is_err())
    }) || !dates.iter().any(|x| x["date"] == day)
        || next.is_none()
        || receipt["plan"]["next"] != json!(next)
        || receipt["plan"]["day"] != day
        || receipt["plan"]["confirmed"] != true
        || receipt["plan"]["open"] != true
    {
        return false;
    }
    let q = &inputs["quotes"];
    let items = rows(&q["item"]);
    items.len() == c.symbols.len()
        && items.iter().filter_map(|x| x["asof"].as_i64()).min() == q["timestamp"].as_i64()
        && c.symbols.iter().all(|s| {
            items.iter().any(|row| {
                row["thscode"] == *s
                    && screen::valid_bar(row).is_some()
                    && stamp(&row["asof"]).is_some_and(|x| {
                        date(x) == day && x.hour() >= 15 && x <= at + Duration::seconds(10)
                    })
            })
        })
}

pub fn supplement(data: &mut V, c: &Config) {
    let extra = local_json("state/supplement-daily.json");
    let attempts = local_json("state/supplement-daily-status.json");
    let t = now();
    let confirmed = t.hour() >= 15
        && data["plan"]["day"] == date(t)
        && extra["data"].is_object()
        && (verified_close(&local_json(&format!("state/{}-close.json", date(t))), c, t)
            || verified_close(&local_json(&format!("state/{}.json", date(t))), c, t));
    for s in &c.symbols {
        let alt = &extra["data"][s];
        let checked = alt.get("checked").unwrap_or(&extra["checked"]);
        let current = checked
            .as_str()
            .and_then(|x| x.parse::<Time>().ok())
            .map(|x| x.with_timezone(t.offset()));
        let primary = &data["bars"][s];
        let candidate = match alt["source"].as_str() {
            Some("tencent") => Some("腾讯"),
            Some("baostock") => Some("BaoStock"),
            _ => None,
        };
        let Route {
            routed,
            overlap,
            reason,
            backup_day,
            matched_day,
        } = route(primary, alt, t, confirmed, current);
        let label = if routed {
            data["bars"][s] = alt["bars"].clone();
            format!("{} · 备用日线", candidate.unwrap_or("未知"))
        } else if last_date(primary).is_some() {
            "扶摇".into()
        } else {
            "日线缺失".into()
        };
        let attempt = &attempts[s];
        let target = attempt["target"]
            .as_str()
            .and_then(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok())
            .filter(|d| *d <= t.date_naive());
        let refresh = if matches!((backup_day, target), (Some(day), Some(goal)) if day < goal) {
            Some("备用仍缺已确认的收盘日")
        } else if attempt["retained"] == true {
            Some("刷新未改善，保留原序列")
        } else if candidate == Some("BaoStock")
            && rows(&attempt["issues"])
                .iter()
                .any(|e| e == "missing_close_day")
        {
            Some("腾讯更新较晚，已选 BaoStock")
        } else if !rows(&attempt["issues"]).is_empty() {
            Some(if candidate.is_some() {
                "部分来源异常"
            } else {
                "备用日线不可用"
            })
        } else {
            None
        };
        data["dailySources"][s] = json!({"label":label,"provider":candidate,"routed":routed,
            "overlap":overlap,"reason":reason,"checked":current.map(|t|t.to_rfc3339()),
            "backup_day":backup_day.map(|x|x.to_string()), "matched_day":matched_day.map(|x|x.to_string()),
            "attempt":attempt["checked"],"refresh":refresh});
    }
}

type Series = std::collections::BTreeMap<chrono::NaiveDate, [f64; 4]>;
fn index(series: &V, backup: bool) -> Option<Series> {
    let mut out = Series::new();
    for row in rows(series) {
        let [ts, o, h, l, c, v] = serde_json::from_value::<[f64; 6]>(row.clone()).ok()?;
        let day = stamp(&json!(ts as i64))?.date_naive();
        if !(1.0..1e14).contains(&ts)
            || ts.fract() != 0.
            || l <= 0.
            || o.min(c) < l
            || o.max(c) > h
            || v < 0.
            || (backup && v == 0.)
            || out.last_key_value().is_some_and(|(d, _)| *d >= day)
        {
            return None;
        }
        out.insert(day, [o, h, l, c]);
    }
    Some(out)
}

#[derive(Debug)]
struct Route {
    routed: bool,
    overlap: usize,
    reason: &'static str,
    backup_day: Option<chrono::NaiveDate>,
    matched_day: Option<chrono::NaiveDate>,
}

fn route(primary: &V, alt: &V, t: Time, confirmed: bool, checked: Option<Time>) -> Route {
    let reject = |reason| Route {
        routed: false,
        overlap: 0,
        reason,
        backup_day: None,
        matched_day: None,
    };
    let Some(end) = last_date(&alt["bars"]).map(|x| x.date_naive()) else {
        return reject("无备用日线");
    };
    if !matches!(alt["source"].as_str(), Some("tencent" | "baostock")) || alt["mismatches"] != 0 {
        return reject("来源或价格核验异常");
    }
    let Some(at) = checked.filter(|v| *v <= t && end <= v.date_naive()) else {
        return reject("备用核验时间无效");
    };
    if (t.date_naive() - end).num_days() > 10 {
        return reject("备用日线已过期");
    }
    if (end == t.date_naive() && (!confirmed || t.hour() < 15))
        || (end == at.date_naive() && at.hour() < 15)
    {
        return reject("收盘证据未确认");
    }
    let (Some(reference), Some(candidate)) = (index(primary, false), index(&alt["bars"], true))
    else {
        return reject("日期或日线字段异常");
    };
    let mut overlap = 0;
    let mut matched_day = None;
    for (day, bar) in &candidate {
        if let Some(original) = reference.get(day) {
            if bar
                .iter()
                .zip(original)
                .any(|(a, b)| (a - b).abs() > 0.010001)
            {
                return reject("开高低收与主源冲突");
            }
            overlap += 1;
            matched_day = Some(*day);
        }
    }
    let routed = reference.last_key_value().is_none_or(|(d, _)| *d < end);
    let reason = if !routed {
        "主源日期未落后"
    } else if reference.is_empty() {
        "主源日线缺失"
    } else {
        "主源日期落后"
    };
    Route {
        routed,
        overlap,
        reason,
        backup_day: Some(end),
        matched_day,
    }
}

#[cfg(test)]
mod routing {
    use super::*;
    #[test]
    fn later_failure_does_not_combine_unrelated_close_fragments() {
        let t: Time = "2026-12-25T15:30:00+08:00".parse().unwrap();
        let c: Config = toml::from_str(include_str!("../fins.example.toml")).unwrap();
        let input = demo(&c, t);
        let plan = analyze(&c, &input, t).unwrap().1;
        let latest = json!({"captured":t.to_rfc3339(),"plan":plan,"inputs":input});
        let archive = json!({"captured":t.to_rfc3339(),"plan":plan,"calendar":input["calendar"]["item"],"quotes":input["quotes"]});
        assert!(verified_close(&latest, &c, t));
        assert!(verified_close(&archive, &c, t));
        assert!(!verified_close(&archive, &c, t - Duration::seconds(1)));
        assert!(!verified_close(&archive, &c, t + Duration::days(1)));
        for (pointer, value) in [
            ("/plan/next", json!("20261229")),
            ("/calendar", V::Null),
            ("/quotes/timestamp", V::Null),
            ("/quotes/item/1/asof", json!(0)),
            ("/quotes/item/1/volume", json!(0)),
            ("/quotes/item/1/thscode", json!(c.symbols[0])),
        ] {
            let mut changed = archive.clone();
            *changed.pointer_mut(pointer).unwrap() = value;
            assert!(!verified_close(&changed, &c, t), "{pointer}");
        }
    }

    #[test]
    fn routes() {
        let t: Time = "2026-12-25T10:00:00+08:00".parse().unwrap();
        let mut alt = json!({"source":"tencent","mismatches":0,"bars":[[(t-Duration::days(1)).timestamp_millis(),1,3,1,2,10]]});
        assert!(route(&V::Null, &alt, t, false, Some(t)).routed);
        let result = route(&alt["bars"], &alt, t, false, Some(t));
        assert_eq!(
            (result.routed, result.overlap, result.reason),
            (false, 1, "主源日期未落后")
        );
        assert_eq!(result.matched_day, result.backup_day);
        assert!(result.backup_day.is_some());
        assert!(!route(&V::Null, &alt, t + Duration::days(10), false, Some(t)).routed);
        alt["mismatches"] = json!(1);
        assert!(!route(&V::Null, &alt, t, false, Some(t)).routed);
    }

    #[test]
    fn backup_requires_evidence_for_current_date() {
        let t: Time = "2026-12-25T15:05:00+08:00".parse().unwrap();
        let mut alt =
            json!({"source":"tencent","mismatches":0,"bars":[[t.timestamp_millis(),1,3,1,2,10]]});
        assert!(route(&V::Null, &alt, t, true, Some(t)).routed);
        assert!(!route(&V::Null, &alt, t, false, Some(t)).routed);
        assert!(!route(&V::Null, &alt, t, true, None).routed);
        for offset in [-10, 10] {
            assert!(!route(&V::Null, &alt, t, true, Some(t + Duration::minutes(offset))).routed);
        }
        alt["bars"][0][0] = json!((t + Duration::days(1)).timestamp_millis());
        assert!(!route(&V::Null, &alt, t, true, Some(t)).routed);
    }

    #[test]
    fn rechecks_ohlc_by_shanghai_day_against_current_primary() {
        let t: Time = "2026-12-25T15:05:00+08:00".parse().unwrap();
        let a = (t - Duration::days(1)).timestamp_millis();
        let mut alt = json!({"source":"baostock","mismatches":0,"bars":[[a,2,4,1,3,10],[t.timestamp_millis(),2,4,1,3,11]]});
        let p = json!([[a - 3600000, 2, 4, 1, 3.01, 22]]);
        let result = route(&p, &alt, t, true, Some(t));
        assert_eq!(
            (result.routed, result.overlap, result.reason),
            (true, 1, "主源日期落后")
        );
        assert_eq!(result.backup_day, Some(t.date_naive()));
        assert_eq!(
            result.matched_day,
            Some((t - Duration::days(1)).date_naive())
        );
        assert!(
            route(&V::Null, &alt, t, true, Some(t))
                .matched_day
                .is_none()
        );
        for i in 1..=4 {
            let mut changed = p.clone();
            changed[0][i] = json!(p[0][i].as_f64().unwrap() + 0.1);
            let rejected = route(&changed, &alt, t, true, Some(t));
            assert_eq!(rejected.reason, "开高低收与主源冲突");
            assert!(rejected.matched_day.is_none() && rejected.backup_day.is_none());
        }
        alt["bars"][1][0] = json!(a + 1000);
        assert_eq!(
            route(&p, &alt, t, true, Some(t)).reason,
            "日期或日线字段异常"
        );
    }
}
