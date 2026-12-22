use std::{collections::BTreeMap, fs, io::Read, path::Path};
use anyhow::Result;
use serde::{Serialize,Deserialize};
use super::{Models, PROVIDERS, valid_id};
use crate::pricing::Overlay;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Catalog {
    pub etag: Option<String>,
    pub fetched_at_ms: i64,
    #[serde(default)]
    pub checked_at_ms: i64,
    pub models: Models,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct ProviderPrices {
    pub pi: Option<Catalog>,
    pub backup: Option<Catalog>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PriceFile {
    pub version: u32,
    pub failed_at_ms: Option<i64>,
    pub providers: BTreeMap<String, ProviderPrices>,
    pub backup_etag: Option<String>,
    #[serde(default)]
    pub misses: BTreeMap<String,i64>,
}

impl Default for PriceFile {
    fn default() -> Self {
        Self {version:1, failed_at_ms:None, providers:BTreeMap::new(), backup_etag:None, misses:BTreeMap::new()}
    }
}

impl PriceFile {
    pub fn overlay(&self) -> Overlay { Overlay::from_file(self) }
}

pub fn load(db: &Path) -> PriceFile {
    let mut bytes = Vec::new();
    let limit = 64 << 20;
    if let Ok(file) = fs::File::open(db.with_file_name("model-prices.json"))
        && file.take(limit+1).read_to_end(&mut bytes).is_ok()
        && bytes.len() as u64 <= limit
        && let Ok(data) = serde_json::from_slice::<PriceFile>(&bytes)
        && data.version == 1
        && data.providers.iter().all(|(name,p)| PROVIDERS.contains(&name.as_str()) &&
            p.pi.iter().chain(&p.backup).all(|cat|cat.models.keys().all(|id|valid_id(id)))) {
        return data;
    }
    PriceFile::default()
}

pub fn save(db: &Path, file: &PriceFile) -> Result<()> {
    let path = db.with_file_name("model-prices.json");
    if let Some(parent) = path.parent() { fs::create_dir_all(parent)?; }
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    fs::write(&tmp, serde_json::to_vec(file)?)?;
    fs::rename(tmp, path)?;
    Ok(())
}
