use super::*;

pub(super) fn name(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|c| c.is_alphanumeric() || " -*（）()ＡＢ".contains(*c))
        .take(16)
        .collect()
}
fn side(parts: &[&str], start: usize, bid: bool) -> V {
    let mut last = None;
    let mut depth = vec![];
    for level in 0..5 {
        let i = start + 2 * level;
        let Some(p) = parts
            .get(i)
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|x| x.is_finite() && *x > 0.)
        else {
            break;
        };
        let Some(lots) = parts
            .get(i + 1)
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|x| *x > 0)
        else {
            break;
        };
        if last.is_some_and(|v| if bid { p >= v } else { p <= v }) {
            break;
        }
        depth.push(json!([p, lots]));
        last = Some(p);
    }
    V::Array(depth)
}
pub(super) fn extend(row: &mut V, parts: &[&str]) {
    row["name"] = json!(name(parts[1]));
    for (key, index) in [
        ("turnover_pct", 38),
        ("pe_ttm", 39),
        ("amplitude_pct", 43),
        ("float_cap_yi", 44),
        ("total_cap_yi", 45),
        ("pb", 46),
        ("limit_up", 47),
        ("limit_down", 48),
        ("volume_ratio", 49),
        ("pe_static", 52),
    ] {
        if let Some(n) = parts
            .get(index)
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|x| {
                x.is_finite()
                    && (*x > 0.
                        || matches!(index, 38 | 43 | 49) && *x == 0.
                        || matches!(index, 39 | 46 | 52) && *x < 0.)
            })
        {
            row[key] = json!(n)
        }
    }
    if let (Some(a), Some(b)) = (row["float_cap_yi"].as_f64(), row["total_cap_yi"].as_f64())
        && a > b
    {
        row["float_cap_yi"] = V::Null;
        row["total_cap_yi"] = V::Null;
    }
    if let Some(wan) = parts
        .get(37)
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v > 0.)
    {
        let precise = parts
            .get(35)
            .and_then(|s| s.split('/').nth(2))
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| *v > 0. && (v / 10000. - wan).abs() <= 1.);
        row["turnover"] = json!(precise.unwrap_or(wan * 10000.));
    }
    let bids = side(parts, 9, true);
    let asks = side(parts, 19, false);
    if let (Some(b), Some(a)) = (bids[0][0].as_f64(), asks[0][0].as_f64())
        && b >= a
    {
        return;
    }
    if !rows(&bids).is_empty() || !rows(&asks).is_empty() {
        row["bids"] = bids;
        row["asks"] = asks;
    }
}
pub(super) fn east(code: &str, data: &V) -> Option<V> {
    if !valid_symbol(code) || data["f57"].as_str()? != &code[..6] {
        return None;
    }
    let p = data["f43"].as_f64()?;
    let prev = data["f60"].as_f64()?;
    let pct = data["f170"].as_f64()?;
    if prev <= 0. || ((p / prev - 1.) * 100. - pct).abs() > 0.06 {
        return None;
    }
    let mut q = json!({"thscode":code,"name":name(data["f58"].as_str().unwrap_or_default()),"last_price":p,"prev_price":prev,"price_change_ratio_pct":pct,
        "high_price":data["f44"].as_f64()?,"low_price":data["f45"].as_f64()?,"open_price":data["f46"].as_f64()?,
        "volume":data["f47"].as_u64()?.checked_mul(100)?,"asof":data["f86"].as_i64()?.checked_mul(1000)?,"fast_source":"东财"});
    let (_, _, h, l, _) = screen::valid_bar(&q)?;
    if !(l..=h).contains(&q["open_price"].as_f64()?) {
        return None;
    }
    for (key, f) in [
        ("turnover", "f48"),
        ("volume_ratio", "f50"),
        ("limit_up", "f51"),
        ("limit_down", "f52"),
        ("total_cap_yi", "f116"),
        ("float_cap_yi", "f117"),
        ("pe_static", "f162"),
        ("pb", "f167"),
        ("turnover_pct", "f168"),
        ("amplitude_pct", "f171"),
    ] {
        if let Some(v) = data[f]
            .as_f64()
            .filter(|v| *v >= 0. || matches!(f, "f162" | "f167"))
        {
            q[key] = json!(if f == "f116" || f == "f117" {
                v / 1e8
            } else {
                v
            });
        }
    }
    Some(q)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_invented_depth_or_market_cap() {
        let mut f = vec![""; 53];
        f[1] = "示例银行";
        f[9] = "10.02";
        f[10] = "100";
        f[11] = "10.01";
        f[12] = "23";
        f[19] = "10.03";
        f[20] = "32";
        f[44] = "100";
        f[45] = "180";
        f[37] = "123";
        f[35] = "10.02/1/1230123";
        let mut q = json!({});
        extend(&mut q, &f);
        assert_eq!(q["turnover"], 1230123.);
        assert_eq!(q["bids"][1][1], 23);
        assert_eq!(q["asks"][0][0], 10.03);
        assert_eq!(q["total_cap_yi"], 180.);
        assert_eq!(q["float_cap_yi"], 100.);
        f[19] = "10.01";
        f[44] = "200";
        let mut q = json!({});
        extend(&mut q, &f);
        assert!(q["bids"].is_null() && q["total_cap_yi"].is_null());
    }
    #[test]
    fn east_requires_real_time_and_identity() {
        let mut d = json!({"f57":"600000","f43":10,"f46":10,"f45":9,"f44":11,"f60":10,"f47":333,"f170":0,"f116":1200000000});
        assert!(east("600000.SH", &d).is_none());
        d["f86"] = json!(1798598553);
        assert!(east("600001.SH", &d).is_none());
        let q = east("600000.SH", &d).unwrap();
        assert_eq!(q["asof"], 1798598553000_i64);
        assert_eq!(q["volume"], 33300);
        assert_eq!(q["total_cap_yi"], 12.);
    }
}
