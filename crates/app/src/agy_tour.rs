//! `ASM_AGY_AUTOPLAY=1`: a scripted tour of Antigravity CLI (`agy`) conversations in the app,
//! for `scripts/screenshot-agy.sh`. The app drives itself and prints `autoplay-agy: <step>` once
//! a step has settled (`<step> skipped` when there is nothing to show), then holds it for the
//! capture. Nothing is typed, and the clipboard is never written: Copy resume is only run on a
//! conversation that cannot be resumed, which copies nothing and says why. The context menus are
//! opened by a right click the app sends itself at the row (`right_click`), not by the system.
//! The app does not take the foreground or the key window in this tour (`main`): keys someone
//! types meanwhile stay in their own app instead of switching views here.
//!
//! Steps: `start` (the table as it starts), `agy-only` (Source = Antigravity, its first row
//! selected: the Conversation note), `mixed` (Source = All, the project with the most rows that
//! has sessions of all three sources, one of its agy rows selected), `resumable` (an agy row
//! that can be resumed, its Metadata), `cannot-resume` (one that cannot, its Metadata with the
//! reason, and the reason Copy resume gives), `menu-resumable` and `menu-cannot-resume` (the
//! context menu of each: what is greyed out and why), `usage-agy` (the Usage view with Source =
//! Antigravity). `ASM_AUTOPLAY_SESSION` / `ASM_AUTOPLAY_BLOCKED` (a native id prefix) pick the
//! rows of `resumable` / `cannot-resume`.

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

    /// Select the first listed agy row `pick` takes, given what it allows; false when none does.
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
    let modifiers = Modifiers::default();
    window.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent { position, pressed_button: None, modifiers }), cx);
    window.dispatch_event(PlatformInput::MouseDown(MouseDownEvent { button: MouseButton::Right, position, modifiers, click_count: 1, first_mouse: false }), cx);
    window.dispatch_event(PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Right, position, modifiers, click_count: 1 }), cx);
}
