//! The Usage view's drawer: a click on a session of "Most expensive sessions" opens it on the
//! right, in the same panel the session table's detail pane is (`detail.rs`), without leaving
//! Usage. Only a click on the drawer's title goes on to the session table (`reveal_session`).
//!
//! The drawer has a `DetailState` of its own, so what the table has selected, opened and scrolled
//! is not touched. `AppRoot::shown_detail` / `shown_session` pick the one that is on screen by
//! view; its conversation is read on the reader thread's `ReadLane::Usage`, so a read of the
//! table's panel in flight is not superseded by it (nor the other way round).
//!
//! The drawer's session is kept when the view changes, not saved in `state.json`.

use std::sync::Arc;

use agent_session_core::format::fmt_usd;
use agent_session_core::model::{Provider, Reader, SessionId};
use gpui_kit::component::ResizableState;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;

use crate::AppRoot;
use crate::actions;
use crate::conversation::ConversationView;
use crate::detail::DetailState;
use crate::drilldown::GONE_NOTICE;
use crate::model::SessionRow;
use crate::store::ReadLane;
use crate::style::{self, FluentBuilder};
use crate::usage_data::{UsageTotals, coverage_note};

/// The drawer's title and ✕ (tests click them).
pub const DRAWER_TITLE_SELECTOR: &str = "usage-drawer-title";
pub const DRAWER_CLOSE_SELECTOR: &str = "usage-drawer-close";
/// The drawer's width until the user drags it, and the range it can be dragged in.
pub const DRAWER_MIN_W: f32 = 360.;
pub const DRAWER_MAX_W: f32 = 1200.;
/// What the Usage content on its left keeps at least.
pub const CONTENT_MIN_W: f32 = 320.;

pub struct UsageDrawer {
    /// The session last opened in it; kept while the drawer is closed (`⌘\` opens it again).
    pub session: Option<Arc<SessionRow>>,
    pub ledger_only: Option<SessionId>,
    /// Its tab, conversation and what is open in it: the detail panel's state.
    pub detail: DetailState,
    /// `Conversation` events of any other read are stale (`ReadLane::Usage`).
    pub seq: u64,
    pub open: bool,
    /// The width the drawer was dragged to (separate from the session table's detail panel).
    pub resizable: Entity<ResizableState>,
}

impl UsageDrawer {
    pub fn new(resizable: Entity<ResizableState>) -> Self {
        UsageDrawer { session: None, ledger_only: None, detail: DetailState::default(), seq: 0, open: false, resizable }
    }

    /// The session on screen is the one of row key `id`.
    pub fn row_key(&self) -> Option<&str> {
        self.session.as_ref().map(|row| row.id.as_ref()).or_else(|| self.ledger_only.as_ref().map(SessionId::row_key))
    }
}

impl AppRoot {
    /// A click on a session line in Usage: open it in the drawer, or swap the drawer to it. The
    /// one the drawer shows already stays as it is. A Codex thread or agy conversation may only
    /// exist in its ledger.
    pub(crate) fn open_in_drawer(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.table.read(cx).delegate().row_by_id(id).cloned() else {
            let session = SessionId::from_row_key(id);
            let in_ledger = match session.provider() {
                Provider::Codex => self.codex_usage.sessions.contains_key(session.native()),
                // agy's ledger is keyed by row key
                Provider::Agy => self.agy_usage.sessions.contains_key(id),
                Provider::Claude => false,
            };
            if in_ledger {
                self.show_ledger_owner(session);
                self.usage_drawer.open = true;
                self.focus_view(window, cx);
                cx.notify();
            } else {
                self.say(GONE_NOTICE, window, cx);
            }
            return;
        };
        let same = self.usage_drawer.row_key() == Some(id) && self.usage_drawer.session.is_some()
            && !matches!(self.usage_drawer.detail.load, crate::detail::Load::Failed(_));
        if !same {
            self.read_for_drawer(&row);
        }
        self.usage_drawer.detail.actions = actions::check(&row, &self.claude, &self.codex, &self.agy);
        println!("drawer: {}", row.short_id);
        self.usage_drawer.session = Some(row);
        self.usage_drawer.ledger_only = None;
        self.usage_drawer.open = true;
        self.request_api_cost();
        self.focus_view(window, cx);
        cx.notify();
    }

    fn show_ledger_owner(&mut self, id: SessionId) {
        println!("drawer: {} · ledger only", id.row_key());
        self.usage_drawer.session = None;
        self.usage_drawer.detail = DetailState::default();
        self.usage_drawer.ledger_only = Some(id);
    }

    pub(crate) fn ledger_drawer_totals(&self, id: &SessionId) -> UsageTotals {
        let mut totals = UsageTotals::default();
        if id.provider() == Provider::Agy {
            for hour in self.agy_usage.sessions.get(id.row_key()).into_iter().flat_map(|s| &s.hours) {
                totals.add(UsageTotals::of_agy(agent_session_core::usage::hour_totals(hour, &agent_session_core::pricing::agy_price)));
            }
            return totals;
        }
        for hour in self.codex_usage.sessions.get(id.native()).into_iter().flat_map(|s| &s.hours) {
            totals.add(hour.into());
        }
        totals
    }

    pub(crate) fn ledger_drawer_tokens(totals: UsageTotals) -> String {
        crate::usage_data::codex_tokens_line(totals.responses, totals.input(), totals.output(), totals.cache_read(), totals.codex.unsplit)
    }

    /// The title of an owner only its ledger has.
    fn ledger_owner_title(&self, id: &SessionId) -> Option<String> {
        let title = match id.provider() {
            Provider::Agy => self.agy_usage.sessions.get(id.row_key()).map(|s| s.session.title.clone()),
            _ => self.codex_usage.sessions.get(id.native()).and_then(|s| s.thread.as_ref()).and_then(|t| t.title.clone()),
        };
        title.filter(|t| !t.trim().is_empty())
    }

    pub(crate) fn render_usage_drawer(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(id) = self.usage_drawer.ledger_only.clone() else { return self.render_detail(cx).into_any_element() };
        let title = self.ledger_owner_title(&id).unwrap_or_else(|| id.native().to_owned());
        let totals = self.ledger_drawer_totals(&id);
        let amount = if totals.responses == 0 { "—".into() } else { totals.marked_cost(fmt_usd) };
        let coverage = coverage_note(totals.coverage());
        let tokens = Self::ledger_drawer_tokens(totals);
        let title = SharedString::from(title.to_owned());
        let native = id.native().to_owned();
        v_flex().w_full().p(px(14.)).gap(px(8.))
            .child(h_flex().gap(px(8.))
                .child(if id.provider() == Provider::Agy { style::agy_badge(cx) } else { style::codex_badge(cx) })
                .child(div().id(DRAWER_TITLE_SELECTOR).debug_selector(|| DRAWER_TITLE_SELECTOR.into())
                    .flex_1().min_w_0().truncate().cursor_pointer().child(title)
                    .on_click(cx.listener(move |this, _, window, cx| this.reveal_session(id.row_key(), window, cx))))
                .child(div().id(DRAWER_CLOSE_SELECTOR).debug_selector(|| DRAWER_CLOSE_SELECTOR.into()).cursor_pointer().px(px(6.)).child("×")
                    .on_click(cx.listener(|this, _, window, cx| this.close_drawer(window, cx)))))
            .child(div().text_color(style::muted()).child(native))
            .child(div().text_color(style::muted()).child("Session unavailable in the table · All recorded usage"))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(format!("API-equivalent estimate {amount}")))
            .when(!coverage.is_empty(), |el| el.child(div().text_color(style::warn()).child(coverage)))
            .child(div().child(tokens))
            .into_any_element()
    }

    /// Ask the reader thread for the drawer session's conversation, with nothing marked (Usage
    /// has no search).
    fn read_for_drawer(&mut self, row: &SessionRow) {
        match row.reader {
            Reader::Unsupported => self.usage_drawer.detail.unreadable(row.unreadable_reason()),
            _ => self.usage_drawer.detail.begin_loading(),
        }
        self.usage_drawer.seq = self.store.read_row(ReadLane::Usage, row, None, None);
    }

    /// The drawer's conversation arrived (`StoreEvent::Conversation` of its lane).
    pub(crate) fn show_in_drawer(&mut self, session_id: &SessionId, seq: u64, conversation: Result<Arc<ConversationView>, String>) -> bool {
        if seq != self.usage_drawer.seq || !self.usage_drawer.session.as_ref().is_some_and(|row| row.session_id == *session_id) {
            return false;
        }
        let unsupported = self.usage_drawer.session.as_ref().is_some_and(|row| row.reader == Reader::Unsupported || row.is_agy());
        match conversation {
            Ok(view) => self.usage_drawer.detail.set_conversation(view, false),
            Err(reason) if unsupported => {
                // a read that failed, not one the row's facts refused: in the log as well
                if self.usage_drawer.session.as_ref().is_some_and(|row| row.reader != Reader::Unsupported) {
                    eprintln!("drawer: {reason}");
                }
                self.usage_drawer.detail.unreadable(reason)
            }
            Err(message) => {
                eprintln!("drawer: {message}");
                self.usage_drawer.detail.fail(message);
            }
        }
        true
    }

    /// New rows came in (a scan, a favorite): the drawer's session as the table has it now, and
    /// what its buttons allow. Read again if a Codex or agy row now reads from elsewhere.
    pub(crate) fn refresh_drawer_row(&mut self, cx: &App) {
        let Some(id) = self.usage_drawer.row_key() else { return };
        let old = self.usage_drawer.session.as_ref();
        let Some(row) = self.table.read(cx).delegate().row_by_id(id).cloned() else {
            let in_ledger = |r: &&Arc<SessionRow>| {
                (r.is_codex() && self.codex_usage.sessions.contains_key(r.session_id.native())) || (r.is_agy() && self.agy_usage.sessions.contains_key(r.id.as_ref()))
            };
            if let Some(old) = old.filter(in_ledger) {
                self.show_ledger_owner(old.session_id.clone());
            }
            return;
        };
        if (row.is_codex() || row.is_agy()) && old.is_none_or(|old| row.reads_elsewhere_than(old)) {
            self.read_for_drawer(&row);
        }
        self.usage_drawer.detail.actions = actions::check(&row, &self.claude, &self.codex, &self.agy);
        self.usage_drawer.session = Some(row);
        self.usage_drawer.ledger_only = None;
    }

    /// ✕, Escape, `⌘\`: close it, the keys back on the view.
    pub(crate) fn close_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.usage_drawer.open {
            return;
        }
        self.usage_drawer.open = false;
        self.focus_view(window, cx);
        cx.notify();
    }

    /// `⌘\` in Usage: close the drawer, or open it again on the session it had; without one
    /// nothing happens.
    pub(crate) fn toggle_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.usage_drawer.open {
            self.close_drawer(window, cx);
        } else if self.usage_drawer.row_key().is_some() {
            self.usage_drawer.open = true;
            self.request_api_cost();
            self.focus_view(window, cx);
            cx.notify();
        }
    }

    /// Escape in Usage: the drawer first, then the day clicked on the chart.
    pub(crate) fn usage_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.usage_drawer.open {
            self.close_drawer(window, cx);
        } else {
            self.leave_day(cx);
        }
    }
}
