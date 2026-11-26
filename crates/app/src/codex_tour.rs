//! `ASM_CODEX_AUTOPLAY=1`: a scripted tour of Codex's threads in the app, for
//! `scripts/screenshot-codex.sh`. The app drives itself and prints `autoplay-codex: <step>` once
//! a step has settled (`<step> skipped` when there is nothing to show), then holds it for the
//! capture. Nothing is typed or clicked, and the clipboard is never written: Copy resume is only
//! run on a thread that cannot be resumed, which copies nothing and says why.
//!
//! Steps: `start` (the table as it starts, nothing picked), `table` (both sources mixed, a Codex
//! thread selected: its Conversation note), `metadata`
//! (its Metadata tab), `cannot-resume` (a thread that cannot be resumed, its Metadata with the
//! reason, and the reason Copy resume gives), `cost` (its Cost tab note), `codex-only` (Source =
//! Codex), `usage-codex` (the Usage view with Source = Codex). `ASM_AUTOPLAY_SESSION` (a native
//! id prefix) picks the thread of the first two steps.
//! `ASM_CODEX_AUTOPLAY=read` exercises reading, search, a fork gap, history and TXT export.
//! `ASM_CODEX_AUTOPLAY=cache` shows a cache read drop and a hit with no observed drop.
//! `favorite-save` saves a selected thread. `favorite-open` reads its snapshot.

use std::path::PathBuf;
use std::time::Duration;

use agent_session_core::model::Reader;
use gpui_kit::*;

use crate::conversation::Card;
use crate::detail::DetailTab;
use crate::model::{MainView, Source};
use crate::{AppRoot, IndexStatus, actions, autoplay_wait};

type Step = Box<dyn FnOnce(&mut AppRoot, &mut Window, &mut Context<AppRoot>) -> bool>;

impl AppRoot {
    pub(crate) fn codex_autoplay(&self, window: &Window, cx: &mut Context<Self>) -> Task<()> {
        match std::env::var("ASM_CODEX_AUTOPLAY").as_deref() {
            Ok("read") => return self.codex_read_autoplay(window, cx),
            Ok("cache") => return self.codex_cache_autoplay(window, cx),
            Ok("favorite-save") => return self.codex_favorite_autoplay(true, window, cx),
            Ok("favorite-open") => return self.codex_favorite_autoplay(false, window, cx),
            _ => {}
        }
        let session = std::env::var("ASM_AUTOPLAY_SESSION").ok().filter(|v| !v.is_empty());
        let steps: Vec<(&str, Step)> = vec![
            // as it starts: with Claude's data only, what the app was plus the Source filter
            ("start", Box::new(|_, _, _| true)),
            ("table", Box::new(move |this, _, cx| this.tour_select(|row, _| row.is_codex() && session.as_deref().is_none_or(|s| row.session_id.native().starts_with(s)), cx))),
            ("metadata", Box::new(|this, _, cx| {
                let codex = this.selected.as_ref().is_some_and(|r| r.is_codex());
                this.set_detail_tab(DetailTab::Metadata, cx);
                codex
            })),
            ("cannot-resume", Box::new(|this, window, cx| {
                if !this.tour_select(|row, a| row.is_codex() && a.copy_resume.is_err(), cx) {
                    return false;
                }
                this.set_detail_tab(DetailTab::Metadata, cx);
                // refused: says why in a notice, copies nothing
                if this.detail.actions.copy_resume.is_err() {
                    this.copy_resume(None, window, cx);
                }
                true
            })),
            ("cost", Box::new(|this, _, cx| {
                this.set_detail_tab(DetailTab::Cost, cx);
                this.selected.as_ref().is_some_and(|r| r.is_codex())
            })),
            ("codex-only", Box::new(|this, _, cx| {
                this.set_detail_tab(DetailTab::Conversation, cx);
                this.set_source(Source::Codex, cx);
                true
            })),
            ("usage-codex", Box::new(|this, window, cx| {
                this.set_view(MainView::Usage, window, cx);
                true
            })),
        ];
        cx.spawn_in(window, async move |this, cx| {
            for _ in 0..3000 {
                let scanning = this.update(cx, |this, _| matches!(this.index_status, IndexStatus::Loading | IndexStatus::Scanning { .. }) || this.scan_in_flight);
                if !scanning.unwrap_or(false) {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(100)).await;
            }
            cx.background_executor().timer(Duration::from_millis(800)).await;
            for (name, step) in steps {
                let Ok(ran) = this.update_in(cx, |this, window, cx| step(this, window, cx)) else { return };
                if !ran {
                    println!("autoplay-codex: {name} skipped");
                    continue;
                }
                this.update(cx, |this, cx| {
                    if let Some(row) = &this.selected {
                        let a = &this.detail.actions;
                        println!("codex-tour: {name} {} resume={}", row.id, a.resume.clone().unwrap_or_else(|| a.copy_resume.clone().err().unwrap_or_default().to_string()));
                    }
                    cx.notify();
                })
                .ok();
                cx.background_executor().timer(Duration::from_millis(900)).await;
                println!("autoplay-codex: {name}");
                cx.background_executor().timer(Duration::from_millis(1500)).await;
            }
            println!("autoplay-codex: done");
        })
    }

    fn codex_read_autoplay(&self, window: &Window, cx: &mut Context<Self>) -> Task<()> {
        let session = std::env::var("ASM_AUTOPLAY_SESSION").unwrap_or_default();
        let query = std::env::var("ASM_AUTOPLAY_QUERY").unwrap_or_default();
        let fork = std::env::var("ASM_AUTOPLAY_FORK").unwrap_or_default();
        let history = std::env::var("ASM_AUTOPLAY_HISTORY").unwrap_or_default();
        let export = std::env::var_os("ASM_AUTOPLAY_EXPORT").map(PathBuf::from);
        let destination = export.clone();
        let steps: Vec<(&str, Step)> = vec![
            ("conversation", Box::new(move |this, _, cx| {
                this.set_detail_tab(DetailTab::Conversation, cx);
                this.tour_select(|row, _| row.reader == Reader::CodexHistory && row.session_id.native().starts_with(&session), cx)
            })),
            ("search-hit", Box::new(move |this, window, cx| {
                this.set_query(&query, window, cx);
                !query.is_empty()
            })),
            ("next-hit", Box::new(|this, _, cx| {
                this.step_hit(true, cx);
                true
            })),
            ("export", Box::new(move |this, window, cx| {
                if destination.as_ref().is_none_or(|dest| dest.exists()) {
                    return false;
                }
                this.export_transcript_to(None, destination, window, cx);
                true
            })),
            ("fork-gap", Box::new(move |this, window, cx| {
                this.set_query("", window, cx);
                this.tour_select(|row, _| row.session_id.native().starts_with(&fork) && row.codex_history_view().is_some_and(|view| view.gap.is_some()), cx)
            })),
            ("history", Box::new(move |this, _, cx| {
                this.tour_select(|row, _| row.reader == Reader::History && row.session_id.native().starts_with(&history), cx)
            })),
        ];
        cx.spawn_in(window, async move |this, cx| {
            if !autoplay_wait(&this, cx, 6000, |this, _| !matches!(this.index_status, IndexStatus::Loading | IndexStatus::Scanning { .. }) && !this.scan_in_flight).await {
                println!("autoplay-codex: failed waiting for the index");
                return;
            }
            for (name, step) in steps {
                let Ok(ran) = this.update_in(cx, |this, window, cx| step(this, window, cx)) else { return };
                let settled = ran && autoplay_wait(&this, cx, 200, |this, _| {
                    this.detail_settled() && !this.search_pending && match name {
                        "search-hit" => this.detail.hit_position().is_some_and(|(pos, total)| pos == 1 && total > 1),
                        "next-hit" => this.detail.hit_position().is_some_and(|(pos, _)| pos == 2),
                        "export" => export.as_ref().and_then(|p| p.metadata().ok()).is_some_and(|m| m.len() > 0),
                        "fork-gap" => this.detail.view.as_ref().is_some_and(|v| v.notes.iter().any(|n| n.starts_with("Earlier conversation"))),
                        "history" => this.detail.view.as_ref().is_some_and(|v| v.history && !v.cards.is_empty()),
                        _ => this.detail.has_conversation(),
                    }
                }).await;
                if !settled {
                    println!("autoplay-codex: failed {name}");
                    return;
                }
                this.update(cx, |this, _| {
                    if let Some(row) = &this.selected {
                        println!("codex-tour: {name} {} hits={:?}", row.id, this.detail.hit_position());
                    }
                }).ok();
                cx.background_executor().timer(Duration::from_millis(300)).await;
                println!("autoplay-codex: {name}");
                cx.background_executor().timer(Duration::from_millis(1500)).await;
            }
            println!("autoplay-codex: done");
        })
    }

    fn codex_cache_autoplay(&self, window: &Window, cx: &mut Context<Self>) -> Task<()> {
        let drop = std::env::var("ASM_AUTOPLAY_SESSION").unwrap_or_default();
        let mut steps = vec![
            ("cache-drop", drop.clone()),
            // the same thread at the top: what was compared, above the cards (agy-p3-app)
            ("cache-drop-note", drop),
            ("cache-hit", std::env::var("ASM_AUTOPLAY_CACHE_HIT").unwrap_or_default()),
        ];
        if let Ok(session) = std::env::var("ASM_AUTOPLAY_CACHE_PARTIAL") && !session.is_empty() {
            steps.push(("cache-partial", session));
        }
        cx.spawn_in(window, async move |this, cx| {
            if !autoplay_wait(&this, cx, 6000, |this, _| matches!(this.index_status, IndexStatus::Idle(_)) && !this.scan_in_flight).await {
                println!("autoplay-codex: failed waiting for the index");
                return;
            }
            for (name, session) in steps {
                let selected = this.update(cx, |this, cx| {
                    this.set_detail_tab(DetailTab::Conversation, cx);
                    !session.is_empty() && this.tour_select(|row, _| {
                        row.reader == Reader::CodexHistory && row.session_id.native().starts_with(&session)
                    }, cx)
                });
                if !matches!(selected, Ok(true)) || !autoplay_wait(&this, cx, 200, |this, _| this.detail.has_conversation()).await {
                    println!("autoplay-codex: failed opening {name} {session}");
                    return;
                }
                let shown = this.update(cx, |this, cx| {
                    let Some(view) = &this.detail.view else { return false };
                    if name == "cache-drop-note" {
                        let Some(note) = view.notes.iter().find(|note| !note.starts_with("No ") && note.contains(" of 10k tokens or more across ")) else { return false };
                        println!("codex-tour: {name} {session} | {note}");
                        this.detail.list.scroll_to(gpui_kit::ListOffset::default());
                        cx.notify();
                        return true;
                    }
                    let no_drop = view.notes.iter().find(|note| note.starts_with("No cache read drops"));
                    let target = view.cards.iter().enumerate().find_map(|(ix, card)| {
                        let Card::Turn(turn) = card else { return None };
                        let stats = turn.cache_read_stats.as_ref()?;
                        let evidence = match name {
                            "cache-drop" => turn.cache_read_notes.iter().find(|note| note.starts_with("Cache read drop")),
                            "cache-hit" if !stats.starts_with("Cache hit 0.0%") && !stats.starts_with("Cache hit —") => no_drop,
                            "cache-partial" if stats.starts_with("Cache hit — · ≥") => {
                                turn.cache_read_notes.iter().find(|note| note.contains("thread rolled back"))
                            }
                            _ => None,
                        };
                        evidence.map(|note| (ix, stats, note))
                    });
                    let Some((ix, stats, note)) = target else { return false };
                    println!("codex-tour: {name} {session} card={} {stats} | {note}", ix + 1);
                    this.detail.scroll_to_card(ix);
                    cx.notify();
                    true
                });
                if !matches!(shown, Ok(true)) {
                    println!("autoplay-codex: failed finding a card for {name} {session}");
                    return;
                }
                cx.background_executor().timer(Duration::from_millis(300)).await;
                println!("autoplay-codex: {name}");
                cx.background_executor().timer(Duration::from_millis(1500)).await;
            }
            println!("autoplay-codex: done");
        })
    }

    fn codex_favorite_autoplay(&self, save: bool, window: &Window, cx: &mut Context<Self>) -> Task<()> {
        let session = std::env::var("ASM_AUTOPLAY_SESSION").unwrap_or_default();
        let query = std::env::var("ASM_AUTOPLAY_QUERY").unwrap_or_default();
        let export = std::env::var_os("ASM_AUTOPLAY_EXPORT").map(PathBuf::from);
        cx.spawn_in(window, async move |this, cx| {
            if session.is_empty() || !autoplay_wait(&this, cx, 6000, |this, _| matches!(this.index_status, IndexStatus::Idle(_)) && !this.scan_in_flight).await {
                println!("autoplay-codex-favorite: failed waiting for the index or session id");
                return;
            }
            let selected = this.update(cx, |this, cx| {
                this.set_detail_tab(DetailTab::Conversation, cx);
                this.tour_select(|row, actions| row.session_id.native() == session && row.favorite != save && actions.export.is_ok(), cx)
            });
            if !matches!(selected, Ok(true)) || !autoplay_wait(&this, cx, 200, |this, _| this.detail.has_conversation()).await {
                println!("autoplay-codex-favorite: failed opening {session}");
                return;
            }
            if save {
                this.update_in(cx, |_, window, cx| window.dispatch_action(Box::new(crate::ToggleFavorite), cx)).ok();
            }
            if !autoplay_wait(&this, cx, 600, |this, _| {
                this.detail_settled() && this.detail.has_conversation() && this.detail.actions.export.is_ok()
                    && this.selected.as_ref().is_some_and(|row| row.favorite && row.codex_history_view().is_some_and(|view| view.snapshot.is_some()))
            }).await {
                println!("autoplay-codex-favorite: failed loading snapshot {session}");
                return;
            }
            println!("autoplay-codex-favorite: {}", if save { "saved" } else { "opened" });
            if let Some(destination) = export {
                if destination.exists() {
                    println!("autoplay-codex-favorite: failed export destination exists");
                    return;
                }
                this.update_in(cx, |this, window, cx| this.export_transcript_to(None, Some(destination.clone()), window, cx)).ok();
                if !autoplay_wait(&this, cx, 200, |_, _| destination.metadata().is_ok_and(|m| m.len() > 0)).await {
                    println!("autoplay-codex-favorite: failed export");
                    return;
                }
                println!("autoplay-codex-favorite: exported");
            }
            if !query.is_empty() {
                this.update_in(cx, |this, window, cx| this.set_query(&query, window, cx)).ok();
                if !autoplay_wait(&this, cx, 200, |this, _| !this.search_pending && this.detail_settled() && this.detail.hit_position().is_some()).await {
                    println!("autoplay-codex-favorite: failed search");
                    return;
                }
                println!("autoplay-codex-favorite: searched");
            }
            println!("autoplay-codex-favorite: done");
        })
    }

    /// Select the first listed row `pick` takes, given what it allows; false when none does.
    fn tour_select(&mut self, pick: impl Fn(&crate::model::SessionRow, &actions::SessionActions) -> bool, cx: &mut Context<Self>) -> bool {
        let delegate = self.table.read(cx).delegate();
        let found = (0..delegate.ix.len()).find(|ix| {
            let row = delegate.row(*ix);
            row.is_codex() && pick(row, &delegate.menu_actions(*ix))
        });
        match found {
            Some(ix) => {
                self.table.update(cx, |table, cx| table.scroll_to_row(ix, cx));
                self.select_row(ix, cx);
                true
            }
            None => false,
        }
    }
}
