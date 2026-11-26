//! `ASM_AGY_AUTOPLAY=1`: a scripted tour of Antigravity CLI (`agy`) conversations in the app,
//! for `scripts/screenshot-agy.sh`. The app drives itself and prints `autoplay-agy: <step>` once
//! a step has settled (`<step> skipped` when there is nothing to show), then holds it for the
//! capture. Nothing is typed, and the clipboard is never written: Copy resume is only run on a
//! conversation that cannot be resumed, which copies nothing and says why. The context menus are
//! opened by a right click the app sends itself at the row (`right_click`), not by the system.
//! As in every tour but the menu bar one, the app does not take the foreground or the key window
//! (launch.rs): keys someone types meanwhile stay in their own app instead of switching views here.
//!
//! Steps: `start` (the table as it starts), `agy-only` (Source = Antigravity, its first row
//! selected: the Conversation note), `mixed` (Source = All, the project with the most rows that
//! has sessions of all three sources, one of its agy rows selected), `resumable` (an agy row
//! that can be resumed, its Metadata), `cannot-resume` (one that cannot, its Metadata with the
//! reason, and the reason Copy resume gives), `menu-resumable` and `menu-cannot-resume` (the
//! context menu of each: what is greyed out and why), `usage-agy` (the Usage view with Source =
//! Antigravity). `ASM_AUTOPLAY_SESSION` / `ASM_AUTOPLAY_BLOCKED` (a native id prefix) pick the
//! rows of `resumable` / `cannot-resume`. `ASM_AGY_AUTOPLAY=read` is the reading tour
//! (`agy_read_autoplay`), `ASM_AGY_AUTOPLAY=fav` the favorites one (`agy_favorite_autoplay`),
//! `ASM_AGY_AUTOPLAY=cache` the cache one (`agy_cache_autoplay`).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use agent_session_core::model::Provider;
use gpui_kit::*;

use crate::detail::DetailTab;
use crate::model::{MainView, SessionRow, Source};
use crate::{AppRoot, IndexStatus, actions, autoplay_wait};

type Step = Box<dyn FnOnce(&mut AppRoot, &mut Window, &mut Context<AppRoot>) -> bool>;

/// What a step does once its frame is drawn: right-click the selected row.
#[derive(Clone, Copy, PartialEq)]
enum Then {
    Hold,
    OpenMenu,
}

impl AppRoot {
    pub(crate) fn agy_autoplay(&mut self, window: &Window, cx: &mut Context<Self>) -> Task<()> {
        let prefix = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
        let (wanted, blocked) = (prefix("ASM_AUTOPLAY_SESSION"), prefix("ASM_AUTOPLAY_BLOCKED"));
        let picks = |wanted: Option<String>| move |row: &SessionRow| wanted.as_deref().is_none_or(|p| row.session_id.native().starts_with(p));
        let (resumable, cannot) = (picks(wanted), picks(blocked));
        let (resumable_again, cannot_again) = (resumable.clone(), cannot.clone());
        // the rows' places on screen, for the right clicks of the menu steps
        self.table.update(cx, |table, _| table.delegate_mut().row_bounds = Some(Rc::new(RefCell::new(HashMap::new()))));
        let steps: Vec<(&str, Then, Step)> = vec![
            ("start", Then::Hold, Box::new(|_, _, _| true)),
            ("agy-only", Then::Hold, Box::new(|this, _, cx| {
                this.set_source(Source::Agy, cx);
                this.agy_select(|_, _| true, cx)
            })),
            ("mixed", Then::Hold, Box::new(|this, _, cx| {
                this.set_source(Source::All, cx);
                let Some(key) = this.mixed_project(cx) else { return false };
                this.set_project(Some(key), cx);
                this.agy_select(|_, _| true, cx)
            })),
            ("resumable", Then::Hold, Box::new(move |this, _, cx| {
                this.set_project(None, cx);
                let found = this.agy_select(|row, a| resumable(row) && a.copy_resume.is_ok(), cx);
                this.set_detail_tab(DetailTab::Metadata, cx);
                found
            })),
            ("cannot-resume", Then::Hold, Box::new(move |this, window, cx| {
                if !this.agy_select(|row, a| cannot(row) && a.copy_resume.is_err(), cx) {
                    return false;
                }
                this.set_detail_tab(DetailTab::Metadata, cx);
                // refused: says why in a notice, copies nothing
                if this.detail.actions.copy_resume.is_err() {
                    this.copy_resume(None, window, cx);
                }
                true
            })),
            ("menu-resumable", Then::OpenMenu, Box::new(move |this, _, cx| {
                this.set_detail_tab(DetailTab::Conversation, cx);
                this.agy_select(|row, a| resumable_again(row) && a.copy_resume.is_ok(), cx)
            })),
            ("menu-cannot-resume", Then::OpenMenu, Box::new(move |this, _, cx| this.agy_select(|row, a| cannot_again(row) && a.copy_resume.is_err(), cx))),
            ("usage-agy", Then::Hold, Box::new(|this, window, cx| {
                this.set_source(Source::Agy, cx);
                this.set_view(MainView::Usage, window, cx);
                true
            })),
        ];
        cx.spawn_in(window, async move |this, cx| {
            if !autoplay_wait(&this, cx, 6000, |this, _| matches!(this.index_status, IndexStatus::Idle(_)) && !this.scan_in_flight).await {
                println!("autoplay-agy: failed waiting for the index");
                return;
            }
            cx.background_executor().timer(Duration::from_millis(800)).await;
            for (name, then, step) in steps {
                let Ok(ran) = this.update_in(cx, |this, window, cx| step(this, window, cx)) else { return };
                if !ran {
                    println!("autoplay-agy: {name} skipped");
                    continue;
                }
                this.update(cx, |this, cx| {
                    if let Some(row) = &this.selected {
                        let a = &this.detail.actions;
                        let resume = a.resume.clone().unwrap_or_else(|| a.copy_resume.clone().err().unwrap_or_default().to_string());
                        println!("agy-tour: {name} {} kind={} resume={resume}", row.id, row.kind.short());
                    }
                    cx.notify();
                })
                .ok();
                cx.background_executor().timer(Duration::from_millis(900)).await;
                if then == Then::OpenMenu {
                    // the row is drawn where the step scrolled it: right-click it there
                    let at = this.update(cx, |this, cx| this.selected_row_point(cx)).ok().flatten();
                    let Some(position) = at else {
                        println!("autoplay-agy: failed finding the row of {name}");
                        return;
                    };
                    cx.update(|window, cx| right_click(window, position, cx)).ok();
                    cx.background_executor().timer(Duration::from_millis(600)).await;
                }
                println!("autoplay-agy: {name}");
                cx.background_executor().timer(Duration::from_millis(1500)).await;
            }
            println!("autoplay-agy: done");
        })
    }

    /// `ASM_AGY_AUTOPLAY=read`: reading agy conversations (agy-p2-app). Steps: `search` (not
    /// captured: Source = Antigravity, a regex search of `ASM_AUTOPLAY_QUERY` in every scope),
    /// `read-search` (the agy row with the most hits opened on its first), `read-next-hit` (`n`
    /// until a hit in a call, at most five times), `labels-menu` and `labels-menu-short` (the
    /// Labels menu opened by a click the app sends itself, in the window as it is, then in one
    /// 440 px tall, too short to show it whole), `read-empty` (a conversation whose log is empty), `read-nolog` (one without a log),
    /// `read-history` (one of which only follow-up prompts are left), `status-bar` (Source = All,
    /// the status bar at the window's default width).
    pub(crate) fn agy_read_autoplay(&mut self, window: &Window, cx: &mut Context<Self>) -> Task<()> {
        let query = std::env::var("ASM_AUTOPLAY_QUERY").ok().filter(|q| !q.is_empty()).unwrap_or_else(|| "README".into());
        self.labels_bounds = Some(Rc::new(std::cell::Cell::new(None)));
        let tall = window.bounds().size;
        let short = size(tall.width, px(440.));
        type Ready = Box<dyn Fn(&AppRoot) -> bool>;
        let steps: Vec<(&str, Step, Ready)> = vec![
            ("search", Box::new(move |this, window, cx| {
                this.set_source(Source::Agy, cx);
                this.search_opts = crate::search::SearchOptions {
                    mode: crate::search::SearchMode::Regex,
                    scope: crate::model::ScopeSet { user: true, assistant: true, tools: true },
                    ..Default::default()
                };
                this.set_query(&query, window, cx);
                true
            }), Box::new(|this| this.search_summary.is_some() && !this.search_pending)),
            ("read-search", Box::new(|this, _, cx| {
                this.set_detail_tab(DetailTab::Conversation, cx);
                let delegate = this.table.read(cx).delegate();
                let most = (0..delegate.ix.len()).max_by_key(|ix| delegate.hit(&delegate.row(*ix).id).map_or(0, |h| h.count));
                let Some(ix) = most else { return false };
                this.table.update(cx, |table, cx| table.scroll_to_row(ix, cx));
                this.select_row(ix, cx);
                true
            }), Box::new(|this| this.detail_settled() && this.detail.hit_position().is_some_and(|(at, _)| at == 1))),
            ("read-next-hit", Box::new(|this, _, cx| {
                for _ in 0..5 {
                    this.step_hit(true, cx);
                    if this.detail.current_tool_part().is_some() {
                        break;
                    }
                }
                true
            }), Box::new(|this| this.detail.hit_position().is_some_and(|(at, _)| at > 1))),
            ("labels-menu", Box::new(|_, _, _| true), Box::new(|_| true)),
            ("labels-menu-short", Box::new(move |_, window, _| {
                window.resize(short);
                true
            }), Box::new(|_| true)),
            ("read-empty", Box::new(move |this, window, cx| {
                window.resize(tall);
                this.set_query("", window, cx);
                this.agy_select(|row, _| row.agy_log().is_some() && row.agy.as_ref().is_some_and(|s| s.file_size == Some(0)), cx)
            }), Box::new(|this| this.detail_settled() && this.detail.view.as_ref().is_some_and(|v| v.empty_note.is_some()))),
            ("read-nolog", Box::new(|this, _, cx| {
                this.agy_select(|row, _| row.reader == agent_session_core::model::Reader::Unsupported && row.kind != crate::model::Kind::History, cx)
            }), Box::new(|this| matches!(this.detail.load, crate::detail::Load::Unreadable(_)))),
            ("read-history", Box::new(|this, _, cx| {
                this.agy_select(|row, _| row.reader == agent_session_core::model::Reader::AgyHistory, cx)
            }), Box::new(|this| this.detail_settled() && this.detail.view.as_ref().is_some_and(|v| v.history))),
            ("status-bar", Box::new(|this, _, cx| {
                this.set_source(Source::All, cx);
                true
            }), Box::new(|_| true)),
        ];
        cx.spawn_in(window, async move |this, cx| {
            if !autoplay_wait(&this, cx, 6000, |this, _| matches!(this.index_status, IndexStatus::Idle(_)) && !this.scan_in_flight).await {
                println!("autoplay-agy: failed waiting for the index");
                return;
            }
            cx.background_executor().timer(Duration::from_millis(800)).await;
            for (name, step, ready) in steps {
                let Ok(ran) = this.update_in(cx, |this, window, cx| step(this, window, cx)) else { return };
                if !ran {
                    println!("autoplay-agy: {name} skipped");
                    continue;
                }
                if !autoplay_wait(&this, cx, 600, |this, _| ready(this)).await {
                    println!("autoplay-agy: failed {name}");
                    return;
                }
                cx.background_executor().timer(Duration::from_millis(900)).await;
                if name.starts_with("labels-menu") {
                    // a click on Labels where it was last drawn opens its menu
                    let at = this.update(cx, |this, _| this.labels_bounds.as_ref().and_then(|b| b.get())).ok().flatten();
                    let Some(bounds) = at else {
                        println!("autoplay-agy: failed finding Labels");
                        return;
                    };
                    cx.update(|window, cx| click(window, bounds.center(), MouseButton::Left, cx)).ok();
                    cx.background_executor().timer(Duration::from_millis(700)).await;
                }
                this.update(cx, |this, _| {
                    let row = this.selected.as_ref().map(|r| r.id.to_string()).unwrap_or_default();
                    let summary = this.detail.view.as_ref().map(|v| v.summary.to_string()).unwrap_or_default();
                    println!("agy-tour: {name} {row} hits={:?} part={:?} {summary}", this.detail.hit_position(), this.detail.current_tool_part());
                })
                .ok();
                println!("autoplay-agy: {name}");
                cx.background_executor().timer(Duration::from_millis(1500)).await;
                if name.starts_with("labels-menu") {
                    // a click on the status bar, outside the menu, closes it
                    cx.update(|window, cx| {
                        let size = window.viewport_size();
                        click(window, point(size.width / 2., size.height - px(8.)), MouseButton::Left, cx);
                    })
                    .ok();
                    cx.background_executor().timer(Duration::from_millis(400)).await;
                }
            }
            println!("autoplay-agy: done");
        })
    }

    /// `ASM_AGY_AUTOPLAY=fav`: an agy conversation kept as a favorite (agy-p2-fav). Steps:
    /// `fav-star` (Source = Antigravity, the conversation `ASM_AUTOPLAY_SESSION` names, or the
    /// first one with a log, made a favorite: the star in its header), `fav-cleaned` (after the
    /// script has taken the original out of its clone of agy's root and made the file
    /// `ASM_AGY_FAV_GATE`, a scan: the favorite's row and its Metadata, which agy can no longer
    /// resume), `fav-hit` (a regex search of `ASM_AUTOPLAY_QUERY` in every scope, the favorite
    /// opened on its first hit, then `n` to the next), `fav-confirm` (once the script has made
    /// `<gate>-confirm` and the user has still been idle 25 s right before, Favorite again: the
    /// confirmation before its last copy goes to the trash, left open; the script quits the app,
    /// so nothing is trashed). Prints
    /// `agy-fav: <native id>` once the favorite is saved: the conversation to clean up.
    pub(crate) fn agy_favorite_autoplay(&mut self, window: &Window, cx: &mut Context<Self>) -> Task<()> {
        let wanted = std::env::var("ASM_AUTOPLAY_SESSION").ok().filter(|v| !v.is_empty());
        let query = std::env::var("ASM_AUTOPLAY_QUERY").ok().filter(|q| !q.is_empty()).unwrap_or_else(|| "README".into());
        let gate = std::env::var_os("ASM_AGY_FAV_GATE").filter(|v| !v.is_empty()).map(std::path::PathBuf::from);
        cx.spawn_in(window, async move |this, cx| {
            let fail = |what: &str| println!("autoplay-agy: failed {what}");
            let Some(gate) = gate else { return fail("without ASM_AGY_FAV_GATE") };
            if !autoplay_wait(&this, cx, 6000, |this, _| matches!(this.index_status, IndexStatus::Idle(_)) && !this.scan_in_flight).await {
                return fail("waiting for the index");
            }
            cx.background_executor().timer(Duration::from_millis(800)).await;
            let shown = |name: &str, this: &AppRoot| {
                let row = this.selected.as_ref().map(|r| r.id.to_string()).unwrap_or_default();
                let a = &this.detail.actions;
                println!("agy-tour: {name} {row} favorite={:?} hits={:?} reveal={:?} resume={:?}", this.selected.as_ref().map(|r| r.favorite), this.detail.hit_position(), a.reveal_path, a.copy_resume);
            };

            // fav-star
            let picked = this.update_in(cx, |this, window, cx| {
                this.set_source(Source::Agy, cx);
                this.set_detail_tab(DetailTab::Conversation, cx);
                let pick = |row: &SessionRow, a: &actions::SessionActions| !row.favorite && a.favorite.is_ok() && wanted.as_deref().is_none_or(|p| row.session_id.native().starts_with(p));
                if !this.agy_select(pick, cx) {
                    return None;
                }
                let id = this.selected.as_ref()?.id.to_string();
                this.favorite_session(&id, window, cx);
                Some(id)
            }).ok().flatten();
            let Some(id) = picked else { return fail("finding an agy conversation to favorite") };
            if !autoplay_wait(&this, cx, 600, |this, _| this.selected.as_ref().is_some_and(|r| r.id == id && r.favorite) && this.detail_settled()).await {
                return fail("fav-star");
            }
            cx.background_executor().timer(Duration::from_millis(900)).await;
            this.update(cx, |this, _| {
                shown("fav-star", this);
                println!("agy-fav: {}", this.selected.as_ref().map(|r| r.session_id.native().to_string()).unwrap_or_default());
            }).ok();
            println!("autoplay-agy: fav-star");

            // fav-cleaned: the script removes the original, then makes the gate
            for _ in 0..6000 {
                if gate.exists() {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(100)).await;
            }
            if !gate.exists() {
                return fail("waiting for the gate");
            }
            let scans = this.update(cx, |this, _| {
                this.store.request(crate::store::StoreRequest::Scan { quiet: false });
                this.scans_done
            }).unwrap_or_default();
            if !autoplay_wait(&this, cx, 6000, |this, _| this.scans_done > scans && !this.scan_in_flight).await {
                return fail("the scan after the cleanup");
            }
            let select = |this: &mut AppRoot, cx: &mut Context<AppRoot>| {
                let at = this.table.read(cx).delegate().position_of(&id);
                if let Some(ix) = at {
                    this.table.update(cx, |table, cx| table.scroll_to_row(ix, cx));
                    this.select_row(ix, cx);
                }
                at.is_some()
            };
            // its Metadata: the reason agy can no longer resume it, and where the favorite is
            let found = this.update(cx, |this, cx| {
                this.set_detail_tab(DetailTab::Metadata, cx);
                select(this, cx)
            });
            if !found.unwrap_or(false) {
                return fail("finding the favorite after the cleanup");
            }
            if !autoplay_wait(&this, cx, 600, |this, _| this.detail_settled() && this.selected.as_ref().is_some_and(|r| r.favorite) && this.detail.actions.copy_resume.is_err()).await {
                return fail("fav-cleaned");
            }
            cx.background_executor().timer(Duration::from_millis(900)).await;
            this.update(cx, |this, _| shown("fav-cleaned", this)).ok();
            println!("autoplay-agy: fav-cleaned");
            cx.background_executor().timer(Duration::from_millis(1500)).await;

            // fav-hit
            this.update_in(cx, |this, window, cx| {
                this.set_detail_tab(DetailTab::Conversation, cx);
                this.search_opts = crate::search::SearchOptions {
                    mode: crate::search::SearchMode::Regex,
                    scope: crate::model::ScopeSet { user: true, assistant: true, tools: true },
                    ..Default::default()
                };
                this.set_query(&query, window, cx);
            }).ok();
            if !autoplay_wait(&this, cx, 600, |this, _| this.search_summary.is_some() && !this.search_pending).await {
                return fail("the search");
            }
            if !this.update(cx, |this, cx| select(this, cx)).unwrap_or(false) {
                return fail("finding the favorite in the search");
            }
            if !autoplay_wait(&this, cx, 600, |this, _| this.detail_settled() && this.detail.hit_position().is_some_and(|(at, _)| at == 1)).await {
                return fail("the favorite's first hit");
            }
            this.update(cx, |this, cx| this.step_hit(true, cx)).ok();
            if !autoplay_wait(&this, cx, 100, |this, _| this.detail.hit_position().is_some_and(|(at, n)| at == 2 || n == 1)).await {
                return fail("the favorite's next hit");
            }
            cx.background_executor().timer(Duration::from_millis(900)).await;
            this.update(cx, |this, _| shown("fav-hit", this)).ok();
            println!("autoplay-agy: fav-hit");
            cx.background_executor().timer(Duration::from_millis(1500)).await;

            // fav-confirm: agy no longer has the log it was saved from. macOS brings the app to the
            // front when the sheet opens, so the script makes `<gate>-confirm` only once the user
            // has been idle a while
            let confirm_gate = std::path::PathBuf::from(format!("{}-confirm", gate.display()));
            // as long as the script waits for the user (30 minutes)
            for _ in 0..18000 {
                if confirm_gate.exists() {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(100)).await;
            }
            if !confirm_gate.exists() {
                return fail("waiting for the confirmation's gate");
            }
            // ...and checks it again right before: the user may have come back since
            let mut idle = None;
            for _ in 0..1800 {
                idle = cx.background_executor().spawn(async { user_idle_seconds() }).await;
                if idle.is_none_or(|seconds| seconds >= 25) {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
            match idle {
                None => return fail("reading the user's idle time"),
                Some(seconds) if seconds < 25 => return fail("waiting for the user to be idle"),
                Some(seconds) => println!("agy-fav: the user idle for {seconds} s right before the confirmation"),
            }
            this.update_in(cx, |this, window, cx| this.favorite_session(&id, window, cx)).ok();
            cx.background_executor().timer(Duration::from_millis(1500)).await;
            this.update(cx, |this, _| shown("fav-confirm", this)).ok();
            println!("autoplay-agy: fav-confirm");
            cx.background_executor().timer(Duration::from_millis(1500)).await;
            println!("autoplay-agy: done");
        })
    }

    /// Select the first listed agy row `pick` takes, given what it allows; false when none does.
    /// `ASM_AGY_AUTOPLAY=cache`: agy's cache read drops on its turn cards (agy-p3-cache), under
    /// Source = Antigravity on the Conversation tab. Steps, each on the agy row whose native id
    /// starts with its variable (`skipped` when unset): `cache-drop` (`ASM_AUTOPLAY_SESSION`)
    /// scrolled to the first card with a drop of unknown cause, `cache-switch`
    /// (`ASM_AUTOPLAY_SWITCH`) to the first card with a model change, `cache-none`
    /// (`ASM_AUTOPLAY_CACHE_NONE`) at its top, which says no drop across the pairs compared,
    /// nothing compared, or a subagent's.
    pub(crate) fn agy_cache_autoplay(&mut self, window: &Window, cx: &mut Context<Self>) -> Task<()> {
        let prefix = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
        let steps = [
            ("cache-drop", prefix("ASM_AUTOPLAY_SESSION")),
            ("cache-switch", prefix("ASM_AUTOPLAY_SWITCH")),
            ("cache-none", prefix("ASM_AUTOPLAY_CACHE_NONE")),
        ];
        cx.spawn_in(window, async move |this, cx| {
            if !autoplay_wait(&this, cx, 6000, |this, _| matches!(this.index_status, IndexStatus::Idle(_)) && !this.scan_in_flight).await {
                println!("autoplay-agy: failed waiting for the index");
                return;
            }
            this.update(cx, |this, cx| this.set_source(Source::Agy, cx)).ok();
            cx.background_executor().timer(Duration::from_millis(800)).await;
            for (name, wanted) in steps {
                let Some(wanted) = wanted else {
                    println!("autoplay-agy: {name} skipped");
                    continue;
                };
                let selected = this.update(cx, |this, cx| {
                    this.set_detail_tab(DetailTab::Conversation, cx);
                    this.agy_select(|row, _| row.session_id.native().starts_with(&wanted), cx)
                });
                if !matches!(selected, Ok(true)) || !autoplay_wait(&this, cx, 600, |this, _| this.detail_settled() && this.detail.has_conversation()).await {
                    println!("autoplay-agy: failed opening {name} {wanted}");
                    return;
                }
                let shown = this.update(cx, |this, cx| {
                    let view = this.detail.view.as_ref()?;
                    let found = view.cards.iter().enumerate().find_map(|(ix, card)| {
                        let crate::conversation::Card::Turn(turn) = card else { return None };
                        let note = match name {
                            "cache-drop" => turn.cache_read_notes.iter().find(|n| n.starts_with("Cache read drop") && n.ends_with("cause unknown")),
                            "cache-switch" => turn.cache_read_notes.iter().find(|n| n.contains("model changed")),
                            _ => view.notes.first().filter(|_| turn.cache_read_stats.is_some()),
                        }?;
                        Some((ix, turn.cache_read_stats.clone().unwrap_or_default(), note.clone()))
                    });
                    let (ix, stats, note) = found?;
                    println!("agy-tour: {name} {wanted} card={} {stats} | {note}", ix + 1);
                    if name == "cache-none" {
                        this.detail.scroll_to_card(0);
                    } else {
                        this.detail.scroll_to_card(ix);
                    }
                    cx.notify();
                    Some(())
                });
                if !matches!(shown, Ok(Some(()))) {
                    println!("autoplay-agy: failed finding a card for {name} {wanted}");
                    return;
                }
                cx.background_executor().timer(Duration::from_millis(900)).await;
                println!("autoplay-agy: {name}");
                cx.background_executor().timer(Duration::from_millis(1500)).await;
            }
            println!("autoplay-agy: done");
        })
    }

    fn agy_select(&mut self, pick: impl Fn(&SessionRow, &actions::SessionActions) -> bool, cx: &mut Context<Self>) -> bool {
        let delegate = self.table.read(cx).delegate();
        let found = (0..delegate.ix.len()).find(|ix| {
            let row = delegate.row(*ix);
            row.is_agy() && pick(row, &delegate.menu_actions(*ix))
        });
        let Some(ix) = found else { return false };
        self.table.update(cx, |table, cx| table.scroll_to_row(ix, cx));
        self.select_row(ix, cx);
        true
    }

    /// The project with sessions of all three sources and the most rows of them.
    fn mixed_project(&self, cx: &App) -> Option<SharedString> {
        let mut by_key: HashMap<&SharedString, ([bool; 3], usize)> = HashMap::new();
        for row in &self.table.read(cx).delegate().rows {
            let entry = by_key.entry(&row.project_key).or_default();
            entry.0[match row.provider() { Provider::Claude => 0, Provider::Codex => 1, Provider::Agy => 2 }] = true;
            entry.1 += 1;
        }
        by_key.into_iter().filter(|(_, (seen, _))| seen.iter().all(|s| *s)).max_by_key(|(_, (_, n))| *n).map(|(key, _)| key.clone())
    }

    /// A point inside the selected row's Preview cell as last drawn.
    fn selected_row_point(&self, cx: &App) -> Option<Point<Pixels>> {
        let table = self.table.read(cx);
        let ix = table.selected_row()?;
        let bounds = table.delegate().row_bounds.as_ref()?.borrow().get(&ix).copied()?;
        Some(point(bounds.origin.x + px(60.), bounds.center().y))
    }
}

/// A right click at `position`, sent to the window as the system would: the table's row takes
/// it (and its context menu opens there). The mouse is moved there first, which the menu checks.
fn right_click(window: &mut Window, position: Point<Pixels>, cx: &mut App) {
    click(window, position, MouseButton::Right, cx);
}

/// A click of `button` at `position`, sent to the window as the system would, the mouse moved
/// there first.
pub(crate) fn click(window: &mut Window, position: Point<Pixels>, button: MouseButton, cx: &mut App) {
    let modifiers = Modifiers::default();
    window.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent { position, pressed_button: None, modifiers }), cx);
    window.dispatch_event(PlatformInput::MouseDown(MouseDownEvent { button, position, modifiers, click_count: 1, first_mouse: false }), cx);
    window.dispatch_event(PlatformInput::MouseUp(MouseUpEvent { button, position, modifiers, click_count: 1 }), cx);
}

/// Whole seconds since the user last touched the keyboard or mouse (`ioreg`); None when it cannot
/// be told.
fn user_idle_seconds() -> Option<u64> {
    let out = std::process::Command::new("ioreg").args(["-c", "IOHIDSystem"]).output().ok()?;
    hid_idle_seconds(&String::from_utf8_lossy(&out.stdout))
}

/// Whole seconds of the first `HIDIdleTime` (nanoseconds) in `ioreg -c IOHIDSystem`'s output.
fn hid_idle_seconds(ioreg: &str) -> Option<u64> {
    let value = ioreg.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        (key.trim_matches(|c: char| c == '|' || c.is_whitespace()) == "\"HIDIdleTime\"").then_some(value)
    })?;
    value.trim().parse::<u64>().ok().map(|ns| ns / 1_000_000_000)
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    /// `ioreg -c IOHIDSystem` gives the time since the last keyboard or mouse input in
    /// nanoseconds: whole seconds of it, from its first `HIDIdleTime`; none without one.
    #[test]
    fn idle_seconds_come_from_ioregs_hid_idle_time() {
        let out = "+-o IOHIDSystem  <class IOHIDSystem>\n    | | |   \"HIDIdleTime\" = 25999999999\n    | |   \"HIDIdleTime\" = 1\n";
        assert_eq!(hid_idle_seconds(out), Some(25));
        assert_eq!(hid_idle_seconds("    \"HIDIdleTime\" = 0\n"), Some(0));
        assert_eq!(hid_idle_seconds("    \"HIDIdleTimeDelta\" = 7\n"), None);
        assert_eq!(hid_idle_seconds("    \"HIDIdleTime\" = soon\n"), None);
        assert_eq!(hid_idle_seconds(""), None);
    }
}
