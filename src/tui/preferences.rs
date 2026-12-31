//! Local display defaults only. Never persist a prompt, permission, or pending action.
use super::*;
use std::{os::unix::fs::OpenOptionsExt, path::Path};
const FILE: &str = "state/tui-preferences.json";

fn read() -> Result<V> {
    let p = Path::new(FILE);
    if Path::new("state").is_symlink() || p.is_symlink() {
        return Err("invalid".into());
    }
    if !p.try_exists()? {
        return Ok(json!({}));
    }
    let v: V = serde_json::from_str(&provider::read_limited(p, 16384)?)?;
    if !v.is_object() {
        return Err("invalid".into());
    }
    Ok(v)
}
fn write(data: &V) -> Result<()> {
    fs::create_dir_all("state")?;
    let tmp = format!("{FILE}.{}.tmp", std::process::id());
    let mut f = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&tmp)?;
    let result = (|| {
        serde_json::to_writer(&mut f, data)?;
        f.sync_all()?;
        fs::rename(&tmp, FILE)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}
fn index(options: &[&str], value: &V) -> Option<usize> {
    options.iter().position(|s| value == *s)
}
impl App {
    pub(super) fn restore_options(&mut self, explicit: bool) {
        if self.demo_time.is_some() || self.offline {
            return;
        }
        let Ok(v) = read() else {
            self.preference_error = true;
            return;
        };
        self.apply_options(&v, explicit);
    }
    fn apply_options(&mut self, v: &V, explicit: bool) {
        if !explicit && let Some(i) = index(&TABS, &v["page"]) {
            self.tab = i;
        }
        self.focused_symbol = v["stock"]
            .as_str()
            .filter(|s| valid_symbol(s))
            .map(str::to_owned);
        self.sort_key = index(&watch::SORT, &v["sort"]).unwrap_or(0);
        self.ascending = v["ascending"] == true;
        if let Some(n @ (10 | 30 | 60 | 90)) = v["window"].as_u64() {
            self.window = n as usize;
        }
        self.depth = v["depth"] == true;
        self.indicators = v["indicators"] == true;
        self.overlays = v["overlays"].as_u64().filter(|n| *n < 8).unwrap_or(0) as u8;
        self.oscillator = index(&chart::PANELS, &v["panel"]).unwrap_or(0);
        if let Some(n) = v["minutes"]
            .as_u64()
            .filter(|n| chart::minute::PERIODS.contains(&(*n as usize)))
        {
            self.minute.period = n as usize;
        }
        self.minute.review = v["review"] == true;
        self.sectors.concept = v["concept"] == true;
        self.tdx.kind = v["detail"].as_u64().filter(|n| *n < 6).unwrap_or(0) as usize;
        self.train = v["train"] == true;
        for (i, name) in TABS.iter().enumerate() {
            self.expansions[i] = v["expanded"][*name] == true;
        }
        self.expanded = self.expansions[self.tab];
        self.weekly = v["weekly"] == true;
        self.conversation.restore_options(v);
    }
    pub(super) fn options(&self) -> V {
        let mut v = json!({
            "page":TABS[self.tab],"sort":watch::SORT[self.sort_key],"ascending":self.ascending,
            "depth":self.depth,"window":self.window,"indicators":self.indicators,"overlays":self.overlays,
            "panel":chart::PANELS[self.oscillator],"minutes":self.minute.period,"review":self.minute.review,
            "concept":self.sectors.concept,"detail":self.tdx.kind,"train":self.train,"weekly":self.weekly
        });
        for (i, name) in TABS.iter().enumerate() {
            if matches!(i, 1 | 5 | 8) {
                v["expanded"][*name] = json!(if self.tab == i {
                    self.expanded
                } else {
                    self.expansions[i]
                });
            }
        }
        if let Some(sym) = self.focused_symbol.as_deref().filter(|s| valid_symbol(s)) {
            v["stock"] = json!(sym);
        }
        self.conversation.options(&mut v);
        v
    }
    pub(super) fn save_changes(&mut self, before: V) {
        let now = self.options();
        if now == before || !Path::new("fins.toml").is_file() {
            return;
        }
        let result = read().and_then(|mut data| {
            for (key, value) in now.as_object().unwrap() {
                if before[key] != *value {
                    data[key] = value.clone();
                }
            }
            write(&data)
        });
        self.preference_error = result.is_err();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn display_options_round_trip_without_transient_state() {
        let mut app = App::default();
        let saved = json!({"page":TABS[5],"stock":"600000.SH","sort":watch::SORT[2],"ascending":true,
            "window":60,"depth":true,"panel":"MACD","overlays":7,"minutes":15,"review":true,
            "indicators":true,"concept":true,"detail":4,"weekly":true,"expanded":{"策略":true},
            "train":true,"role":"量化研究","tools":true,"paused":true,"question":"private"});
        app.apply_options(&saved, false);
        let v = app.options();
        for (k, x) in saved.as_object().unwrap() {
            if !matches!(k.as_str(), "expanded" | "paused" | "question") {
                assert_eq!(&v[k], x, "{k}");
            }
        }
        assert!(app.expanded && !app.paused && !v.to_string().contains("private"));
        app.tab = 1;
        app.apply_options(&saved, true);
        assert_eq!(app.tab, 1);
        app.apply_options(
            &json!({"minutes":2,"sort":"?","detail":999,"overlays":255,"panel":"?","stock":"../"}),
            false,
        );
        assert!(app.focused_symbol.is_none());
        assert_eq!(
            (app.tdx.kind, app.sort_key, app.overlays, app.oscillator),
            (0, 0, 0, 0)
        );
    }
}
