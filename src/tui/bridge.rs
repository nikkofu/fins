//! Temporary quote rows for configured symbols not yet in the collector's batch.
//! Keep the published quote block intact for workspace and ETag verification.
use super::*;
use records::requests::Issue;
use std::{collections::BTreeMap, sync::mpsc};

#[derive(Default)]
pub(super) struct Bridge {
    original: Option<V>,
    cache: BTreeMap<String, (V, Instant)>,
    pending: Option<(String, mpsc::Receiver<V>)>,
    next: Option<Instant>,
    pub dirty: bool,
}
impl Bridge {
    pub fn retry(&mut self, sym: &str) {
        self.cache.remove(sym);
        self.dirty = true;
    }
    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }
    pub fn restore(&mut self, data: &mut V) {
        if let Some(q) = self.original.take() {
            data["quotes"] = q;
        }
    }
    fn overlay(&mut self, data: &mut V, pool: &[String]) {
        self.restore(data);
        let published = rows(&data["quotes"]["item"]);
        let usable = |q: &V| {
            q["last_price"].as_f64().is_some_and(|p| p > 0.)
                || data["plan"]["quote_state"] == "awaiting_open"
        };
        let missing = |s: &str| !published.iter().any(|q| q["thscode"] == s && usable(q));
        self.cache.retain(|s, _| pool.contains(s) && missing(s));
        if published.iter().all(usable)
            && pool
                .iter()
                .map(String::as_str)
                .eq(published.iter().filter_map(|q| q["thscode"].as_str()))
        {
            return;
        }
        let items = pool
            .iter()
            .map(|s| {
                published
                    .iter()
                    .find(|q| q["thscode"] == *s && usable(q))
                    .cloned()
                    .or_else(|| self.cache.get(s).map(|(q, _)| q.clone()))
                    .unwrap_or_else(|| json!({"thscode":s,"bridge":"待取价"}))
            })
            .collect::<Vec<_>>();
        if !data.is_object() {
            *data = json!({});
        }
        self.original = Some(data["quotes"].clone());
        if !data["quotes"].is_object() {
            data["quotes"] = json!({});
        }
        data["quotes"]["item"] = V::Array(items);
    }
    pub fn sync(&mut self, data: &mut V) {
        self.dirty = false;
        if let Ok(c) = config() {
            self.overlay(data, &c.symbols);
        }
    }
    pub fn poll(&mut self, data: &mut V, paused: bool, rich: bool) {
        if self.dirty {
            self.sync(data);
        }
        if paused {
            return;
        }
        if let Some((sym, rx)) = &self.pending {
            let row = match rx.try_recv() {
                Ok(q) => q,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => json!({"thscode":sym,"bridge":"补取失败"}),
            };
            let delay = if row["last_price"].is_number() && !session::trading(now()) {
                900
            } else {
                60
            };
            let row = if let Some((old, _)) = self.cache.get(sym)
                && old["asof"].as_i64() > row["asof"].as_i64()
            {
                old.clone()
            } else {
                row
            };
            self.cache
                .insert(sym.clone(), (row, Instant::now() + Wait::from_secs(delay)));
            self.pending = None;
            self.sync(data);
        }
        if self.original.is_none() || self.next.is_some_and(|t| Instant::now() < t) {
            return;
        }
        let Some(sym) = rows(&data["quotes"]["item"])
            .iter()
            .filter(|q| q["bridge"].is_string())
            .filter_map(|q| q["thscode"].as_str())
            .find(|s| {
                self.cache
                    .get(*s)
                    .is_none_or(|(_, due)| *due <= Instant::now())
            })
            .map(str::to_owned)
        else {
            return;
        };
        let (tx, rx) = mpsc::sync_channel(1);
        self.pending = Some((sym.clone(), rx));
        self.next = Some(Instant::now() + Wait::from_secs(2));
        thread::spawn(move || {
            // Prefer a timestamped, complete single-source row outside live hours.
            if rich
                && config().is_ok_and(|c| c.symbols.contains(&sym))
                && let Ok(items) = fast::fetch_batch(vec![sym.clone()])
                && let Some(mut q) = items.into_iter().find(|q| {
                    q["thscode"] == sym
                        && stamp(&q["asof"]).is_some_and(|at| {
                            at <= now()
                                && (date(at) == date(now())
                                    || (now().hour() * 100 + now().minute() < 930
                                        && at.hour() >= 15
                                        && now() - at < Duration::days(14)))
                        })
                })
            {
                q["bridge"] = json!("独立报价");
                let _ = tx.send(q);
                return;
            }
            let q = market_api::watch_snapshot(&sym)
                .and_then(|v| validated(&sym, &v, now()))
                .unwrap_or_else(|e| json!({"thscode":sym,"bridge":e.message()}));
            let _ = tx.send(q);
        });
    }
}

fn validated(sym: &str, snap: &V, t: Time) -> std::result::Result<V, Issue> {
    let [q] = rows(&snap["item"]) else {
        return Err(Issue::Payload);
    };
    if q["thscode"] != sym
        || stamp(&snap["timestamp"]).is_none_or(|at| at > t + Duration::seconds(10))
    {
        return Err(Issue::Payload);
    }
    if screen::valid_bar(q).is_none() {
        return Err(Issue::NotReady);
    }
    let mut row = q.clone();
    row["bridge"] = json!("补取");
    row["asof"] = snap["timestamp"].clone();
    Ok(row)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bridge_tracks_pool_without_changing_published_batch() {
        let mut b = Bridge::default();
        let raw = json!({"quotes":{"timestamp":1,"item":[{"thscode":"A","last_price":2}]}});
        let mut data = raw.clone();
        let pool = ["B".to_owned(), "A".to_owned()];
        b.overlay(&mut data, &pool);
        assert_eq!(data["quotes"]["item"][0]["bridge"], "待取价");
        b.cache.insert(
            "B".into(),
            (
                json!({"thscode":"B","last_price":3,"bridge":"补取"}),
                Instant::now(),
            ),
        );
        b.overlay(&mut data, &pool);
        assert_eq!(data["quotes"]["item"][0]["last_price"], 3);
        b.restore(&mut data);
        assert_eq!(raw, data);
        b.overlay(&mut data, &pool[1..]);
        assert!(b.cache.is_empty());
        assert_eq!(raw, data);
        data["quotes"]["item"]
            .as_array_mut()
            .unwrap()
            .push(json!({"thscode":"B","last_price":4}));
        b.overlay(&mut data, &pool);
        assert_eq!(data["quotes"]["item"][0]["last_price"], 4);
    }
    #[test]
    fn supplemental_prices_require_identity_time_and_valid_bar() {
        let t = now();
        let mut snap = json!({"timestamp":t.timestamp_millis(),"item":[{"thscode":"A","last_price":5,"low_price":4,"high_price":6,"volume":100,"price_change_ratio_pct":1}]});
        assert!(validated("A", &snap, t).is_ok());
        assert!(validated("B", &snap, t).is_err());
        assert!(validated("A", &snap, t - Duration::minutes(1)).is_err());
        snap["item"][0]["volume"] = json!(0);
        assert!(validated("A", &snap, t).is_err());
    }
}
