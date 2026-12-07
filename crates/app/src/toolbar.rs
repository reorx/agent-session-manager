//! Toolbar: the `Sessions | Usage` switch, then for the session table `Label value ▾` dropdowns
//! (Project / Scope / Updated / Kind / Preview), the search box with its mode toggles, and the
//! search life cycle (debounce → `Searcher` → hits into the table); for the Usage view its ranges,
//! the three filters it shares with the table, and when its data is from.

use std::time::Duration;

use chrono::{Datelike, Days, Months, NaiveDate};
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants};
use gpui_kit::component::date_picker::{DatePicker, DateRangePreset};
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme, Disableable, Icon, IconName, Sizable, h_flex};
use gpui_kit::*;

use crate::model::{ActiveRange, DisplayMode, Filter, Kind, KindSet, MainView, ModelEntry, ProjectEntry, RangePreset, ScopeSet, Source, entry_for, model_key, model_name, offered_kinds, offered_sources};
use crate::usage_view::{RANGE_BUTTONS, fmt_day_in};
use agent_session_core::model::Provider;
use agent_session_core::usage::UsageRange;
use crate::search::{LABELS, MAX_RESULT_SESSIONS, SearchEvent, SearchMode};
use crate::style::{self, FluentBuilder};
use crate::AppRoot;

pub const TOOLBAR_H: f32 = 36.;
const CONTROL_H: f32 = 22.;
const MENU_ITEM_H: f32 = 24.;
const DATE_PICKER_W: f32 = 190.;
/// The session table's search box: its width when there is room, and what it shrinks to
/// before the toolbar wraps.
const SEARCH_W: f32 = 220.;
const SEARCH_MIN_W: f32 = 160.;
/// Typing pause before a search starts.
pub(crate) const SEARCH_DEBOUNCE: Duration = Duration::from_millis(150);
/// What the Labels menu leaves of the window for the toolbar above it (a wrapped row included)
/// and a gap below, and the least it is cut to.
const LABELS_MENU_RESERVE: f32 = 2. * TOOLBAR_H;
const LABELS_MENU_MIN_H: f32 = 160.;

/// The Labels menu's height cap in a window whose content is `viewport_h` tall. Its 15 labels
/// and the note under them stand taller than the 420pt the long menus scroll at, so it is capped
/// by the window it opens in instead: whole at the default size, scrolling only in a window too
/// short to show it.
pub(crate) fn labels_menu_max_h(viewport_h: Pixels) -> Pixels {
    (viewport_h - px(LABELS_MENU_RESERVE)).max(px(LABELS_MENU_MIN_H))
}

/// `Label value ▾` trigger button styled like the mockup.
pub(crate) fn trigger(id: &'static str, label: &'static str, value: SharedString, cx: &App) -> Button {
    let variant = ButtonCustomVariant::new(cx)
        .color(style::white())
        .foreground(style::text())
        .hover(style::control_hover())
        .active(style::control_hover());
    Button::new(id)
        .debug_selector(move || format!("toolbar-{id}"))
        .custom(variant)
        .small()
        .h(px(CONTROL_H))
        .pl(px(8.))
        .pr(px(6.))
        .border_1()
        .border_color(style::control_border())
        .rounded(px(5.))
        .dropdown_caret(true)
        .child(
            h_flex()
                .gap(px(4.))
                .text_size(px(12.))
                .child(div().text_color(style::label()).child(label))
                .child(div().font_weight(FontWeight::MEDIUM).child(value)),
        )
}

/// A button of a segmented control (`Sessions | Usage`, the Usage ranges, the chart metric): the
/// picked one is white on the control's grey.
pub(crate) fn segment(id: impl Into<ElementId>, label: impl Into<SharedString>, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .h_full()
        .px(px(9.))
        .flex()
        .items_center()
        .rounded(px(4.))
        .text_size(px(12.))
        .cursor_pointer()
        .when(on, |el| el.bg(style::white()).text_color(style::text()).font_weight(FontWeight::SEMIBOLD).border_1().border_color(style::control_border()))
        .when(!on, |el| el.text_color(style::text_secondary()).hover(|s| s.text_color(style::text())))
        .child(label.into())
}

/// The grey frame of a segmented control.
pub(crate) fn segmented() -> Div {
    h_flex().flex_none().h(px(CONTROL_H)).p(px(2.)).gap(px(1.)).rounded(px(6.)).bg(style::segment_bg())
}

/// A thin upright line between groups of controls.
fn separator() -> Div {
    div().flex_none().w(px(1.)).h(px(16.)).mx(px(2.)).bg(style::border())
}

/// A button in the toolbar with a word or an icon on it (`Custom…`, rescan): lit like the search
/// box's toggles while it is on.
fn tool_button(id: &'static str, on: bool, cx: &App) -> Button {
    let (bg, fg) = if on { (style::toggle_on_bg(), style::toggle_on_fg()) } else { (style::white(), style::text()) };
    let hover = if on { bg } else { style::control_hover() };
    Button::new(id)
        .debug_selector(move || format!("toolbar-{id}"))
        .custom(ButtonCustomVariant::new(cx).color(bg).foreground(fg).hover(hover).active(hover))
        .small()
        .h(px(CONTROL_H))
        .px(px(8.))
        .border_1()
        .border_color(if on { style::toggle_on_fg().opacity(0.35) } else { style::control_border() })
        .rounded(px(5.))
}

/// Square on / off button next to the search box (`.*`, `Aa`).
fn toggle(id: &'static str, glyph: &'static str, on: bool, tooltip: &'static str, cx: &App) -> Button {
    let (bg, fg) = if on { (style::toggle_on_bg(), style::toggle_on_fg()) } else { (style::white(), style::label()) };
    let hover = if on { bg } else { style::control_hover() };
    Button::new(id)
        .debug_selector(move || format!("toolbar-{id}"))
        .custom(ButtonCustomVariant::new(cx).color(bg).foreground(fg).hover(hover).active(hover))
        .small()
        .h(px(CONTROL_H))
        .w(px(26.))
        .px(px(0.))
        .border_1()
        .border_color(if on { style::toggle_on_fg().opacity(0.35) } else { style::control_border() })
        .rounded(px(5.))
        .tooltip(tooltip)
        .child(div().font_family(style::mono(cx)).text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).child(glyph))
}

/// One row inside a dropdown: `name` on the left, an optional right-aligned `hint`.
fn menu_row(name: SharedString, hint: SharedString, hint_mono: bool, cx: &App) -> Div {
    h_flex()
        .h(px(MENU_ITEM_H))
        .w_full()
        .items_center()
        .gap(px(6.))
        .text_size(px(12.))
        .child(div().flex_1().truncate().child(name))
        .when(!hint.is_empty(), |el| {
            el.child(
                div()
                    .flex_none()
                    .text_size(px(11.))
                    .opacity(0.6)
                    .when(hint_mono, |el| el.font_family(style::mono(cx)))
                    .child(hint),
            )
        })
}

/// One project of a Project dropdown, as the menu lists it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ProjectChoice {
    pub key: SharedString,
    pub name: SharedString,
    pub count: usize,
    /// The pick is this project.
    pub checked: bool,
}

/// The session table's projects, as the Sessions view's Project dropdown lists them after the
/// hidden ones.
pub(crate) fn project_choices(projects: &[ProjectEntry], current: Option<&SharedString>) -> Vec<ProjectChoice> {
    projects
        .iter()
        .map(|p| ProjectChoice { key: p.key.clone(), name: p.name.clone(), count: p.count, checked: current.is_some_and(|key| p.covers(key)) })
        .collect()
}

/// The Usage view's Project dropdown: every project with calls in the ledger, checked when the
/// pick is its key or a directory name of it (`ProjectEntry::covers`). A pick no project covers
/// stays listed, so it can be undone.
pub(crate) fn usage_project_choices(projects: &[agent_session_core::usage::ProjectEntry], current: Option<&SharedString>) -> Vec<ProjectChoice> {
    let mut choices: Vec<ProjectChoice> = projects
        .iter()
        .map(|p| ProjectChoice { key: p.key.clone().into(), name: p.name.clone().into(), count: p.sessions, checked: current.is_some_and(|key| p.covers(key)) })
        .collect();
    if let Some(key) = current.filter(|k| !projects.iter().any(|p| p.covers(k))) {
        choices.insert(0, ProjectChoice { key: key.clone(), name: key.clone(), count: 0, checked: true });
    }
    choices
}

pub(crate) fn menu_item(
    name: SharedString,
    hint: SharedString,
    hint_mono: bool,
    checked: bool,
    on_click: impl Fn(&mut App) + 'static,
) -> PopupMenuItem {
    PopupMenuItem::element(move |_, cx| menu_row(name.clone(), hint.clone(), hint_mono, cx))
        .checked(checked)
        .on_click(move |_, _, cx| on_click(cx))
}

/// `menu_item` with a debug selector (the tests click it).
fn selected_menu_item(selector: &'static str, name: SharedString, hint: SharedString, checked: bool, on_click: impl Fn(&mut Window, &mut App) + 'static) -> PopupMenuItem {
    PopupMenuItem::element(move |_, cx| menu_row(name.clone(), hint.clone(), true, cx).debug_selector(move || selector.into()))
        .checked(checked)
        .on_click(move |_, window, cx| on_click(window, cx))
}

fn model_menu_item(
    model: &str,
    name: SharedString,
    hint: SharedString,
    checked: bool,
    on_click: impl Fn(&mut App) + 'static,
) -> PopupMenuItem {
    let selector = format!("model-option:{model}:{hint}:{checked}");
    PopupMenuItem::element(move |_, cx| {
        let selector = selector.clone();
        menu_row(name.clone(), hint.clone(), true, cx).debug_selector(move || selector.clone())
    }).checked(checked).on_click(move |_, _, cx| on_click(cx))
}

fn model_label(filter: &Filter) -> SharedString {
    filter.model.as_deref().map_or_else(|| "All".into(), |model| {
        model_name(filter.model_source.or(filter.source.provider()).unwrap_or(Provider::Claude), model)
    })
}

impl AppRoot {
    pub(crate) fn current_filter(&self, cx: &App) -> Filter {
        self.table.read(cx).delegate().filter().clone()
    }

    /// `project` is a `project_key`.
    pub fn set_project(&mut self, project: Option<SharedString>, cx: &mut Context<Self>) {
        let mut filter = self.current_filter(cx);
        filter.project = project;
        self.apply_filter(filter, cx);
    }

    /// Hidden projects never show, whatever else is picked; the Project dropdown lists them apart.
    pub fn hide_project(&mut self, key: SharedString, cx: &mut Context<Self>) {
        let mut filter = self.current_filter(cx);
        filter.hide_project(key, self.table.read(cx).delegate().rows.iter());
        self.apply_filter(filter, cx);
    }

    pub fn show_project(&mut self, key: &str, cx: &mut Context<Self>) {
        let mut filter = self.current_filter(cx);
        filter.show_project(key, self.table.read(cx).delegate().rows.iter());
        self.apply_filter(filter, cx);
    }

    pub fn set_range(&mut self, range: RangePreset, cx: &mut Context<Self>) {
        self.range = range;
        let mut filter = self.current_filter(cx);
        (filter.since_ms, filter.until_ms) = range.bounds_on(self.usage_day, self.custom_range);
        self.apply_filter(filter, cx);
        // the range is saved even when the filter came out the same (Custom over the same days)
        self.persist(cx);
    }

    /// A range picked in the date picker: both days included.
    pub fn set_custom_range(&mut self, start: NaiveDate, end: NaiveDate, cx: &mut Context<Self>) {
        self.custom_range = Some((start, end));
        self.set_range(RangePreset::Custom, cx);
    }

    pub fn toggle_kind(&mut self, kind: Kind, cx: &mut Context<Self>) {
        let mut filter = self.current_filter(cx);
        filter.kinds.toggle(kind);
        self.apply_filter(filter, cx);
    }

    /// Set an unqualified model key, as in a saved filter from before model picks had a source.
    pub fn set_model_filter(&mut self, model: Option<SharedString>, cx: &mut Context<Self>) {
        let source = self.current_filter(cx).source.provider().unwrap_or(Provider::Claude);
        let model = model.map(|model| model_key(source, &model).to_owned().into());
        self.pick_model(model, None, cx);
    }

    fn pick_model(&mut self, model: Option<SharedString>, source: Option<Provider>, cx: &mut Context<Self>) {
        let mut filter = self.current_filter(cx);
        filter.model = model;
        filter.model_source = source;
        self.apply_filter(filter, cx);
    }

    /// Both sources, or one; the table, its search and Usage all follow it.
    pub fn set_source(&mut self, source: Source, cx: &mut Context<Self>) {
        let mut filter = self.current_filter(cx);
        filter.source = source;
        self.apply_filter(filter, cx);
    }

    pub fn toggle_empty_sessions(&mut self, cx: &mut Context<Self>) {
        let mut filter = self.current_filter(cx);
        filter.show_empty = !filter.show_empty;
        self.apply_filter(filter, cx);
    }

    pub(crate) fn apply_filter(&mut self, filter: Filter, cx: &mut Context<Self>) {
        // Project, Kind, Model and Source are the Usage view's filters too
        let current = self.current_filter(cx);
        let model_changed = (&filter.model, filter.model_source) != (&current.model, current.model_source);
        let usage_changed = model_changed || (&filter.project, filter.kinds, filter.source)
            != (&current.project, current.kinds, current.source);
        // the sessions of the Active filter's days (and its model) come from the usage data,
        // ready before the filter asks for them
        let active_ids = (model_changed || (filter.active, filter.source) != (current.active, current.source))
            .then(|| self.active_ids_for(&filter));
        let (changed, ms, shown) = self.table.update(cx, |table, cx| {
            if let Some(ids) = active_ids {
                table.delegate_mut().set_active_ids(ids);
            }
            let changed = table.delegate_mut().set_filter(filter);
            if changed {
                table.scroll_to_row(0, cx);
                cx.notify();
            }
            (changed, table.delegate().last_filter_ms, table.delegate().ix.len())
        });
        if changed {
            println!("filter + sort: {shown} rows in {ms}ms");
            self.status = format!("filtered {shown} sessions in {ms}ms").into();
            self.after_rows_changed(cx);
            self.persist(cx);
            // the search looks into the filtered sessions only, so it has to look again (once the
            // table is back, when this came from the Usage view)
            if self.searching() {
                match self.view {
                    MainView::Sessions => self.run_search(cx),
                    MainView::Usage => self.search_went_stale(crate::StaleSearch::Rerun),
                }
            }
        }
        if usage_changed {
            self.refresh_usage(cx);
        }
        cx.notify();
    }

    /// A search is showing its results or on its way.
    pub fn searching(&self) -> bool {
        !self.query.is_empty()
    }

    /// The search box changed: wait for a pause in typing, then search.
    pub fn schedule_search(&mut self, cx: &mut Context<Self>) {
        self._debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCH_DEBOUNCE).await;
            this.update(cx, |this, cx| this.run_search(cx)).ok();
        }));
    }

    /// Search for what the box holds now, in the sessions the filters let through. The table
    /// keeps the previous results until the first ones of this search arrive.
    pub fn run_search(&mut self, cx: &mut Context<Self>) {
        self.search_refresh = None;
        self.query = self.search.read(cx).value().trim().to_string().into();
        self.matcher = self.search_opts.matcher(&self.query);
        // the conversation is marked when it is read: read it again only for another search
        // (this runs on filter changes and reloads too, with the same one)
        let pattern = self.matcher.as_ref().map(|m| m.pattern().to_string());
        if let Some(row) = self.selected.clone()
            && (pattern != self.conversation_pattern
                || (row.reads_scoped() && self.matcher.is_some() && self.conversation_scoped_options.as_ref() != Some(&self.search_opts)))
        {
            self.read_conversation(&row);
        }
        self.search_summary = None;
        self.search_error = None;
        if self.query.is_empty() {
            self.end_search(cx);
            return;
        }
        let targets = self.table.read(cx).delegate().search_targets();
        self.search_seq = self.searcher.search(self.query.to_string(), self.search_opts.clone(), targets);
        self.search_pending = true;
        cx.notify();
    }

    /// A reload changed the rows under the results on screen: search for the same again, without
    /// the user noticing. The table keeps the old results and the status bar their summary until
    /// the new ones are all in; they then replace them in one go, and the table is not scrolled
    /// (`on_refresh_events`). When the results on screen are not those of the box (it changed,
    /// or the first results have not come yet) this is a new search.
    pub(crate) fn refresh_search(&mut self, cx: &mut Context<Self>) {
        let typed = self.search.read(cx).value().trim().to_string();
        let shown = self.table.read(cx).delegate().search_active() && (!self.search_pending || self.search_refresh.is_some());
        if typed != self.query.as_ref() || !shown {
            self.run_search(cx);
            return;
        }
        let targets = self.table.read(cx).delegate().search_targets();
        self.search_seq = self.searcher.search(self.query.to_string(), self.search_opts.clone(), targets);
        self.search_pending = true;
        self.search_refresh = Some(Vec::new());
    }

    fn end_search(&mut self, cx: &mut Context<Self>) {
        self.search_seq = self.searcher.cancel();
        self.search_pending = false;
        self.show_search_results(false, cx);
        self.after_rows_changed(cx);
        cx.notify();
    }

    /// Switch the table into (a fresh) search mode or out of it.
    fn show_search_results(&mut self, active: bool, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            if !active && !table.delegate().search_active() {
                return;
            }
            table.delegate_mut().set_search(active);
            table.refresh(cx);
            table.scroll_to_row(0, cx);
        });
    }

    /// Apply a batch of search events; anything of a superseded search is dropped.
    pub fn on_search_events(&mut self, batch: Vec<SearchEvent>, cx: &mut Context<Self>) {
        let seq_of = |ev: &SearchEvent| match ev {
            SearchEvent::Hits { seq, .. } | SearchEvent::Done { seq, .. } | SearchEvent::Failed { seq, .. } => *seq,
        };
        let current: Vec<SearchEvent> = batch.into_iter().filter(|ev| seq_of(ev) == self.search_seq).collect();
        if current.is_empty() {
            return;
        }
        if self.search_refresh.is_some() {
            self.on_refresh_events(current, cx);
            return;
        }
        if std::mem::take(&mut self.search_pending) {
            self.show_search_results(true, cx);
        }
        for ev in current {
            match ev {
                SearchEvent::Hits { hits, .. } => self.table.update(cx, |table, _| table.delegate_mut().add_hits(hits)),
                SearchEvent::Done { summary, .. } => {
                    println!("search {:?} ({:?}): {summary:?}", self.query, self.search_opts.mode);
                    self.search_summary = Some(summary);
                }
                SearchEvent::Failed { message, .. } => {
                    eprintln!("search: {message}");
                    self.search_error = Some(message.into());
                }
            }
        }
        self.after_rows_changed(cx);
        cx.notify();
    }

    /// Events of a refresh (`refresh_search`): hold the hits until it ends, then swap them in.
    /// A session that is still found stays selected, and the table stays where it was scrolled.
    fn on_refresh_events(&mut self, events: Vec<SearchEvent>, cx: &mut Context<Self>) {
        let mut ended = false;
        for ev in events {
            match ev {
                SearchEvent::Hits { hits, .. } => self.search_refresh.get_or_insert_default().extend(hits),
                SearchEvent::Done { summary, .. } => {
                    println!("search {:?} ({:?}): {summary:?}", self.query, self.search_opts.mode);
                    self.search_summary = Some(summary);
                    self.search_error = None;
                    ended = true;
                }
                SearchEvent::Failed { message, .. } => {
                    eprintln!("search: {message}");
                    self.search_error = Some(message.into());
                    ended = true;
                }
            }
        }
        if !ended {
            return;
        }
        let hits = self.search_refresh.take().unwrap_or_default();
        let read = self.conversation_seq;
        self.table.update(cx, |table, _| table.delegate_mut().replace_hits(hits));
        self.relocate_selection(false, cx);
        self.search_pending = false;
        // The first address and count can stay the same across edits. Refresh the matching
        // Codex text as well, keeping the cursor when its address is still in the results.
        if self.conversation_seq == read
            && let Some(row) = self.selected.clone().filter(|row| row.reader == agent_session_core::model::Reader::CodexHistory)
            && self.table.read(cx).delegate().hit(&row.id).is_some()
        {
            let cursor = self.detail.codex_cursor();
            self.read_conversation(&row);
            self.codex_refresh_cursor = cursor;
        } else if self.conversation_seq == read
            && let Some(row) = self.selected.clone().filter(|row| row.reader == agent_session_core::model::Reader::AgyTranscript)
            && let Some(count) = self.table.read(cx).delegate().hit(&row.id).map(|hit| hit.count as usize)
            && self.detail.view.as_ref().is_some_and(|view| view.hits.len() != count)
        {
            // an agy log the scan found more (or fewer) matches in: read it again, on the same hit
            let current = self.detail.hit_position().map(|(n, _)| n - 1);
            self.read_conversation(&row);
            self.agy_refresh_hit = current;
        }
        self.align_codex_hit(cx);
        cx.notify();
    }

    /// Status bar text of the search: (what it found, how long it took).
    pub fn search_status(&self) -> Option<(SharedString, SharedString)> {
        if !self.searching() {
            return None;
        }
        if let Some(message) = &self.search_error {
            return Some((format!("search failed: {message}").into(), "".into()));
        }
        let scope = self.search_opts.scope;
        if self.search_opts.mode == SearchMode::Text && !scope.user && !scope.assistant {
            return Some(("nothing to search: the Tools scope needs regex mode (.*)".into(), "".into()));
        }
        let Some(summary) = &self.search_summary else { return Some(("searching…".into(), "".into())) };
        let mut found = format!("{} sessions · {} matches", summary.total_sessions.unwrap_or(summary.sessions), summary.matches);
        if summary.truncated {
            let more = if summary.total_sessions.is_some() { "" } else { ", more match" };
            found.push_str(&format!(" · newest {MAX_RESULT_SESSIONS} shown{more}"));
        }
        if summary.unread > 0 {
            let threads = if summary.unread == 1 { "thread" } else { "threads" };
            found.push_str(&format!(" · {} Codex {threads} not readable now", summary.unread));
        }
        let ms = summary.elapsed.as_secs_f64() * 1000.0;
        let took = if ms < 10.0 { format!("search {ms:.1}ms") } else { format!("search {ms:.0}ms") };
        Some((found.into(), took.into()))
    }

    /// Scope / mode / case / labels changed: remember it and search again.
    pub(crate) fn search_options_changed(&mut self, cx: &mut Context<Self>) {
        self.persist(cx);
        if self.searching() {
            self.run_search(cx);
        }
        cx.notify();
    }

    pub fn toggle_regex(&mut self, cx: &mut Context<Self>) {
        self.search_opts.mode = match self.search_opts.mode {
            SearchMode::Text => SearchMode::Regex,
            SearchMode::Regex => SearchMode::Text,
        };
        self.search_options_changed(cx);
    }

    pub fn toggle_case(&mut self, cx: &mut Context<Self>) {
        self.search_opts.case_sensitive = !self.search_opts.case_sensitive;
        self.search_options_changed(cx);
    }

    pub fn set_mode(&mut self, mode: DisplayMode, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            table.delegate_mut().mode = mode;
            cx.notify();
        });
        self.persist(cx);
        cx.notify();
    }

    fn project_menu(&self, cx: &Context<Self>) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let this = cx.entity().downgrade();
        let current = self.current_filter(cx).project;
        let total: usize = self.projects.iter().map(|p| p.count).sum();
        let projects = self.projects.clone();
        let hidden = self.hidden_projects.clone();
        let picked = current.as_ref().and_then(|key| entry_for(&projects, key)).cloned();
        let choices = project_choices(&projects, current.as_ref());
        move |menu, _, _| {
            let this_all = this.clone();
            let mut menu = menu.min_w(px(248.)).max_h(px(420.)).scrollable(true).item(menu_item(
                "All projects".into(),
                total.to_string().into(),
                true,
                current.is_none(),
                move |cx| {
                    this_all.update(cx, |app, cx| app.set_project(None, cx)).ok();
                },
            ));
            // extra rows only show up once a project is picked or hidden, so the default list keeps its layout
            if let Some(picked) = &picked {
                let this = this.clone();
                let key = picked.key.clone();
                menu = menu.item(menu_item(format!("Hide “{}”", picked.name).into(), "".into(), false, false, move |cx| {
                    let key = key.clone();
                    this.update(cx, |app, cx| app.hide_project(key, cx)).ok();
                }));
            }
            if !hidden.is_empty() {
                menu = menu.separator().label("Hidden · click to show again");
            }
            for project in &hidden {
                let this = this.clone();
                let key = project.key.clone();
                menu = menu.item(menu_item(project.name.clone(), project.count.to_string().into(), true, false, move |cx| {
                    this.update(cx, |app, cx| app.show_project(&key, cx)).ok();
                }));
            }
            if picked.is_some() || !hidden.is_empty() {
                menu = menu.separator();
            }
            for choice in &choices {
                let this = this.clone();
                let pick = choice.key.clone();
                menu = menu.item(menu_item(choice.name.clone(), choice.count.to_string().into(), true, choice.checked, move |cx| {
                    let pick = pick.clone();
                    this.update(cx, |app, cx| app.set_project(Some(pick), cx)).ok();
                }));
            }
            menu
        }
    }

    fn scope_menu(&self, cx: &Context<Self>) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let this = cx.entity().downgrade();
        let scope = self.search_opts.scope;
        move |menu, _, _| {
            let mut menu = menu.min_w(px(200.));
            for (ix, (label, hint)) in ScopeSet::ITEMS.iter().enumerate() {
                let this = this.clone();
                menu = menu.item(menu_item((*label).into(), (*hint).into(), false, scope.get(ix), move |cx| {
                    this.update(cx, |app, cx| {
                        app.search_opts.scope.toggle(ix);
                        app.search_options_changed(cx);
                    })
                    .ok();
                }));
            }
            menu.separator().label("Applies to search. Tools = tool input/output, regex only.")
        }
    }

    fn label_menu(&self, cx: &Context<Self>) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let this = cx.entity().downgrade();
        let picked = self.search_opts.labels.clone();
        move |menu, window, _| {
            let mut menu = menu.min_w(px(200.)).max_h(labels_menu_max_h(window.viewport_size().height)).scrollable(true);
            for (label, hint) in LABELS {
                let this = this.clone();
                menu = menu.item(menu_item(label.into(), hint.into(), false, picked.iter().any(|l| l == label), move |cx| {
                    this.update(cx, |app, cx| {
                        app.search_opts.toggle_label(label);
                        app.search_options_changed(cx);
                    })
                    .ok();
                }));
            }
            menu.separator().label("Only matches inside these pieces. Regex mode.")
        }
    }

    fn range_menu(&self, cx: &Context<Self>) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let this = cx.entity().downgrade();
        let current = self.range;
        move |menu, _, _| {
            let mut menu = menu.min_w(px(180.));
            for preset in RangePreset::ALL {
                if preset == RangePreset::Custom {
                    menu = menu.separator();
                }
                let this = this.clone();
                menu = menu.item(menu_item(preset.menu_label().into(), "".into(), false, preset == current, move |cx| {
                    this.update(cx, |app, cx| app.set_range(preset, cx)).ok();
                }));
            }
            menu
        }
    }

    fn kind_dropdown(&self, id: &'static str, kinds: KindSet, offered: Vec<Kind>, counts: [usize; Kind::ALL.len()], cx: &Context<Self>) -> impl IntoElement + use<> {
        let this = cx.entity().downgrade();
        trigger(id, "Kind", kinds.label(&offered).into(), cx).dropdown_menu(move |menu, _, _| {
            let app = this.clone();
            let choices = offered.clone();
            let select_all = PopupMenuItem::element(|_, cx| {
                menu_row("Select all".into(), "".into(), false, cx).debug_selector(|| "kind-select-all".into())
            })
            .disabled(offered.iter().all(|&kind| kinds.contains(kind)))
            .on_click(move |_, _, cx| {
                app.update(cx, |app, cx| {
                    let mut filter = app.current_filter(cx);
                    for &kind in &choices {
                        filter.kinds.select(kind);
                    }
                    app.apply_filter(filter, cx);
                }).ok();
            });
            let mut menu = menu.min_w(px(160.)).item(select_all).separator();
            for kind in offered.iter().copied() {
                let this = this.clone();
                let count = counts[kind as usize].to_string();
                menu = menu.item(menu_item(kind.short().into(), count.into(), true, kinds.contains(kind), move |cx| {
                    this.update(cx, |app, cx| app.toggle_kind(kind, cx)).ok();
                }));
            }
            menu
        })
    }

    /// All, Claude, Codex (and Antigravity when there is some, `offered_sources`), with the
    /// sessions of each (as the table lists them, hidden projects left out). Shared by both views.
    fn source_menu(&self, cx: &Context<Self>) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let this = cx.entity().downgrade();
        let current = self.current_filter(cx).source;
        let counts = self.source_counts;
        let offered = offered_sources(current, &counts);
        move |menu, _, _| {
            let mut menu = menu.min_w(px(160.));
            for (ix, source) in offered.iter().copied() {
                let this = this.clone();
                menu = menu.item(menu_item(source.label().into(), counts[ix].to_string().into(), true, current == source, move |cx| {
                    this.update(cx, |app, cx| app.set_source(source, cx)).ok();
                }));
                if source == Source::All {
                    menu = menu.separator();
                }
            }
            menu
        }
    }

    fn model_menu(&self, cx: &Context<Self>) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        self.model_popup(&self.models, false, cx)
    }

    fn model_popup(&self, entries: &[ModelEntry], usage: bool, cx: &Context<Self>) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let this = cx.entity().downgrade();
        let filter = self.current_filter(cx);
        let mut entries: Vec<_> = entries.iter().filter(|e| filter.source.matches(e.source)).cloned().collect();
        // a saved pick whose sessions are gone (or not loaded yet) stays listed, so it can be undone
        if let Some(model) = filter.model.as_deref().filter(|_| !entries.iter().any(|e| filter.model_is_picked(e.source, &e.model))) {
            let source = filter.model_source.or(filter.source.provider()).unwrap_or(Provider::Claude);
            entries.push(ModelEntry::new(source, model, 0));
        }
        move |menu, _, _| {
            let all = this.clone();
            let mut menu = menu.min_w(px(if usage { 200. } else { 180. })).max_h(px(420.)).scrollable(true).item(menu_item("All".into(), "".into(), false, filter.model.is_none(), move |cx| {
                all.update(cx, |app, cx| app.set_model_filter(None, cx)).ok();
            }));
            if !entries.is_empty() {
                menu = menu.separator();
            }
            for entry in &entries {
                let (this, model, source) = (this.clone(), entry.model.clone(), entry.source);
                let checked = filter.model_is_picked(source, &model);
                let label = if entries.iter().any(|e| e.source != source && e.name == entry.name) {
                    format!("{} · {}", entry.name, Source::of(source).label()).into()
                } else {
                    entry.name.clone()
                };
                let hint = if usage { format!("{} calls", crate::resident::thousands(entry.count as u64)) } else { entry.count.to_string() };
                menu = menu.item(model_menu_item(&entry.model, label, hint.into(), checked, move |cx| {
                    this.update(cx, |app, cx| app.pick_model(Some(model.clone()), Some(source), cx)).ok();
                }));
            }
            menu
        }
    }

    fn preview_menu(&self, cx: &Context<Self>) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let this = cx.entity().downgrade();
        let current = self.table.read(cx).delegate().mode;
        move |menu, _, _| {
            let mut menu = menu.min_w(px(200.));
            for mode in DisplayMode::ALL {
                let this = this.clone();
                menu = menu.item(menu_item(mode.label().into(), mode.shortcut().into(), true, mode == current, move |cx| {
                    this.update(cx, |app, cx| app.set_mode(mode, cx)).ok();
                }));
            }
            menu
        }
    }

    /// `Sessions | Usage`, then the controls of the view on screen.
    pub fn render_toolbar(&self, cx: &mut Context<Self>) -> Div {
        let bar = h_flex()
            .debug_selector(|| TOOLBAR_SELECTOR.into())
            .w_full()
            .h(px(TOOLBAR_H))
            .flex_none()
            .items_center()
            .gap(px(6.))
            .px(px(10.))
            .bg(style::toolbar_bg())
            .border_b_1()
            .border_color(style::border_soft())
            .child(self.render_view_switch(cx))
            .child(separator());
        match self.view {
            MainView::Sessions => self.render_session_controls(bar, cx),
            MainView::Usage => self.render_usage_controls(bar, cx),
        }
    }

    fn render_view_switch(&self, cx: &mut Context<Self>) -> Div {
        let item = |id: &'static str, label: &'static str, view: MainView| {
            segment(id, label, self.view == view).on_click(cx.listener(move |this, _, window, cx| this.set_view(view, window, cx)))
        };
        segmented().child(item("view-sessions", "Sessions", MainView::Sessions)).child(item("view-usage", "Usage", MainView::Usage))
    }

    /// The session table's toolbar. Too narrow a window for one row wraps it (as the Usage
    /// toolbar does) instead of pushing the search box and Preview out of the window: rows
    /// break between controls, Preview stays right-aligned on whichever row it lands, and the
    /// search box gives up some width (down to 160 px) before anything wraps.
    fn render_session_controls(&self, bar: Div, cx: &mut Context<Self>) -> Div {
        let filter = self.current_filter(cx);
        let project_label: SharedString = match (&filter.project, filter.hidden_projects.len()) {
            (Some(key), _) => entry_for(&self.projects, key).map_or_else(|| key.clone(), |p| p.name.clone()),
            (None, 0) => "All".into(),
            (None, hidden) => format!("All · {hidden} hidden").into(),
        };
        let mode = self.table.read(cx).delegate().mode;
        let regex = self.search_opts.mode == SearchMode::Regex;
        let this = cx.entity().downgrade();
        let on_regex = this.clone();

        let layout = self.session_toolbar.clone();
        let measure = move |bounds: Vec<Bounds<Pixels>>, window: &mut Window, _: &mut App| {
            let mut rows: Vec<Pixels> = bounds.iter().map(|b| b.center().y).collect();
            rows.dedup();
            let width = window.viewport_size().width;
            layout.set((rows.len(), bounds.iter().all(|b| b.origin.x >= px(0.) && b.right() <= width)));
        };
        bar.h_auto()
            .min_h(px(TOOLBAR_H))
            .py(px(4.))
            .flex_wrap()
            .on_children_prepainted(measure)
            .child(trigger("project", "Project", project_label, cx).dropdown_menu(self.project_menu(cx)))
            .child(trigger("scope", "Scope", self.search_opts.scope.label().into(), cx).dropdown_menu(self.scope_menu(cx)))
            .child(trigger("range", "Updated", self.range.label().into(), cx).dropdown_menu(self.range_menu(cx)))
            .when(self.range == RangePreset::Custom, |el| {
                el.child(
                    div().debug_selector(|| "toolbar-date-picker".into()).w(px(DATE_PICKER_W)).child(
                        DatePicker::new(&self.date_picker).small().number_of_months(2).presets(date_presets(self.usage_day)),
                    ),
                )
            })
            .children(filter.active.map(|range| self.active_tag(range, cx)))
            .child(self.kind_dropdown("kind", filter.kinds, offered_kinds(&filter.kinds, &self.kind_counts), self.kind_counts, cx))
            .child(
                tool_button("favorites-only", filter.favorites_only, cx)
                    .toggled(filter.favorites_only)
                    .icon(if filter.favorites_only { IconName::StarFill } else { IconName::Star })
                    .label("Favorites only")
                    .tooltip("Show favorites only")
                    .on_click(cx.listener(|app, _, _, cx| app.toggle_favorites_only(cx))),
            )
            .child(trigger("model", "Model", model_label(&filter), cx).dropdown_menu(self.model_menu(cx)))
            .child(trigger("source", "Source", filter.source.label().into(), cx).dropdown_menu(self.source_menu(cx)))
            .child(
                div().debug_selector(|| SEARCH_BOX_SELECTOR.into()).ml(px(4.)).flex_basis(px(SEARCH_MIN_W)).flex_grow(1.).max_w(px(SEARCH_W)).child(
                    Input::new(&self.search)
                        .small()
                        .h(px(CONTROL_H))
                        .prefix(Icon::new(IconName::Search).xsmall().text_color(style::muted_light()))
                        .suffix(
                            div()
                                .font_family(style::mono(cx))
                                .text_size(px(10.))
                                .text_color(cx.theme().muted_foreground.opacity(0.8))
                                .child("⌘F"),
                        ),
                ),
            )
            .child(toggle("regex", ".*", regex, "Regex search over transcripts (⌥⌘R)", cx).on_click(move |_, _, cx| {
                on_regex.update(cx, |app, cx| app.toggle_regex(cx)).ok();
            }))
            .when(regex, |el| {
                el.child(toggle("case", "Aa", self.search_opts.case_sensitive, "Match case (⌥⌘C)", cx).on_click(move |_, _, cx| {
                    this.update(cx, |app, cx| app.toggle_case(cx)).ok();
                }))
                .child({
                    let labels = trigger("labels", "Labels", self.search_opts.labels_label().into(), cx).dropdown_menu(self.label_menu(cx));
                    // the agy tour clicks it where it was drawn (`agy_tour.rs`)
                    match self.labels_bounds.clone() {
                        Some(store) => div().relative().child(labels)
                            .child(canvas(move |bounds, _, _| store.set(Some(bounds)), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
                            .into_any_element(),
                        None => labels.into_any_element(),
                    }
                })
            })
            .child(
                div().ml_auto().child(
                    trigger("preview", "Preview", mode.label().into(), cx)
                        .dropdown_menu_with_anchor(Anchor::TopRight, self.preview_menu(cx)),
                ),
            )
    }
}

/// The toolbar's `Active …` tag (tests click it).
pub const ACTIVE_TAG_SELECTOR: &str = "toolbar-active-tag";
/// The toolbar, and the session table's search box in it (tests). Its dropdowns and toggles
/// are `toolbar-<id>`: `toolbar-project`, `toolbar-preview`, `toolbar-regex`, ….
pub const TOOLBAR_SELECTOR: &str = "toolbar";
pub const SEARCH_BOX_SELECTOR: &str = "toolbar-search";

impl AppRoot {
    /// `Active 11-12 ✕` after Updated while a jump from Usage keeps only the sessions active in
    /// those days; a click clears that filter.
    fn active_tag(&self, range: ActiveRange, cx: &mut Context<Self>) -> Button {
        let variant = ButtonCustomVariant::new(cx)
            .color(style::lit_bg())
            .foreground(style::text())
            .hover(style::control_hover())
            .active(style::control_hover());
        Button::new("active-tag")
            .custom(variant)
            .small()
            .h(px(CONTROL_H))
            .px(px(8.))
            .border_1()
            .border_color(style::control_border())
            .rounded(px(5.))
            .tooltip("Only sessions with calls in these days, from the Usage view · click to clear")
            .debug_selector(|| ACTIVE_TAG_SELECTOR.into())
            .child(
                h_flex()
                    .gap(px(4.))
                    .text_size(px(12.))
                    .child(div().text_color(style::label()).child("Active"))
                    .child(div().font_weight(FontWeight::MEDIUM).child(range.label(self.usage_day.year())))
                    .child(div().text_color(style::label()).child("✕")),
            )
            .on_click(cx.listener(|this, _, window, cx| this.clear_active(window, cx)))
    }
}

/// Shortcuts beside the calendar of the Custom range; `today` is a usage day (from 4:00).
fn date_presets(today: NaiveDate) -> Vec<DateRangePreset> {
    let month = today.with_day(1).unwrap_or(today);
    let last_month = month.checked_sub_months(Months::new(1)).unwrap_or(month);
    let back = |days: u64| today.checked_sub_days(Days::new(days)).unwrap_or(today);
    vec![
        DateRangePreset::range("This month", month, today),
        DateRangePreset::range("Last month", last_month, month.pred_opt().unwrap_or(month)),
        DateRangePreset::range("Last 7 days", back(6), today),
        DateRangePreset::range("Last 30 days", back(29), today),
    ]
}

/// The Usage toolbar's Model button, and its `as of` with the refresh button (tests).
pub const USAGE_MODEL_SELECTOR: &str = "usage-toolbar-model";
/// The line between the Usage toolbar's ranges and its Project / Kind / Model (tests).
pub const USAGE_SEPARATOR_SELECTOR: &str = "usage-toolbar-separator";
pub const USAGE_END_SELECTOR: &str = "usage-toolbar-end";

impl AppRoot {
    /// The Usage view's toolbar: ranges, `Custom…` (and its picker), Project / Kind / Model, and
    /// on the right when the data is from and a button that scans now. Too narrow a window for
    /// one row (1,140 px, 1,330 with the date picker) wraps it onto a second;
    /// `as of` and the refresh button stay right-aligned on whichever row they land. The line
    /// before Project is painted only between two controls on one row: laid out always (so
    /// hiding it cannot change where the rows break), measured after each layout.
    fn render_usage_controls(&self, bar: Div, cx: &mut Context<Self>) -> Div {
        let u = &self.usage_view;
        // the bar's children: view switch, line, ranges, Custom…, the picker while Custom is on,
        // then this line
        let separator_ix = 4 + usize::from(u.range == UsageRange::Custom);
        let shown = u.separator_shown.clone();
        let this = cx.entity().downgrade();
        let measure = move |bounds: Vec<Bounds<Pixels>>, _: &mut Window, cx: &mut App| {
            let row = |ix: usize| bounds.get(ix).map(|b| b.center().y);
            let between = row(separator_ix - 1).is_some() && row(separator_ix - 1) == row(separator_ix) && row(separator_ix) == row(separator_ix + 1);
            if shown.replace(between) != between {
                this.update(cx, |_, cx| cx.notify()).ok();
            }
        };
        let filter = self.current_filter(cx);
        let mut ranges = segmented();
        for (ix, (range, label)) in RANGE_BUTTONS.iter().copied().enumerate() {
            ranges = ranges.child(segment(("usage-range", ix), label, u.range == range).on_click(cx.listener(move |this, _, _, cx| this.set_usage_range(range, cx))));
        }
        // a day clicked on the chart: its chip, ✕ goes back
        if let (UsageRange::Day, Some(day)) = (u.range, u.day) {
            ranges = ranges.child(
                segment("usage-day", format!("{} ✕", fmt_day_in(day, self.usage_day.year())), true)
                    .tooltip(|window, cx| gpui_kit::component::tooltip::Tooltip::new("Back to the range before (Esc)").build(window, cx))
                    .on_click(cx.listener(|this, _, _, cx| this.leave_day(cx))),
            );
        }
        let custom = u.range == UsageRange::Custom;
        let project = match &filter.project {
            // a directory name from an older saved state names a project by it
            Some(key) => u.projects.iter().find(|p| p.key == key.as_ref()).or_else(|| u.projects.iter().find(|p| p.covers(key)))
                .map(|p| p.name.clone().into())
                .or_else(|| entry_for(&self.projects, key).map(|p| p.name.clone()))
                .unwrap_or_else(|| key.clone()),
            None => "All".into(),
        };
        let as_of: SharedString = match (self.scan_in_flight, self.scan_record.done_at) {
            (true, _) => "scanning…".into(),
            (false, Some(at)) => format!("as of {}", at.format("%H:%M")).into(),
            (false, None) => "".into(),
        };
        bar.h_auto()
            .min_h(px(TOOLBAR_H))
            .py(px(4.))
            .flex_wrap()
            .on_children_prepainted(measure)
            .child(ranges)
            .child(
                tool_button("usage-custom", custom, cx)
                    .tooltip("Pick the first and last day")
                    .child(div().text_size(px(12.)).child("Custom…"))
                    .on_click(cx.listener(|this, _, _, cx| this.set_usage_range(UsageRange::Custom, cx))),
            )
            .when(custom, |el| {
                el.child(div().debug_selector(|| "toolbar-date-picker-usage".into()).w(px(DATE_PICKER_W)).child(DatePicker::new(&u.date_picker).small().number_of_months(2).presets(date_presets(self.usage_day))))
            })
            .child(separator().debug_selector(|| USAGE_SEPARATOR_SELECTOR.into()).when(!u.separator_shown.get(), |el| el.invisible()))
            .child(trigger("usage-project", "Project", project, cx).dropdown_menu(self.usage_project_menu(cx)))
            .child(self.kind_dropdown("usage-kind", filter.kinds, usage_kinds(filter.source, &u.kind_counts), u.kind_counts, cx))
            .child(div().debug_selector(|| USAGE_MODEL_SELECTOR.into()).child(trigger("usage-model", "Model", model_label(&filter), cx).dropdown_menu(self.usage_model_menu(cx))))
            .child(trigger("usage-source", "Source", filter.source.label().into(), cx).dropdown_menu(self.source_menu(cx)))
            .child(
                h_flex()
                    .debug_selector(|| USAGE_END_SELECTOR.into())
                    .ml_auto()
                    .gap(px(6.))
                    .child(div().flex_none().text_size(px(11.)).text_color(style::muted()).child(as_of))
                    .child(self.weekly_report_button(cx))
                    .child(
                        tool_button("usage-rescan", false, cx)
                            .w(px(26.))
                            .px(px(0.))
                            .tooltip("Scan for new calls now")
                            .child(Icon::new(IconName::RotateCw).size(px(13.)).text_color(style::label()))
                            .disabled(self.scan_in_flight)
                            .on_click(cx.listener(|this, _, _, cx| this.rescan(false, cx))),
                    ),
            )
    }

    /// Every project with calls in the ledger, including those whose transcripts are all gone;
    /// hidden ones too (Usage counts them).
    fn usage_project_menu(&self, cx: &Context<Self>) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let this = cx.entity().downgrade();
        let current = self.current_filter(cx).project;
        let projects = usage_project_choices(&self.usage_view.projects, current.as_ref());
        let total: usize = projects.iter().map(|p| p.count).sum();
        move |menu, _, _| {
            let all = this.clone();
            let mut menu = menu.min_w(px(248.)).max_h(px(420.)).scrollable(true).item(menu_item("All projects".into(), total.to_string().into(), true, current.is_none(), move |cx| {
                all.update(cx, |app, cx| app.set_project(None, cx)).ok();
            }));
            if !projects.is_empty() {
                menu = menu.separator();
            }
            for choice in &projects {
                let (this, pick) = (this.clone(), choice.key.clone());
                menu = menu.item(menu_item(choice.name.clone(), choice.count.to_string().into(), true, choice.checked, move |cx| {
                    let pick = pick.clone();
                    this.update(cx, |app, cx| app.set_project(Some(pick), cx)).ok();
                }));
            }
            menu
        }
    }

    /// `Weekly Report ▾`: this week so far, last week, the week before (each made on the reader
    /// thread and opened in the browser), then the Redact switch. No Hide Cost here: that is
    /// `asm report --hide-cost` only (decision 6). `Weekly Report…` while a report is being made.
    fn weekly_report_button(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let this = cx.entity().downgrade();
        let clock = self.weekly.clock;
        let redact = self.weekly.redact;
        let making = !self.weekly.making.is_empty();
        tool_button("usage-weekly", false, cx)
            .tooltip(if making { "Making the report…" } else { "Make a weekly report and open it in the browser" })
            .dropdown_caret(true)
            .child(div().text_size(px(12.)).child(if making { "Weekly Report…" } else { "Weekly Report" }))
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                // the weeks as of the opening (run each time the menu opens), not of the last frame:
                // a window left on Usage over Monday 04:00 offers the new week at once
                let this_monday = crate::weekly::current_monday(clock(), &chrono::Local);
                let mut menu = menu.min_w(px(220.));
                for choice in crate::weekly::WeekChoice::ALL {
                    let (this, week) = (this.clone(), choice.iso_week(this_monday));
                    let hint: SharedString = week.clone().into();
                    menu = menu.item(selected_menu_item(choice.selector(), choice.label().into(), hint, false, move |window, cx| {
                        this.update(cx, |app, cx| app.weekly_report(Some(week.clone()), window, cx)).ok();
                    }));
                }
                let toggle = this.clone();
                menu.separator()
                    .item(selected_menu_item(crate::weekly::REDACT_SELECTOR, "Redact Names".into(), "".into(), redact, move |_, cx| {
                        toggle.update(cx, |app, cx| app.toggle_weekly_redact(cx)).ok();
                    }))
                    .label("Project names and session titles replaced")
            })
    }

    /// Every model in the ledger and its calls: Usage filters each call by its own model.
    fn usage_model_menu(&self, cx: &Context<Self>) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        self.model_popup(&self.usage_view.models, true, cx)
    }
}

fn usage_kinds(source: Source, counts: &[usize; Kind::ALL.len()]) -> Vec<Kind> {
    Kind::ALL.into_iter().filter(|&kind| counts[kind as usize] > 0 || match source {
        Source::Codex => matches!(kind, Kind::Cli | Kind::Subagent | Kind::Exec | Kind::AppServer | Kind::Other),
        // agy's kinds (`SessionKind::of`); none has usage before P3
        Source::Agy => matches!(kind, Kind::Cli | Kind::Subagent),
        _ => matches!(kind, Kind::Cli | Kind::Sdk | Kind::Background),
    }).collect()
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    /// About what the 15 labels and the note under them stand (`agy-p2-app` screenshots: 440pt).
    const LABELS_MENU_H: f32 = 15. * (MENU_ITEM_H + 2.) + 60.;

    #[test]
    fn the_labels_menu_is_whole_at_the_default_size_and_capped_by_a_short_window() {
        for viewport in [900., 770., 560.] {
            assert!(labels_menu_max_h(px(viewport)) > px(LABELS_MENU_H), "{viewport}pt shows it whole");
        }
        for viewport in [480., 440.] {
            let cap = labels_menu_max_h(px(viewport));
            assert!(cap < px(LABELS_MENU_H), "{viewport}pt scrolls it");
            assert!(cap + px(TOOLBAR_H) < px(viewport), "{viewport}pt holds it under the toolbar");
        }
        assert_eq!(labels_menu_max_h(px(120.)), px(LABELS_MENU_MIN_H));
    }
}
