use super::*;
fn choice(r: &agents::ChatRoute) -> V {
    let (service, model, level) = r.selected();
    json!({"provider":r.provider(),"service":service,"model":model,"level":level,
        "preset":if service.is_empty(){r.0.split(" · ").next()}else{None}})
}
impl Chat {
    pub(in crate::tui) fn restore_options(&mut self, v: &V) {
        self.role = ROLES.iter().position(|r| v["role"] == r.0).unwrap_or(0);
        self.details = v["tools"] == true;
        self.preferred = v["chat"].clone();
    }
    pub(in crate::tui) fn options(&self, v: &mut V) {
        v["role"] = json!(ROLES[self.role].0);
        v["tools"] = json!(self.details);
        v["chat"] = self.preferred.clone();
    }
    pub(super) fn select(&mut self, index: usize) {
        if let Some(r) = self.routes.get(index) {
            self.model = index;
            self.preferred = choice(r);
            for room in self.rooms.values_mut() {
                room.preview = None;
            }
        }
    }
    pub(super) fn restore_route(&mut self) {
        let v = &self.preferred;
        if v.is_null() {
            return;
        }
        if let Some(i) = self.routes.iter().position(|r| choice(r) == *v) {
            self.model = i;
            return;
        }
        // No route is selected until an exact match or a new user selection.
        self.model = self.routes.len();
        let (Some(name), Some(model), Some(level)) = (
            v["service"].as_str(),
            v["model"].as_str(),
            v["level"].as_str(),
        ) else {
            return;
        };
        if !matches!(name, "codex" | "codex-acp" | "opencode" | "agy")
            || model.is_empty()
            || ![model, level]
                .iter()
                .all(|s| s.len() <= 180 && *s != "?" && s.bytes().all(|c| c.is_ascii_graphic()))
        {
            return;
        }
        if let Some(base) = self
            .routes
            .iter()
            .find(|r| v["provider"] == r.provider())
            .or_else(|| self.routes.first())
        {
            let r = base.service(name, model, level);
            if choice(&r) == *v {
                self.routes.push(r);
            }
        }
    }
    pub(super) fn missing_label(&self) -> &'static str {
        if self.preferred.is_null() {
            "本地模式"
        } else {
            "上次的模型配置不可用，请按 Tab 重新选择"
        }
    }
}
