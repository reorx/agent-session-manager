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

use agent_session_core::model::{Reader, SessionId};
use gpui_kit::component::ResizableState;
use gpui_kit::*;

use crate::AppRoot;
use crate::actions;
use crate::conversation::ConversationView;
use crate::detail::DetailState;
use crate::drilldown::GONE_NOTICE;
use crate::model::SessionRow;
use crate::store::ReadLane;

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
        UsageDrawer { session: None, detail: DetailState::default(), seq: 0, open: false, resizable }
    }

    /// The session on screen is the one of row key `id`.
    fn shows(&self, id: &str) -> bool {
        self.session.as_ref().is_some_and(|row| row.id == id)
    }
}

impl AppRoot {
    /// A click on a session line in Usage: open it in the drawer, or swap the drawer to it. The
    /// one the drawer shows already stays as it is. A session the session table has no row for
    /// (transcript and history gone) says so and leaves the drawer alone.
    pub(crate) fn open_in_drawer(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.table.read(cx).delegate().row_by_id(id).cloned() else {
            self.say(GONE_NOTICE, window, cx);
            return;
        };
        let same = self.usage_drawer.shows(id) && !matches!(self.usage_drawer.detail.load, crate::detail::Load::Failed(_));
        if !same {
            self.read_for_drawer(&row);
        }
        self.usage_drawer.detail.actions = actions::check(&row, &self.claude, &self.codex);
        println!("drawer: {}", row.short_id);
        self.usage_drawer.session = Some(row);
        self.usage_drawer.open = true;
        self.focus_view(window, cx);
        cx.notify();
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
        let unsupported = self.usage_drawer.session.as_ref().is_some_and(|row| row.reader == Reader::Unsupported);
        match conversation {
            Ok(view) => self.usage_drawer.detail.set_conversation(view, false),
            Err(reason) if unsupported => self.usage_drawer.detail.unreadable(reason),
            Err(message) => {
                eprintln!("drawer: {message}");
                self.usage_drawer.detail.fail(message);
            }
        }
        true
    }

    /// New rows came in (a scan, a favorite): the drawer's session as the table has it now, and
    /// what its buttons allow. Read again if a Codex row changed carriers or history views.
    pub(crate) fn refresh_drawer_row(&mut self, cx: &App) {
        let Some(old) = self.usage_drawer.session.as_ref() else { return };
        let Some(row) = self.table.read(cx).delegate().row_by_id(&old.id).cloned() else { return };
        if row.is_codex() && (row.reader != old.reader || row.codex_history_view() != old.codex_history_view()) {
            self.read_for_drawer(&row);
        }
        self.usage_drawer.detail.actions = actions::check(&row, &self.claude, &self.codex);
        self.usage_drawer.session = Some(row);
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
        } else if self.usage_drawer.session.is_some() {
            self.usage_drawer.open = true;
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
