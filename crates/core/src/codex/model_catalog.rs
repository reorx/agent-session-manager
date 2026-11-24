//! Effective context windows from the Codex client's cached model catalog.

use std::collections::HashMap;
use std::path::Path;

use serde::Deserialize;

#[derive(Default)]
pub(crate) struct ModelCatalog(HashMap<String, u64>);

#[derive(Deserialize)]
struct Cache {
    models: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
struct Model {
    slug: String,
    context_window: u64,
    effective_context_window_percent: u64,
}

impl ModelCatalog {
    pub(crate) fn load(root: &Path) -> Self {
        let Some(cache) = std::fs::read(root.join("models_cache.json")).ok()
            .and_then(|data| serde_json::from_slice::<Cache>(&data).ok()) else { return Self::default() };
        Self(cache.models.into_iter().filter_map(|value| {
            let model: Model = serde_json::from_value(value).ok()?;
            let percent = model.effective_context_window_percent;
            if !(1..=100).contains(&percent) {
                return None;
            }
            let effective = model.context_window.checked_mul(percent)? / 100;
            (effective > 0).then_some((model.slug, effective))
        }).collect())
    }

    pub(crate) fn window(&self, model: Option<&str>) -> Option<u64> {
        self.0.get(model?).copied()
    }
}
