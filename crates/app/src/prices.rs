//! One catalog worker per running app. Only the store can publish prices or open the index.
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use agent_session_core::claude::model_catalog::ModelCatalog;
use agent_session_core::format::{fmt_usd, partial_cost};
use agent_session_core::model::{Provider, SessionSummary};
use agent_session_core::prices::{self as catalog, Curl, Fetch, Outcome};
use agent_session_core::{config, pricing::{self, Overlay}};
use anyhow::Result;
use async_channel::Receiver;
use gpui_kit::{Context, Window};

use crate::{AppRoot, model::SessionRow, store::StoreRequest};

/// A published standard price can leave a group unpriced. Mark the subtotal, keeping
/// the original display for unknown models and all sessions without a catalog.
fn partial_claude(s: &SessionSummary, book: &Overlay) -> bool {
    s.id.provider() == Provider::Claude && s.model_usage.iter().any(|group|
        group.cost_usd.is_none() && book.price(&group.model).is_some())
}

pub(crate) fn session_row(s: &SessionSummary, windows: &ModelCatalog) -> SessionRow {
    let mut row = SessionRow::from_summary(s, windows);
    if let Some(usd) = s.cost_usd && !s.unpriced_models.is_empty() && partial_claude(s, &pricing::overlay()) {
        row.cost_fmt = partial_cost(usd, 0.01, fmt_usd).into();
    }
    row
}

#[derive(Clone)]
pub(crate) struct Lookup {
    pub unpriced: BTreeSet<String>,
    pub forced: bool,
}

type Reply = Option<(Outcome, Overlay)>;

fn automatic(test: bool, autoplay: bool) -> bool {
    !test && !autoplay
}

fn check(db: &Path, lookup: &Lookup, fetch: &dyn Fetch, now: i64, allow_auto: bool) -> Result<Reply> {
    // Read the switch for every scan. Even a broken config must not prevent a manual update.
    let enabled = allow_auto && !lookup.forced && config::price_updates(db)?;
    fetch_if_due(db, lookup, fetch, now, enabled)
}

fn fetch_if_due(db: &Path, lookup: &Lookup, fetch: &dyn Fetch, now: i64, enabled: bool) -> Result<Reply> {
    let file = catalog::load(db);
    if !catalog::should_fetch(&file, &lookup.unpriced, now, lookup.forced, enabled) {
        println!("prices: skipped ({})", if enabled { "not due" } else { "automatic updates disabled" });
        return Ok(None);
    }
    println!("prices: checking catalogs ({})", if lookup.forced { "manual" } else { "automatic" });
    let (file, outcome) = catalog::update(file, fetch, &lookup.unpriced, now);
    catalog::save(db, &file)?;
    Ok(Some((outcome, file.overlay())))
}

fn spawn(db: PathBuf, allow_auto: bool) -> (mpsc::Sender<Lookup>, Receiver<Reply>) {
    let (tx, requests) = mpsc::channel::<Lookup>();
    let (events, rx) = async_channel::unbounded();
    std::thread::Builder::new().name("asm-prices".into()).spawn(move || {
        for lookup in requests {
            let reply = match check(&db, &lookup, &Curl, crate::now_ms(), allow_auto) {
                Ok(reply) => reply,
                Err(error) => Some((Outcome::Failed { reason: error.to_string() }, Overlay::default())),
            };
            if events.send_blocking(reply).is_err() { break; }
        }
    }).expect("spawn asm-prices");
    (tx, rx)
}

#[derive(Default)]
pub(crate) struct State {
    pub tx: Option<mpsc::Sender<Lookup>>,
    pub unpriced: BTreeSet<String>,
    active: Option<Lookup>,
    manual_pending: bool,
}

impl State {
    pub fn lookup(&mut self, forced: bool) {
        let Some(tx) = &self.tx else { return };
        if let Some(active) = &self.active {
            self.manual_pending |= forced && !active.forced;
            return;
        }
        let lookup = Lookup { unpriced: self.unpriced.clone(), forced };
        if tx.send(lookup.clone()).is_ok() {
            self.active = Some(lookup);
        }
    }

    fn complete(&mut self) {
        let forced = std::mem::take(&mut self.manual_pending);
        let previous = self.active.take();
        if forced || previous.is_some_and(|l| l.unpriced != self.unpriced) {
            self.lookup(forced);
        }
    }

    pub fn start(db: PathBuf, window: &Window, cx: &mut Context<AppRoot>) -> Self {
        if cfg!(test) { return Self::default(); }
        let (tx, replies) = spawn(db, automatic(cfg!(test), crate::launch::Tour::from_env().is_some()));
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(reply) = replies.recv().await {
                if this.update_in(cx, |app, window, cx| app.on_prices(reply, window, cx)).is_err() { break; }
            }
        }).detach();
        // Dropping the last sender with AppRoot ends the worker and then the receiver task.
        Self { tx: Some(tx), ..Self::default() }
    }
}

impl AppRoot {
    fn on_prices(&mut self, reply: Reply, window: &mut Window, cx: &mut Context<Self>) {
        match reply {
            None => self.prices.complete(),
            Some((failure @ Outcome::Failed { .. }, _)) => self.finish_prices(failure, window, cx),
            Some((_, overlay)) => {
                // Even an identical price may now come from pi.dev instead of models.dev.
                if !self.store.request(StoreRequest::ApplyPrices(overlay)) {
                    self.finish_prices(Outcome::Failed { reason: "index unavailable".into() }, window, cx);
                }
            }
        }
    }

    pub(crate) fn finish_prices(&mut self, outcome: Outcome, window: &mut Window, cx: &mut Context<Self>) {
        let manual = self.prices.active.as_ref().is_some_and(|l| l.forced);
        if let Outcome::Failed { reason } = &outcome { eprintln!("prices: {reason}"); }
        for message in messages(&outcome, manual) {
            self.say(message, window, cx);
        }
        self.prices.complete();
        cx.notify();
    }
}

fn messages(outcome: &Outcome, manual: bool) -> Vec<String> {
    let total = match outcome {
        Outcome::Changed { added, changed } => added.len() + changed.len(),
        Outcome::Missing { models } => models.len(),
        _ => 0,
    };
    let names = |models: &[String]| {
        if total > 3 && models.len() > 1 { format!("{} models", models.len()) } else { models.join(", ") }
    };
    match outcome {
        Outcome::Changed { added, changed } => {
            let mut messages = Vec::new();
            if !added.is_empty() { messages.push(format!("Price added for {}", names(added))); }
            if !changed.is_empty() { messages.push(format!("Price changed for {}", names(changed))); }
            messages
        }
        _ if !manual => Vec::new(),
        Outcome::UpToDate => vec!["Model prices are up to date".into()],
        Outcome::Missing { models } => vec![format!("No published price yet for {}", names(models))],
        Outcome::Failed { reason } => vec![format!("Couldn't update model prices: {reason}")],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_session_core::prices::{Fetch, Response};
    use std::cell::Cell;

    struct Fake(Cell<u32>);
    impl Fetch for Fake {
        fn get(&self, _: &str, _: Option<&str>, _: u64) -> anyhow::Result<Response> {
            self.0.set(self.0.get() + 1);
            if self.0.get() > 12 { anyhow::bail!("offline"); }
            Ok(Response::Data(br#"[{"id":"claude-new","cost":{"input":4,"cacheRead":0.2,"output":20,"cacheWrite":5}}]"#.to_vec(), None))
        }
    }

    #[test]
    fn lookup_clock_switches_and_four_outcomes() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("index.sqlite");
        let fetch = Fake(Cell::new(0));
        let mut lookup = Lookup { unpriced: Default::default(), forced: false };
        assert!(!automatic(true, false));
        assert!(!automatic(false, true));
        assert!(automatic(false, false));
        assert!(fetch_if_due(&db, &lookup, &fetch, 1, false).unwrap().is_none());
        assert_eq!(fetch.0.get(), 0);
        lookup.forced = true;
        assert!(matches!(fetch_if_due(&db, &lookup, &fetch, 1, false).unwrap(), Some((Outcome::Changed { .. }, _))));
        lookup.forced = false;
        assert!(fetch_if_due(&db, &lookup, &fetch, 2, true).unwrap().is_none());
        assert!(matches!(fetch_if_due(&db, &lookup, &fetch, 86_400_001, true).unwrap(), Some((Outcome::UpToDate, _))));
        lookup.unpriced.insert("worker".into());
        assert!(matches!(fetch_if_due(&db, &lookup, &fetch, 86_400_002, true).unwrap(), Some((Outcome::Missing { .. }, _))));
        assert!(fetch_if_due(&db, &lookup, &fetch, 86_400_003, true).unwrap().is_none());
        lookup.forced = true;
        fetch_if_due(&db, &lookup, &fetch, 86_400_004, true).unwrap();
        assert!(matches!(fetch_if_due(&db, &lookup, &fetch, 86_400_005, true).unwrap(), Some((Outcome::Failed { .. }, _))));
        assert!(catalog::load(&db).overlay().price("claude-new").is_some());
    }

    #[test]
    fn disabled_worker_skips_the_download_even_on_a_new_missing_model() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("index.sqlite");
        std::fs::write(tmp.path().join("config.json"), r#"{"price_updates":false}"#).unwrap();
        let fetch = Fake(Cell::new(0));
        let mut lookup = Lookup { unpriced: BTreeSet::from(["claude-new".into()]), forced: false };
        assert!(check(&db, &lookup, &fetch, 1, true).unwrap().is_none());
        assert_eq!(fetch.0.get(), 0);
        lookup.forced = true;
        assert!(matches!(check(&db, &lookup, &fetch, 2, true).unwrap(), Some((Outcome::Changed { .. }, _))));
        assert_eq!(fetch.0.get(), 3);
    }

    #[test]
    fn partial_claude_cost_is_marked_only_when_the_catalog_cannot_price_every_group() {
        use agent_session_core::model::ModelUsage;
        let mut s = SessionSummary::transcript("s", "project", Path::new("s.jsonl"));
        s.cost_usd = Some(1.);
        s.unpriced_models.insert("claude-new".to_owned());
        s.model_usage = vec![
            ModelUsage { model: "claude-new".into(), fast: false, cost_usd: Some(1.), ..Default::default() },
            ModelUsage { model: "claude-new".into(), fast: true, cost_usd: None, ..Default::default() },
        ];
        let file: catalog::PriceFile = serde_json::from_value(serde_json::json!({
            "version":1, "providers":{"anthropic":{"pi":{"fetched_at_ms":1,
                "models":{"claude-new":{"input":1,"output":5,"cache_read":0.1}}
            }}}
        })).unwrap();
        assert!(partial_claude(&s, &file.overlay()));
        assert!(!partial_claude(&s, &Overlay::default()));
        s.model_usage.pop();
        s.unpriced_models.clear();
        assert!(!partial_claude(&s, &file.overlay()));
    }

    #[test]
    fn coalesce_while_running_and_keep_a_manual_request() {
        let (tx, rx) = mpsc::channel();
        let mut state = State { tx: Some(tx), ..Default::default() };
        state.lookup(false);
        state.lookup(false);
        state.lookup(true);
        state.lookup(true);
        assert!(!rx.try_recv().unwrap().forced);
        assert!(rx.try_recv().is_err());
        state.complete();
        assert!(rx.try_recv().unwrap().forced);
        state.complete();
        assert!(rx.try_recv().is_err());
        assert!(messages(&Outcome::Missing { models: vec!["missing".into()] }, false).is_empty());
        assert!(messages(&Outcome::Failed { reason: "offline".into() }, false).is_empty());
        assert_eq!(messages(&Outcome::Changed { added: vec![], changed: vec!["a".into(),"b".into(),"c".into(),"d".into()] }, false),
            ["Price changed for 4 models"]);
    }
}
