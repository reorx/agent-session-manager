use std::collections::BTreeMap;
use anyhow::{Result, ensure, bail};
use serde::{Serialize, Deserialize};
use serde_json::Value;
use super::{PROVIDERS, PI_LIMIT, BACKUP_LIMIT};

pub type Models = BTreeMap<String, CatalogPrice>;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct CatalogPrice {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    #[serde(default)]
    pub cache_write: f64,
    #[serde(default)]
    pub tiers: Vec<Tier>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct Tier {
    pub above: u64,
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    #[serde(default)]
    pub cache_write: f64,
}

pub(crate) fn valid_id(id: &str) -> bool {
    (1..=160).contains(&id.len()) && id.bytes().all(|c| c.is_ascii_alphanumeric() || b".-_:[]/".contains(&c))
}

// Keep malformed rates as invalid entries: discarding them would silently enable the backup.
fn price(c: &Value, pi: bool) -> CatalogPrice {
    let read = if pi { "cacheRead" } else { "cache_read" };
    let write = if pi { "cacheWrite" } else { "cache_write" };
    let number = |v: &Value| v.as_f64().unwrap_or(-1.);
    let rates = |v: &Value| Tier {
        above: if pi { v["inputTokensAbove"].as_u64() }
            else if v["tier"]["type"] == "context" { v["tier"]["size"].as_u64() }
            else { None }.unwrap_or(0),
        input: number(&v["input"]), output: number(&v["output"]),
        cache_read: v.get(read).map_or(0., number), cache_write: v.get(write).map_or(0., number),
    };
    let base = rates(c);
    let tiers = match c.get("tiers") {
        None => vec![],
        Some(Value::Array(items)) => items.iter().map(rates).collect(),
        Some(_) => vec![rates(&Value::Null)],
    };
    CatalogPrice { input:base.input, output:base.output, cache_read:base.cache_read, cache_write:base.cache_write, tiers }
}

fn models(value: &Value, pi: bool) -> Result<Models> {
    let mut result = Models::new();
    let mut insert = |key: Option<&str>, row: &Value| {
        if let Some(id) = key.or_else(||row["id"].as_str()).filter(|id| valid_id(id))
            && let Some(cost) = row.get("cost") {
            result.insert(id.to_owned(), price(cost, pi));
        }
    };
    match value {
        Value::Array(rows) => for row in rows { insert(None, row); },
        Value::Object(rows) => for (id,row) in rows { insert(Some(id),row); },
        _ => bail!("invalid model list"),
    }
    // An empty list is a successful lookup with no prices, not a failed request.
    let empty = value.as_array().is_some_and(Vec::is_empty)
        || value.as_object().is_some_and(serde_json::Map::is_empty);
    ensure!(empty || !result.is_empty(), "invalid model entries");
    Ok(result)
}

pub fn parse_pi(bytes: &[u8]) -> Result<Models> {
    ensure!(bytes.len() as u64 <= PI_LIMIT, "pi.dev response too large");
    let v: Value = serde_json::from_slice(bytes)?;
    models(v.get("models").unwrap_or(&v), true)
}

pub fn parse_models_dev(bytes: &[u8]) -> Result<BTreeMap<String, Models>> {
    ensure!(bytes.len() as u64 <= BACKUP_LIMIT, "models.dev response too large");
    // Skip all other providers without building a DOM for their catalog.
    let providers: BTreeMap<String, &serde_json::value::RawValue> = serde_json::from_slice(bytes)?;
    let mut result = BTreeMap::new();
    for name in PROVIDERS {
        if let Some(raw) = providers.get(name) {
            let provider: Value = serde_json::from_str(raw.get())?;
            if let Ok(rows) = models(&provider["models"],false) {
                result.insert(name.to_owned(), rows);
            }
        }
    }
    ensure!(!result.is_empty(), "missing models.dev providers");
    Ok(result)
}
