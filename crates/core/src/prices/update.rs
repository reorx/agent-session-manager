use std::collections::BTreeSet;
use anyhow::{Result, Context};
use super::*;
use crate::pricing;

#[derive(Debug,Clone,PartialEq)]
pub enum Outcome {
    Changed { added:Vec<String>, changed:Vec<String> },
    UpToDate,
    Missing { models:Vec<String> },
    Failed { reason:String },
}

fn primary(fetch:&dyn Fetch, url:&str, prior:&mut Option<Catalog>, now:i64) -> Result<()> {
    let tag = prior.as_ref().filter(|p|!p.models.is_empty()).and_then(|p|p.etag.as_deref());
    match fetch.get(url,tag,PI_LIMIT)? {
        Response::NotModified => prior.as_mut().context("304 without prior catalog")?.checked_at_ms = now,
        Response::Data(body,etag) => {
            let models = parse_pi(&body)?;
            *prior = Some(Catalog {models,etag,fetched_at_ms:now,checked_at_ms:now});
        }
    }
    Ok(())
}

fn backup(file:&mut PriceFile, fetch:&dyn Fetch, failed:&[&str], now:i64) -> Result<usize> {
    let url = std::env::var("ASM_PRICES_BACKUP_URL").unwrap_or_else(|_|"https://models.dev/api.json".into());
    // Only a subset of the backup is saved. Never accept a 304 for a different subset.
    let tag = file.backup_etag.as_deref().filter(|tag|failed.iter().all(|name|
        file.providers.get(*name).and_then(|p|p.backup.as_ref()).is_some_and(|b|b.etag.as_deref()==Some(*tag))));
    match fetch.get(&url,tag,BACKUP_LIMIT)? {
        Response::NotModified => {
            tag.context("304 without prior backup")?;
            for &name in failed {
                file.providers.get_mut(name).unwrap().backup.as_mut().unwrap().checked_at_ms = now;
            }
            Ok(failed.len())
        }
        Response::Data(bytes,etag) => {
            let mut providers = parse_models_dev(&bytes)?;
            let mut count = 0;
            for &name in failed {
                if let Some(models) = providers.remove(name) {
                    file.providers.entry(name.into()).or_default().backup = Some(Catalog {
                        models,etag:etag.clone(),fetched_at_ms:now,checked_at_ms:now,
                    });
                    count += 1;
                }
            }
            anyhow::ensure!(count>0,"no matching backup providers");
            file.backup_etag = etag;
            Ok(count)
        }
    }
}

pub fn update(mut file:PriceFile, fetch:&dyn Fetch, unpriced:&BTreeSet<String>, now_ms:i64) -> (PriceFile,Outcome) {
    let old = file.overlay();
    let prefix = std::env::var("ASM_PRICES_URL").unwrap_or_else(|_|"https://pi.dev/api/models/providers".into());
    let mut failed = Vec::new();
    let mut errors = Vec::new();
    for name in PROVIDERS {
        let url = format!("{}/{name}", prefix.trim_end_matches('/'));
        let mut provider = file.providers.remove(name).unwrap_or_default();
        if let Err(e) = primary(fetch,&url,&mut provider.pi,now_ms) {
            errors.push(format!("pi.dev/{name}: {e}"));
            failed.push(name);
        }
        if provider.pi.is_some() || provider.backup.is_some() {
            file.providers.insert(name.into(),provider);
        }
    }
    let mut unavailable = failed.len();
    if unavailable>0 {
        match backup(&mut file,fetch,&failed,now_ms) {
            Ok(n) => unavailable -= n,
            Err(e) => errors.push(format!("models.dev: {e}")),
        }
    }
    file.failed_at_ms = (unavailable>0).then_some(now_ms);
    if unavailable==PROVIDERS.len() {
        return (file,Outcome::Failed {reason:errors.join(", ")});
    }
    let new = file.overlay();
    let (added,changed) = old.diff(&new);
    file.misses.retain(|model, _| unpriced.contains(model));
    for model in unpriced {
        if added.iter().any(|id| id==model || id==pricing::normalize(pricing::agy_base_model(model))) {
            file.misses.remove(model);
        } else {
            file.misses.insert(model.clone(),now_ms);
        }
    }
    let outcome = if !added.is_empty() || !changed.is_empty() {
        Outcome::Changed {added,changed}
    } else if !file.misses.is_empty() {
        Outcome::Missing {models:file.misses.keys().cloned().collect()}
    } else { Outcome::UpToDate };
    (file,outcome)
}
