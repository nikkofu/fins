//! A fixed, synthetic session. No service discovery, local state, config or CLI.
use super::*;
use chrono::Datelike;

pub(super) fn time() -> Time {
    "2026-06-12T15:10:00+08:00".parse().unwrap()
}

fn series(c: &Config, t: Time, quotes: &V) -> (V, V) {
    // Use the normal window estimator, keeping these samples out of the
    // production validation inputs, experiment archive and close files.
    let mut days: Vec<_> = (1..=140)
        .map(|i| t - Duration::days(i))
        .filter(|d| d.weekday().number_from_monday() <= 5)
        .take(90)
        .collect();
    days.reverse();
    let mut chart = json!({});
    let mut history = json!({});
    for (j, s) in c.symbols.iter().enumerate() {
        let prior = quotes["item"][j]["prev_price"].as_f64().unwrap();
        let path = |i: f64| {
            1. + 0.001 * i
                + 0.032 * (i * 0.36 + j as f64).sin()
                + 0.012 * (i * 1.23).sin()
                + 0.022 * (i * 0.12).cos()
        };
        let base = prior / path(days.len() as f64 - 1.);
        let mut candles = Vec::new();
        for (i, d) in days.iter().enumerate() {
            let k = i as f64;
            let close = base * path(k);
            let open = close - base * (0.011 * (k * 0.74 + j as f64).sin() + 0.003);
            let high = open.max(close) + base * (0.003 + 0.002 * (0.87 * k).sin());
            let low = open.min(close) - base * 0.005;
            let vol = 20000 + (i * 3079 + j * 1500) % 17000;
            candles.push(json!([d.timestamp_millis(), open, high, low, close, vol]));
            history["bars"][s][date(*d)] = json!([open, high, low, close, vol]);
        }
        chart[s] = json!(candles);
    }
    let names: Vec<_> = days.into_iter().map(date).collect();
    let dates: Vec<_> = names.iter().map(String::as_str).collect();
    let (train, holdout) = dates.split_at(dates.len() * 7 / 10);
    let eval = |period: &[&str]| crate::validation::window(c, &history, period, 0.0008);
    (
        chart,
        json!({"source":"demo","fee_bps":3,"slippage_bps":5,"train":eval(train),"holdout":eval(holdout)}),
    )
}

pub(super) fn ledger(t: Time) -> V {
    let started = t.timestamp() - 120;
    let market = json!({"call_id":"1","started":started,"at":started+3,"ms":3024,"ok":true,
        "provider":"codex","model":"demo","thinking":"low","answer":"合成演示","reserved_tokens":2000,"cost_units":null,
        "usage":{"input":640,"output":140,"cached":180,"total":780}});
    let sentiment = json!({"call_id":"2","started":started+3,"at":started+13,"ms":10000,"ok":false,
        "provider":"agy","model":"demo","thinking":"low","failure":"timeout","reserved_tokens":2000,"cost_units":null});
    json!({"calls":2,"known":1,"reserved":2000,"tokens":780,"cost":0,
        "cache":{"market":market,"sentiment":sentiment},
        "history":[{"role":"market","result":market},{"role":"sentiment","result":sentiment}]})
}

impl App {
    pub(super) fn install_demo(&mut self, t: Time) -> Result<()> {
        let c = Config {
            symbols: ["SIM.A", "SIM.B", "SIM.C"].map(str::to_owned).to_vec(),
            goal: "核验合成收盘样本和下一交易日观察条件".into(),
            min_gain: 0.5,
            max_gain: 4.0,
            min_breadth: 0.5,
            interval_seconds: 300,
            auto_review: false,
            retry_transient: false,
        };
        let mut raw = demo(&c, t);
        for (i, (price, gain)) in [(10.90, 2.0), (20.82, 0.8), (30.22, -1.2)]
            .into_iter()
            .enumerate()
        {
            let q = &mut raw["quotes"]["item"][i];
            let base = 10.0 * (i + 1) as f64;
            q["last_price"] = json!(price);
            q["low_price"] = json!(base);
            q["high_price"] = json!(base + 1.);
            q["price_change_ratio_pct"] = json!(gain);
            q["prev_price"] = json!(price / (1. + gain / 100.));
            q["open_price"] = json!(base + 0.45);
            q["turnover"] = json!(price * 10000.);
        }
        let (_, plan) = analyze(&c, &raw, t)?;
        let (bars, experiment) = series(&c, t, &raw["quotes"]);
        self.experiment = experiment;
        let ts = t.timestamp_millis();
        let mut data = json!({"quotes":raw["quotes"],"plan":plan,"bars":bars,"goal":c.goal,
            "captured":t.to_rfc3339(),"status":"演示 · 未接入真实服务","build":"demo",
            "breadth":{"up":120,"down":156,"flat":4,"total":284,"excluded":4,"timestamp":ts},
            "study":replay::study(&c,&bars,t),
            "hot":["示例甲","示例乙","示例丙"],"heatTime":ts,
            "news":[[ts-180000,"示例甲 · 模拟公告发布，等待核验原始文件"],
                    [ts-310000,"示例乙 · 热度上升，成交额与净流入分开观察"]],
            "flows":[{"kind":"模拟资金样本","source":"demo","asof":"2026-06-12","covered":2,"total":3,
                 "values":{"SIM.A":42000,"SIM.B":-8000,"SIM.C":null},
                 "coverage":{"net":4,"expected":12},
                 "levels":{"SIM.A":{"super_large":{"net":20000},"large":{"net":22000},"medium":{"net":-18000},"small":{"net":-24000}}}}]});
        for symbol in &c.symbols {
            data["dailySources"][symbol]["label"] = json!("合成日线");
        }
        let mut chief = chief::plan(&data, t, &V::Null);
        chief["approval"] = json!(false);
        chief["blocked"] = json!("演示事件不接受审批，不启动模型");
        let bill = ledger(t);
        let items=agents::evidence_for(&data,t).into_iter().map(|(name,note,ready)|{
            let last=&bill["cache"][name];
            if !last.is_null(){
                let mut row=json!({"name":name,"note":note,"provider":last["provider"],"last":last,
                    "model":"demo","thinking":"low","ttl":1800,"timeout":10,"reserve_tokens":last["reserved_tokens"]});
                row["status"]=json!(if last["ok"]==true{"演示完成"}else{"演示超时"});
                row["last"]["answer"]=json!(if last["ok"]==true{"自选与市场方向分化，样本较少。"}else{"超时，无有效结论。"});
                row
            }else{
                json!({"name":name,"note":note,"status":if ready{"演示完成"}else{"等待条件"},"provider":"rust"})
            }
        }).collect::<Vec<_>>();
        data["agents"] = json!({"chief":chief,"items":items,"captured":t.to_rfc3339(),
            "running":0,"limit":2,"calls":2,"budget":6,"tokenLimit":10000,"reserved":2000});
        self.data = data;
        self.account = json!({"cash_cents":9892000,
            "positions":{"SIM.A":{"day":date(t),"qty":100,"locked":100}},
            "fills":[{"side":"buy","price_cents":1080,"time":(t-Duration::hours(1)).to_rfc3339(),
                "symbol":"SIM.A","qty":100}]});
        self.coverage = vec!["演示窗口 · 仅展示读法，不计入真实长测".into()];
        self.health = json!({"samples":6,"failures":0,"requests":36,"min_rss_kib":7100,"max_rss_kib":7500,
            "first":(t-Duration::minutes(25)).to_rfc3339(),"last":t.to_rfc3339()});
        self.checked = t.format("%m-%d %H:%M").to_string();
        Ok(())
    }
    pub(super) fn demo_records(&mut self, t: Time) {
        if self.day == date(t) && !self.usage.is_null() {
            return;
        }
        self.history.clear();
        self.closing = V::Null;
        self.usage = V::Null;
        if self.day != date(t) {
            self.err = "演示只提供 20260612，按 t 返回".into();
            return;
        }
        self.usage = audit::terminal_snapshot(&self.day, &ledger(t)).expect("fixed sample ledger");
        self.closing =
            json!({"captured":self.data["captured"],"origin":"合成收盘","plan":self.data["plan"]});
        let mut chief = self.data["agents"]["chief"].clone();
        chief["type"] = json!("chief");
        self.history.push(chief);
        let mut plan = self.data["plan"].clone();
        plan["type"] = json!("采集");
        plan["at"] = self.data["captured"].clone();
        self.history.push(plan);
    }
}

#[test]
fn nine_synthetic_views_never_need_the_service() {
    let t = time();
    let mut app = App {
        demo_time: Some(t),
        window: 30,
        ..Default::default()
    };
    app.install_demo(t).unwrap();
    let mut tag = "untouched".to_owned();
    for i in 0..9 {
        app.jump(i);
        app.refresh(&mut tag);
        let p = app.page(100, 0);
        assert!(!p.head.is_empty() && !p.detail.is_empty(), "page {}", i + 1);
    }
    assert_eq!(tag, "untouched");
    assert!(!app.connected);
    assert_eq!(app.usage["integrity"]["state"], "matched");
    assert_eq!(app.data["agents"]["items"].as_array().unwrap().len(), 11);
    assert_eq!(rows(&app.data["plan"]["plans"]).len(), 2);
    assert!(app.experiment["holdout"]["matched"].as_u64().unwrap() > 0);
}
