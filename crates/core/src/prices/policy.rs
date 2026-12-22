use std::collections::BTreeSet;
use super::{PriceFile,PROVIDERS};

pub fn should_fetch(file:&PriceFile, unpriced:&BTreeSet<String>, now_ms:i64, forced:bool, enabled:bool) -> bool {
    if forced { return true; }
    if !enabled || file.failed_at_ms.is_some_and(|t| now_ms.saturating_sub(t) < 600_000) { return false; }
    unpriced.iter().any(|id|!file.misses.contains_key(id)) || PROVIDERS.iter().any(|name| {
        file.providers.get(*name).and_then(|p| p.pi.iter().chain(&p.backup).map(|c|c.checked_at_ms).max())
            .is_none_or(|t| now_ms.saturating_sub(t) >= 86_400_000)
    })
}
