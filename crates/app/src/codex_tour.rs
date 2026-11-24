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

use std::time::Duration;

use gpui_kit::*;

use crate::detail::DetailTab;
use crate::model::{MainView, Source};
use crate::{AppRoot, IndexStatus, actions};

impl AppRoot {
    pub(crate) fn codex_autoplay(&self, window: &Window, cx: &mut Context<Self>) -> Task<()> {
        let session = std::env::var("ASM_AUTOPLAY_SESSION").ok().filter(|v| !v.is_empty());
        type Step = Box<dyn FnOnce(&mut AppRoot, &mut Window, &mut Context<AppRoot>) -> bool>;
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

    /// Select the first listed row `pick` takes, given what it allows; false when none does.
    fn tour_select(&mut self, pick: impl Fn(&crate::model::SessionRow, &actions::SessionActions) -> bool, cx: &mut Context<Self>) -> bool {
        let delegate = self.table.read(cx).delegate();
        let found = (0..delegate.ix.len()).find(|ix| {
            let row = delegate.row(*ix);
            row.is_codex() && pick(row, &delegate.menu_actions(*ix))
        });
        match found {
            Some(ix) => {
                self.select_row(ix, cx);
                true
            }
            None => false,
        }
    }
}
