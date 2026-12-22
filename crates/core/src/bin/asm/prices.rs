//! Display the installed catalog. Manual refresh is asm's only catalog network path.
use std::io::Write;
use agent_session_core::{model::Provider, prices::{self,Curl,Outcome}, pricing::{self,PriceSource,Rates,Rejected}};
use anyhow::Result;
use chrono::{DateTime,Local,Utc};
use serde_json::json;
use super::App;

impl App {
    pub(super) fn prices(&mut self, update: bool, json: bool) -> Result<()> {
        let mut db = self.open_db(true)?;
        if update {
            let (file,outcome) = prices::update(prices::load(&self.db_path), &Curl, &db.unpriced_models()?, Utc::now().timestamp_millis());
            prices::save(&self.db_path,&file)?;
            if let Outcome::Failed {reason} = outcome { anyhow::bail!("Couldn't update model prices: {reason}"); }
            pricing::install(file.overlay());
            let ids = db.reprice()?;
            if !json { writeln!(self.out,"Repriced {} sessions",ids.len())?; }
        }

        let book = pricing::overlay();
        let mut rows = Vec::new();
        if !json {
            writeln!(self.out,"USD per million tokens · input / cache read / output")?;
        }
        for (provider,model,api) in db.used_models()? {
            let supported = provider != Provider::Codex || api.as_deref()==Some("openai");
            let rates = supported.then(|| book.rates(provider,&model)).flatten();
            let (source,rejected) = if supported {book.origin(provider,&model)} else {(None,None)};
            let fetched = book.fetched_at_ms(provider,&model).filter(|_| supported)
                .and_then(DateTime::from_timestamp_millis)
                .map(|d| d.with_timezone(&Local).format("%Y-%m-%d").to_string());
            if json {
                rows.push(json!({"provider": provider, "model": model, "api_provider": api,
                    "source":source, "fetched":fetched, "rates":rates, "rejected":rejected}));
            } else {
                let origin = match source {
                    Some(PriceSource::Pi) => "pi.dev",
                    Some(PriceSource::Backup) => "models.dev",
                    Some(PriceSource::BuiltIn) => "built-in",
                    None => "unpriced",
                };
                let reason = match rejected {
                    None => "",
                    Some(Rejected::Zero) => " · rejected zero rate",
                    Some(Rejected::OutOfRange) => " · rejected invalid rate or rate over $10,000",
                    Some(Rejected::UnsupportedTiers) => " · rejected unsupported tiers",
                    Some(Rejected::FarFromBuiltIn) => " · rejected rate differs by at least 10× from built-in",
                };
                let api = if supported {""} else {api.as_deref().unwrap_or("unknown provider")};
                let date = fetched.as_deref().unwrap_or(api);
                writeln!(self.out,"{:<7} {model:<36} {}  {origin} {date}{reason}",provider.as_str(),describe(rates,provider))?;
            }
        }
        if json { self.write_json(&rows.into())?; }
        Ok(())
    }
}

fn describe(rates: Option<Rates>, provider: Provider) -> String {
    match rates {
        Some(Rates::Standard(p)) => {
            let mut text = format!("{} / {} / {}",p.input,p.cache_read,p.output);
            if let Some(mult) = p.long_prompt {text.push_str(&format!(" (>100k ×{mult})"));}
            if provider==Provider::Claude {
                text.push_str(&format!(" · write 5m {} / 1h {}",p.cache_write_5m(),p.cache_write_1h()));
                if !p.fast_known {text.push_str(" · fast unpriced");}
                else if p.fast_mult!=1. {text.push_str(&format!(" · fast ×{}",p.fast_mult));}
            }
            text
        }
        Some(Rates::OpenAi(p)) => {
            let mut text = format!("{} / {} / {} · write 30m {}",p.input,p.cache_read,p.output,p.cache_write_30m);
            if let Some(rate) = p.cache_write_12h {text.push_str(&format!(" / 12h {rate}"));}
            if let Some(t) = p.long {
                text.push_str(&format!(" (>{} {} / {} / {} · write 30m {})",t.above,t.input,t.cache_read,t.output,t.cache_write));
            }
            text
        }
        None => "—".into(),
    }
}
