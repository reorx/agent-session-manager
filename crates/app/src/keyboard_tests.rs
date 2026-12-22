//! Behavior: the keyboard paths of a search. The whole app runs in a headless window on the core
//! fixture tree, and keys go through GPUI's own dispatch: the bindings of `bind_keys`, the key
//! contexts of the focused element and the action handlers of `AppRoot`. No OS event is sent,
//! so nothing can land in another application.
//!
//! No `use gpui_kit::*` here: with `test-support` on, the glob carries GPUI's `test` attribute.

use std::time::Duration;

use agent_session_core::claude::paths::ClaudeDir;
use agent_session_core::model::SessionId;
use gpui_kit::component::Root;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, App, AppContext as _, Entity, Focusable as _, TestAppContext, Window};

use crate::toolbar::SEARCH_DEBOUNCE;
use crate::{AppPaths, AppRoot, IndexStatus, bind_keys, style};

struct Harness {
    _dir: tempfile::TempDir,
    app: Entity<AppRoot>,
    window: AnyWindowHandle,
}

/// The app on the fixture sessions, with a throw-away index and view state, once the start-up
/// scan is over.
fn launch(cx: &mut TestAppContext) -> Harness {
    launch_with(cx, |_| {})
}

/// `launch`, after `prepare` put whatever it likes into the throw-away directory (`state.json`).
fn launch_with(cx: &mut TestAppContext, prepare: impl FnOnce(&std::path::Path)) -> Harness {
    let h = start(cx, prepare, |dir| dir.join("index.sqlite"));
    wait_until(cx, &h, "the start-up scan", |app, cx| matches!(app.index_status, IndexStatus::Idle(_)) && shown_rows(app, cx) > 0);
    h
}

/// The app with its window, without waiting for anything; `db` says where the index goes.
fn start(cx: &mut TestAppContext, prepare: impl FnOnce(&std::path::Path), db: impl FnOnce(&std::path::Path) -> std::path::PathBuf) -> Harness {
    start_on(cx, prepare, |_| {}, db)
}

/// `start`, after `more` added its own files to the copy of the fixture Claude directory.
fn start_on(
    cx: &mut TestAppContext,
    prepare: impl FnOnce(&std::path::Path),
    more: impl FnOnce(&std::path::Path),
    db: impl FnOnce(&std::path::Path) -> std::path::PathBuf,
) -> Harness {
    start_at(cx, prepare, more, db, default_agy)
}

/// The harness's agy root: agy's default one (`.gemini/antigravity-cli`) under a home of its
/// own in the throw-away directory, never the real one. Missing unless `prepare` put a copy of
/// the fixture there (`copy_agy`).
fn default_agy(dir: &std::path::Path) -> agent_session_core::agy::AgyDir {
    agent_session_core::agy::AgyDir::new(dir.join("home/.gemini/antigravity-cli")).with_home(&dir.join("home"))
}

/// `start_on`, with the agy root `agy` gives.
fn start_at(
    cx: &mut TestAppContext,
    prepare: impl FnOnce(&std::path::Path),
    more: impl FnOnce(&std::path::Path),
    db: impl FnOnce(&std::path::Path) -> std::path::PathBuf,
    agy: impl FnOnce(&std::path::Path) -> agent_session_core::agy::AgyDir,
) -> Harness {
    // no live thread, no herdr: what these tests never start (`a_test_app_starts_no_live_thread…`)
    start_full(cx, prepare, more, db, agy, |_| crate::live::LiveConfig::default())
}

/// `start_at`, with the live thread `live` configures (given the throw-away directory).
fn start_full(
    cx: &mut TestAppContext,
    prepare: impl FnOnce(&std::path::Path),
    more: impl FnOnce(&std::path::Path),
    db: impl FnOnce(&std::path::Path) -> std::path::PathBuf,
    agy: impl FnOnce(&std::path::Path) -> agent_session_core::agy::AgyDir,
    live: impl FnOnce(&std::path::Path) -> crate::live::LiveConfig,
) -> Harness {
    let dir = tempfile::tempdir().unwrap();
    prepare(dir.path());
    let claude = dir.path().join("claude");
    copy_fixture(std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../core/tests/fixtures/claude")), &claude);
    more(&claude);
    let paths = AppPaths {
        claude: ClaudeDir::new(claude),
        // missing unless `prepare` put a Codex home there (`copy_codex`)
        codex: agent_session_core::codex::CodexDir::new(dir.path().join("codex")),
        agy: agy(dir.path()),
        db: db(dir.path()),
        state: dir.path().join("state.json"),
        favorites: agent_session_core::favorites::FavoritesDir { root: dir.path().join("favorites"), trash: agent_session_core::favorites::Trash::Dir(dir.path().join("trash")), from_env: false },
        live: live(dir.path()),
    };
    // the store and search threads are real ones; the test scheduler must put up with their wake-ups
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        style::install_theme(cx);
        bind_keys(cx);
    });
    let mut app = None;
    let window = cx.add_window(|window, cx| {
        let view = cx.new(|cx| AppRoot::new(paths, window, cx));
        app = Some(view.clone());
        Root::new(view, window, cx)
    });
    Harness { _dir: dir, app: app.expect("the window builds the app"), window: window.into() }
}

/// The store and search threads answer in real time, while the test executor only runs what
/// is ready: look again every few milliseconds.
fn wait_until(cx: &mut TestAppContext, h: &Harness, what: &str, ready: impl Fn(&AppRoot, &App) -> bool) {
    for _ in 0..500 {
        cx.run_until_parked();
        if h.app.read_with(cx, |app, cx| ready(app, cx)) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for {what}");
}

fn in_window<R>(cx: &mut TestAppContext, h: &Harness, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
    cx.update_window(h.window, |_, window, cx| f(window, cx)).expect("the test window is open")
}

fn press(cx: &mut TestAppContext, h: &Harness, key: &str) {
    in_window(cx, h, |window, cx| window.press(key, cx));
}

fn type_text(cx: &mut TestAppContext, h: &Harness, text: &str) {
    in_window(cx, h, |window, cx| window.input(text, cx));
}

fn shown_rows(app: &AppRoot, cx: &App) -> usize {
    app.table.read(cx).delegate().ix.len()
}

fn search_box(cx: &mut TestAppContext, h: &Harness) -> String {
    h.app.read_with(cx, |app, cx| app.search.read(cx).value().to_string())
}

/// (the search box has the focus, the table has the focus)
fn focus(cx: &mut TestAppContext, h: &Harness) -> (bool, bool) {
    let app = h.app.clone();
    in_window(cx, h, |window, cx| {
        let app = app.read(cx);
        (app.search.read(cx).focus_handle(cx).is_focused(window), app.table.read(cx).focus_handle(cx).is_focused(window))
    })
}

fn search_done(app: &AppRoot, _: &App) -> bool {
    app.search_summary.is_some()
}

fn sort_like_header(cx: &mut TestAppContext, h: &Harness, key: &str) {
    use gpui_kit::component::table::{ColumnSort, TableDelegate};
    let (table, col, sort) = h.app.read_with(cx, |app, cx| {
        let delegate = app.table.read(cx).delegate();
        let col = (0..delegate.columns_count(cx)).find(|ix| delegate.column(*ix, cx).key == key).unwrap();
        let sort = match delegate.column(col, cx).sort.unwrap() {
            ColumnSort::Default => ColumnSort::Descending,
            ColumnSort::Descending => ColumnSort::Ascending,
            ColumnSort::Ascending => ColumnSort::Default,
        };
        (app.table.clone(), col, sort)
    });
    // TableState::perform_sort is private. Use its delegate entry point with the same
    // direction cycle and notification, without calling AppRoot's selection repair.
    // Native icon hit testing and TableState's header arrows are verified on the desktop.
    in_window(cx, h, |window, cx| {
        table.update(cx, |table, cx| {
            table.delegate_mut().perform_sort(col, sort, window, cx);
            cx.notify();
        });
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_scan_refreshes_catalog_context_in_the_table_and_selected_metadata(cx: &mut TestAppContext) {
    let h = launch(cx);
    let id = "11111111-aaaa-4bbb-8ccc-000000000001";
    h.app.update(cx, |app, cx| {
        let ix = app.table.read(cx).delegate().ix.iter().position(|&i| app.table.read(cx).delegate().rows[i].id == id).unwrap();
        app.select_row(ix, cx);
        assert_eq!(app.selected.as_ref().unwrap().context_fmt, "1%");
    });
    let dir = h._dir.path().join("claude/cache/model-catalog");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("test-cc.json"), r#"{"catalog":{"config":{"models":[{"id":"claude-opus-5","runtime":{"max_input_tokens":100000}}]}}}"#).unwrap();
    h.app.update(cx, |app, _| app.store.request(crate::store::StoreRequest::Scan { quiet: false }));
    wait_until(cx, &h, "catalog context refresh", |app, _| app.catalog.window("claude-opus-5") == Some(100_000));
    h.app.read_with(cx, |app, cx| {
        let row = app.table.read(cx).delegate().rows.iter().find(|r| r.id == id).unwrap();
        assert_eq!(row.context_fmt, "14%");
        assert_eq!(app.selected.as_ref().unwrap().id, id);
        assert_eq!(app.selected.as_ref().unwrap().context_detail, "14k / 100k · peak 40k");
        assert!((row.context_pct.unwrap() - 0.14305).abs() < 1e-6);
    });
}

#[gpui_kit::test]
fn header_sort_keeps_the_selected_session_in_all_three_directions(cx: &mut TestAppContext) {
    use gpui_kit::component::table::ColumnSort;
    let h = launch(cx);
    let id = h.app.update(cx, |app, cx| {
        app.selection_event_count = Some(0);
        app.select_row(0, cx);
        app.selected.as_ref().unwrap().id.clone()
    });
    for sort in [Some(ColumnSort::Descending), Some(ColumnSort::Ascending), None] {
        sort_like_header(cx, &h, "prompts");
        let position = h.app.read_with(cx, |app, cx| {
            let delegate = app.table.read(cx).delegate();
            assert_eq!(delegate.sort_state().map(|(_, dir)| dir), sort);
            assert_eq!(app.selected.as_ref().unwrap().id, id, "detail must keep its session");
            delegate.position_of(&id).unwrap()
        });
        assert_selection_settled(cx, &h, position);
    }
}

#[gpui_kit::test]
fn header_sort_on_an_empty_table_does_not_create_a_selection(cx: &mut TestAppContext) {
    let h = launch(cx);
    h.app.update(cx, |app, cx| {
        app.selection_event_count = Some(0);
        app.set_project(Some("no-such-project".into()), cx);
    });
    for _ in 0..3 {
        sort_like_header(cx, &h, "prompts");
        h.app.read_with(cx, |app, cx| {
            assert!(app.selected.is_none());
            assert!(app.saved.selected_id.is_none());
            assert_eq!(app.table.read(cx).selected_row(), None);
            assert_eq!(app.selection_event_count, Some(0));
        });
    }
}

#[gpui_kit::test]
fn matches_header_sort_keeps_the_selected_session_and_detail_hit(cx: &mut TestAppContext) {
    use gpui_kit::component::table::ColumnSort;
    let h = launch(cx);
    press(cx, &h, "cmd-f");
    type_text(cx, &h, "e");
    press(cx, &h, "enter");
    wait_until(cx, &h, "multiple search results", |app, cx| search_done(app, cx) && shown_rows(app, cx) > 1);
    wait_until(cx, &h, "selected result messages", |app, _| app.detail.hit_position().is_some());
    let (id, hit) = h.app.update(cx, |app, _| {
        app.selection_event_count = Some(0);
        (app.selected.as_ref().unwrap().id.clone(), app.detail.hit_position())
    });
    for sort in [Some(ColumnSort::Descending), Some(ColumnSort::Ascending), None] {
        sort_like_header(cx, &h, "matches");
        let position = h.app.read_with(cx, |app, cx| {
            let delegate = app.table.read(cx).delegate();
            assert_eq!(delegate.sort_state().map(|(_, dir)| dir), sort);
            assert_eq!(app.selected.as_ref().unwrap().id, id);
            assert_eq!(app.detail.hit_position(), hit, "sorting must not clear or reload the detail");
            delegate.position_of(&id).unwrap()
        });
        assert_selection_settled(cx, &h, position);
    }
}

fn assert_selection_settled(cx: &mut TestAppContext, h: &Harness, row: usize) {
    cx.run_until_parked();
    h.app.read_with(cx, |app, cx| {
        assert!(app.selection_event_count.unwrap() <= 32, "selection feedback loop: {:?} events", app.selection_event_count);
        let table = app.table.read(cx);
        assert_eq!(table.selected_row(), Some(row));
        assert_eq!(app.selected.as_ref().unwrap().id, table.delegate().row(row).id);
        assert_eq!(app.saved.selected_id.as_deref(), Some(table.delegate().row(row).id.as_ref()));
    });
}

#[gpui_kit::test]
fn multiple_selections_in_one_update_settle_on_the_last_row(cx: &mut TestAppContext) {
    let h = launch(cx);
    h.app.update(cx, |app, cx| {
        app.selection_event_count = Some(0);
        app.select_row(1, cx);
        app.select_row(0, cx);
    });
    assert_selection_settled(cx, &h, 0);
}

#[gpui_kit::test]
fn table_click_notifications_and_keyboard_navigation_still_select_rows(cx: &mut TestAppContext) {
    let h = launch(cx);
    h.app.update(cx, |app, cx| {
        app.selection_event_count = Some(0);
        // This is the same TableState entry point used by mouse clicks, including its events.
        app.table.update(cx, |table, cx| {
            table.set_selected_row(0, cx);
            table.set_selected_row(1, cx);
        });
    });
    assert_selection_settled(cx, &h, 1);
    press(cx, &h, "down");
    assert_selection_settled(cx, &h, 2);
}

#[gpui_kit::test]
fn filtering_after_a_selection_and_clearing_the_table_discard_old_events(cx: &mut TestAppContext) {
    let h = launch(cx);
    h.app.update(cx, |app, cx| {
        app.selection_event_count = Some(0);
        app.select_row(1, cx);
        app.set_project(Some("/Users/me/Code/beta".into()), cx);
        app.select_row(0, cx);
    });
    assert_selection_settled(cx, &h, 0);
    h.app.update(cx, |app, cx| {
        app.select_row(1, cx);
        app.set_project(Some("no-such-project".into()), cx);
    });
    cx.run_until_parked();
    h.app.read_with(cx, |app, cx| {
        assert!(app.selection_event_count.unwrap() <= 32);
        assert!(app.selected.is_none());
        assert_eq!(app.table.read(cx).selected_row(), None);
    });
}

#[gpui_kit::test]
fn autoplay_filter_sort_and_explicit_selection_settle_together(cx: &mut TestAppContext) {
    use gpui_kit::component::table::ColumnSort;
    use crate::model::{RangePreset, project_entries};

    let h = launch(cx);
    h.app.update(cx, |app, cx| app.select_row(2, cx));
    h.app.update(cx, |app, cx| {
        app.selection_event_count = Some(0);
        app.set_project(None, cx);
        app.set_range(RangePreset::Days30, cx);
        let delegate = app.table.read(cx).delegate();
        let busiest = project_entries((0..delegate.ix.len()).map(|i| delegate.row(i)))
            .into_iter().max_by_key(|p| p.count).expect("fixture has recent transcripts");
        app.set_project(Some(busiest.key), cx);
        app.table.update(cx, |table, cx| {
            table.delegate_mut().set_sort("cost", ColumnSort::Descending);
            table.refresh(cx);
        });
        app.select_row(0, cx);
    });
    assert_selection_settled(cx, &h, 0);
}

#[gpui_kit::test]
fn the_table_has_the_focus_after_launch_so_shortcuts_work_before_any_click(cx: &mut TestAppContext) {
    let h = launch(cx);
    assert_eq!(focus(cx, &h), (false, true), "a window without a focus drops every key binding and menu action");
    assert!(h.app.read_with(cx, |app, _| app.detail_visible));
    press(cx, &h, "cmd-\\");
    assert!(!h.app.read_with(cx, |app, _| app.detail_visible), "cmd-\\ hides the detail panel");
}

#[gpui_kit::test]
fn escape_in_the_search_box_drops_the_search_and_hands_the_focus_to_the_table(cx: &mut TestAppContext) {
    let h = launch(cx);
    let all = h.app.read_with(cx, shown_rows);

    press(cx, &h, "cmd-f");
    assert_eq!(focus(cx, &h), (true, false), "cmd-f puts the cursor into the search box");
    type_text(cx, &h, "parser");
    assert_eq!(search_box(cx, &h), "parser");
    cx.executor().advance_clock(SEARCH_DEBOUNCE + Duration::from_millis(10));
    wait_until(cx, &h, "the search for a typed query", search_done);
    h.app.read_with(cx, |app, cx| {
        assert_eq!(app.query, "parser");
        assert!(app.table.read(cx).delegate().search_active());
        assert_eq!(shown_rows(app, cx), 1, "only the session with hits is listed");
    });

    press(cx, &h, "escape");
    assert_eq!(search_box(cx, &h), "", "the box is emptied");
    assert_eq!(focus(cx, &h), (false, true), "the focus goes back to the table");
    h.app.read_with(cx, |app, cx| {
        assert!(!app.searching() && app.search_summary.is_none());
        assert!(!app.table.read(cx).delegate().search_active(), "the Matches column is gone");
        assert_eq!(shown_rows(app, cx), all, "every session is listed again");
    });
}

#[gpui_kit::test]
fn enter_searches_at_once_and_n_steps_through_the_hits_while_the_table_has_the_focus(cx: &mut TestAppContext) {
    let h = launch(cx);
    let hit = |app: &AppRoot, _: &App| app.detail.hit_position();

    press(cx, &h, "cmd-f");
    type_text(cx, &h, "parser");
    press(cx, &h, "enter");
    assert_eq!(focus(cx, &h), (false, true), "enter hands the focus to the table");
    // no clock moved: the search did not wait for the typing pause
    wait_until(cx, &h, "the search started by enter", search_done);
    // hits count by place (a prompt, a step, a reply, a summary): one in each of turns 1, 2 and 4
    wait_until(cx, &h, "the conversation of the session with hits", |app, cx| hit(app, cx) == Some((1, 3)));

    press(cx, &h, "n");
    assert_eq!(h.app.read_with(cx, hit), Some((2, 3)));
    press(cx, &h, "shift-n");
    assert_eq!(h.app.read_with(cx, hit), Some((1, 3)));
    press(cx, &h, "shift-n");
    assert_eq!(h.app.read_with(cx, hit), Some((3, 3)), "stepping wraps around");
    press(cx, &h, "cmd-g");
    assert_eq!(h.app.read_with(cx, hit), Some((1, 3)));

    press(cx, &h, "cmd-f");
    type_text(cx, &h, "n");
    assert_eq!(search_box(cx, &h), "parsern", "in the search box n is a letter");
    assert_eq!(h.app.read_with(cx, hit), Some((1, 3)));
    press(cx, &h, "cmd-g");
    assert_eq!(h.app.read_with(cx, hit), Some((2, 3)), "cmd-g steps from anywhere");
}

#[gpui_kit::test]
fn rerunning_the_same_search_does_not_reread_the_conversation(cx: &mut TestAppContext) {
    let h = launch(cx);
    press(cx, &h, "cmd-f");
    type_text(cx, &h, "parser");
    press(cx, &h, "enter");
    wait_until(cx, &h, "the search started by enter", search_done);
    wait_until(cx, &h, "the conversation marked for it", |app, _| app.detail.hit_position().is_some());
    let (seq, id) = h.app.read_with(cx, |app, _| (app.conversation_seq, app.selected.as_ref().unwrap().id.clone()));

    // a filter change searches again, with the same query
    h.app.update(cx, |app, cx| app.toggle_empty_sessions(cx));
    wait_until(cx, &h, "the search after the filter change", search_done);
    h.app.read_with(cx, |app, _| {
        assert_eq!(app.selected.as_ref().unwrap().id, id);
        assert_eq!(app.conversation_seq, seq, "the same search marks the same places: nothing to read again");
        assert!(app.detail.hit_position().is_some());
    });

    in_window(cx, &h, |window, cx| h.app.update(cx, |app, cx| app.set_query("parse", window, cx)));
    assert_ne!(h.app.read_with(cx, |app, _| app.conversation_seq), seq, "another query reads the transcript again");
}

#[gpui_kit::test]
fn a_picked_custom_range_filters_the_table_and_hands_the_focus_back_to_it(cx: &mut TestAppContext) {
    use chrono::NaiveDate;
    use gpui_kit::component::calendar::Date;
    use gpui_kit::component::date_picker::DatePickerEvent;

    use crate::model::RangePreset;

    let h = launch(cx);
    h.app.update(cx, |app, cx| app.set_range(RangePreset::Custom, cx));
    // while the user clicks through the calendar, the picker has the focus
    let picker = h.app.read_with(cx, |app, _| app.date_picker.clone());
    in_window(cx, &h, |window, cx| picker.read(cx).focus_handle(cx).focus(window, cx));
    assert_eq!(focus(cx, &h), (false, false));

    // what the picker sends once both ends are picked; fixture transcripts carry checkout mtimes,
    // so the range picks a history-only session with a fixed date (S4, 2026-08-20)
    let day = |d: u32| NaiveDate::from_ymd_opt(2026, 8, d).unwrap();
    picker.update(cx, |_, cx| cx.emit(DatePickerEvent::Change(Date::Range(Some(day(1)), Some(day(31))))));
    cx.run_until_parked();
    h.app.read_with(cx, |app, cx| {
        assert_eq!((app.range, app.custom_range), (RangePreset::Custom, Some((day(1), day(31)))));
        let delegate = app.table.read(cx).delegate();
        let shown: Vec<&str> = (0..delegate.ix.len()).map(|i| delegate.row(i).short_id.as_ref()).collect();
        assert_eq!(shown, ["44444444"]);
    });
    assert_eq!(focus(cx, &h), (false, true), "the table has the focus again");
    press(cx, &h, "cmd-\\");
    assert!(!h.app.read_with(cx, |app, _| app.detail_visible), "so its shortcuts work right away");

    // half a range (the first click) changes nothing yet
    picker.update(cx, |_, cx| cx.emit(DatePickerEvent::Change(Date::Range(Some(day(5)), None))));
    cx.run_until_parked();
    assert_eq!(h.app.read_with(cx, |app, _| app.custom_range), Some((day(1), day(31))));
}

#[gpui_kit::test]
fn command_d_favorites_and_unfavorites_and_filter_composes(cx: &mut TestAppContext) {
    let h = launch(cx);
    h.app.update(cx, |app, cx| app.select_row(0, cx));
    press(cx, &h, "cmd-d");
    wait_until(cx, &h, "favorite", |app, _| app.selected.as_ref().is_some_and(|r| r.favorite));
    click_on(cx, &h, "toolbar-favorites-only");
    assert_eq!(h.app.read_with(cx, shown_rows), 1);
    press(cx, &h, "cmd-d");
    wait_until(cx, &h, "unfavorite", |app, cx| shown_rows(app, cx) == 0);
    assert!(!cx.has_pending_prompt());
    click_on(cx, &h, "toolbar-favorites-only");
    assert!(h.app.read_with(cx, shown_rows) > 1);
}

#[gpui_kit::test]
fn select_all_kinds_only_changes_the_kinds_offered_in_the_menu(cx: &mut TestAppContext) {
    use crate::model::{Kind, KindSet};
    let h = start(cx, |dir| {
        std::fs::write(dir.join("state.json"), r#"{"kinds":{"cli":false,"sdk":false,"exec":false},"favorites_only":true}"#).unwrap();
    }, |dir| dir.join("index.sqlite"));
    wait_until(cx, &h, "the ledger", usage_loaded);
    usage_on(cx, &h, september());
    click_on(cx, &h, "toolbar-usage-kind");
    click_on(cx, &h, "kind-select-all");
    h.app.read_with(cx, |app, cx| {
        let filter = app.current_filter(cx);
        assert!(filter.kinds.contains(Kind::Cli) && filter.kinds.contains(Kind::Sdk));
        assert!(!filter.kinds.contains(Kind::Exec), "Exec was not offered in Usage");
        assert!(filter.favorites_only);
    });
    press(cx, &h, "ctrl-1");
    click_on(cx, &h, "toolbar-kind");
    click_on(cx, &h, "kind-select-all");
    assert!(gpui_kit::VisualTestContext::from_window(h.window, cx).debug_bounds("kind-select-all").is_none());
    h.app.read_with(cx, |app, cx| {
        let filter = app.current_filter(cx);
        assert_eq!(filter.kinds, KindSet::default());
        assert!(filter.favorites_only);
    });
    click_on(cx, &h, "toolbar-kind");
    click_on(cx, &h, "kind-select-all");
    assert!(gpui_kit::VisualTestContext::from_window(h.window, cx).debug_bounds("kind-select-all").is_some(), "already selected: the disabled item leaves the menu open");
}
#[gpui_kit::test]
fn changing_favorites_directory_moves_files_and_restores_focus(cx: &mut TestAppContext) {
    let h = launch(cx); h.app.update(cx, |app, cx| app.select_row(0, cx)); press(cx, &h, "cmd-d");
    wait_until(cx, &h, "favorite", |app, _| app.selected.as_ref().is_some_and(|r| r.favorite));
    in_window(cx, &h, |window, cx| h.app.update(cx, |app, cx| app.change_favorites_folder(window, cx)));
    let new = agent_session_core::config::canonical_root(&h._dir.path().join("new-favorites")).unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![new.clone()]));
    wait_until(cx, &h, "migration", |app, _| app.selected.as_ref().is_some_and(|r| r.transcript_path.as_ref().is_some_and(|p| p.starts_with(&new))));
    assert_eq!(focus(cx, &h), (false, true));
}

pub(crate) fn copy_fixture(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap(); let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() { copy_fixture(&entry.path(), &target); }
        else { std::fs::copy(entry.path(), target).unwrap(); }
    }
}

/// Tokens of the response `append_response` writes.
pub(crate) const APPENDED: agent_session_core::model::Tokens =
    agent_session_core::model::Tokens { input: 10, cache_write_5m: 0, cache_write_1h: 3_000, cache_read: 50_000, output: 1_200, web_search: 0 };

/// Append one assistant response of `model` at `ts_ms` (ms since epoch) to the transcript of
/// `session_id` under `claude/projects/-Users-me-Code-alpha`, as Claude Code would.
pub(crate) fn append_response(claude: &std::path::Path, session_id: &str, msg_id: &str, model: &str, ts_ms: i64) {
    use std::io::Write as _;
    let ts = chrono::DateTime::from_timestamp_millis(ts_ms).unwrap().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let t = APPENDED;
    let line = serde_json::json!({
        "parentUuid": null, "isSidechain": false, "userType": "external", "entrypoint": "cli", "cwd": "/Users/me/Code/alpha",
        "sessionId": session_id, "version": "2.1.260", "gitBranch": "main", "uuid": format!("appended-{msg_id}"), "timestamp": ts,
        "requestId": format!("req_{msg_id}"), "type": "assistant",
        "message": {"model": model, "id": msg_id, "type": "message", "role": "assistant", "content": [{"type": "text", "text": "Appended."}],
            "stop_reason": "end_turn",
            "usage": {"input_tokens": t.input, "cache_creation_input_tokens": t.cache_write_1h, "cache_read_input_tokens": t.cache_read, "output_tokens": t.output,
                "server_tool_use": {"web_search_requests": 0, "web_fetch_requests": 0}, "service_tier": "standard",
                "cache_creation": {"ephemeral_1h_input_tokens": t.cache_write_1h, "ephemeral_5m_input_tokens": 0}, "speed": "standard"}},
    });
    let path = claude.join("projects/-Users-me-Code-alpha").join(format!("{session_id}.jsonl"));
    let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
    writeln!(file, "{line}").unwrap();
}

#[gpui_kit::test]
fn last_copy_requires_confirmation_and_cancel_keeps_it(cx: &mut TestAppContext) {
    let h = launch(cx);
    let original = h.app.update(cx, |app, cx| { app.select_row(0, cx); app.selected.as_ref().unwrap().transcript_path.clone().unwrap() });
    press(cx, &h, "cmd-d");
    wait_until(cx, &h, "favorite", |app, _| app.selected.as_ref().is_some_and(|r| r.favorite));
    std::fs::remove_file(original).unwrap();
    press(cx, &h, "cmd-d"); cx.run_until_parked(); assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("取消"); cx.run_until_parked();
    assert!(h.app.read_with(cx, |app, _| app.selected.as_ref().unwrap().transcript_path.as_ref().unwrap().exists()));
    assert_eq!(focus(cx, &h), (false, true));
}

const S1: &str = "11111111-aaaa-4bbb-8ccc-000000000001";
const S4: &str = "44444444-aaaa-4bbb-8ccc-000000000004";

fn select(cx: &mut TestAppContext, h: &Harness, id: &str) {
    h.app.update(cx, |app, cx| {
        let row = app.table.read(cx).delegate().position_of(id).expect("the session is listed");
        app.select_row(row, cx);
    });
}

/// The test platform's clipboard: the system one is never touched.
fn clipboard(cx: &mut TestAppContext) -> Option<String> {
    cx.read_from_clipboard().and_then(|item| item.text())
}

#[gpui_kit::test]
fn command_c_copies_the_session_id_and_shift_command_c_the_resume_command(cx: &mut TestAppContext) {
    let h = launch(cx);
    select(cx, &h, S1);
    assert_eq!(focus(cx, &h), (false, true));
    press(cx, &h, "cmd-c");
    assert_eq!(clipboard(cx).as_deref(), Some(S1));
    press(cx, &h, "cmd-shift-c");
    // without a cd when the fixture's project folder is not on this machine
    let project = "/Users/me/Code/alpha";
    assert_eq!(clipboard(cx), crate::actions::resume_command(&SessionId::claude(S1), project, std::path::Path::new(project).is_dir()));
    assert!(clipboard(cx).unwrap().ends_with(&format!("claude --resume {S1}")));
}

#[gpui_kit::test]
fn dragging_conversation_text_copies_the_selected_tool_output_input_prompt_and_reply(cx: &mut TestAppContext) {
    use gpui_kit::{Modifiers, VisualTestContext, point, px, size};
    use crate::conversation::Card;

    let h = launch(cx);
    press(cx, &h, "cmd-alt-r");
    h.app.update(cx, |app, _| app.search_opts.scope.tools = true);
    press(cx, &h, "cmd-f");
    type_text(cx, &h, r"Cargo\.toml");
    press(cx, &h, "enter");
    wait_until(cx, &h, "the search", search_done);
    wait_until(cx, &h, "the conversation with tool hits", |app, _| app.detail.hit_position() == Some((1, 2)));
    h.app.read_with(cx, |app, _| {
        let Card::Turn(turn) = &app.detail.view.as_ref().unwrap().cards[0] else { panic!("the first turn") };
        assert_eq!(turn.steps[1].label, "Bash");
        assert!(app.detail.open_steps.contains(&(0, 1)), "the search opened the tool output");
    });

    // Starting a selection in the conversation takes focus from the search input.
    press(cx, &h, "cmd-f");
    let mut window = VisualTestContext::from_window(h.window, cx);
    window.simulate_resize(size(px(1440.), px(1600.)));
    window.run_until_parked();

    for (selector, y, expected) in [
        ("conversation-text-0-4", 37.5, "Cargo.toml"),
        ("conversation-input-0-1-0", 7.5, "# List files"),
        ("conversation-text-1-0", 8., "Please refactor the parser to handle nested arrays"),
        ("conversation-text-3-1", 8., "Done. The parser now handles nested arrays; 14 tests pass."),
    ] {
        let bounds = window.debug_bounds(selector).unwrap_or_else(|| panic!("{selector} on screen"));
        let start = point(bounds.left() + px(0.5), bounds.top() + px(y));
        let end = point(bounds.right() - px(1.), start.y);
        drag_text(&mut window, start, end);
        press(&mut window, &h, "cmd-c");
        assert_eq!(clipboard(&mut window).as_deref(), Some(expected), "{selector}");
    }

    let first = window.debug_bounds("conversation-input-0-1-0").unwrap();
    let last = window.debug_bounds("conversation-input-0-1-1").unwrap();
    drag_text(&mut window, point(last.right() - px(1.), last.top() + px(22.5)), point(first.left() + px(0.5), first.center().y));
    press(&mut window, &h, "cmd-c");
    assert_eq!(clipboard(&mut window).as_deref(), Some("# List files\n$ ls -la\nfind . -name '*.rs'"));

    window.simulate_click(first.center(), Modifiers::none());
    press(&mut window, &h, "cmd-c");
    assert_eq!(clipboard(&mut window).as_deref(), Some(S1), "clicking without a drag clears the selection");
}

#[gpui_kit::test]
fn dragging_conversation_text_copies_across_prose_and_code_in_the_usage_drawer(cx: &mut TestAppContext) {
    use agent_session_core::model::ConvItem;
    use gpui_kit::{VisualTestContext, point, px, size};
    use crate::conversation::tests::{text, turn, view_of};

    let h = launch(cx);
    press(cx, &h, "ctrl-2");
    open_in_drawer(cx, &h, S1);
    wait_until(cx, &h, "the drawer's conversation", drawer_ready);
    h.app.update(cx, |app, cx| {
        let mut turn = turn(Some(1), None, "Prompt", Vec::new());
        turn.reply.as_mut().unwrap().text = text("Use `路径`.\n\n```text\n    first\n    second\n```");
        app.usage_drawer.detail.set_conversation(view_of(vec![ConvItem::Turn(turn)]).into(), false);
        cx.notify();
    });

    let mut window = VisualTestContext::from_window(h.window, cx);
    window.simulate_resize(size(px(1440.), px(900.)));
    window.run_until_parked();
    let prose = window.debug_bounds("conversation-text-0-1-0").expect("the prose");
    let code = window.debug_bounds("conversation-text-0-1-1").expect("the fenced code");
    let start = point(prose.left() + px(0.5), prose.center().y);
    let end = point(code.right() - px(10.), code.top() + px(29.5));
    drag_text(&mut window, start, end);
    press(&mut window, &h, "cmd-c");
    assert_eq!(clipboard(&mut window).as_deref(), Some("Use `路径`.\n    first\n    second"));
    assert_eq!(view_focus(&mut window, &h), (true, false), "Usage shortcuts work after a drag");
}

fn drag_text(window: &mut gpui_kit::VisualTestContext, start: gpui_kit::Point<gpui_kit::Pixels>, end: gpui_kit::Point<gpui_kit::Pixels>) {
    use gpui_kit::{Modifiers, MouseButton};
    window.simulate_mouse_move(start, None, Modifiers::none());
    window.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    window.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
    window.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
}

#[gpui_kit::test]
fn command_c_in_the_search_box_does_not_copy_the_session_id(cx: &mut TestAppContext) {
    let h = launch(cx);
    select(cx, &h, S1);
    press(cx, &h, "cmd-f");
    type_text(cx, &h, "parser");
    press(cx, &h, "cmd-a");
    press(cx, &h, "cmd-c");
    assert_eq!(clipboard(cx).as_deref(), Some("parser"), "the box copies its own text");
    press(cx, &h, "escape");
    press(cx, &h, "cmd-c");
    assert_eq!(clipboard(cx).as_deref(), Some(S1), "back in the table cmd-c copies the id again");
}

#[gpui_kit::test]
fn copying_the_resume_command_of_a_history_session_copies_nothing(cx: &mut TestAppContext) {
    let h = launch(cx);
    select(cx, &h, S4);
    press(cx, &h, "cmd-shift-c");
    assert_eq!(clipboard(cx), None, "the transcript is gone: there is nothing to resume");
    press(cx, &h, "cmd-c");
    assert_eq!(clipboard(cx).as_deref(), Some(S4), "its id can still be copied");
}

/// The row at the top of the conversation list.
fn top_row(app: &AppRoot, _: &App) -> Option<crate::conversation::Row> {
    app.detail.rows.get(app.detail.list.logical_scroll_top().item_ix).copied()
}

fn conversation_shown(app: &AppRoot, _: &App) -> bool {
    app.detail.load == crate::detail::Load::Ready && app.detail.has_conversation()
}

#[gpui_kit::test]
fn brackets_jump_between_turns_and_stop_at_the_ends(cx: &mut TestAppContext) {
    use crate::conversation::Row::Head;
    let h = launch(cx);
    select(cx, &h, S1);
    wait_until(cx, &h, "the conversation of S1", conversation_shown);
    // a short session fits the window, and the list pulls a scroll past its end back: a small one
    cx.simulate_window_resize(h.window, gpui_kit::size(gpui_kit::px(1000.), gpui_kit::px(300.)));
    h.app.update(cx, |app, _| app.detail.toggle_turn(1));
    let open = h.app.read_with(cx, |app, _| app.detail.open_turns.clone());
    assert_eq!(h.app.read_with(cx, top_row), Some(Head(0)));

    for expected in [Head(1), Head(2), Head(3), Head(3)] {
        press(cx, &h, "]");
        assert_eq!(h.app.read_with(cx, top_row), Some(expected));
    }
    for expected in [Head(2), Head(1), Head(0), Head(0)] {
        press(cx, &h, "[");
        assert_eq!(h.app.read_with(cx, top_row), Some(expected), "and back, to the first card");
    }
    h.app.read_with(cx, |app, _| assert_eq!(app.detail.open_turns, open, "jumping opens and closes nothing"));
}

#[gpui_kit::test]
fn brackets_do_nothing_on_the_metadata_tab(cx: &mut TestAppContext) {
    use crate::conversation::Row::Head;
    use crate::detail::DetailTab;
    let h = launch(cx);
    select(cx, &h, S1);
    wait_until(cx, &h, "the conversation of S1", conversation_shown);
    cx.simulate_window_resize(h.window, gpui_kit::size(gpui_kit::px(1000.), gpui_kit::px(300.)));
    h.app.update(cx, |app, cx| app.set_detail_tab(DetailTab::Metadata, cx));
    press(cx, &h, "]");
    press(cx, &h, "]");
    h.app.read_with(cx, |app, cx| {
        assert!(app.detail.tab == DetailTab::Metadata);
        assert_eq!(top_row(app, cx), Some(Head(0)), "the hidden conversation stays where it was");
    });
    h.app.update(cx, |app, cx| app.set_detail_tab(DetailTab::Conversation, cx));
    press(cx, &h, "]");
    assert_eq!(h.app.read_with(cx, top_row), Some(Head(1)), "back on Conversation the keys work");
}

#[gpui_kit::test]
fn a_history_session_shows_its_prompts_as_cards(cx: &mut TestAppContext) {
    use crate::conversation::{Card, Row};
    let h = launch(cx);
    select(cx, &h, S4);
    wait_until(cx, &h, "the prompts of S4", conversation_shown);
    h.app.read_with(cx, |app, _| {
        let view = app.detail.view.as_ref().unwrap();
        assert!(view.history);
        assert_eq!(view.summary, "4 prompts from history.jsonl");
        assert!(matches!(&view.cards[1], Card::Turn(t) if t.prompt_only && t.prompt.text.contains("line1\nline2\nline3")), "pasted text restored");
        assert_eq!(app.detail.rows, [Row::Head(0), Row::Head(1), Row::Head(2), Row::Head(3)]);
    });
    // (a search never lists a history-only session: search mode reads transcripts only)
    cx.simulate_window_resize(h.window, gpui_kit::size(gpui_kit::px(1000.), gpui_kit::px(300.)));
    press(cx, &h, "]");
    assert_eq!(h.app.read_with(cx, top_row), Some(Row::Head(1)), "] steps from prompt to prompt");
}

#[gpui_kit::test]
fn hiding_the_sorted_column_from_the_header_menu_keeps_the_selection_and_is_remembered(cx: &mut TestAppContext) {
    use crate::table::{ShowAllColumns, ToggleColumn};
    let h = launch(cx);
    let position = |cx: &mut TestAppContext| h.app.read_with(cx, |app, cx| app.table.read(cx).delegate().position_of(S4).unwrap());
    let by_default = position(cx);
    sort_like_header(cx, &h, "prompts");
    // otherwise the old row index would still point at the session and the test would prove nothing
    assert_ne!(position(cx), by_default, "S4 sits on another row when sorted by prompts");
    select(cx, &h, S4);
    // what a click on a menu item does: the action goes to the focused table and up to AppRoot
    in_window(cx, &h, |window, cx| window.dispatch_action(Box::new(ToggleColumn { key: "prompts".into() }), cx));
    cx.run_until_parked();
    let state = || crate::settings::ViewState::load(&h._dir.path().join("state.json"));
    h.app.read_with(cx, |app, cx| {
        let table = app.table.read(cx);
        assert_eq!(table.delegate().hidden_columns(), ["prompts"]);
        assert_eq!(table.delegate().sort_state(), None, "the order went back to the default");
        let selected = table.selected_row().map(|ix| table.delegate().row(ix).id.to_string());
        assert_eq!(selected.as_deref(), Some(S4), "the same session stays selected where it moved");
    });
    assert_eq!(state().hidden_columns, ["prompts"]);
    assert_eq!(state().sort, None);
    in_window(cx, &h, |window, cx| window.dispatch_action(Box::new(ShowAllColumns), cx));
    cx.run_until_parked();
    assert!(state().hidden_columns.is_empty());
}

// ---- today's usage and automatic scans ----------------------------------------------------

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn usage_loaded(app: &AppRoot, _: &App) -> bool {
    !app.today_label.is_empty()
}

/// What `append_response`'s call costs on `model`, as the status bar writes it.
fn today_of_one_appended(model: &str) -> String {
    use agent_session_core::pricing::{price, price_tokens};
    let cost = price_tokens(&price(model).expect("a model with a price"), &APPENDED, false, false).total();
    format!("Today {}", agent_session_core::format::fmt_usd(cost))
}

fn updated_at(app: &AppRoot, cx: &App, id: &str) -> i64 {
    app.table.read(cx).delegate().rows.iter().find(|r| r.id == id).expect("the session is listed").updated_at
}

#[gpui_kit::test]
fn the_status_bar_shows_todays_cost_and_follows_a_scan(cx: &mut TestAppContext) {
    let h = launch(cx);
    wait_until(cx, &h, "today's usage", usage_loaded);
    h.app.read_with(cx, |app, cx| {
        assert_eq!(app.today_label, "Today $0.00", "the fixture's calls were all made on other days");
        assert!(app.status_left(cx).ends_with(" · Today $0.00"), "{}", app.status_left(cx));
    });

    append_response(&h._dir.path().join("claude"), S1, "msg_today", "claude-opus-5", now_ms());
    h.app.update(cx, |app, cx| app.rescan(false, cx));
    let expected = today_of_one_appended("claude-opus-5");
    wait_until(cx, &h, "today's cost after the scan", |app, _| app.today_label != "Today $0.00");
    h.app.read_with(cx, |app, cx| {
        assert_eq!(app.today_label, expected.as_str(), "the price of the one call made today");
        assert!(app.status_left(cx).ends_with(&format!(" · {expected}")), "{}", app.status_left(cx));
    });

    // the filter does not change what today cost
    h.app.update(cx, |app, cx| app.set_project(Some("no-such-project".into()), cx));
    assert_eq!(h.app.read_with(cx, |app, _| app.today_label.clone()), expected.as_str());

    // a model without a price costs nothing and is counted
    append_response(&h._dir.path().join("claude"), S1, "msg_unpriced", "claude-unknown-9", now_ms());
    h.app.update(cx, |app, cx| app.rescan(false, cx));
    wait_until(cx, &h, "the unpriced call", |app, _| app.today_label.ends_with("(1 unpriced)"));
    assert_eq!(h.app.read_with(cx, |app, _| app.today_label.clone()), format!("{expected} (1 unpriced)").as_str());
}

#[gpui_kit::test]
fn ten_minutes_later_an_appended_transcript_shows_up_without_any_input(cx: &mut TestAppContext) {
    let h = launch(cx);
    wait_until(cx, &h, "today's usage", usage_loaded);
    let before = h.app.read_with(cx, |app, cx| updated_at(app, cx, S1));
    let at = now_ms();
    append_response(&h._dir.path().join("claude"), S1, "msg_idle", "claude-opus-5", at);
    cx.executor().advance_clock(crate::AUTO_SCAN_MIN_GAP);
    cx.run_until_parked();
    std::thread::sleep(Duration::from_millis(300));
    cx.run_until_parked();
    assert_eq!(h.app.read_with(cx, |app, cx| updated_at(app, cx, S1)), before, "nothing scans before the timer is due");

    cx.executor().advance_clock(crate::AUTO_SCAN_IDLE);
    wait_until(cx, &h, "S1 updated by the automatic scan", |app, cx| updated_at(app, cx, S1) != before);
    h.app.read_with(cx, |app, cx| {
        assert_eq!(updated_at(app, cx, S1) / 1000, at / 1000);
        assert_eq!(app.table.read(cx).delegate().row(0).id, S1, "the newest session sorts first");
        assert_eq!(app.today_label, today_of_one_appended("claude-opus-5"));
    });
}

#[gpui_kit::test]
fn scans_triggered_within_thirty_seconds_run_once(cx: &mut TestAppContext) {
    let h = launch(cx);
    let done = |cx: &mut TestAppContext| h.app.read_with(cx, |app, _| app.scans_done);
    let base = done(cx);
    assert!(!h.app.update(cx, |app, cx| app.auto_scan("test", cx)), "the start-up scan just ended");

    cx.executor().advance_clock(crate::AUTO_SCAN_MIN_GAP);
    let sent = h.app.update(cx, |app, cx| [app.auto_scan("test", cx), app.auto_scan("test", cx)]);
    assert_eq!(sent, [true, false], "the second waits for the first to end");
    wait_until(cx, &h, "the automatic scan", |app, _| !app.scan_in_flight);
    std::thread::sleep(Duration::from_millis(100));
    cx.run_until_parked();
    assert_eq!(done(cx), base + 1, "one request, one scan");

    cx.executor().advance_clock(crate::AUTO_SCAN_MIN_GAP - Duration::from_secs(1));
    assert!(!h.app.update(cx, |app, cx| app.auto_scan("test", cx)), "29 s after the last one ended");
    cx.executor().advance_clock(Duration::from_secs(1));
    assert!(h.app.update(cx, |app, cx| app.auto_scan("test", cx)), "30 s after");
    wait_until(cx, &h, "the next automatic scan", |app, _| app.scans_done == base + 2);
}

#[gpui_kit::test]
fn an_automatic_scan_that_finds_nothing_leaves_the_status_bar_alone(cx: &mut TestAppContext) {
    let h = launch(cx);
    h.app.update(cx, |app, _| app.index_status = IndexStatus::Idle("indexed 4 of 4 files in 0.10s".into()));
    cx.executor().advance_clock(crate::AUTO_SCAN_MIN_GAP);
    let base = h.app.update(cx, |app, cx| {
        assert!(app.auto_scan("test", cx));
        assert!(matches!(app.index_status, IndexStatus::Idle(_)), "no 'loading index…' for an automatic scan");
        app.scans_done
    });
    wait_until(cx, &h, "the automatic scan", |app, _| app.scans_done == base + 1);
    h.app.read_with(cx, |app, _| {
        assert!(matches!(&app.index_status, IndexStatus::Idle(s) if s == "indexed 4 of 4 files in 0.10s"), "the summary of the last scan stays");
    });
    // one the user asks for reports even when nothing changed
    h.app.update(cx, |app, cx| app.rescan(false, cx));
    wait_until(cx, &h, "the manual scan", |app, _| app.scans_done == base + 2);
    h.app.read_with(cx, |app, _| assert!(matches!(&app.index_status, IndexStatus::Idle(s) if s.starts_with("index up to date"))));
}

#[gpui_kit::test]
fn crossing_four_moves_today_and_the_range_filter(cx: &mut TestAppContext) {
    use agent_session_core::usage::day_start_ms;
    use chrono::{Local, NaiveDate};

    use crate::model::RangePreset;

    let h = launch(cx);
    wait_until(cx, &h, "today's usage", usage_loaded);
    append_response(&h._dir.path().join("claude"), S1, "msg_today", "claude-opus-5", now_ms());
    h.app.update(cx, |app, cx| {
        app.set_range(RangePreset::Today, cx);
        app.rescan(false, cx);
    });
    let paid = today_of_one_appended("claude-opus-5");
    wait_until(cx, &h, "today's cost", |app, _| app.today_label == paid.as_str());
    let today = h.app.read_with(cx, |app, _| app.usage_day);
    let tomorrow = today.succ_opt().unwrap();
    let at = |day: NaiveDate, h: u32, m: u32| day.and_hms_opt(h, m, 0).unwrap().and_local_timezone(Local).earliest().unwrap().timestamp_millis();
    let since = |app: &AppRoot, cx: &App| app.current_filter(cx).since_ms;

    h.app.update(cx, |app, cx| app.roll_day(at(tomorrow, 3, 59), cx));
    h.app.read_with(cx, |app, cx| {
        assert_eq!((app.usage_day, since(app, cx)), (today, Some(day_start_ms(today, &Local))), "3:59 is still today");
        assert_eq!(app.today_label, paid.as_str());
    });

    h.app.update(cx, |app, cx| app.roll_day(at(tomorrow, 4, 0), cx));
    h.app.read_with(cx, |app, cx| {
        assert_eq!(app.usage_day, tomorrow);
        assert_eq!(since(app, cx), Some(day_start_ms(tomorrow, &Local)), "Today starts at 4:00 of the new day");
        assert_eq!(app.today_label, "Today $0.00", "and counts from zero again");
        assert_eq!(app.range, RangePreset::Today);
    });
}

#[gpui_kit::test]
fn coming_back_to_the_window_scans_at_once(cx: &mut TestAppContext) {
    let h = launch(cx);
    wait_until(cx, &h, "today's usage", usage_loaded);
    let before = h.app.read_with(cx, |app, cx| updated_at(app, cx, S1));
    append_response(&h._dir.path().join("claude"), S1, "msg_back", "claude-opus-5", now_ms());
    cx.executor().advance_clock(crate::AUTO_SCAN_MIN_GAP);
    in_window(cx, &h, |window, _| window.activate_window());
    wait_until(cx, &h, "S1 updated by the scan on activation", |app, cx| updated_at(app, cx, S1) != before);

    // the window loses the focus to another one: nothing scans; it comes back: a scan
    cx.executor().advance_clock(crate::AUTO_SCAN_MIN_GAP);
    let base = h.app.read_with(cx, |app, _| app.scans_done);
    let other = cx.add_window(|_, _| gpui_kit::EmptyView);
    other.update(cx, |_, window, _| window.activate_window()).unwrap();
    cx.run_until_parked();
    std::thread::sleep(Duration::from_millis(100));
    cx.run_until_parked();
    assert_eq!(h.app.read_with(cx, |app, _| (app.scans_done, app.scan_in_flight)), (base, false), "losing the focus scans nothing");
    in_window(cx, &h, |window, _| window.activate_window());
    wait_until(cx, &h, "the scan on coming back", |app, _| app.scans_done == base + 1);
}

#[gpui_kit::test]
fn an_automatic_scan_does_not_scroll_the_table_back_to_the_selected_row(cx: &mut TestAppContext) {
    let h = launch(cx);
    // a few rows tall: the table scrolls
    cx.simulate_window_resize(h.window, gpui_kit::size(gpui_kit::px(1000.), gpui_kit::px(260.)));
    let (last, mover) = h.app.update(cx, |app, cx| {
        app.select_row(0, cx);
        let delegate = app.table.read(cx).delegate();
        let last = delegate.ix.len() - 1;
        // the transcript listed lowest: once written to, it moves to the top and row 0 moves down
        let mover = [S1, "22222222-aaaa-4bbb-8ccc-000000000002", "55555555-aaaa-4bbb-8ccc-000000000005"]
            .into_iter()
            .max_by_key(|id| delegate.position_of(id))
            .unwrap();
        (last, mover)
    });
    let selected = h.app.read_with(cx, |app, _| app.selected.as_ref().unwrap().id.clone());
    assert_ne!(selected, mover);
    h.app.update(cx, |app, cx| app.table.update(cx, |table, cx| table.scroll_to_row(last, cx)));
    cx.run_until_parked();
    let offset = |cx: &mut TestAppContext| h.app.read_with(cx, |app, cx| app.table.read(cx).vertical_scroll_handle.0.borrow().base_handle.offset());
    let scrolled = offset(cx);
    assert!(scrolled.y < gpui_kit::px(0.), "the table scrolled down, away from the selected first row: {scrolled:?}");

    append_response(&h._dir.path().join("claude"), mover, "msg_mover", "claude-opus-5", now_ms());
    cx.executor().advance_clock(crate::AUTO_SCAN_MIN_GAP);
    h.app.update(cx, |app, cx| assert!(app.auto_scan("test", cx)));
    wait_until(cx, &h, "the written session on top", |app, cx| app.table.read(cx).delegate().row(0).id == mover);
    cx.run_until_parked();
    h.app.read_with(cx, |app, cx| {
        let table = app.table.read(cx);
        assert_eq!(app.selected.as_ref().unwrap().id, selected, "the same session stays selected");
        assert_eq!(table.selected_row(), table.delegate().position_of(&selected), "on its new row");
    });
    assert_eq!(offset(cx), scrolled, "the table stays where the user scrolled to");
}

#[gpui_kit::test]
fn an_automatic_scan_that_finds_the_index_busy_changes_nothing_on_screen(cx: &mut TestAppContext) {
    let h = launch(cx);
    // asm scanning the same index, with something for this scan to write
    let writer = agent_session_core::index::Db::open(&h._dir.path().join("index.sqlite")).unwrap();
    append_response(&h._dir.path().join("claude"), S1, "msg_busy", "claude-opus-5", now_ms());
    writer.conn().execute_batch("BEGIN IMMEDIATE").unwrap();
    cx.executor().advance_clock(crate::AUTO_SCAN_MIN_GAP);
    let before = h.app.update(cx, |app, cx| {
        app.index_status = IndexStatus::Idle("previous summary".into());
        assert!(app.auto_scan("test", cx));
        updated_at(app, cx, S1)
    });
    let unchanged = |app: &AppRoot, cx: &App| {
        assert!(matches!(&app.index_status, IndexStatus::Idle(s) if s == "previous summary"), "status: {:?}", app.index_status);
        assert_eq!(updated_at(app, cx, S1), before, "nothing of the skipped scan reaches the table");
    };
    for _ in 0..800 {
        cx.run_until_parked();
        if h.app.read_with(cx, |app, cx| {
            unchanged(app, cx);
            !app.scan_in_flight
        }) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    writer.conn().execute_batch("ROLLBACK").unwrap();
    h.app.read_with(cx, |app, cx| {
        assert!(!app.scan_in_flight, "the scan gave up on the lock");
        unchanged(app, cx);
    });
    // the next one writes it
    cx.executor().advance_clock(crate::AUTO_SCAN_MIN_GAP);
    h.app.update(cx, |app, cx| assert!(app.auto_scan("test", cx)));
    wait_until(cx, &h, "S1 written by the next scan", |app, cx| updated_at(app, cx, S1) != before);
}

#[gpui_kit::test]
fn an_automatic_scan_does_not_scroll_search_results_back_to_the_top(cx: &mut TestAppContext) {
    let h = launch(cx);
    // enough matching sessions for the results to scroll
    let project = h._dir.path().join("claude/projects/-Users-me-Code-alpha");
    let template = std::fs::read_to_string(project.join(format!("{S1}.jsonl"))).unwrap();
    for n in 10..22 {
        let id = format!("aaaaaaaa-aaaa-4bbb-8ccc-{n:012}");
        std::fs::write(project.join(format!("{id}.jsonl")), template.replace(S1, &id)).unwrap();
    }
    let base = h.app.update(cx, |app, cx| {
        app.rescan(false, cx);
        app.scans_done
    });
    wait_until(cx, &h, "the extra sessions", |app, cx| app.scans_done > base && shown_rows(app, cx) > 12);

    press(cx, &h, "cmd-f");
    type_text(cx, &h, "e");
    // The typed query is searched once its debounce timer is due, and that timer starts only when
    // the executor first runs the task. Left pending, it would fire when the test moves the clock
    // for the automatic scan, and a new search scrolls to the top on its own.
    cx.run_until_parked();
    cx.executor().advance_clock(SEARCH_DEBOUNCE);
    wait_until(cx, &h, "search results", |app, cx| search_done(app, cx) && shown_rows(app, cx) > 12);
    cx.simulate_window_resize(h.window, gpui_kit::size(gpui_kit::px(1000.), gpui_kit::px(220.)));
    let selected = h.app.update(cx, |app, cx| {
        app.select_row(0, cx);
        let last = app.table.read(cx).delegate().ix.len() - 1;
        app.table.update(cx, |table, cx| table.scroll_to_row(last, cx));
        app.selected.as_ref().unwrap().id.clone()
    });
    cx.run_until_parked();
    let offset = |cx: &mut TestAppContext| h.app.read_with(cx, |app, cx| app.table.read(cx).vertical_scroll_handle.0.borrow().base_handle.offset());
    let before = offset(cx);
    assert!(before.y < gpui_kit::px(0.), "the results scrolled down: {before:?}");

    let (seq, summary) = h.app.read_with(cx, |app, _| (app.search_seq, app.search_summary.clone().unwrap()));
    append_response(&h._dir.path().join("claude"), S1, "msg_search", "claude-opus-5", now_ms());
    cx.executor().advance_clock(crate::AUTO_SCAN_MIN_GAP);
    cx.run_until_parked();
    assert_eq!(offset(cx), before, "nothing pending moves the results before the scan");
    h.app.update(cx, |app, cx| assert!(app.auto_scan("test", cx)));
    // the scan, its reload and the same search run again, all of it on screen
    wait_until(cx, &h, "the scan and the repeated search", |app, cx| {
        !app.scan_in_flight && app.search_seq > seq && !app.search_pending && search_done(app, cx)
    });
    cx.run_until_parked();
    h.app.read_with(cx, |app, cx| {
        let table = app.table.read(cx);
        assert_eq!(table.delegate().row(0).id, S1, "the written session sorts first in the new results");
        assert_eq!(app.search_summary.as_ref().unwrap().matches, summary.matches + 1, "the new results are on screen");
        assert_eq!(app.selected.as_ref().unwrap().id, selected, "the same session stays selected");
        assert_eq!(table.selected_row(), table.delegate().position_of(&selected), "on its row");
    });
    assert_eq!(offset(cx), before, "the results stay where the user scrolled to");
}

#[gpui_kit::test]
fn a_selected_session_gone_from_refreshed_results_hands_the_selection_to_the_first_row(cx: &mut TestAppContext) {
    let h = launch(cx);
    press(cx, &h, "cmd-f");
    type_text(cx, &h, "e");
    cx.run_until_parked();
    cx.executor().advance_clock(SEARCH_DEBOUNCE);
    wait_until(cx, &h, "search results", |app, cx| search_done(app, cx) && shown_rows(app, cx) > 1);
    // the second result's transcript goes away: the next search cannot find it
    let (gone, path) = h.app.update(cx, |app, cx| {
        app.select_row(1, cx);
        let row = app.selected.clone().unwrap();
        (row.id.clone(), row.transcript_path.clone().unwrap())
    });
    let removed = h._dir.path().join("removed");
    std::fs::create_dir_all(&removed).unwrap();
    std::fs::rename(&path, removed.join(path.file_name().unwrap())).unwrap();

    let seq = h.app.read_with(cx, |app, _| app.search_seq);
    cx.executor().advance_clock(crate::AUTO_SCAN_MIN_GAP);
    h.app.update(cx, |app, cx| assert!(app.auto_scan("test", cx)));
    wait_until(cx, &h, "the scan and the repeated search", |app, cx| {
        !app.scan_in_flight && app.search_seq > seq && !app.search_pending && search_done(app, cx)
    });
    h.app.read_with(cx, |app, cx| {
        let table = app.table.read(cx);
        assert_eq!(table.delegate().position_of(&gone), None, "no longer found");
        assert_eq!(table.selected_row(), Some(0));
        assert_eq!(app.selected.as_ref().unwrap().id, table.delegate().row(0).id, "the highlight and the detail panel agree");
    });
}

// ---- closing the window into the menu bar ---------------------------------------------------

/// The app as on every launch after the first close: the menu bar notice was shown before.
fn launch_noticed(cx: &mut TestAppContext) -> Harness {
    launch_with(cx, |dir| crate::settings::ViewState { resident_notice_shown: true, ..Default::default() }.save(&dir.join("state.json")).unwrap())
}

/// What a click on the red button does: AppKit asks the window whether it may close. True when
/// it was closed.
fn close_like_the_red_button(cx: &mut TestAppContext, h: &Harness) -> bool {
    let closed = gpui_kit::VisualTestContext::from_window(h.window, cx).simulate_close();
    cx.run_until_parked();
    closed
}

fn hidden(cx: &mut TestAppContext, h: &Harness) -> bool {
    h.app.read_with(cx, |app, _| app.window_hidden)
}

fn menu_command(cx: &mut TestAppContext, h: &Harness, command: crate::resident::ResidentCommand) {
    let app = h.app.clone();
    in_window(cx, h, |window, cx| app.update(cx, |app, cx| app.on_resident_command(command, window, cx)));
    cx.run_until_parked();
}

fn window_active(cx: &mut TestAppContext, h: &Harness) -> bool {
    in_window(cx, h, |window, _| window.is_window_active())
}

fn saved_state(h: &Harness) -> crate::settings::ViewState {
    crate::settings::ViewState::load(&h._dir.path().join("state.json"))
}

#[cfg(test)]
mod live_tests;

#[cfg(test)]
mod weekly_tests;
mod price_tests;

#[gpui_kit::test]
fn closing_the_window_hides_it_and_keeps_the_app_running(cx: &mut TestAppContext) {
    let h = launch_noticed(cx);
    wait_until(cx, &h, "today's usage", usage_loaded);
    assert!(!close_like_the_red_button(cx, &h), "the window is not closed, only hidden");
    assert!(hidden(cx, &h));
    assert!(!cx.has_pending_prompt(), "the notice was shown on an earlier run");

    // the app, its store thread and its timer are all still there
    let before = h.app.read_with(cx, |app, cx| updated_at(app, cx, S1));
    append_response(&h._dir.path().join("claude"), S1, "msg_hidden", "claude-opus-5", now_ms());
    cx.executor().advance_clock(crate::AUTO_SCAN_IDLE);
    wait_until(cx, &h, "S1 updated by the timer while hidden", |app, cx| updated_at(app, cx, S1) != before);
    let paid = today_of_one_appended("claude-opus-5");
    h.app.read_with(cx, |app, _| {
        assert_eq!(app.today_label, paid.as_str());
        let menu = app.resident_view.as_ref().expect("the menu follows today");
        assert_eq!(menu.today, paid.replace("Today ", "Today  "));
        assert_eq!(menu.title, "$0");
        assert!(app.window_hidden, "a scan does not bring the window back");
    });
}

#[gpui_kit::test]
fn command_w_closes_like_the_red_button(cx: &mut TestAppContext) {
    use crate::resident::ResidentCommand::OpenSessions;
    let h = launch_noticed(cx);
    press(cx, &h, "cmd-w");
    assert!(hidden(cx, &h));
    menu_command(cx, &h, OpenSessions);
    assert!(!hidden(cx, &h));
    // from the search box too
    press(cx, &h, "cmd-f");
    assert_eq!(focus(cx, &h), (true, false));
    press(cx, &h, "cmd-w");
    assert!(hidden(cx, &h));
}

#[gpui_kit::test]
fn reopening_restores_the_view_and_gives_the_table_the_focus(cx: &mut TestAppContext) {
    use crate::model::RangePreset;
    use crate::resident::ResidentCommand::OpenSessions;
    let h = launch_noticed(cx);
    let hit = |app: &AppRoot, _: &App| app.detail.hit_position();
    h.app.update(cx, |app, cx| app.set_range(RangePreset::Days30, cx));
    sort_like_header(cx, &h, "prompts");
    press(cx, &h, "cmd-f");
    type_text(cx, &h, "parser");
    press(cx, &h, "enter");
    wait_until(cx, &h, "the search", search_done);
    wait_until(cx, &h, "the first hit", |app, cx| hit(app, cx) == Some((1, 3)));
    let view = |cx: &mut TestAppContext| h.app.read_with(cx, |app, cx| (app.view_state(cx), app.query.clone(), app.selected.as_ref().map(|r| r.id.clone())));
    let before = view(cx);
    // closed while typing in the search box
    press(cx, &h, "cmd-f");
    press(cx, &h, "cmd-w");
    assert!(hidden(cx, &h));

    menu_command(cx, &h, OpenSessions);
    assert!(!hidden(cx, &h));
    assert!(window_active(cx, &h), "the window is in front");
    assert_eq!(view(cx), before, "range, sort, selection and query as they were");
    assert_eq!(search_box(cx, &h), "parser");
    assert_eq!(focus(cx, &h), (false, true), "the table has the focus");
    press(cx, &h, "n");
    assert_eq!(h.app.read_with(cx, hit), Some((2, 3)), "its keys work without a click");
}

#[gpui_kit::test]
fn the_first_close_asks_once(cx: &mut TestAppContext) {
    use crate::resident::ResidentCommand::OpenSessions;
    let h = launch(cx);
    assert!(!close_like_the_red_button(cx, &h));
    assert!(cx.has_pending_prompt(), "the first close explains the menu bar item");
    assert!(!hidden(cx, &h), "the window waits for the answer");
    // a second close while the notice is up changes nothing
    press(cx, &h, "cmd-w");
    assert!(!hidden(cx, &h));

    cx.simulate_prompt_answer("好");
    cx.run_until_parked();
    assert!(hidden(cx, &h));
    assert!(saved_state(&h).resident_notice_shown, "remembered for the next launch");

    menu_command(cx, &h, OpenSessions);
    assert!(!close_like_the_red_button(cx, &h));
    assert!(!cx.has_pending_prompt(), "only once");
    assert!(hidden(cx, &h));
    assert!(h.app.read_with(cx, |app, _| !app.quitting));
}

#[gpui_kit::test]
fn quit_now_in_the_first_close_notice_quits(cx: &mut TestAppContext) {
    let h = launch(cx);
    press(cx, &h, "cmd-w");
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("立即退出");
    cx.run_until_parked();
    // the test platform's quit does nothing: what the app asked for is all there is to see
    assert!(h.app.read_with(cx, |app, _| app.quitting));
    assert!(saved_state(&h).resident_notice_shown, "the notice was read");
}

#[gpui_kit::test]
fn the_menu_commands_come_over_a_channel(cx: &mut TestAppContext) {
    use crate::resident::ResidentCommand::{OpenSessions, ScanNow};
    let h = launch_noticed(cx);
    // as the menu bar item's target (and Finder's reopen) send them
    let (menu, commands) = async_channel::unbounded();
    let app = h.app.clone();
    in_window(cx, &h, |window, cx| app.update(cx, |app, cx| app.listen_to_menu(commands, window, cx)));
    press(cx, &h, "cmd-w");
    menu.try_send(OpenSessions).unwrap();
    cx.run_until_parked();
    assert!(!hidden(cx, &h));
    let base = h.app.read_with(cx, |app, _| app.scans_done);
    cx.executor().advance_clock(crate::AUTO_SCAN_MIN_GAP);
    menu.try_send(ScanNow).unwrap();
    wait_until(cx, &h, "the scan from the menu", |app, _| app.scans_done > base);
}

#[gpui_kit::test]
fn scans_fail_at_once_when_the_index_never_opened(cx: &mut TestAppContext) {
    use crate::resident::ResidentCommand::ScanNow;
    // a file where the index's directory should be: the store thread reports it and stops
    let h = start(
        cx,
        |dir| {
            std::fs::write(dir.join("not-a-dir"), "x").unwrap();
            crate::settings::ViewState { resident_notice_shown: true, ..Default::default() }.save(&dir.join("state.json")).unwrap();
        },
        |dir| dir.join("not-a-dir").join("index.sqlite"),
    );
    let failed = |app: &AppRoot| matches!(&app.index_status, IndexStatus::Failed(m) if m.starts_with("open index"));
    wait_until(cx, &h, "the open failure", |app, _| failed(app) && !app.scan_in_flight);
    let menu = |cx: &mut TestAppContext| h.app.read_with(cx, |app, _| app.resident_view.clone().expect("the menu follows the scans"));
    assert!(menu(cx).scanned.starts_with("Scan failed "), "{:?}", menu(cx));

    // Scan Now, with the window hidden
    press(cx, &h, "cmd-w");
    menu_command(cx, &h, ScanNow);
    h.app.read_with(cx, |app, _| {
        assert!(!app.scan_in_flight, "no scan is running: nobody would ever end it");
        assert!(failed(app), "the status bar keeps saying why: {:?}", app.index_status);
    });
    let after = menu(cx);
    assert!(!after.scanning && after.scanned.starts_with("Scan failed "), "not Scanning… for ever: {after:?}");

    // the idle timer's scan, too
    cx.executor().advance_clock(crate::AUTO_SCAN_IDLE);
    cx.run_until_parked();
    h.app.read_with(cx, |app, _| assert!(!app.scan_in_flight));
    assert!(menu(cx).scanned.starts_with("Scan failed "));
}

#[gpui_kit::test]
fn scan_now_from_the_menu_scans_while_hidden(cx: &mut TestAppContext) {
    use crate::resident::ResidentCommand::ScanNow;
    let h = launch_noticed(cx);
    wait_until(cx, &h, "today's usage", usage_loaded);
    press(cx, &h, "cmd-w");
    assert!(hidden(cx, &h));
    h.app.read_with(cx, |app, _| {
        let menu = app.resident_view.as_ref().unwrap();
        assert!(!menu.scanning && menu.scanned.starts_with("Scanned "), "{menu:?}");
    });

    append_response(&h._dir.path().join("claude"), S1, "msg_scan_now", "claude-opus-5", now_ms());
    let base = h.app.read_with(cx, |app, _| app.scans_done);
    // the fixture scans in a few milliseconds: look in the same update
    let app = h.app.clone();
    in_window(cx, &h, |window, cx| {
        app.update(cx, |app, cx| {
            app.on_resident_command(ScanNow, window, cx);
            let menu = app.resident_view.as_ref().unwrap();
            assert!(menu.scanning, "Scan Now is greyed out while it scans");
            assert_eq!(menu.scanned, "Scanning…");
        })
    });
    wait_until(cx, &h, "the scan from the menu", |app, _| app.scans_done > base);
    let paid = today_of_one_appended("claude-opus-5");
    h.app.read_with(cx, |app, _| {
        let menu = app.resident_view.as_ref().unwrap();
        assert!(!menu.scanning && menu.scanned.starts_with("Scanned "), "{menu:?}");
        assert_eq!(menu.today, paid.replace("Today ", "Today  "), "the new call is counted");
        assert!(app.window_hidden);
    });
}

// ---- the Usage view ---------------------------------------------------------------------------

/// (the Usage view has the focus, the table has the focus)
fn view_focus(cx: &mut TestAppContext, h: &Harness) -> (bool, bool) {
    let app = h.app.clone();
    in_window(cx, h, |window, cx| {
        let app = app.read(cx);
        (app.usage_view.focus.is_focused(window), app.table.read(cx).focus_handle(cx).is_focused(window))
    })
}

fn view(cx: &mut TestAppContext, h: &Harness) -> crate::model::MainView {
    h.app.read_with(cx, |app, _| app.view)
}

/// The fixture's calls were all made in September 2026.
fn september() -> (chrono::NaiveDate, chrono::NaiveDate) {
    (chrono::NaiveDate::from_ymd_opt(2026, 9, 1).unwrap(), chrono::NaiveDate::from_ymd_opt(2026, 9, 30).unwrap())
}

#[gpui_kit::test]
fn control_2_shows_usage_and_control_1_goes_back_with_the_focus_following(cx: &mut TestAppContext) {
    use crate::model::MainView;
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    press(cx, &h, "ctrl-2");
    assert_eq!(view(cx, &h), MainView::Usage);
    assert_eq!(view_focus(cx, &h), (true, false), "the keys go to the Usage view");
    assert_eq!(saved_state(&h).view, MainView::Usage, "remembered for the next launch");
    h.app.read_with(cx, |app, _| {
        let cards: Vec<&str> = app.usage_view.snapshot.cards.iter().map(|c| c.label.as_ref()).collect();
        assert_eq!(cards, ["Cost", "In", "Out", "Calls", "Sessions"], "the view was built on the way in");
    });

    press(cx, &h, "ctrl-1");
    assert_eq!(view(cx, &h), MainView::Sessions);
    assert_eq!(view_focus(cx, &h), (false, true), "the table has the focus again");
    let selected = h.app.read_with(cx, |app, cx| app.table.read(cx).selected_row());
    press(cx, &h, "down");
    assert_ne!(h.app.read_with(cx, |app, cx| app.table.read(cx).selected_row()), selected, "its keys work without a click");
    assert_eq!(saved_state(&h).view, MainView::Sessions);

    // the View menu's items are the same actions
    in_window(cx, &h, |window, cx| window.dispatch_action(Box::new(crate::ShowUsage), cx));
    cx.run_until_parked();
    assert_eq!((view(cx, &h), view_focus(cx, &h)), (MainView::Usage, (true, false)));
}

#[gpui_kit::test]
fn the_view_shortcuts_work_from_the_search_box(cx: &mut TestAppContext) {
    use crate::model::MainView;
    let h = launch(cx);
    press(cx, &h, "cmd-f");
    type_text(cx, &h, "parser");
    press(cx, &h, "ctrl-2");
    assert_eq!(view(cx, &h), MainView::Usage);
    assert_eq!(view_focus(cx, &h), (true, false));
    assert_eq!(search_box(cx, &h), "parser", "typing in the box did not eat the shortcut, nor the shortcut the text");
}

#[gpui_kit::test]
fn command_1_to_4_still_switch_the_preview_mode(cx: &mut TestAppContext) {
    use crate::model::{DisplayMode, MainView};
    let h = launch(cx);
    let mode = |cx: &mut TestAppContext| h.app.read_with(cx, |app, cx| app.table.read(cx).delegate().mode);
    for (key, expected) in [("cmd-1", DisplayMode::Title), ("cmd-3", DisplayMode::LastPrompt), ("cmd-4", DisplayMode::LastMessage), ("cmd-2", DisplayMode::FirstPrompt)] {
        press(cx, &h, key);
        assert_eq!(mode(cx), expected, "{key}");
    }
    assert_eq!(view(cx, &h), MainView::Sessions, "⌘1–⌘4 are not the view shortcuts");
}

#[gpui_kit::test]
fn command_f_in_usage_goes_to_sessions_and_focuses_the_search(cx: &mut TestAppContext) {
    use crate::model::MainView;
    let h = launch(cx);
    press(cx, &h, "ctrl-2");
    press(cx, &h, "cmd-f");
    assert_eq!(view(cx, &h), MainView::Sessions);
    assert_eq!(focus(cx, &h), (true, false), "the cursor is in the search box");
    type_text(cx, &h, "parser");
    assert_eq!(search_box(cx, &h), "parser");
}

#[gpui_kit::test]
fn session_only_shortcuts_do_nothing_in_usage(cx: &mut TestAppContext) {
    use crate::actions::HideProject;
    use crate::{NextHit, ToggleEmptySessions, ToggleFavorite};
    let h = launch(cx);
    select(cx, &h, S1);
    let state = |cx: &mut TestAppContext| {
        h.app.read_with(cx, |app, cx| {
            let f = app.current_filter(cx);
            (app.table.read(cx).delegate().mode, app.detail_visible, f.hidden_projects.clone(), f.show_empty, app.selected.as_ref().map(|r| (r.id.clone(), r.favorite)))
        })
    };
    let before = state(cx);
    press(cx, &h, "ctrl-2");
    for key in ["cmd-d", "cmd-\\", "cmd-1", "cmd-4", "cmd-g", "alt-cmd-r"] {
        press(cx, &h, key);
    }
    // the menu items of the same actions
    for action in [Box::new(ToggleFavorite) as Box<dyn gpui_kit::Action>, Box::new(HideProject { id: None }), Box::new(ToggleEmptySessions), Box::new(NextHit)] {
        in_window(cx, &h, |window, cx| window.dispatch_action(action, cx));
    }
    cx.run_until_parked();
    std::thread::sleep(Duration::from_millis(100));
    cx.run_until_parked();
    assert_eq!(state(cx), before, "preview mode, detail panel, hidden projects and favorites as they were");
    assert_eq!(h.app.read_with(cx, |app, _| app.search_opts.mode), crate::search::SearchMode::Text);
    assert_eq!(view_focus(cx, &h), (true, false));
}

#[gpui_kit::test]
fn escape_leaves_a_drilled_day(cx: &mut TestAppContext) {
    use agent_session_core::usage::UsageRange;
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    append_response(&h._dir.path().join("claude"), S1, "msg_today", "claude-opus-5", now_ms());
    h.app.update(cx, |app, cx| app.rescan(false, cx));
    wait_until(cx, &h, "today's call", |app, _| app.today.responses == 1);
    press(cx, &h, "ctrl-2");
    h.app.update(cx, |app, cx| app.set_usage_range(UsageRange::Days7, cx));
    let today = h.app.read_with(cx, |app, _| app.usage_day);
    let empty_day = today.pred_opt().unwrap();
    assert!(!h.app.update(cx, |app, cx| app.drill_into_day(empty_day, cx)), "a day without calls does not open");
    assert!(h.app.update(cx, |app, cx| app.drill_into_day(today, cx)));
    h.app.read_with(cx, |app, _| {
        assert_eq!((app.usage_view.range, app.usage_view.day), (UsageRange::Day, Some(today)));
        assert!(app.usage_view.snapshot.chart.hourly, "the day by the hour");
        assert_eq!(app.usage_view.snapshot.cards[3].value, "1");
    });
    assert_eq!(saved_state(&h).usage_range, UsageRange::Days7, "a clicked day is not saved: the range it came from is");

    press(cx, &h, "escape");
    h.app.read_with(cx, |app, _| {
        assert_eq!((app.usage_view.range, app.usage_view.day), (UsageRange::Days7, None), "back to the 7 days");
        assert!(!app.usage_view.snapshot.chart.hourly);
    });
    press(cx, &h, "escape");
    assert_eq!(h.app.read_with(cx, |app, _| app.usage_view.range), UsageRange::Days7, "nothing more to leave");
}

/// The chart on screen in the test window: where it was painted and its layout.
fn chart_on_screen(cx: &mut TestAppContext, h: &Harness) -> (gpui_kit::Bounds<gpui_kit::Pixels>, crate::usage_chart::Layout) {
    cx.run_until_parked();
    h.app.read_with(cx, |app, _| {
        let bounds = app.usage_view.chart_bounds.get();
        (bounds, crate::usage_chart::Layout::of(bounds, &app.usage_view.snapshot.chart))
    })
}

#[gpui_kit::test]
fn clicking_a_day_s_bar_opens_its_hours_and_other_clicks_do_nothing(cx: &mut TestAppContext) {
    use agent_session_core::usage::UsageRange;
    use gpui_kit::{Modifiers, VisualTestContext, point, px};
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    append_response(&h._dir.path().join("claude"), S1, "msg_today", "claude-opus-5", now_ms());
    h.app.update(cx, |app, cx| app.rescan(false, cx));
    wait_until(cx, &h, "today's call", |app, _| app.today.responses == 1);
    press(cx, &h, "ctrl-2");
    h.app.update(cx, |app, cx| app.set_usage_range(UsageRange::Days7, cx));
    let (bounds, l) = chart_on_screen(cx, &h);
    assert!(bounds.size.width > px(100.) && l.slots == 7, "the week was painted");
    let at = |x: f32, y: f32| point(bounds.origin.x + px(x), bounds.origin.y + px(y));
    let range = |cx: &mut TestAppContext| h.app.read_with(cx, |app, _| (app.usage_view.range, app.usage_view.day));

    VisualTestContext::from_window(h.window, cx).simulate_click(at(l.center(5), l.bottom() - 2.), Modifiers::none());
    assert_eq!(range(cx), (UsageRange::Days7, None), "yesterday has no calls: nothing opens");
    VisualTestContext::from_window(h.window, cx).simulate_click(at(l.left - 20., l.bottom() - 2.), Modifiers::none());
    assert_eq!(range(cx), (UsageRange::Days7, None), "over the value labels");

    // anywhere in today's column, its bar is short
    VisualTestContext::from_window(h.window, cx).simulate_click(at(l.center(6), l.top + 4.), Modifiers::none());
    let today = h.app.read_with(cx, |app, _| app.usage_day);
    assert_eq!(range(cx), (UsageRange::Day, Some(today)), "today by the hour");
    let (_, hours) = chart_on_screen(cx, &h);
    assert_eq!(hours.slots, 24);
    VisualTestContext::from_window(h.window, cx).simulate_click(at(hours.center(10), hours.bottom() - 2.), Modifiers::none());
    assert_eq!(range(cx), (UsageRange::Day, Some(today)), "an hour does not open anything");
    press(cx, &h, "escape");
    assert_eq!(range(cx), (UsageRange::Days7, None));
}

#[gpui_kit::test]
fn a_bar_shows_its_tooltip_under_the_mouse_or_when_pinned(cx: &mut TestAppContext) {
    use gpui_kit::{Modifiers, VisualTestContext, point, px};
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    press(cx, &h, "ctrl-2");
    let (first, last) = september();
    h.app.update(cx, |app, cx| app.set_usage_custom_range(first, last, cx));
    let (bounds, l) = chart_on_screen(cx, &h);
    let mut window = VisualTestContext::from_window(h.window, cx);
    let tooltip = |window: &mut VisualTestContext| {
        window.run_until_parked();
        window.debug_bounds(crate::usage_chart::TOOLTIP_SELECTOR)
    };
    assert_eq!(tooltip(&mut window), None, "no tooltip until asked");

    // autoplay's hover step: the mouse is elsewhere
    h.app.update(&mut window, |app, cx| {
        app.usage_view.hover = Some(3);
        cx.notify();
    });
    assert!(tooltip(&mut window).is_some(), "the pinned bar's tooltip");
    h.app.update(&mut window, |app, cx| {
        app.usage_view.hover = None;
        cx.notify();
    });
    assert_eq!(tooltip(&mut window), None);

    // the mouse over a bar, then off the chart
    window.simulate_mouse_move(point(bounds.origin.x + px(l.center(10)), bounds.origin.y + px(l.bottom() - 4.)), None, Modifiers::none());
    let shown = tooltip(&mut window).expect("the tooltip under the mouse");
    assert!(shown.size.width > px(150.));
    window.simulate_mouse_move(point(bounds.origin.x + px(l.center(10)), bounds.origin.y + bounds.size.height + px(80.)), None, Modifiers::none());
    assert_eq!(tooltip(&mut window), None, "gone with the mouse");
}

#[gpui_kit::test]
fn a_filter_set_in_usage_is_still_set_in_sessions(cx: &mut TestAppContext) {
    use agent_session_core::usage::UsageRange;
    use crate::model::{Kind, MainView};
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    press(cx, &h, "ctrl-2");
    let (first, last) = september();
    h.app.update(cx, |app, cx| app.set_usage_custom_range(first, last, cx));
    let all = h.app.read_with(cx, |app, _| app.usage_view.snapshot.totals);
    assert!(all.responses > 0, "the fixture's calls are in September");

    // hidden projects still cost money: Usage counts them
    h.app.update(cx, |app, cx| app.hide_project("/Users/me/Code/beta".into(), cx));
    assert_eq!(h.app.read_with(cx, |app, _| app.usage_view.snapshot.totals), all);

    h.app.update(cx, |app, cx| {
        app.show_project("/Users/me/Code/beta", cx);
        app.set_project(Some("/Users/me/Code/alpha".into()), cx);
        app.toggle_kind(Kind::Sdk, cx);
    });
    let alpha = h.app.read_with(cx, |app, _| {
        let snap = &app.usage_view.snapshot;
        assert!(snap.projects.iter().all(|p| p.key.as_deref() == Some("/Users/me/Code/alpha")));
        assert!(snap.projects[0].selected);
        assert_eq!(snap.cards[0].value, snap.projects[0].cost, "Cost is the picked project's cost");
        snap.totals
    });
    assert!(alpha.responses > 0 && alpha.responses < all.responses);
    assert_eq!(h.app.read_with(cx, |app, _| app.usage_view.range), UsageRange::Custom);

    press(cx, &h, "ctrl-1");
    assert_eq!(view(cx, &h), MainView::Sessions);
    h.app.read_with(cx, |app, cx| {
        let filter = app.current_filter(cx);
        assert_eq!(filter.project.as_deref(), Some("/Users/me/Code/alpha"));
        assert!(!filter.kinds.sdk);
        let delegate = app.table.read(cx).delegate();
        assert!((0..delegate.ix.len()).all(|i| delegate.row(i).project_key == "/Users/me/Code/alpha"), "the table shows the project picked in Usage");
    });
}

#[gpui_kit::test]
fn picking_a_custom_range_in_usage_hands_the_focus_back_to_usage(cx: &mut TestAppContext) {
    use agent_session_core::usage::UsageRange;
    use gpui_kit::component::calendar::Date;
    use gpui_kit::component::date_picker::DatePickerEvent;
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    press(cx, &h, "ctrl-2");
    h.app.update(cx, |app, cx| app.set_usage_range(UsageRange::Custom, cx));
    let picker = h.app.read_with(cx, |app, _| app.usage_view.date_picker.clone());
    in_window(cx, &h, |window, cx| picker.read(cx).focus_handle(cx).focus(window, cx));
    assert_eq!(view_focus(cx, &h), (false, false), "the picker has the focus while the user clicks through it");

    let (first, last) = september();
    picker.update(cx, |_, cx| cx.emit(DatePickerEvent::Change(Date::Range(Some(first), Some(last)))));
    cx.run_until_parked();
    h.app.read_with(cx, |app, _| {
        assert_eq!((app.usage_view.range, app.usage_view.custom), (UsageRange::Custom, Some((first, last))));
        assert!(app.usage_view.snapshot.totals.responses > 0);
        // the fixture's September is in 2026: other years write it out
        let label = if chrono::Datelike::year(&app.usage_day) == 2026 { "Sep 1 – Sep 30" } else { "Sep 1 – Sep 30, 2026" };
        assert_eq!(app.usage_view.snapshot.range_label, label);
    });
    assert_eq!(view_focus(cx, &h), (true, false), "the Usage view has the focus again");
    assert_eq!(saved_state(&h).usage_custom_range, Some((first, last)));
    press(cx, &h, "ctrl-1");
    assert_eq!(view(cx, &h), crate::model::MainView::Sessions, "so its shortcuts work right away");
    assert_eq!(h.app.read_with(cx, |app, _| app.range), crate::model::RangePreset::Any, "the table's own range is another one");
}

#[gpui_kit::test]
fn usage_scans_every_minute_and_sessions_every_ten(cx: &mut TestAppContext) {
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    let done = |cx: &mut TestAppContext| h.app.read_with(cx, |app, _| app.scans_done);
    let base = done(cx);
    cx.executor().advance_clock(crate::AUTO_SCAN_MIN_GAP);
    press(cx, &h, "ctrl-2");
    wait_until(cx, &h, "the scan on showing Usage", |app, _| app.scans_done == base + 1);

    let quiet = |cx: &mut TestAppContext| {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(150));
        cx.run_until_parked();
    };
    cx.executor().advance_clock(crate::USAGE_SCAN_IDLE - Duration::from_secs(1));
    quiet(cx);
    assert_eq!(done(cx), base + 1, "not before the minute is up");
    cx.executor().advance_clock(Duration::from_secs(1));
    wait_until(cx, &h, "the scan a minute later", |app, _| app.scans_done == base + 2);
    cx.executor().advance_clock(crate::USAGE_SCAN_IDLE);
    wait_until(cx, &h, "and the next minute", |app, _| app.scans_done == base + 3);

    press(cx, &h, "ctrl-1");
    cx.executor().advance_clock(crate::USAGE_SCAN_IDLE);
    quiet(cx);
    assert_eq!(done(cx), base + 3, "the session table scans every ten minutes");
    cx.executor().advance_clock(crate::AUTO_SCAN_IDLE - crate::USAGE_SCAN_IDLE);
    wait_until(cx, &h, "the scan ten minutes later", |app, _| app.scans_done == base + 4);
}

#[gpui_kit::test]
fn a_reload_in_usage_defers_the_search_until_sessions_is_shown(cx: &mut TestAppContext) {
    let h = launch(cx);
    press(cx, &h, "cmd-f");
    type_text(cx, &h, "parser");
    press(cx, &h, "enter");
    wait_until(cx, &h, "the search", search_done);
    let (seq, matches) = h.app.read_with(cx, |app, _| (app.search_seq, app.search_summary.as_ref().unwrap().matches));

    press(cx, &h, "ctrl-2");
    let base = h.app.read_with(cx, |app, _| app.scans_done);
    append_response(&h._dir.path().join("claude"), S1, "msg_search", "claude-opus-5", now_ms());
    h.app.update(cx, |app, cx| app.rescan(false, cx));
    // ScanDone precedes the Loaded event that marks the search stale.
    wait_until(cx, &h, "the scan and its reload", |app, _| {
        app.scans_done > base && app.search_stale == Some(crate::StaleSearch::Refresh)
    });
    assert_eq!(h.app.read_with(cx, |app, _| app.search_seq), seq, "no search while Usage is shown");

    press(cx, &h, "ctrl-1");
    assert!(h.app.read_with(cx, |app, _| app.search_seq) > seq, "searched again on the way back");
    wait_until(cx, &h, "the repeated search", |app, cx| search_done(app, cx) && !app.search_pending);
    h.app.read_with(cx, |app, _| assert_eq!(app.search_summary.as_ref().unwrap().matches, matches, "the same hits (the appended reply says no 'parser')"));
}

#[gpui_kit::test]
fn the_view_its_range_and_the_chart_metric_come_back_after_a_restart(cx: &mut TestAppContext) {
    use agent_session_core::usage::{Metric, UsageRange};
    use crate::model::MainView;
    let (first, last) = september();
    let h = launch_with(cx, |dir| {
        crate::settings::ViewState {
            view: MainView::Usage,
            usage_range: UsageRange::Custom,
            usage_custom_range: Some((first, last)),
            usage_metric: Metric::HitRate,
            ..Default::default()
        }
        .save(&dir.join("state.json"))
        .unwrap()
    });
    wait_until(cx, &h, "the ledger in the Usage view", |app, _| app.usage_view.snapshot.totals.responses > 0);
    assert_eq!(view(cx, &h), MainView::Usage);
    assert_eq!(view_focus(cx, &h), (true, false), "the keys go to the Usage view from the start");
    h.app.read_with(cx, |app, _| {
        assert_eq!((app.usage_view.range, app.usage_view.custom, app.usage_view.metric), (UsageRange::Custom, Some((first, last)), Metric::HitRate));
        assert_eq!(app.usage_view.snapshot.chart.metric, Metric::HitRate);
    });
    h.app.update(cx, |app, cx| app.set_usage_metric(Metric::Out, cx));
    assert_eq!(saved_state(&h).usage_metric, Metric::Out);
}

#[gpui_kit::test]
fn todays_cost_in_the_status_bar_opens_todays_usage_and_matches_it(cx: &mut TestAppContext) {
    use agent_session_core::usage::UsageRange;
    use crate::model::MainView;
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    append_response(&h._dir.path().join("claude"), S1, "msg_today", "claude-opus-5", now_ms());
    h.app.update(cx, |app, cx| app.rescan(false, cx));
    let paid = today_of_one_appended("claude-opus-5");
    wait_until(cx, &h, "today's cost", |app, _| app.today_label == paid.as_str());
    h.app.update(cx, |app, cx| app.set_usage_range(UsageRange::Days30, cx));

    // what a click on `Today $…` does
    in_window(cx, &h, |window, cx| h.app.update(cx, |app, cx| app.show_todays_usage(window, cx)));
    assert_eq!(view(cx, &h), MainView::Usage);
    assert_eq!(view_focus(cx, &h), (true, false));
    h.app.read_with(cx, |app, cx| {
        assert_eq!(app.usage_view.range, UsageRange::Today);
        assert_eq!(format!("Today {}", app.usage_view.snapshot.cards[0].value), paid, "the Cost card is the status bar's Today");
        assert_eq!(app.status_left(cx), paid, "in Usage the status bar's left is only today");
    });
}

#[gpui_kit::test]
fn open_usage_in_the_menu_bar_menu_shows_the_window_on_usage(cx: &mut TestAppContext) {
    use crate::model::MainView;
    use crate::resident::ResidentCommand::{OpenSessions, OpenUsage, Reopen};
    let h = launch_noticed(cx);
    press(cx, &h, "cmd-w");
    assert!(hidden(cx, &h));
    menu_command(cx, &h, OpenUsage);
    assert!(!hidden(cx, &h));
    assert_eq!((view(cx, &h), view_focus(cx, &h)), (MainView::Usage, (true, false)));

    // opened again from Finder: the window as it was
    press(cx, &h, "cmd-w");
    menu_command(cx, &h, Reopen);
    assert_eq!((view(cx, &h), view_focus(cx, &h)), (MainView::Usage, (true, false)));

    press(cx, &h, "cmd-w");
    menu_command(cx, &h, OpenSessions);
    assert_eq!((view(cx, &h), view_focus(cx, &h)), (MainView::Sessions, (false, true)));
}

#[gpui_kit::test]
fn a_hidden_usage_view_scans_every_ten_minutes(cx: &mut TestAppContext) {
    let h = launch_noticed(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    press(cx, &h, "ctrl-2");
    press(cx, &h, "cmd-w");
    assert!(hidden(cx, &h));
    wait_until(cx, &h, "no scan under way", |app, _| !app.scan_in_flight);
    let base = h.app.read_with(cx, |app, _| app.scans_done);
    cx.executor().advance_clock(crate::USAGE_SCAN_IDLE);
    cx.run_until_parked();
    std::thread::sleep(Duration::from_millis(150));
    cx.run_until_parked();
    assert_eq!(h.app.read_with(cx, |app, _| app.scans_done), base, "no scan a minute after the window went away");
    cx.executor().advance_clock(crate::AUTO_SCAN_IDLE - crate::USAGE_SCAN_IDLE);
    wait_until(cx, &h, "the scan ten minutes later", |app, _| app.scans_done == base + 1);
}

// ---- the Usage view, rework R1 ----------------------------------------------------------------

#[gpui_kit::test]
fn changing_the_favorites_folder_from_usage_gives_the_keys_back_to_usage(cx: &mut TestAppContext) {
    use crate::model::MainView;
    let h = launch(cx);
    press(cx, &h, "ctrl-2");
    // the Favorites menu works in either view
    in_window(cx, &h, |window, cx| window.dispatch_action(Box::new(crate::ChangeFavoritesFolder), cx));
    cx.run_until_parked();
    assert!(cx.did_prompt_for_paths(), "the folder dialog is up");
    cx.simulate_path_prompt_response(|_| None);
    cx.run_until_parked();
    assert_eq!(view(cx, &h), MainView::Usage);
    assert_eq!(view_focus(cx, &h), (true, false), "back to Usage, not to the table it hides");
    press(cx, &h, "ctrl-1");
    assert_eq!((view(cx, &h), view_focus(cx, &h)), (MainView::Sessions, (false, true)), "so its keys work");
}

const S2: &str = "22222222-aaaa-4bbb-8ccc-000000000002";

/// Usage lists models without their date or `[1m]`; the session table knows its sessions by
/// the main model as written in the transcript (`claude-haiku-4-5-20251001`).
#[gpui_kit::test]
fn a_model_picked_in_usage_keeps_its_sessions_in_sessions(cx: &mut TestAppContext) {
    use crate::model::MainView;
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    press(cx, &h, "ctrl-2");
    let pick = h.app.read_with(cx, |app, _| app.usage_view.models.iter().map(|e| e.model.to_string()).find(|m| m.starts_with("claude-haiku")).expect("the fixture's Haiku call"));
    assert_eq!(pick, "claude-haiku-4-5", "Usage lists it without its date");
    h.app.update(cx, |app, cx| app.set_model_filter(Some(pick.into()), cx));
    press(cx, &h, "ctrl-1");
    assert_eq!(view(cx, &h), MainView::Sessions);
    h.app.read_with(cx, |app, cx| {
        let delegate = app.table.read(cx).delegate();
        let ids: Vec<String> = (0..delegate.ix.len()).map(|i| delegate.row(i).id.to_string()).collect();
        assert_eq!(ids, [S2], "the session whose main model is Haiku 4.5");
        let haiku: Vec<&str> = app.models.iter().filter(|e| e.model.starts_with("claude-haiku")).map(|e| e.model.as_ref()).collect();
        assert_eq!(haiku, ["claude-haiku-4-5"], "one entry in the Sessions menu, the same as Usage's");
    });

    // a pick saved by an older version (the dated name) still finds it, and Usage still counts it
    h.app.update(cx, |app, cx| app.set_model_filter(Some("claude-haiku-4-5-20251001".into()), cx));
    assert_eq!(h.app.read_with(cx, |app, cx| app.current_filter(cx).model), Some("claude-haiku-4-5".into()), "kept without its date");
    assert_eq!(h.app.read_with(cx, shown_rows), 1);
    press(cx, &h, "ctrl-2");
    let (first, last) = september();
    h.app.update(cx, |app, cx| app.set_usage_custom_range(first, last, cx));
    let haiku = h.app.read_with(cx, |app, _| app.usage_view.snapshot.totals);
    assert_eq!((haiku.responses, haiku.claude.unpriced_responses), (1, 0), "Usage still has its one call");
}

/// 900 px is narrower than the Usage toolbar: it wraps onto a second row instead of pushing
/// Model, `as of` and the refresh button out of the window (acceptance, 12-narrow.png).
#[gpui_kit::test]
fn the_usage_toolbar_wraps_in_a_narrow_window_instead_of_running_off_it(cx: &mut TestAppContext) {
    use agent_session_core::usage::UsageRange;
    use gpui_kit::{VisualTestContext, px, size};
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    press(cx, &h, "ctrl-2");
    h.app.update(cx, |app, cx| app.set_project(Some("/Users/me/Code/alpha".into()), cx));
    let mut window = VisualTestContext::from_window(h.window, cx);
    let check = |window: &mut VisualTestContext, what: &str, width: f32| {
        window.simulate_resize(size(px(width), px(800.)));
        window.run_until_parked();
        for selector in [crate::toolbar::USAGE_MODEL_SELECTOR, crate::toolbar::USAGE_END_SELECTOR] {
            let b = window.debug_bounds(selector).unwrap_or_else(|| panic!("{selector} on screen"));
            assert!(b.origin.x >= px(0.) && b.right() <= px(width), "{what} at {width} px: {selector} at {b:?}");
        }
    };
    for width in [1400., 900., 700.] {
        check(&mut window, "Today", width);
    }
    // Custom's date picker takes room too
    h.app.update(&mut window, |app, cx| app.set_usage_range(UsageRange::Custom, cx));
    for width in [1400., 900., 700.] {
        check(&mut window, "Custom", width);
    }
}

/// A wrapped Usage toolbar never ends a row with the line before Project (usage-p4-accept,
/// problem 2: at 700 pt it stood alone after `Custom…`): it shows only between two controls on
/// one row, and is not hidden where it has them.
#[gpui_kit::test]
fn the_usage_toolbar_s_separator_never_ends_a_row(cx: &mut TestAppContext) {
    use agent_session_core::usage::UsageRange;
    use gpui_kit::{VisualTestContext, px, size};
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    press(cx, &h, "ctrl-2");
    let mut window = VisualTestContext::from_window(h.window, cx);
    for (range, before) in [(UsageRange::Today, "toolbar-usage-custom"), (UsageRange::Custom, "toolbar-date-picker-usage")] {
        h.app.update(&mut window, |app, cx| app.set_usage_range(range, cx));
        let mut seen = (false, false);
        for width in (700..=1500).step_by(10) {
            window.simulate_resize(size(px(width as f32), px(800.)));
            window.run_until_parked();
            window.update(|window, _| window.refresh());
            window.run_until_parked();
            let row = |window: &mut VisualTestContext, selector: &'static str| window.debug_bounds(selector).unwrap_or_else(|| panic!("{selector}")).center().y;
            let (sep, prev, project) = (row(&mut window, crate::toolbar::USAGE_SEPARATOR_SELECTOR), row(&mut window, before), row(&mut window, "toolbar-usage-project"));
            let shown = h.app.read_with(&window, |app, _| app.usage_view.separator_shown.get());
            let between = sep == prev && sep == project;
            assert_eq!(shown, between, "{range:?} at {width} px: shown {shown}, rows {prev} | {sep} | {project}");
            seen = (seen.0 || shown, seen.1 || !shown);
        }
        assert_eq!(seen, (true, true), "{range:?}: one row in a wide window, wrapped in a narrow one");
    }
}

/// The cards' numbers stay on one line inside their cards (usage-p4-accept, problem 2: at
/// 700 pt `$5,913.96` broke after `$5,913`); below 960 px the cards take two rows.
#[gpui_kit::test]
fn the_cards_numbers_keep_to_one_line_in_a_narrow_window(cx: &mut TestAppContext) {
    use gpui_kit::{VisualTestContext, px, size};
    let at = "2026-10-20T03:00:00Z";
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    // a five-figure day: ten characters, wider than a card of a 700 px window
    let mut session = h.app.read_with(cx, |app, _| app.usage.sessions[S1].clone());
    let hour = chrono::DateTime::parse_from_rfc3339(at).unwrap().timestamp_millis() / 3_600_000;
    session.hours.push(agent_session_core::model::HourlyUsage {
        hour,
        model: "claude-opus-5".into(),
        responses: 1,
        tokens: agent_session_core::model::Tokens { output: 500_000_000, ..Default::default() },
        ..Default::default()
    });
    let app = h.app.clone();
    in_window(cx, &h, |window, cx| app.update(cx, |app, cx| app.on_store_events(vec![crate::store::StoreEvent::Usage { sessions: vec![session], full: false, codex: None, agy: None }], window, cx)));
    let day = local_day(at);
    usage_on(cx, &h, (day, day));
    let cost = h.app.read_with(cx, |app, _| app.usage_view.snapshot.cards[0].value.to_string());
    assert!(cost.len() >= 10, "{cost}");
    let mut window = VisualTestContext::from_window(h.window, cx);
    for width in [1440., 900., 700.] {
        window.simulate_resize(size(px(width), px(800.)));
        window.run_until_parked();
        for ix in 0..5 {
            let card = window.debug_bounds(crate::usage_view::CARD_SELECTORS[ix]).unwrap();
            let value = window.debug_bounds(crate::usage_view::CARD_VALUE_SELECTORS[ix]).unwrap();
            assert_eq!(value.size.height, px(30.), "at {width} px card {ix}'s number takes one line: {value:?}");
            assert!(value.right() <= card.right() && card.right() <= px(width), "at {width} px card {ix}'s number {value:?} is inside it {card:?}");
        }
    }
}

/// The session table's toolbar wraps onto more rows in a narrow window instead of pushing the
/// search box and Preview out of it (usage-p4-accept, problem 1: at 900 pt Preview was cut, at
/// 700 the search box and Preview were out of reach), also with the Active tag, the Custom
/// range's date picker and the regex toggles. At the default width it stays one row.
#[gpui_kit::test]
fn the_session_toolbar_wraps_in_a_narrow_window_instead_of_running_off_it(cx: &mut TestAppContext) {
    use crate::toolbar::{SEARCH_BOX_SELECTOR, TOOLBAR_H, TOOLBAR_SELECTOR};
    use gpui_kit::{VisualTestContext, px, size};
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    let mut controls = vec!["toolbar-project", "toolbar-scope", "toolbar-range", "toolbar-kind", "toolbar-favorites-only", "toolbar-model", "toolbar-source", SEARCH_BOX_SELECTOR, "toolbar-regex", "toolbar-preview"];
    // (rows of controls, toolbar height)
    let check = |cx: &mut TestAppContext, controls: &[&'static str], what: &str, width: f32| -> (usize, f32) {
        let mut window = VisualTestContext::from_window(h.window, cx);
        window.simulate_resize(size(px(width), px(800.)));
        window.run_until_parked();
        let bar = window.debug_bounds(TOOLBAR_SELECTOR).expect("the toolbar");
        let mut rows = Vec::new();
        for selector in controls {
            let b = window.debug_bounds(selector).unwrap_or_else(|| panic!("{what} at {width} px: {selector} on screen"));
            assert!(b.origin.x >= px(0.) && b.right() <= px(width) && b.bottom() <= bar.bottom(), "{what} at {width} px: {selector} at {b:?}, the toolbar {bar:?}");
            if !rows.contains(&b.center().y) {
                rows.push(b.center().y);
            }
        }
        let search = window.debug_bounds(SEARCH_BOX_SELECTOR).unwrap();
        assert!(search.size.width >= px(160.), "{what} at {width} px: the search box is {search:?}");
        // what the Usage tour reports of it
        assert_eq!(h.app.read_with(&window, |app, _| app.session_toolbar.get()), (rows.len(), true), "{what} at {width} px");
        (rows.len(), bar.size.height.as_f32())
    };
    assert_eq!(check(cx, &controls, "default", 1440.), (1, TOOLBAR_H), "one row at the default width");
    for width in [900., 700.] {
        check(cx, &controls, "default", width);
    }
    // everything the toolbar can have: the Active tag, the Custom range's picker, regex's toggles
    usage_on(cx, &h, september());
    jump(cx, &h, None);
    h.app.update(cx, |app, cx| {
        let day = chrono::NaiveDate::from_ymd_opt(2026, 9, 1).unwrap();
        app.set_custom_range(day, day, cx);
        app.toggle_regex(cx);
    });
    controls.extend([crate::toolbar::ACTIVE_TAG_SELECTOR, "toolbar-date-picker", "toolbar-case", "toolbar-labels"]);
    for width in [1440., 900., 700.] {
        check(cx, &controls, "everything", width);
    }
}

/// The tooltip box stays in the plot area, under the chart's title row and legend, wherever the
/// mouse is on the bar (acceptance, 04-hover-bar.png: it covered the legend).
#[gpui_kit::test]
fn a_bar_s_tooltip_never_covers_the_chart_s_legend(cx: &mut TestAppContext) {
    use gpui_kit::{Modifiers, VisualTestContext, point, px};
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    press(cx, &h, "ctrl-2");
    let (first, last) = september();
    h.app.update(cx, |app, cx| app.set_usage_custom_range(first, last, cx));
    let (bounds, l) = chart_on_screen(cx, &h);
    // the busiest day has the tallest tooltip
    let busiest = h.app.read_with(cx, |app, _| {
        let slots = &app.usage_view.snapshot.chart.slots;
        (0..slots.len()).max_by_key(|ix| slots[*ix].totals.responses).unwrap()
    });
    let mut window = VisualTestContext::from_window(h.window, cx);
    let plot_top = bounds.origin.y + px(l.top);
    // just under the middle the box used to open upwards from the mouse, over the title row
    let middle = bounds.size.height.as_f32() / 2.;
    for (ix, y) in [(busiest, l.bottom() - 4.), (busiest, middle + 4.), (busiest, middle + 30.), (l.slots - 1, l.top + l.height * 0.7), (0, l.top + 2.)] {
        window.simulate_mouse_move(point(bounds.origin.x + px(l.center(ix)), bounds.origin.y + px(y)), None, Modifiers::none());
        window.run_until_parked();
        let tip = window.debug_bounds(crate::usage_chart::TOOLTIP_SELECTOR).expect("a tooltip");
        // the box starts at the plot area's top, its content a padding below
        assert!(tip.origin.y >= plot_top, "bar {ix}, mouse {y} px down: the tooltip starts at {:?}, above the plot area at {plot_top:?}", tip.origin.y);
    }
}

// ---- from Usage back to the session table (usage-drilldown) -----------------------------------

const S3: &str = "33333333-aaaa-4bbb-8ccc-000000000003";
const ALPHA: &str = "-Users-me-Code-alpha";
const BETA: &str = "-Users-me-Code-beta";
/// A session the ledger kept after its transcript was gone, with no row in the table.
const GONE: &str = "99999999-aaaa-4bbb-8ccc-000000000009";

/// The usage day (from 4:00 here) of a fixture time.
fn local_day(at: &str) -> chrono::NaiveDate {
    agent_session_core::usage::usage_day(chrono::DateTime::parse_from_rfc3339(at).unwrap().timestamp_millis(), &chrono::Local)
}

/// S1's first calls, S2's only one, S3's.
fn s1_day() -> chrono::NaiveDate {
    local_day("2026-09-01T08:00:05Z")
}
fn s2_day() -> chrono::NaiveDate {
    local_day("2026-09-05T12:00:02Z")
}
fn s3_day() -> chrono::NaiveDate {
    local_day("2026-09-10T02:00:03Z")
}

/// The Usage view on these days.
fn usage_on(cx: &mut TestAppContext, h: &Harness, (first, last): (chrono::NaiveDate, chrono::NaiveDate)) {
    press(cx, h, "ctrl-2");
    h.app.update(cx, |app, cx| app.set_usage_custom_range(first, last, cx));
}

fn notices(cx: &mut TestAppContext, h: &Harness) -> Vec<String> {
    h.app.read_with(cx, |app, _| app.notices.iter().map(|n| n.to_string()).collect())
}

/// The ids the table lists, sorted.
fn listed(app: &AppRoot, cx: &App) -> Vec<String> {
    let delegate = app.table.read(cx).delegate();
    let mut ids: Vec<String> = (0..delegate.ix.len()).map(|i| delegate.row(i).id.to_string()).collect();
    ids.sort();
    ids
}

/// What a click on a row of the most expensive sessions does.
fn reveal(cx: &mut TestAppContext, h: &Harness, id: &str) {
    let app = h.app.clone();
    in_window(cx, h, |window, cx| app.update(cx, |app, cx| app.reveal_session(id, window, cx)));
    cx.run_until_parked();
}

/// What a click on a project's `↗` (`Some`) or the Sessions card's does.
fn jump(cx: &mut TestAppContext, h: &Harness, project: Option<&str>) {
    let app = h.app.clone();
    in_window(cx, h, |window, cx| app.update(cx, |app, cx| app.show_active_sessions(project.map(|p| p.to_string().into()), window, cx)));
    cx.run_until_parked();
}

fn clear_active(cx: &mut TestAppContext, h: &Harness) {
    let app = h.app.clone();
    in_window(cx, h, |window, cx| app.update(cx, |app, cx| app.clear_active(window, cx)));
    cx.run_until_parked();
}

/// The ledger hands over a session with one call at `at` whose transcript is long gone.
fn ledger_only(cx: &mut TestAppContext, h: &Harness, id: &str, project: &str, at: &str) {
    use agent_session_core::model::{HourlyUsage, LedgerSession, SessionUsage, Tokens};
    let hour = chrono::DateTime::parse_from_rfc3339(at).unwrap().timestamp_millis() / 3_600_000;
    let session = SessionUsage {
        session: LedgerSession {
            id: id.into(),
            project_key: format!("-Users-me-Code-{project}"),
            project_path: Some(format!("/Users/me/Code/{project}")),
            title: "cleaned up long ago".into(),
            entrypoint: Some("cli".into()),
            ..Default::default()
        },
        hours: vec![HourlyUsage { hour, model: "claude-opus-5".into(), responses: 1, tokens: Tokens { input: 10, output: 10, ..Default::default() }, ..Default::default() }],
    };
    let app = h.app.clone();
    in_window(cx, h, |window, cx| app.update(cx, |app, cx| app.on_store_events(vec![crate::store::StoreEvent::Usage { sessions: vec![session], full: false, codex: None, agy: None }], window, cx)));
    cx.run_until_parked();
}

#[gpui_kit::test]
fn revealing_a_session_from_usage_selects_it_and_focuses_the_table(cx: &mut TestAppContext) {
    use crate::model::MainView;
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    select(cx, &h, S1);
    h.app.update(cx, |app, _| app.detail_visible = false);
    usage_on(cx, &h, september());
    assert!(h.app.read_with(cx, |app, _| app.usage_view.snapshot.sessions.iter().any(|s| s.id == S2 && s.listed)), "S2 is in the list, with a row");

    reveal(cx, &h, S2);
    assert_eq!(view(cx, &h), MainView::Sessions);
    h.app.read_with(cx, |app, cx| {
        assert_eq!(app.selected.as_ref().unwrap().id, S2);
        let table = app.table.read(cx);
        assert_eq!(table.selected_row(), table.delegate().position_of(S2), "the table's own selection is on it");
        assert!(app.detail_visible, "the detail panel shows it");
    });
    assert_eq!(view_focus(cx, &h), (false, true), "the keys go to the table");
    assert!(notices(cx, &h).is_empty(), "nothing was in its way");
    press(cx, &h, "cmd-c");
    assert_eq!(clipboard(cx).as_deref(), Some(S2), "⌘C works at once");
}

#[gpui_kit::test]
fn revealing_a_filtered_out_session_relaxes_only_what_hides_it(cx: &mut TestAppContext) {
    use crate::model::{MainView, RangePreset};
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    h.app.update(cx, |app, cx| {
        app.set_project(Some(ALPHA_PATH.into()), cx);
        let day = chrono::NaiveDate::from_ymd_opt(2000, 1, 3).unwrap();
        app.set_custom_range(day, day, cx);
    });
    assert_eq!(h.app.read_with(cx, shown_rows), 0, "nothing was updated in 2000");
    usage_on(cx, &h, september());

    reveal(cx, &h, S2);
    assert_eq!(view(cx, &h), MainView::Sessions);
    h.app.read_with(cx, |app, cx| {
        assert_eq!(app.selected.as_ref().unwrap().id, S2);
        let filter = app.current_filter(cx);
        assert_eq!((filter.since_ms, filter.until_ms, app.range), (None, None, RangePreset::Any), "Updated is any time");
        assert_eq!(filter.project.as_deref(), Some(ALPHA_PATH), "the project was S2's: it stays");
    });
    assert_eq!(notices(cx, &h), ["已清除过滤：Updated"]);
    assert_eq!(saved_state(&h).range, RangePreset::Any, "saved like a pick in the Updated menu");
}

#[gpui_kit::test]
fn revealing_a_session_hidden_by_a_search_clears_the_search(cx: &mut TestAppContext) {
    use crate::model::MainView;
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    press(cx, &h, "cmd-f");
    type_text(cx, &h, "parser");
    press(cx, &h, "enter");
    wait_until(cx, &h, "the search", |app, cx| search_done(app, cx) && !app.search_pending);
    assert_eq!(h.app.read_with(cx, listed), [S1], "S2 says no 'parser'");
    usage_on(cx, &h, september());

    reveal(cx, &h, S2);
    assert_eq!(view(cx, &h), MainView::Sessions);
    assert_eq!(search_box(cx, &h), "", "the search box is emptied");
    h.app.read_with(cx, |app, cx| {
        assert!(!app.searching() && !app.table.read(cx).delegate().search_active(), "and the search is over");
        assert_eq!(app.selected.as_ref().unwrap().id, S2);
    });
    assert_eq!(view_focus(cx, &h), (false, true));
    assert_eq!(notices(cx, &h), ["已清除过滤：Search"]);

    // a session among the hits keeps the search
    press(cx, &h, "cmd-f");
    type_text(cx, &h, "parser");
    press(cx, &h, "enter");
    wait_until(cx, &h, "the search", |app, cx| search_done(app, cx) && !app.search_pending);
    usage_on(cx, &h, september());
    reveal(cx, &h, S1);
    assert_eq!(search_box(cx, &h), "parser");
    assert_eq!(h.app.read_with(cx, |app, _| app.selected.as_ref().unwrap().id.to_string()), S1);
    assert_eq!(notices(cx, &h).len(), 1, "nothing new to say");
}

/// The answer of the search `seq` comes: hits on these sessions, then the end.
fn search_answers(cx: &mut TestAppContext, h: &Harness, seq: u64, ids: &[&str]) {
    use crate::search::{RowHit, SearchEvent, SearchSummary};
    let hit = || std::sync::Arc::new(RowHit { count: 1, label: "user".into(), snippet: "…".into(), ranges: Vec::new(), at: None });
    let hits = ids.iter().map(|id| (gpui_kit::SharedString::from(id.to_string()), hit())).collect();
    let summary = SearchSummary { sessions: ids.len(), total_sessions: Some(ids.len()), matches: ids.len(), truncated: false, unread: 0, elapsed: Duration::ZERO };
    h.app.update(cx, |app, cx| app.on_search_events(vec![SearchEvent::Hits { seq, hits }, SearchEvent::Done { seq, summary }], cx));
    cx.run_until_parked();
}

/// Where a reveal must leave things: on the session table, the session selected and in the
/// detail panel, the keys on the table.
fn assert_revealed(cx: &mut TestAppContext, h: &Harness, id: &str) {
    use crate::model::MainView;
    assert_eq!(view(cx, h), MainView::Sessions);
    h.app.read_with(cx, |app, cx| {
        assert_eq!(app.selected.as_ref().map(|r| r.id.to_string()).as_deref(), Some(id), "the session stays selected");
        let table = app.table.read(cx);
        assert_eq!(table.selected_row(), table.delegate().position_of(id), "the table's own selection is on it");
        assert!(app.detail_visible);
    });
    assert_eq!(view_focus(cx, h), (false, true), "the keys go to the table");
}

/// usage-p4-rv R1: the table keeps the hits of the last search until the first results of the
/// next one come. S1 was among the old hits ("parser"); "hello" (S2 only) is on its way when
/// S1 is clicked in Usage. Its results must not take S1 away: the reveal ends that search.
#[gpui_kit::test]
fn revealing_a_session_while_another_search_is_on_its_way_ends_that_search(cx: &mut TestAppContext) {
    use crate::model::MainView;
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    press(cx, &h, "cmd-f");
    type_text(cx, &h, "parser");
    press(cx, &h, "enter");
    wait_until(cx, &h, "the search", |app, cx| search_done(app, cx) && !app.search_pending);
    assert_eq!(h.app.read_with(cx, listed), [S1]);

    // one update: nothing the search thread sends is applied before the click
    let app = h.app.clone();
    let hello = in_window(cx, &h, |window, cx| {
        app.update(cx, |app, cx| {
            app.set_query("hello", window, cx);
            assert!(app.search_pending && app.table.read(cx).delegate().hit(S1).is_some(), "the old hits are still on screen");
            let seq = app.search_seq;
            app.set_view(MainView::Usage, window, cx);
            app.reveal_session(S1, window, cx);
            seq
        })
    });
    // then the answer to "hello" comes, as the search thread would send it
    search_answers(cx, &h, hello, &[S2]);
    for _ in 0..20 {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }

    assert_revealed(cx, &h, S1);
    assert_eq!(search_box(cx, &h), "", "the search box is emptied");
    assert!(h.app.read_with(cx, |app, cx| !app.searching() && !app.table.read(cx).delegate().search_active()));
    assert_eq!(notices(cx, &h), ["已清除过滤：Search"]);
}

/// The same with a query still typed but not searched (the debounce has not run out): the old
/// hits are not those of the box.
#[gpui_kit::test]
fn revealing_a_session_while_a_typed_query_waits_ends_the_search(cx: &mut TestAppContext) {
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    press(cx, &h, "cmd-f");
    type_text(cx, &h, "parser");
    press(cx, &h, "enter");
    wait_until(cx, &h, "the search", |app, cx| search_done(app, cx) && !app.search_pending);
    press(cx, &h, "cmd-f");
    press(cx, &h, "cmd-a");
    type_text(cx, &h, "hello");
    assert_eq!(search_box(cx, &h), "hello");
    assert_eq!(h.app.read_with(cx, |app, _| app.query.to_string()), "parser", "not searched yet");
    usage_on(cx, &h, september());

    reveal(cx, &h, S1);
    cx.executor().advance_clock(SEARCH_DEBOUNCE + Duration::from_millis(10));
    for _ in 0..20 {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }

    assert_revealed(cx, &h, S1);
    assert_eq!(search_box(cx, &h), "");
    assert!(h.app.read_with(cx, |app, _| !app.searching()), "the waiting query never runs");
    assert_eq!(notices(cx, &h), ["已清除过滤：Search"]);
}

/// One update, so nothing the search thread sends comes in between: the click on `id` in Usage,
/// then, when a search is on its way after it, its answer: the `newer` sessions fill the newest
/// results and the rest is cut off, as when more than 200 sessions match.
fn reveal_then_newer_hits(cx: &mut TestAppContext, h: &Harness, id: &str, newer: &[&str]) {
    use crate::search::{RowHit, SearchEvent, SearchSummary};
    let hit = || std::sync::Arc::new(RowHit { count: 1, label: "user".into(), snippet: "…".into(), ranges: Vec::new(), at: None });
    let hits: Vec<_> = newer.iter().map(|id| (gpui_kit::SharedString::from(id.to_string()), hit())).collect();
    let summary = SearchSummary { sessions: hits.len(), total_sessions: None, matches: hits.len(), truncated: true, unread: 0, elapsed: Duration::ZERO };
    let app = h.app.clone();
    in_window(cx, h, |window, cx| {
        app.update(cx, |app, cx| {
            app.reveal_session(id, window, cx);
            if app.search_pending {
                let seq = app.search_seq;
                app.on_search_events(vec![SearchEvent::Hits { seq, hits }, SearchEvent::Done { seq, summary }], cx);
            }
        })
    });
    // whatever the search thread still sends
    for _ in 0..20 {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// "parser" in S1's project only: its one hit, all of them in.
fn search_parser_in_s1_s_project(cx: &mut TestAppContext, h: &Harness) {
    let project = h.app.read_with(cx, |app, cx| app.table.read(cx).delegate().row_by_id(S1).unwrap().project_key.clone());
    h.app.update(cx, |app, cx| app.set_project(Some(project), cx));
    press(cx, h, "cmd-f");
    type_text(cx, h, "parser");
    press(cx, h, "enter");
    wait_until(cx, h, "the search", |app, cx| search_done(app, cx) && !app.search_pending);
    assert_eq!(h.app.read_with(cx, listed), [S1]);
}

/// usage-p4-rv R1.1: Project set to All in Usage. The search is not run there, its old results
/// stay on screen until the table is back, and then it runs over every project: other
/// sessions may fill its newest 200 and leave S1 out. The reveal relaxes nothing itself, and
/// the old results were not cut, which says nothing about the new ones.
#[gpui_kit::test]
fn revealing_a_hit_after_usage_widened_a_filter_ends_the_search(cx: &mut TestAppContext) {
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    search_parser_in_s1_s_project(cx, &h);
    assert!(h.app.read_with(cx, |app, _| !app.search_summary.as_ref().unwrap().truncated), "all its hits are in");
    usage_on(cx, &h, september());
    // Usage's Project menu: All
    h.app.update(cx, |app, cx| app.set_project(None, cx));
    assert!(h.app.read_with(cx, |app, cx| app.table.read(cx).delegate().hit(S1).is_some()), "the old hits are still there");

    reveal_then_newer_hits(cx, &h, S1, &[S2, S3]);

    assert_revealed(cx, &h, S1);
    assert_eq!(search_box(cx, &h), "", "the search box is emptied");
    assert!(h.app.read_with(cx, |app, cx| !app.searching() && !app.table.read(cx).delegate().search_active()));
    assert_eq!(notices(cx, &h), ["已清除过滤：Search"]);
}

/// The same with old results that were cut to the newest: the reveal relaxes nothing, the
/// widening was Usage's.
#[gpui_kit::test]
fn revealing_a_hit_of_cut_results_after_usage_widened_a_filter_ends_the_search(cx: &mut TestAppContext) {
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    search_parser_in_s1_s_project(cx, &h);
    // as if more than 200 sessions of the project had matched, S1 among the newest
    h.app.update(cx, |app, _| app.search_summary.as_mut().unwrap().truncated = true);
    usage_on(cx, &h, september());
    h.app.update(cx, |app, cx| app.set_project(None, cx));

    reveal_then_newer_hits(cx, &h, S1, &[S2, S3]);

    assert_revealed(cx, &h, S1);
    assert_eq!(search_box(cx, &h), "");
    assert!(h.app.read_with(cx, |app, _| !app.searching()));
    assert_eq!(notices(cx, &h), ["已清除过滤：Search"]);
}

/// A scan in Usage that reloads the rows leaves the search to run again once the table is
/// back, over sessions that may have new hits: as unsure as a widened filter.
#[gpui_kit::test]
fn revealing_a_hit_after_a_scan_in_usage_reloaded_the_rows_ends_the_search(cx: &mut TestAppContext) {
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    press(cx, &h, "cmd-f");
    type_text(cx, &h, "parser");
    press(cx, &h, "enter");
    wait_until(cx, &h, "the search", |app, cx| search_done(app, cx) && !app.search_pending);
    assert_eq!(h.app.read_with(cx, listed), [S1]);
    press(cx, &h, "ctrl-2");
    let base = h.app.read_with(cx, |app, _| app.scans_done);
    append_response(&h._dir.path().join("claude"), S2, "msg_r11", "claude-opus-5", now_ms());
    h.app.update(cx, |app, cx| app.rescan(false, cx));
    wait_until(cx, &h, "the scan and its reload", |app, _| app.scans_done > base && !app.scan_in_flight);
    cx.run_until_parked();

    reveal_then_newer_hits(cx, &h, S1, &[S2, S3]);

    assert_revealed(cx, &h, S1);
    assert_eq!(search_box(cx, &h), "");
    assert_eq!(notices(cx, &h), ["已清除过滤：Search"]);
}

/// A search that is over and has the session among its hits still ends when a filter has to
/// give way for it: the search would run again over more sessions, and their newest 200 may
/// not have it (R1.1). The session is shown, the filter and the search are both said.
#[gpui_kit::test]
fn a_finished_search_with_the_session_among_its_hits_ends_when_a_filter_gives_way(cx: &mut TestAppContext) {
    use crate::model::Kind;
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    press(cx, &h, "cmd-f");
    type_text(cx, &h, "parser");
    press(cx, &h, "enter");
    wait_until(cx, &h, "the search", |app, cx| search_done(app, cx) && !app.search_pending);
    usage_on(cx, &h, september());
    // Kind is the Usage view's filter too: turned off there, S1 (CLI) leaves the table
    h.app.update(cx, |app, cx| app.toggle_kind(Kind::Cli, cx));
    assert!(h.app.read_with(cx, |app, cx| app.table.read(cx).delegate().position_of(S1).is_none()));

    reveal(cx, &h, S1);
    assert_revealed(cx, &h, S1);
    assert_eq!(search_box(cx, &h), "", "the search ends");
    assert!(h.app.read_with(cx, |app, cx| !app.searching() && !app.table.read(cx).delegate().search_active()));
    assert!(h.app.read_with(cx, |app, cx| app.current_filter(cx).kinds.contains(Kind::Cli)), "CLI is back");
    assert_eq!(notices(cx, &h), ["已清除过滤：Search、Kind"]);
}

#[gpui_kit::test]
fn a_session_without_a_row_stays_in_usage_and_explains(cx: &mut TestAppContext) {
    use crate::model::MainView;
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    usage_on(cx, &h, september());
    ledger_only(cx, &h, GONE, "alpha", "2026-09-03T08:00:00Z");
    h.app.read_with(cx, |app, _| {
        let lines = &app.usage_view.snapshot.sessions;
        assert!(lines.iter().any(|s| s.id == GONE && !s.listed), "listed in Usage, greyed: the table has no row for it");
        assert!(lines.iter().filter(|s| s.id != GONE).all(|s| s.listed));
    });

    reveal(cx, &h, GONE);
    assert_eq!(view(cx, &h), MainView::Usage, "nothing to show in the table");
    assert_eq!(view_focus(cx, &h), (true, false));
    assert_eq!(notices(cx, &h), [crate::drilldown::GONE_NOTICE]);
}

#[gpui_kit::test]
fn a_session_left_only_in_history_is_revealed_as_its_history_row(cx: &mut TestAppContext) {
    use crate::model::{Kind, MainView};
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    usage_on(cx, &h, september());
    // the ledger kept S4's calls; its transcript is gone, history.jsonl still has its prompts
    ledger_only(cx, &h, S4, "alpha", "2026-09-03T08:00:00Z");
    assert!(h.app.read_with(cx, |app, _| app.usage_view.snapshot.sessions.iter().any(|s| s.id == S4 && s.listed)), "the table has its History row");

    reveal(cx, &h, S4);
    assert_eq!(view(cx, &h), MainView::Sessions);
    h.app.read_with(cx, |app, _| {
        let row = app.selected.as_ref().expect("a selected row");
        assert_eq!((row.id.as_ref(), row.kind), (S4, Kind::History));
        assert!(app.detail_visible, "the detail panel shows its prompts");
    });
    assert_eq!(view_focus(cx, &h), (false, true));
}

#[gpui_kit::test]
fn a_session_of_a_hidden_project_is_not_revealed(cx: &mut TestAppContext) {
    use crate::model::MainView;
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    h.app.update(cx, |app, cx| app.hide_project(BETA_PATH.into(), cx));
    usage_on(cx, &h, september());
    reveal(cx, &h, S3);
    assert_eq!(view(cx, &h), MainView::Usage);
    assert_eq!(notices(cx, &h), [crate::drilldown::HIDDEN_NOTICE]);
    assert!(h.app.read_with(cx, |app, cx| app.current_filter(cx).hidden_projects.contains(BETA_PATH)), "still hidden: that is the user's to undo");
}

#[gpui_kit::test]
fn jumping_from_a_project_sets_project_any_time_and_active(cx: &mut TestAppContext) {
    use crate::model::{ActiveRange, MainView, RangePreset};
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    h.app.update(cx, |app, cx| app.set_range(RangePreset::Today, cx));
    let (first, last) = september();
    usage_on(cx, &h, (first, last));

    jump(cx, &h, Some(ALPHA_PATH));
    assert_eq!(view(cx, &h), MainView::Sessions);
    assert_eq!(view_focus(cx, &h), (false, true));
    h.app.read_with(cx, |app, cx| {
        let filter = app.current_filter(cx);
        assert_eq!(filter.project.as_deref(), Some(ALPHA_PATH));
        assert_eq!((filter.since_ms, filter.until_ms, app.range), (None, None, RangePreset::Any));
        assert_eq!(filter.active, Some(ActiveRange { first, last }), "the days Usage showed");
        assert_eq!(listed(app, cx), [S1, S2], "alpha's sessions with calls in September");
        assert!(app.table.read(cx).delegate().search_targets().iter().all(|t| t.encoded_dir == ALPHA));
    });
    assert!(notices(cx, &h).is_empty(), "every session Usage counts is listed");
}

#[gpui_kit::test]
fn jumping_from_the_sessions_card_keeps_project_kind_and_model(cx: &mut TestAppContext) {
    use crate::model::{ActiveRange, Kind, MainView};
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    h.app.update(cx, |app, cx| {
        app.set_project(Some(BETA_PATH.into()), cx);
        app.toggle_kind(Kind::Sdk, cx);
        app.set_model_filter(Some("claude-opus-5".into()), cx);
    });
    let before = h.app.read_with(cx, |app, cx| app.current_filter(cx));
    usage_on(cx, &h, (s3_day(), s3_day()));
    jump(cx, &h, None);
    assert_eq!(view(cx, &h), MainView::Sessions);
    h.app.read_with(cx, |app, cx| {
        let filter = app.current_filter(cx);
        assert_eq!((filter.project, filter.kinds, filter.model), (before.project, before.kinds, before.model), "Project, Kind and Model as they were");
        assert_eq!(filter.active, Some(ActiveRange { first: s3_day(), last: s3_day() }));
        assert_eq!(listed(app, cx), [S3]);
    });
}

#[gpui_kit::test]
fn the_notice_counts_the_sessions_the_table_cannot_list(cx: &mut TestAppContext) {
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    usage_on(cx, &h, september());
    ledger_only(cx, &h, GONE, "alpha", "2026-09-03T08:00:00Z");
    ledger_only(cx, &h, "88888888-aaaa-4bbb-8ccc-000000000008", "beta", "2026-09-03T08:00:00Z");
    let alpha_sessions = h.app.update(cx, |app, cx| {
        app.set_project(Some(ALPHA_PATH.into()), cx);
        app.usage_view.snapshot.cards[4].value.to_string()
    });
    assert_eq!(alpha_sessions, "3", "Usage counts S1, S2 and the one without a transcript");

    jump(cx, &h, Some(ALPHA_PATH));
    assert_eq!(h.app.read_with(cx, shown_rows), 2);
    assert_eq!(notices(cx, &h), ["这段时间还有 1 个 session 的记录已被清理，未列出"], "3 in Usage − 2 listed; the beta one is another project");

    // without such a session nothing is said
    usage_on(cx, &h, (s1_day(), s1_day()));
    jump(cx, &h, Some(ALPHA_PATH));
    assert_eq!(h.app.read_with(cx, listed), [S1]);
    assert_eq!(notices(cx, &h).len(), 1);
}

/// The ledger hands over `id` again with these calls added (time, model), its metadata as it was.
fn more_calls(cx: &mut TestAppContext, h: &Harness, id: &str, calls: &[(&str, &str)]) {
    use agent_session_core::model::{HourlyUsage, Tokens};
    let mut session = h.app.read_with(cx, |app, _| app.usage.sessions[id].clone());
    for (at, model) in calls {
        let hour = chrono::DateTime::parse_from_rfc3339(at).unwrap().timestamp_millis() / 3_600_000;
        session.hours.push(HourlyUsage { hour, model: model.to_string(), responses: 1, tokens: Tokens { input: 10, output: 10, ..Default::default() }, ..Default::default() });
    }
    let app = h.app.clone();
    in_window(cx, h, |window, cx| app.update(cx, |app, cx| app.on_store_events(vec![crate::store::StoreEvent::Usage { sessions: vec![session], full: false, codex: None, agy: None }], window, cx)));
    cx.run_until_parked();
}

/// usage-p4-rv D1, decided as decision 20: under the Active filter Model means "called that
/// model in those days", as Usage counts. On one day, with Opus picked: A (S1) is mostly Opus
/// but called only Haiku that day, B (S2) is mostly Haiku but called Opus that day, C called
/// Opus that day and its records are gone. Usage counts B and C; the jump lists B and says C.
#[gpui_kit::test]
fn under_the_active_filter_the_model_is_the_one_called_in_those_days(cx: &mut TestAppContext) {
    const OPUS: &str = "claude-opus-5";
    const HAIKU: &str = "claude-haiku-4-5";
    let at = "2026-10-20T03:00:00Z";
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    let main_models = h.app.read_with(cx, |app, cx| {
        let d = app.table.read(cx).delegate();
        [S1, S2].map(|id| d.row_by_id(id).unwrap().primary_model.clone().unwrap().to_string())
    });
    assert_eq!(main_models, [OPUS, HAIKU]);
    more_calls(cx, &h, S1, &[(at, "claude-haiku-4-5-20251001")]);
    more_calls(cx, &h, S2, &[(at, OPUS)]);
    ledger_only(cx, &h, GONE, "alpha", at);
    let day = local_day(at);
    usage_on(cx, &h, (day, day));
    let counted = h.app.update(cx, |app, cx| {
        app.set_model_filter(Some(OPUS.into()), cx);
        app.usage_view.snapshot.cards[4].value.to_string()
    });
    assert_eq!(counted, "2", "Usage counts B and C");

    jump(cx, &h, None);
    assert_eq!(h.app.read_with(cx, listed), [S2], "B, not A");
    assert_eq!(notices(cx, &h), ["这段时间还有 1 个 session 的记录已被清理，未列出"], "2 counted − 1 listed: C");

    // another model under Active: the sessions that called it then
    h.app.update(cx, |app, cx| app.set_model_filter(Some(HAIKU.into()), cx));
    assert_eq!(h.app.read_with(cx, listed), [S1]);
    // Active gone: the main model again
    clear_active(cx, &h);
    let listed_now = h.app.read_with(cx, listed);
    assert!(listed_now.contains(&S2.to_string()) && !listed_now.contains(&S1.to_string()), "{listed_now:?}");
}

/// A click on a session that called other models in the Active days than the one picked lifts
/// the Model pick, not the Active filter.
#[gpui_kit::test]
fn revealing_a_session_that_called_other_models_then_lifts_only_the_model(cx: &mut TestAppContext) {
    let at = "2026-10-20T03:00:00Z";
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    more_calls(cx, &h, S1, &[(at, "claude-haiku-4-5-20251001")]);
    more_calls(cx, &h, S2, &[(at, "claude-opus-5")]);
    let day = local_day(at);
    usage_on(cx, &h, (day, day));
    h.app.update(cx, |app, cx| app.set_model_filter(Some("claude-opus-5".into()), cx));
    jump(cx, &h, None);
    assert_eq!(h.app.read_with(cx, listed), [S2]);
    usage_on(cx, &h, (day, day));

    reveal(cx, &h, S1);
    assert_revealed(cx, &h, S1);
    h.app.read_with(cx, |app, cx| {
        let filter = app.current_filter(cx);
        assert_eq!((filter.model, filter.active.map(|r| (r.first, r.last))), (None, Some((day, day))), "Active stays");
    });
    assert_eq!(h.app.read_with(cx, listed), [S1, S2]);
    assert_eq!(notices(cx, &h).last().map(String::as_str), Some("已清除过滤：Model"));
}

#[gpui_kit::test]
fn clearing_the_active_tag_keeps_the_other_filters_and_the_focus(cx: &mut TestAppContext) {
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    usage_on(cx, &h, (s1_day(), s1_day()));
    jump(cx, &h, Some(ALPHA_PATH));
    assert_eq!(h.app.read_with(cx, listed), [S1], "S2's call was on another day");
    let with_active = h.app.read_with(cx, |app, cx| app.current_filter(cx));
    // the focus somewhere else first (set directly: after `press("cmd-f")` the test window now
    // and then hands the focus back to the box once the clear's effects run, whoever took it)
    let app = h.app.clone();
    in_window(cx, &h, |window, cx| app.update(cx, |app, cx| app.focus_search(window, cx)));
    assert_eq!(focus(cx, &h), (true, false));

    clear_active(cx, &h);
    h.app.read_with(cx, |app, cx| {
        let filter = app.current_filter(cx);
        assert_eq!(filter, crate::model::Filter { active: None, ..with_active.clone() }, "only the Active filter went");
        assert!(listed(app, cx).contains(&S2.to_string()), "alpha's other sessions are back");
    });
    assert_eq!(focus(cx, &h), (false, true), "the keys go to the table");
}

#[gpui_kit::test]
fn searching_under_the_active_filter_and_clearing_it_reruns_the_search(cx: &mut TestAppContext) {
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    usage_on(cx, &h, (s1_day(), s1_day()));
    jump(cx, &h, None);
    h.app.update(cx, |app, cx| app.toggle_regex(cx));
    press(cx, &h, "cmd-f");
    type_text(cx, &h, "parser|hello");
    press(cx, &h, "enter");
    wait_until(cx, &h, "the search", |app, cx| search_done(app, cx) && !app.search_pending);
    h.app.read_with(cx, |app, cx| {
        assert_eq!(listed(app, cx), [S1], "S2 says 'hello', but had no call that day");
        assert_eq!(app.search_summary.as_ref().unwrap().sessions, 1, "it was not even searched");
    });
    let seq = h.app.read_with(cx, |app, _| app.search_seq);

    clear_active(cx, &h);
    assert!(h.app.read_with(cx, |app, _| app.search_seq) > seq, "searched again");
    wait_until(cx, &h, "the search over all sessions", |app, cx| search_done(app, cx) && !app.search_pending);
    assert_eq!(h.app.read_with(cx, listed), [S1, S2]);
    assert_eq!(search_box(cx, &h), "parser|hello");
}

#[gpui_kit::test]
fn the_active_filter_is_not_restored_after_a_restart(cx: &mut TestAppContext) {
    use crate::model::RangePreset;
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    h.app.update(cx, |app, cx| app.set_range(RangePreset::Today, cx));
    usage_on(cx, &h, september());
    jump(cx, &h, Some(ALPHA_PATH));
    let state = saved_state(&h);
    assert_eq!((state.range, state.project_key.as_deref()), (RangePreset::Any, Some(ALPHA)), "what the jump set is saved like any pick");

    let again = launch_with(cx, |dir| state.save(&dir.join("state.json")).unwrap());
    again.app.read_with(cx, |app, cx| {
        let filter = app.current_filter(cx);
        assert_eq!(filter.active, None, "the Active filter is not");
        // the directory name it was saved by picks the project's sessions
        assert_eq!((app.range, filter.since_ms, filter.project.as_deref()), (RangePreset::Any, None, Some(ALPHA)));
        assert!(listed(app, cx).contains(&S2.to_string()));
    });
}

#[gpui_kit::test]
fn a_scan_that_adds_calls_in_range_adds_the_session_to_the_list(cx: &mut TestAppContext) {
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    usage_on(cx, &h, (s2_day(), s2_day()));
    jump(cx, &h, Some(ALPHA_PATH));
    assert_eq!(h.app.read_with(cx, listed), [S2]);

    let at = chrono::DateTime::parse_from_rfc3339("2026-09-05T12:00:30Z").unwrap().timestamp_millis();
    append_response(&h._dir.path().join("claude"), S1, "msg_same_day", "claude-opus-5", at);
    // an automatic scan, as the timer or coming back to the window starts it
    cx.executor().advance_clock(crate::AUTO_SCAN_MIN_GAP);
    assert!(h.app.update(cx, |app, cx| app.auto_scan("test", cx)));
    wait_until(cx, &h, "S1 with its call that day", |app, cx| listed(app, cx).len() == 2);
    assert_eq!(h.app.read_with(cx, listed), [S1, S2]);
}

// ---- the same with the mouse ------------------------------------------------------------------

/// A window tall enough for the Usage view's tables to be on screen, and a click on `selector`.
fn click_on(cx: &mut TestAppContext, h: &Harness, selector: &'static str) {
    use gpui_kit::{Modifiers, VisualTestContext, px, size};
    let mut window = VisualTestContext::from_window(h.window, cx);
    window.simulate_resize(size(px(1440.), px(1600.)));
    window.run_until_parked();
    let b = window.debug_bounds(selector).unwrap_or_else(|| panic!("{selector} on screen"));
    window.simulate_click(b.center(), Modifiers::none());
    window.run_until_parked();
}

/// Frames over a little more real time than a notification's slide-in (GPUI animations run on
/// the real clock, the test executor's does not move them), at the size `click_on` uses.
fn settle_animations(cx: &mut TestAppContext, h: &Harness) {
    use gpui_kit::{VisualTestContext, px, size};
    let mut window = VisualTestContext::from_window(h.window, cx);
    window.simulate_resize(size(px(1440.), px(1600.)));
    for _ in 0..60 {
        window.run_until_parked();
        window.update(|window, _| window.refresh());
        std::thread::sleep(Duration::from_millis(10));
    }
    window.run_until_parked();
}

/// A notice stays up for a few seconds and must not sit on what is clicked next: here the
/// Sessions card's `↗` right after a click on a session without a row (usage-p4-accept,
/// problem 4: a real click landed on the notice).
#[gpui_kit::test]
fn a_notice_on_screen_does_not_cover_the_sessions_card_s_arrow(cx: &mut TestAppContext) {
    use crate::model::MainView;
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    usage_on(cx, &h, september());
    ledger_only(cx, &h, GONE, "alpha", "2026-09-03T08:00:00Z");
    reveal(cx, &h, GONE);
    assert_eq!(notices(cx, &h), [crate::drilldown::GONE_NOTICE]);
    assert_eq!(view(cx, &h), MainView::Usage);

    // the toast slides in on the real clock: let it settle where it stays for its 5 seconds
    settle_animations(cx, &h);
    click_on(cx, &h, crate::usage_view::SESSIONS_JUMP_SELECTOR);
    assert_eq!(view(cx, &h), MainView::Sessions, "the click reached the arrow");
}

/// What a click on a row of the most expensive sessions does: open it in the drawer.
fn open_in_drawer(cx: &mut TestAppContext, h: &Harness, id: &str) {
    let app = h.app.clone();
    in_window(cx, h, |window, cx| app.update(cx, |app, cx| app.open_in_drawer(id, window, cx)));
    cx.run_until_parked();
}

fn drawer_ready(app: &AppRoot, _: &App) -> bool {
    app.usage_drawer.detail.load == crate::detail::Load::Ready
}

fn table_detail_ready(app: &AppRoot, _: &App) -> bool {
    app.detail.load == crate::detail::Load::Ready
}

/// The id of the session the drawer shows, `None` for no session.
fn drawer_session(cx: &mut TestAppContext, h: &Harness) -> Option<String> {
    h.app.read_with(cx, |app, _| app.usage_drawer.session.as_ref().map(|row| row.id.to_string()))
}

fn selected_id(cx: &mut TestAppContext, h: &Harness) -> Option<String> {
    h.app.read_with(cx, |app, _| app.selected.as_ref().map(|row| row.id.to_string()))
}

#[gpui_kit::test]
fn a_click_on_a_session_line_in_usage_opens_it_in_the_drawer(cx: &mut TestAppContext) {
    use crate::model::MainView;
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    usage_on(cx, &h, september());
    let top = h.app.read_with(cx, |app, _| app.usage_view.snapshot.sessions[0].id.to_string());
    let selected = selected_id(cx, &h);
    assert!(h.app.read_with(cx, |app, _| !app.usage_drawer.open));

    click_on(cx, &h, crate::usage_view::SESSION_LINE_SELECTOR);
    assert_eq!(view(cx, &h), MainView::Usage, "Usage stays");
    assert_eq!(drawer_session(cx, &h).as_deref(), Some(top.as_str()));
    assert!(h.app.read_with(cx, |app, _| app.usage_drawer.open));
    assert_eq!(selected_id(cx, &h), selected, "the session table's selection is not touched");
    wait_until(cx, &h, "the drawer's conversation", drawer_ready);
    assert_eq!(view_focus(cx, &h), (true, false), "the keys stay on Usage");
    assert!(notices(cx, &h).is_empty());

    // another line swaps the drawer; the one it shows already changes nothing
    let other = h.app.read_with(cx, |app, _| app.usage_view.snapshot.sessions.iter().find(|s| s.listed && s.id != top).map(|s| s.id.to_string())).expect("a second session");
    open_in_drawer(cx, &h, &other);
    assert_eq!(drawer_session(cx, &h).as_deref(), Some(other.as_str()));
    wait_until(cx, &h, "the other conversation", drawer_ready);
    let seq = h.app.read_with(cx, |app, _| app.usage_drawer.seq);
    open_in_drawer(cx, &h, &other);
    assert_eq!(h.app.read_with(cx, |app, _| app.usage_drawer.seq), seq, "not read again");
    assert!(h.app.read_with(cx, drawer_ready));
}

#[gpui_kit::test]
fn the_drawer_s_title_shows_the_session_in_the_session_table(cx: &mut TestAppContext) {
    use crate::model::MainView;
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    usage_on(cx, &h, september());
    let top = h.app.read_with(cx, |app, _| app.usage_view.snapshot.sessions[0].id.to_string());
    open_in_drawer(cx, &h, &top);
    wait_until(cx, &h, "the drawer's conversation", drawer_ready);

    click_on(cx, &h, crate::usage_drawer::DRAWER_TITLE_SELECTOR);
    assert_eq!(view(cx, &h), MainView::Sessions);
    assert_eq!(selected_id(cx, &h).as_deref(), Some(top.as_str()));
    assert_eq!(view_focus(cx, &h), (false, true), "the keys go to the table");
    assert!(h.app.read_with(cx, |app, _| app.detail_visible), "the detail panel shows it");
}

#[gpui_kit::test]
fn the_drawer_and_the_detail_panel_keep_their_own_sessions(cx: &mut TestAppContext) {
    use crate::model::MainView;
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    usage_on(cx, &h, september());
    // a filter changed in Usage selects another row in the table, and the drawer asks for its own
    // read before the reader thread has the table's: neither may drop the other
    let app = h.app.clone();
    in_window(cx, &h, |window, cx| {
        app.update(cx, |app, cx| {
            let row = app.table.read(cx).delegate().position_of(S1).expect("S1 is listed");
            app.select_row(row, cx);
            app.open_in_drawer(S2, window, cx);
        })
    });
    wait_until(cx, &h, "both conversations", |app, cx| table_detail_ready(app, cx) && drawer_ready(app, cx));

    press(cx, &h, "ctrl-1");
    assert_eq!(view(cx, &h), MainView::Sessions);
    assert_eq!(selected_id(cx, &h).as_deref(), Some(S1));
    h.app.read_with(cx, |app, _| {
        assert_eq!(app.shown_session().map(|row| row.id.as_ref()), Some(S1));
        assert!(app.detail.has_conversation() && app.detail.load == crate::detail::Load::Ready, "the panel shows S1, read to the end");
    });

    press(cx, &h, "ctrl-2");
    assert_eq!(view(cx, &h), MainView::Usage);
    assert_eq!(drawer_session(cx, &h).as_deref(), Some(S2), "the drawer kept S2");
    h.app.read_with(cx, |app, _| {
        assert!(app.usage_drawer.open);
        assert_eq!(app.shown_session().map(|row| row.id.as_ref()), Some(S2));
    });
    assert_eq!(selected_id(cx, &h).as_deref(), Some(S1), "and the table's selection is still S1");
}

#[gpui_kit::test]
fn the_drawer_s_buttons_act_on_its_session(cx: &mut TestAppContext) {
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    select(cx, &h, S1);
    usage_on(cx, &h, september());
    open_in_drawer(cx, &h, S2);
    wait_until(cx, &h, "the drawer's conversation", drawer_ready);
    assert_eq!(selected_id(cx, &h).as_deref(), Some(S1));

    click_on(cx, &h, "detail-button-copy-id");
    assert_eq!(clipboard(cx).as_deref(), Some(S2), "the drawer's session, not the table's selection");
    assert_eq!(selected_id(cx, &h).as_deref(), Some(S1));
    assert_eq!(view_focus(cx, &h), (true, false));
}

#[gpui_kit::test]
fn the_drawer_s_cross_closes_it(cx: &mut TestAppContext) {
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    usage_on(cx, &h, september());
    open_in_drawer(cx, &h, S2);
    click_on(cx, &h, crate::usage_drawer::DRAWER_CLOSE_SELECTOR);
    assert!(h.app.read_with(cx, |app, _| !app.usage_drawer.open));
    assert_eq!(drawer_session(cx, &h).as_deref(), Some(S2), "kept for ⌘\\");
    assert_eq!(view_focus(cx, &h), (true, false));
}

#[gpui_kit::test]
fn escape_in_usage_closes_the_drawer_before_leaving_the_day(cx: &mut TestAppContext) {
    use agent_session_core::usage::UsageRange;
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    usage_on(cx, &h, september());
    assert!(h.app.update(cx, |app, cx| app.drill_into_day(s1_day(), cx)));
    assert_eq!(h.app.read_with(cx, |app, _| app.usage_view.range), UsageRange::Day);
    open_in_drawer(cx, &h, S2);
    assert_eq!(view_focus(cx, &h), (true, false));

    press(cx, &h, "escape");
    assert!(h.app.read_with(cx, |app, _| !app.usage_drawer.open), "the drawer first");
    assert_eq!(h.app.read_with(cx, |app, _| app.usage_view.range), UsageRange::Day, "the day is still open");
    assert_eq!(view_focus(cx, &h), (true, false));

    press(cx, &h, "escape");
    assert_eq!(h.app.read_with(cx, |app, _| app.usage_view.range), UsageRange::Custom, "then the day");
    assert_eq!(view_focus(cx, &h), (true, false));
}

#[gpui_kit::test]
fn cmd_backslash_in_usage_hides_and_shows_the_drawer(cx: &mut TestAppContext) {
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    usage_on(cx, &h, september());
    let detail_visible = h.app.read_with(cx, |app, _| app.detail_visible);

    press(cx, &h, "cmd-\\");
    assert!(h.app.read_with(cx, |app, _| !app.usage_drawer.open), "no session was opened yet: nothing to show");
    assert_eq!(h.app.read_with(cx, |app, _| app.detail_visible), detail_visible, "the table's panel is not toggled");

    open_in_drawer(cx, &h, S2);
    press(cx, &h, "cmd-\\");
    assert!(h.app.read_with(cx, |app, _| !app.usage_drawer.open));
    assert_eq!(view_focus(cx, &h), (true, false));
    press(cx, &h, "cmd-\\");
    assert!(h.app.read_with(cx, |app, _| app.usage_drawer.open));
    assert_eq!(drawer_session(cx, &h).as_deref(), Some(S2));
    assert_eq!(view_focus(cx, &h), (true, false));
    assert_eq!(h.app.read_with(cx, |app, _| app.detail_visible), detail_visible);
}

#[gpui_kit::test]
fn a_session_without_a_row_opens_no_drawer(cx: &mut TestAppContext) {
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    usage_on(cx, &h, september());
    ledger_only(cx, &h, GONE, "alpha", "2026-09-03T08:00:00Z");

    open_in_drawer(cx, &h, GONE);
    assert_eq!(notices(cx, &h), [crate::drilldown::GONE_NOTICE]);
    assert!(h.app.read_with(cx, |app, _| !app.usage_drawer.open && app.usage_drawer.session.is_none()));

    // one the drawer shows stays when another has no row
    open_in_drawer(cx, &h, S2);
    open_in_drawer(cx, &h, GONE);
    assert_eq!(drawer_session(cx, &h).as_deref(), Some(S2));
    assert!(h.app.read_with(cx, |app, _| app.usage_drawer.open));
}

/// Where things are laid out, read from the debug bounds of the elements (the test platform
/// paints nothing, but it does lay out): the Usage cards side by side without the drawer and
/// stacked with it, the drawer's header with its ✕ at the end and Copy resume as a square icon.
#[gpui_kit::test]
fn the_usage_panels_stack_by_the_width_the_drawer_leaves_them(cx: &mut TestAppContext) {
    use crate::usage_view::CARD_SELECTORS;
    use gpui_kit::{VisualTestContext, px, size};
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    usage_on(cx, &h, september());
    let mut window = VisualTestContext::from_window(h.window, cx);
    window.simulate_resize(size(px(1440.), px(1600.)));
    window.run_until_parked();
    let (first, fourth) = (window.debug_bounds(CARD_SELECTORS[0]).expect("card 0"), window.debug_bounds(CARD_SELECTORS[3]).expect("card 3"));
    assert_eq!(first.origin.y, fourth.origin.y, "five cards in a row in a window this wide");
    drop(window);
    let content_w = |cx: &mut TestAppContext| in_window(cx, &h, |window, cx| h.app.read(cx).usage_content_width(window, cx));
    assert_eq!(content_w(cx), px(1440.), "the whole window without the drawer");

    open_in_drawer(cx, &h, S2);
    let mut window = VisualTestContext::from_window(h.window, cx);
    window.run_until_parked();
    let (first, fourth) = (window.debug_bounds(CARD_SELECTORS[0]).expect("card 0"), window.debug_bounds(CARD_SELECTORS[3]).expect("card 3"));
    assert!(fourth.origin.y > first.origin.y, "the cards stack: {first:?} / {fourth:?}");
    let title = window.debug_bounds(crate::usage_drawer::DRAWER_TITLE_SELECTOR).expect("the title");
    let (resume, id, close) = (window.debug_bounds("detail-button-copy-resume").expect("Copy resume"), window.debug_bounds("detail-button-copy-id").expect("copy ID"), window.debug_bounds(crate::usage_drawer::DRAWER_CLOSE_SELECTOR).expect("the ✕"));
    assert_eq!(resume.size.width, px(22.), "Copy resume is an icon, as wide as the other buttons: {resume:?}");
    assert_eq!(resume.size.width, id.size.width);
    assert!(title.right() <= resume.left(), "the title ends before the buttons: {title:?} / {resume:?}");
    assert!(close.left() >= id.right() && close.right() <= px(1440.), "the ✕ closes the row of buttons, inside the window: {close:?}");
    assert!(first.origin.x < title.left() && title.right() < close.left(), "the content is left of the drawer");
    drop(window);
    let narrowed = content_w(cx);
    assert!(narrowed < px(1440. - 300.), "the drawer takes its width off the content: {narrowed:?}");
}

/// The arrow sits on the project's row, whose own click sets (or unsets) the Project filter: a
/// click on the arrow is the arrow's alone.
#[gpui_kit::test]
fn a_click_on_a_project_s_arrow_jumps_and_does_not_also_click_its_row(cx: &mut TestAppContext) {
    use crate::model::MainView;
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    usage_on(cx, &h, september());
    let top = h.app.update(cx, |app, cx| {
        let key = app.usage_view.snapshot.projects[0].key.clone().unwrap();
        // picked: a click on its row would unset it
        app.set_project(Some(key.clone()), cx);
        key
    });
    click_on(cx, &h, crate::usage_view::PROJECT_JUMP_SELECTOR);
    assert_eq!(view(cx, &h), MainView::Sessions);
    h.app.read_with(cx, |app, cx| {
        let filter = app.current_filter(cx);
        assert_eq!(filter.project, Some(top), "the row's click did not run too");
        assert!(filter.active.is_some());
    });
}

#[gpui_kit::test]
fn the_sessions_card_s_arrow_and_the_tag_s_cross_work_with_the_mouse(cx: &mut TestAppContext) {
    use crate::model::MainView;
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    usage_on(cx, &h, (s1_day(), s1_day()));
    click_on(cx, &h, crate::usage_view::SESSIONS_JUMP_SELECTOR);
    assert_eq!(view(cx, &h), MainView::Sessions);
    assert_eq!(h.app.read_with(cx, listed), [S1]);
    click_on(cx, &h, crate::toolbar::ACTIVE_TAG_SELECTOR);
    assert!(h.app.read_with(cx, |app, cx| app.current_filter(cx).active.is_none()), "the tag's ✕ cleared it");
    assert_eq!(focus(cx, &h), (false, true));
}

// ---- view state saved before projects were keyed by their path (Codex P0, I2) -----------------

const ALPHA_PATH: &str = "/Users/me/Code/alpha";
const BETA_PATH: &str = "/Users/me/Code/beta";

/// `state.json` names projects by Claude's directory names, as the installed 1.0 writes them.
fn launch_with_old_state(cx: &mut TestAppContext, state: crate::settings::ViewState) -> Harness {
    let h = launch_with(cx, |dir| state.save(&dir.join("state.json")).unwrap());
    wait_until(cx, &h, "the saved selection", |app, _| app.selected.is_some());
    h
}

#[gpui_kit::test]
fn a_hidden_project_and_the_selection_saved_by_directory_name_come_back(cx: &mut TestAppContext) {
    let h = launch_with_old_state(cx, crate::settings::ViewState { hidden_projects: vec![BETA.into()], selected_id: Some(S2.into()), ..Default::default() });
    assert_eq!(selected_id(cx, &h).as_deref(), Some(S2));
    h.app.read_with(cx, |app, cx| {
        let delegate = app.table.read(cx).delegate();
        let shown: Vec<&str> = delegate.ix.iter().map(|&i| delegate.rows[i].project_key.as_ref()).collect();
        assert!(!shown.is_empty() && shown.iter().all(|key| *key != BETA_PATH), "beta's sessions stay hidden: {shown:?}");
        assert_eq!(app.hidden_projects.iter().map(|p| p.name.as_ref()).collect::<Vec<_>>(), ["beta"], "the dropdown lists it among the hidden ones");
        let state = app.view_state(cx);
        assert_eq!((state.hidden_projects, state.selected_id.as_deref()), (vec![BETA.to_string()], Some(S2)), "written back as it was read");
    });
}

#[gpui_kit::test]
fn a_project_filter_saved_by_directory_name_comes_back(cx: &mut TestAppContext) {
    let h = launch_with_old_state(cx, crate::settings::ViewState { project_key: Some(ALPHA.into()), selected_id: Some(S1.into()), ..Default::default() });
    assert_eq!(selected_id(cx, &h).as_deref(), Some(S1));
    h.app.read_with(cx, |app, cx| {
        let filter = app.current_filter(cx);
        let delegate = app.table.read(cx).delegate();
        assert!(!delegate.ix.is_empty() && delegate.ix.iter().all(|&i| delegate.rows[i].project_key.as_ref() == ALPHA_PATH));
        let picked = filter.project.as_deref().and_then(|p| crate::model::entry_for(&app.projects, p));
        assert_eq!(picked.map(|p| p.name.as_ref()), Some("alpha"), "the toolbar names it");
        assert_eq!(app.view_state(cx).project_key.as_deref(), Some(ALPHA), "written back as it was read");
    });
    // picking it again in the dropdown keeps the old format on disk
    h.app.update(cx, |app, cx| app.set_project(Some(ALPHA_PATH.into()), cx));
    h.app.update(cx, |app, cx| app.hide_project(BETA_PATH.into(), cx));
    let saved = saved_state(&h);
    assert_eq!((saved.project_key.as_deref(), saved.hidden_projects), (Some(ALPHA), vec![BETA.to_string()]));
}

// ---- Codex P0 rework 1: a directory name behind two paths (R4), a Codex twin (R5, R8) --------

/// Two sessions in one Claude directory, `-a-b-c`, from two working directories that both encode
/// to it. UNDER is the newer.
const UNDER: &str = "aaaaaaaa-0000-4000-8000-00000000000a";
const DOT: &str = "bbbbbbbb-0000-4000-8000-00000000000b";
const COLLIDED: &str = "-a-b-c";
const UNDER_AT: i64 = 1_789_100_000_000;
const DOT_AT: i64 = 1_789_000_000_000;

fn collided(id: &str, path: &str, updated_at: i64) -> agent_session_core::model::SessionSummary {
    let mut s = agent_session_core::model::SessionSummary::transcript(id, COLLIDED, std::path::Path::new(&format!("/nowhere/{id}.jsonl")));
    s.project_key = path.into();
    s.project_path = Some(path.into());
    s.cwd = Some(path.into());
    s.first_prompt = format!("prompt of {id}");
    s.user_msg_count = 1;
    s.started_at = Some(updated_at - 1000);
    s.updated_at = updated_at;
    s
}

/// The two collided sessions as a scan of the index sends them: in one batch, or a batch each
/// (each batch handled before the next arrives).
fn stream_collided(cx: &mut TestAppContext, h: &Harness, apart: bool) {
    let rows = vec![collided(UNDER, "/a/b_c", UNDER_AT), collided(DOT, "/a/b.c", DOT_AT)];
    let batches: Vec<Vec<_>> = if apart { rows.into_iter().map(|s| vec![s]).collect() } else { vec![rows] };
    for batch in batches {
        let events = batch.into_iter().map(crate::store::StoreEvent::Session).collect();
        let app = h.app.clone();
        in_window(cx, h, |window, cx| app.update(cx, |app, cx| app.on_store_events(events, window, cx)));
        cx.run_until_parked();
    }
}

/// The two collided sessions as transcripts Claude Code wrote.
fn write_collided(claude: &std::path::Path) {
    for (id, cwd, at) in [(UNDER, "/a/b_c", "2026-09-12T00:00:00.000Z"), (DOT, "/a/b.c", "2026-09-11T00:00:00.000Z")] {
        let line = format!(
            r#"{{"parentUuid":null,"isSidechain":false,"type":"user","message":{{"role":"user","content":"prompt of {id}"}},"uuid":"u-{id}","timestamp":"{at}","sessionId":"{id}","cwd":"{cwd}","version":"2.1.261"}}"#
        );
        let path = claude.join("projects").join(COLLIDED).join(format!("{id}.jsonl"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, format!("{line}\n")).unwrap();
    }
}

/// R4: a project filter saved by its directory name (as 1.0 writes `state.json`) still selects
/// every session of that directory when the name now stands for two projects; the saved
/// selection on the older one comes back, and the name is written back as it was read.
#[gpui_kit::test]
fn a_directory_name_saved_as_the_project_keeps_both_paths_behind_it(cx: &mut TestAppContext) {
    let state = crate::settings::ViewState { project_key: Some(COLLIDED.into()), selected_id: Some(DOT.into()), ..Default::default() };
    let h = start_on(cx, |dir| state.save(&dir.join("state.json")).unwrap(), write_collided, |dir| dir.join("index.sqlite"));
    wait_until(cx, &h, "the start-up scan", |app, cx| matches!(app.index_status, IndexStatus::Idle(_)) && shown_rows(app, cx) > 0 && app.selected.is_some());
    assert_eq!(h.app.read_with(cx, listed), [UNDER, DOT]);
    assert_eq!(selected_id(cx, &h).as_deref(), Some(DOT));
    assert_eq!(h.app.read_with(cx, |app, cx| app.view_state(cx).project_key), Some(COLLIDED.to_string()));
}

/// R4: what a saved directory name hides or picks does not depend on how the sessions of its two
/// projects arrive: together, or one batch at a time.
#[gpui_kit::test]
fn a_saved_directory_name_covers_both_paths_whether_their_sessions_come_together_or_apart(cx: &mut TestAppContext) {
    for apart in [false, true] {
        let hidden = crate::settings::ViewState { hidden_projects: vec![COLLIDED.into()], ..Default::default() };
        let h = launch_with(cx, |dir| hidden.save(&dir.join("state.json")).unwrap());
        stream_collided(cx, &h, apart);
        h.app.read_with(cx, |app, cx| {
            let shown = listed(app, cx);
            assert!(!shown.is_empty() && !shown.iter().any(|id| id == UNDER || id == DOT), "apart={apart}: {shown:?}");
            let mut names: Vec<&str> = app.hidden_projects.iter().map(|p| p.name.as_ref()).collect();
            names.sort();
            assert_eq!(names, ["b.c", "b_c"], "apart={apart}: both are listed as hidden");
            assert_eq!(app.view_state(cx).hidden_projects, [COLLIDED], "apart={apart}");
        });

        let picked = crate::settings::ViewState { project_key: Some(COLLIDED.into()), ..Default::default() };
        let h = start(cx, |dir| picked.save(&dir.join("state.json")).unwrap(), |dir| dir.join("index.sqlite"));
        wait_until(cx, &h, "the start-up scan", |app, _| matches!(app.index_status, IndexStatus::Idle(_)));
        stream_collided(cx, &h, apart);
        assert_eq!(h.app.read_with(cx, listed), [UNDER, DOT], "apart={apart}");
        assert_eq!(h.app.read_with(cx, |app, cx| app.view_state(cx).project_key), Some(COLLIDED.to_string()), "apart={apart}");
    }
}

/// A Codex thread with S1's native id. Its record file is S2's transcript: a Claude reader that
/// took it for Claude's would show S2's conversation under it.
fn codex_twin(h: &Harness) -> agent_session_core::model::SessionSummary {
    let file = h._dir.path().join("claude/projects").join(ALPHA).join(format!("{S2}.jsonl"));
    let mut s = agent_session_core::model::SessionSummary::transcript(S1, ALPHA, &file);
    s.id = SessionId::codex(S1);
    s.encoded_dir = None;
    s.project_key = ALPHA_PATH.into();
    s.project_path = Some(ALPHA_PATH.into());
    s.cwd = Some(ALPHA_PATH.into());
    s.title = Some("codex thread".into());
    s.first_prompt = "codex prompt".into();
    s.user_msg_count = 1;
    s.started_at = Some(1_788_274_000_000);
    s.updated_at = 1_788_274_800_000;
    s
}

fn not_loading(load: &crate::detail::Load) -> bool {
    !matches!(load, crate::detail::Load::Loading)
}

/// R5, R8: the twin and Claude's S1 stay two sessions in the app: selecting one is not selecting
/// the other; the twin is neither read (table or drawer), exported, favorited nor resumed, and
/// says so; the regex scan does not read its file; the Active set (Claude's ledger) leaves it out.
#[gpui_kit::test]
fn a_codex_twin_of_a_listed_session_stays_apart_in_the_app(cx: &mut TestAppContext) {
    use crate::actions::UNSUPPORTED;
    use crate::detail::Load;
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    let twin = codex_twin(&h);
    let key = twin.id.row_key().to_string();
    let app = h.app.clone();
    in_window(cx, &h, |window, cx| app.update(cx, |app, cx| app.on_store_events(vec![crate::store::StoreEvent::Session(twin)], window, cx)));
    cx.run_until_parked();

    // the table: two rows, each its own selection
    select(cx, &h, &key);
    assert_eq!(selected_id(cx, &h).as_deref(), Some(key.as_str()));
    wait_until(cx, &h, "the twin's detail", |app, _| not_loading(&app.detail.load));
    std::thread::sleep(Duration::from_millis(50));
    cx.run_until_parked();
    h.app.read_with(cx, |app, _| {
        assert_eq!(app.detail.load, Load::Unreadable(UNSUPPORTED.into()), "not S2's conversation, and no failure");
        let a = &app.detail.actions;
        let no = || Err::<(), gpui_kit::SharedString>(UNSUPPORTED.into());
        assert_eq!([a.favorite.clone(), a.copy_resume.clone(), a.reveal.clone(), a.export.clone()], [no(), no(), no(), no()]);
        assert_eq!(a.resume, None);
    });
    select(cx, &h, S1);
    assert_eq!(selected_id(cx, &h).as_deref(), Some(S1));
    wait_until(cx, &h, "S1's conversation", table_detail_ready);

    // the regex scan reads Claude's transcripts: S2's words are found under S2 only
    h.app.update(cx, |app, _| app.search_opts.mode = crate::search::SearchMode::Regex);
    in_window(cx, &h, |window, cx| h.app.update(cx, |app, cx| app.set_query("Hello there friend", window, cx)));
    wait_until(cx, &h, "the regex search", search_done);
    assert_eq!(h.app.read_with(cx, listed), [S2]);
    in_window(cx, &h, |window, cx| h.app.update(cx, |app, cx| app.set_query("", window, cx)));
    cx.run_until_parked();

    // the drawer
    usage_on(cx, &h, september());
    open_in_drawer(cx, &h, &key);
    wait_until(cx, &h, "the twin in the drawer", |app, _| not_loading(&app.usage_drawer.detail.load));
    std::thread::sleep(Duration::from_millis(50));
    cx.run_until_parked();
    assert_eq!(h.app.read_with(cx, |app, _| app.usage_drawer.detail.load.clone()), Load::Unreadable(UNSUPPORTED.into()));
    open_in_drawer(cx, &h, S1);
    wait_until(cx, &h, "S1 in the drawer", drawer_ready);

    // the Active set is Claude's ledger: S1 had calls that day, the twin is not listed with it
    usage_on(cx, &h, (s1_day(), s1_day()));
    jump(cx, &h, None);
    assert_eq!(h.app.read_with(cx, listed), [S1]);
}

// ---- Codex P0 rework 2: a project saved by its directory name, in both views (N2) ------------

/// The checked choices of a Project dropdown, and any it lists without sessions: (key, name, count).
fn checked_or_empty(choices: Vec<crate::toolbar::ProjectChoice>) -> Vec<(String, String, usize)> {
    choices.into_iter().filter(|c| c.checked || c.count == 0).map(|c| (c.key.to_string(), c.name.to_string(), c.count)).collect()
}

/// N2: a project saved by its directory name (1.0's `state.json`) is one pick in both views: each
/// Project dropdown checks the project, and lists no extra entry for the name; the Usage row
/// shows as picked, and one click on it goes back to all projects.
#[gpui_kit::test]
fn a_project_saved_by_directory_name_is_one_checked_pick_in_both_views(cx: &mut TestAppContext) {
    use crate::toolbar::{project_choices, usage_project_choices};
    let state = crate::settings::ViewState { project_key: Some(ALPHA.into()), ..Default::default() };
    let h = launch_with(cx, |dir| state.save(&dir.join("state.json")).unwrap());
    wait_until(cx, &h, "the ledger", usage_loaded);

    // the Sessions view
    h.app.read_with(cx, |app, cx| {
        let got = checked_or_empty(project_choices(&app.projects, app.current_filter(cx).project.as_ref()));
        assert_eq!(got.iter().map(|(key, name, _)| (key.as_str(), name.as_str())).collect::<Vec<_>>(), [(ALPHA_PATH, "alpha")], "{got:?}");
    });

    // the Usage view
    usage_on(cx, &h, september());
    h.app.read_with(cx, |app, cx| {
        let got = checked_or_empty(usage_project_choices(&app.usage_view.projects, app.current_filter(cx).project.as_ref()));
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!((got[0].0.as_str(), got[0].1.as_str()), (ALPHA_PATH, "alpha"));
        assert!(got[0].2 > 0, "the project with its calls: {got:?}");
        let rows: Vec<(&str, bool)> = app.usage_view.snapshot.projects.iter().map(|r| (r.name.as_ref(), r.selected)).collect();
        assert_eq!(rows, [("alpha", true)]);
    });
    click_on(cx, &h, crate::usage_view::PROJECT_ROW_SELECTOR);
    assert_eq!(h.app.read_with(cx, |app, cx| app.current_filter(cx).project), None, "one click goes back to all projects");
}

// ---- Codex P1: both sources in the app (cdx-p1-app) ----------------------------------------

/// Threads of core's Codex fixture (`gen_fixtures.py`, `codex_threads`): `019a<n>-c0de-…`.
fn cid(n: u32) -> String {
    format!("019a{n:04x}-c0de-7000-8000-{n:012x}")
}
/// The terminal client's thread in alpha (its folder is not on this machine).
fn c_cli() -> String { cid(1) }
/// A subagent of it.
fn c_sub() -> String { cid(6) }
/// A fork whose ancestor Codex no longer has.
fn c_orphan() -> String { cid(8) }
/// A thread without any rollout.
fn c_nofile() -> String { cid(13) }
/// The thread working in `My Code/O'Brien`, a real folder here (`copy_codex`).
fn c_quote() -> String { cid(16) }
/// A thread without a working directory.
fn c_nocwd() -> String { cid(17) }
/// A thread Codex deleted that ASM never saw: only its prompts in `history.jsonl`.
fn h_gone() -> String { cid(20) }
fn codex_key(native: &str) -> String {
    format!("codex:{native}")
}

/// A copy of core's Codex fixture at `<dir>/codex` (the harness's Codex home), its rollout paths
/// pointing into the copy as Codex wrote them (core's `tests/common::codex_copy`). The thread of
/// `My Code/O'Brien` works in a real folder of that name under `dir`, returned.
fn copy_codex(dir: &std::path::Path) -> std::path::PathBuf {
    let root = dir.join("codex");
    copy_fixture(std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../core/tests/fixtures/codex")), &root);
    let quoted = dir.join("My Code").join("O'Brien");
    std::fs::create_dir_all(&quoted).unwrap();
    for db in ["state_5.sqlite", "thread_history_1.sqlite"] {
        let conn = rusqlite::Connection::open(root.join(db)).unwrap();
        if db.starts_with("state") {
            conn.execute("UPDATE threads SET rollout_path = replace(rollout_path, '/CODEX_HOME', ?1)", [root.to_string_lossy()]).unwrap();
            conn.execute("UPDATE threads SET cwd = ?1 WHERE id = ?2", [quoted.to_string_lossy().into_owned(), c_quote()]).unwrap();
        }
        let _: String = conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0)).unwrap();
    }
    quoted
}

/// The app on the fixture's Claude sessions and Codex threads, once both are listed.
fn launch_codex(cx: &mut TestAppContext) -> Harness {
    launch_codex_with(cx, |_| {})
}

fn launch_codex_with(cx: &mut TestAppContext, prepare: impl FnOnce(&std::path::Path)) -> Harness {
    let h = launch_with(cx, |dir| {
        copy_codex(dir);
        prepare(dir);
    });
    wait_until(cx, &h, "the Codex threads", |app, cx| app.table.read(cx).delegate().rows.iter().any(|r| r.is_codex()));
    h
}

fn shows_empty(cx: &mut TestAppContext, h: &Harness) {
    h.app.update(cx, |app, cx| {
        if !app.current_filter(cx).show_empty {
            app.toggle_empty_sessions(cx);
        }
    });
}

fn set_source(cx: &mut TestAppContext, h: &Harness, source: crate::model::Source) {
    h.app.update(cx, |app, cx| app.set_source(source, cx));
    cx.run_until_parked();
}

/// The listed rows: (row key, is a Codex thread).
fn listed_sources(app: &AppRoot, cx: &App) -> Vec<(String, bool)> {
    let delegate = app.table.read(cx).delegate();
    (0..delegate.ix.len()).map(|i| (delegate.row(i).id.to_string(), delegate.row(i).is_codex())).collect()
}

/// S1: both sources in one table, counted per source, one or the other on its own; the pick is
/// saved in `state.json`.
#[gpui_kit::test]
fn the_source_filter_counts_both_sources_and_shows_one_when_picked(cx: &mut TestAppContext) {
    use crate::model::Source;
    let h = launch_codex(cx);
    let (counts, all) = h.app.read_with(cx, |app, cx| (app.source_counts, listed_sources(app, cx)));
    let codex = all.iter().filter(|(_, codex)| *codex).count();
    assert!(codex > 0 && all.len() > codex, "both sources listed: {all:?}");
    assert_eq!(counts, [all.len(), all.len() - codex, codex, 0], "All, Claude, Codex, no Antigravity");
    // the same project for both: alpha by its path
    h.app.read_with(cx, |app, cx| {
        let rows = &app.table.read(cx).delegate().rows;
        assert!(rows.iter().any(|r| r.is_codex() && r.project_key == ALPHA_PATH) && rows.iter().any(|r| !r.is_codex() && r.project_key == ALPHA_PATH));
    });

    set_source(cx, &h, Source::Codex);
    let only = h.app.read_with(cx, listed_sources);
    assert_eq!(only.len(), codex);
    assert!(only.iter().all(|(_, codex)| *codex));
    let saved = std::fs::read_to_string(h._dir.path().join("state.json")).unwrap();
    assert!(saved.contains(r#""source": "Codex""#), "{saved}");
    // the counts are of both sources whatever is picked; the kinds are the picked source's
    h.app.read_with(cx, |app, _| {
        assert_eq!(app.source_counts, counts);
        assert_eq!(app.kind_counts[crate::model::Kind::Sdk as usize], 0, "Codex has no SDK sessions");
    });

    set_source(cx, &h, Source::Claude);
    let claude = h.app.read_with(cx, listed_sources);
    assert_eq!(claude.len(), all.len() - codex);
    assert!(claude.iter().all(|(_, codex)| !codex));
    assert_eq!(h.app.read_with(cx, |app, cx| crate::model::offered_kinds(&app.current_filter(cx).kinds, &app.kind_counts)), crate::model::Kind::CLAUDE);
}

/// A search looks into the sessions the filters let through: picking a source runs it again.
/// The full text of Codex threads is not indexed yet (P2), so All finds what Claude does.
#[gpui_kit::test]
fn picking_a_source_runs_the_search_again(cx: &mut TestAppContext) {
    use crate::model::Source;
    let h = launch_codex(cx);
    in_window(cx, &h, |window, cx| h.app.update(cx, |app, cx| app.set_query("parse", window, cx)));
    wait_until(cx, &h, "the search", search_done);
    let found = h.app.read_with(cx, listed_sources);
    let (codex, claude): (Vec<_>, Vec<_>) = found.iter().cloned().partition(|(_, codex)| *codex);
    // "fix the parser in alpha" is a Codex thread's prompt
    assert!(!codex.is_empty() && !claude.is_empty(), "both sources are searched: {found:?}");

    let seq = h.app.read_with(cx, |app, _| app.search_seq);
    set_source(cx, &h, Source::Codex);
    wait_until(cx, &h, "the search over Codex's threads", |app, _| app.search_seq > seq && app.search_summary.is_some());
    assert_eq!(h.app.read_with(cx, listed_sources), codex);

    let seq = h.app.read_with(cx, |app, _| app.search_seq);
    set_source(cx, &h, Source::Claude);
    wait_until(cx, &h, "the search over Claude's sessions", |app, _| app.search_seq > seq && app.search_summary.is_some());
    assert_eq!(h.app.read_with(cx, listed_sources), claude);
}

/// The core's Codex fixture `codex_history` (threads read from Codex's thread history database)
/// as the harness's Codex home.
pub(crate) fn copy_codex_history(dir: &std::path::Path) {
    let root = dir.join("codex");
    copy_fixture(std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../core/tests/fixtures/codex_history")), &root);
    for db in ["state_5.sqlite", "thread_history_1.sqlite"] {
        let conn = rusqlite::Connection::open(root.join(db)).unwrap();
        if db.starts_with("state") {
            conn.execute("UPDATE threads SET rollout_path = replace(rollout_path, '/CODEX_HOME', ?1)", [root.to_string_lossy()]).unwrap();
        }
        let _: String = conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0)).unwrap();
    }
}

fn reading_thread(n: u32) -> String {
    codex_key(&format!("019a{n:04x}-c0de-7000-8000-{n:012x}"))
}

#[gpui_kit::test]
fn command_d_keeps_a_codex_favorite_readable_and_confirms_trashing_the_last_copy(cx: &mut TestAppContext) {
    let h = launch_with(cx, copy_codex_history);
    let key = reading_thread(0x42);
    select(cx, &h, &key);
    wait_until(cx, &h, "live Codex conversation", |app, _| app.detail.has_conversation());
    press(cx, &h, "cmd-d");
    wait_until(cx, &h, "Codex favorite", |app, _| app.selected.as_ref().is_some_and(|r| r.favorite));
    let path = h.app.read_with(cx, |app, _| app.detail.actions.reveal_path.clone().unwrap());
    assert!(path.join("manifest.json").is_file());
    std::fs::rename(h._dir.path().join("codex"), h._dir.path().join("removed-codex")).unwrap();

    in_window(cx, &h, |window, cx| h.app.update(cx, |app, cx| app.set_query("解析器", window, cx)));
    wait_until(cx, &h, "snapshot hits", |app, _| app.detail.hit_position().is_some());
    press(cx, &h, "cmd-d");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !cx.has_pending_prompt() && std::time::Instant::now() < deadline {
        cx.run_until_parked();
        std::thread::yield_now();
    }
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("取消");
    cx.run_until_parked();
    assert!(path.is_dir());
    assert_eq!(focus(cx, &h), (false, true));

    press(cx, &h, "cmd-d");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !cx.has_pending_prompt() && std::time::Instant::now() < deadline {
        cx.run_until_parked();
        std::thread::yield_now();
    }
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("移到废纸篓");
    wait_until(cx, &h, "snapshot trashed", |app, _| app.selected.as_ref().is_none_or(|r| !r.favorite));
    assert!(!path.exists());
    assert_eq!(std::fs::read_dir(h._dir.path().join("trash")).unwrap().count(), 1);
}

#[gpui_kit::test]
fn codex_matches_highlight_and_navigate_each_in_scope_segment(cx: &mut TestAppContext) {
    use agent_session_core::model::{HitPlace, Part};
    use crate::model::ScopeSet;
    use crate::search::SearchMode;
    use crate::conversation::{Card, Tail};
    let h = launch_with(cx, copy_codex_history);
    let main = reading_thread(0x41);
    h.app.update(cx, |app, _| app.search_opts.scope = ScopeSet { user: false, assistant: true, tools: false });
    for mode in [SearchMode::Text, SearchMode::Regex] {
        in_window(cx, &h, |window, cx| h.app.update(cx, |app, cx| {
            app.search_opts.mode = mode;
            app.set_query("解析器", window, cx);
        }));
        wait_until(cx, &h, "the search", search_done);
        select(cx, &h, &main);
        wait_until(cx, &h, "the scoped reply", |app, _| app.detail.current_place() == Some(&HitPlace { item: 0, part: Part::Reply }));
        h.app.read_with(cx, |app, cx| {
            let view = app.detail.view.as_ref().unwrap();
            let Card::Turn(turn) = &view.cards[0] else { panic!("first turn") };
            let Tail::Reply { text, .. } = &turn.tail else { panic!("first reply") };
            assert!(turn.prompt.hits.is_empty());
            assert!(!text.hits.is_empty());
            let table = app.table.read(cx);
            let hit = table.delegate().hit(&main).unwrap();
            assert_eq!(view.place_of(hit.at.as_ref().unwrap()), Some(Some(HitPlace { item: 0, part: Part::Reply })));
            assert_eq!(app.detail.hit_position(), Some((1, hit.count as usize)));
        });
    }

    // The reply has one word, but only the prompt has both words in the same text.
    in_window(cx, &h, |window, cx| h.app.update(cx, |app, cx| {
        app.search_opts.mode = SearchMode::Text;
        app.search_opts.scope = ScopeSet::default();
        app.set_query("parser.rs 解析器", window, cx);
    }));
    wait_until(cx, &h, "both text terms", search_done);
    select(cx, &h, &main);
    wait_until(cx, &h, "the text segment with both terms", |app, _| app.detail.hit_position() == Some((1, 1)));
    assert_eq!(h.app.read_with(cx, |app, _| app.detail.current_place().cloned()), Some(HitPlace { item: 0, part: Part::Prompt }));

    // The rg invocation's command, cwd and output all match; these are separate positions.
    in_window(cx, &h, |window, cx| h.app.update(cx, |app, cx| {
        app.search_opts.mode = SearchMode::Regex;
        app.search_opts.scope = ScopeSet { user: false, assistant: false, tools: true };
        app.set_query("rg -n|/Users/me/Code/alpha|fn parse", window, cx);
    }));
    wait_until(cx, &h, "the tool search", search_done);
    select(cx, &h, &main);
    wait_until(cx, &h, "the tool input", |app, _| app.detail.current_tool_part() == Some(0));
    h.app.read_with(cx, |app, cx| {
        let table = app.table.read(cx);
        let hit = table.delegate().hit(&main).unwrap();
        assert_eq!(hit.at.as_ref().unwrap().part, 0);
        assert_eq!(app.detail.hit_position(), Some((1, hit.count as usize)));
    });
    let place = h.app.read_with(cx, |app, _| app.detail.current_place().cloned());
    for part in [1, 2] {
        press(cx, &h, "n");
        assert_eq!(h.app.read_with(cx, |app, _| (app.detail.current_place().cloned(), app.detail.current_tool_part())), (place.clone(), Some(part)));
    }
    press(cx, &h, "shift-n");
    assert_eq!(h.app.read_with(cx, |app, _| app.detail.current_tool_part()), Some(1));

    // Changing Labels with the same matcher restricts both the result and the card's marks.
    in_window(cx, &h, |window, cx| h.app.update(cx, |app, cx| {
        app.search_opts.labels = vec!["tool_result".into()];
        app.set_query("rg -n|/Users/me/Code/alpha|fn parse", window, cx);
    }));
    wait_until(cx, &h, "the output under the narrower label", |app, cx| search_done(app, cx) && app.detail.current_tool_part() == Some(2));
}

#[gpui_kit::test]
fn codex_details_show_turn_states_fork_gaps_and_unreadable_reasons(cx: &mut TestAppContext) {
    use crate::conversation::{Card, Status};
    use crate::detail::Load;
    use agent_session_core::model::Unreadable;
    let h = launch_with(cx, copy_codex_history);
    let main = reading_thread(0x41);
    select(cx, &h, &main);
    open_in_drawer(cx, &h, &main);
    wait_until(cx, &h, "both conversations", |app, cx| table_detail_ready(app, cx) && drawer_ready(app, cx));
    h.app.read_with(cx, |app, _| {
        for detail in [&app.detail, &app.usage_drawer.detail] {
            let view = detail.view.as_ref().unwrap();
            assert!(view.cards.iter().any(|c| matches!(c, Card::Turn(t) if t.auto)));
            assert!(view.cards.iter().any(|c| matches!(c, Card::Compact(_))));
            assert!(view.cards.iter().any(|c| matches!(c, Card::Turn(t) if t.label.as_ref() == "TURN 6" && t.status == Status::Failed && t.end_note.as_ref() == "failed")));
            assert!(view.cards.iter().any(|c| matches!(c, Card::Turn(t) if t.label.as_ref() == "TURN 8" && t.end_note.as_ref() == "running")));
        }
    });

    for (n, note) in [(0x42, "first 3 cards"), (0x44, "missing"), (0x45, "cycle")] {
        select(cx, &h, &reading_thread(n));
        wait_until(cx, &h, "the fork cards", table_detail_ready);
        assert!(h.app.read_with(cx, |app, _| app.detail.view.as_ref().unwrap().notes.iter().any(|s| s.contains(note))), "{n:x}: {note}");
    }
    let no_history = reading_thread(0x48);
    select(cx, &h, &no_history);
    open_in_drawer(cx, &h, &no_history);
    assert_eq!(h.app.read_with(cx, |app, _| app.detail.load.clone()), Load::Unreadable(Unreadable::NotInHistory.reason().into()));
    assert_eq!(h.app.read_with(cx, |app, _| app.usage_drawer.detail.load.clone()), Load::Unreadable(Unreadable::NotInHistory.reason().into()));
}

#[gpui_kit::test]
fn a_deleted_codex_thread_shows_its_inputs_and_stays_out_of_search(cx: &mut TestAppContext) {
    let h = launch_codex(cx);
    let id = codex_key(&h_gone());
    select(cx, &h, &id);
    wait_until(cx, &h, "the History cards", table_detail_ready);
    let prompt = h.app.read_with(cx, |app, _| {
        let view = app.detail.view.as_ref().unwrap();
        assert!(view.history);
        assert_eq!(view.notes[0], crate::conversation::CODEX_HISTORY_NOTE);
        let crate::conversation::Card::Turn(turn) = &view.cards[0] else { panic!("history card") };
        assert!(turn.prompt_only);
        turn.prompt.text.clone()
    });
    for mode in [crate::search::SearchMode::Text, crate::search::SearchMode::Regex] {
        in_window(cx, &h, |window, cx| h.app.update(cx, |app, cx| {
            app.search_opts.mode = mode;
            app.set_query(&prompt, window, cx);
        }));
        wait_until(cx, &h, "the search", search_done);
        assert!(!h.app.read_with(cx, listed).contains(&id));
    }
}

/// R2: what Codex adds to a thread after a scan shows up in the search's results once the next
/// scan has it: the index's rows in text mode (the search runs again after the scan,
/// `refresh_search`), the history database's items in regex mode.
#[gpui_kit::test]
fn codex_items_added_after_a_scan_show_up_when_the_search_runs_again(cx: &mut TestAppContext) {
    let h = launch_with(cx, copy_codex_history);
    wait_until(cx, &h, "the Codex threads", |app, cx| app.table.read(cx).delegate().rows.iter().any(|r| r.is_codex()));
    let live = codex_key(&format!("019a{:04x}-c0de-7000-8000-{:012x}", 0x49, 0x49));
    in_window(cx, &h, |window, cx| h.app.update(cx, |app, cx| app.set_query("zqxlater", window, cx)));
    wait_until(cx, &h, "the search", search_done);
    assert!(h.app.read_with(cx, listed_sources).is_empty());

    let native = SessionId::from_row_key(&live).native().to_string();
    let conn = rusqlite::Connection::open(h._dir.path().join("codex/thread_history_1.sqlite")).unwrap();
    let next: i64 = conn.query_row("SELECT next_rollout_ordinal FROM thread_history_projection_state WHERE thread_id = ?1", [&native], |r| r.get(0)).unwrap();
    conn.execute(
        "INSERT INTO thread_items (thread_id, turn_id, item_id, rollout_ordinal, created_at_ms, item_json, item_type, updated_at_ordinal)
         VALUES (?1, 'l2', 'l2-later', ?2, 1790000009000, '{\"type\":\"agentMessage\",\"id\":\"l2-later\",\"text\":\"zqxlater answer\",\"phase\":\"final_answer\"}', 'agentMessage', ?2)",
        rusqlite::params![native, next],
    )
    .unwrap();
    conn.execute("UPDATE thread_history_projection_state SET next_rollout_ordinal = ?2 WHERE thread_id = ?1", rusqlite::params![native, next + 1]).unwrap();
    drop(conn);
    let scans = h.app.read_with(cx, |app, _| app.scans_done);
    h.app.update(cx, |app, _| app.store.request(crate::store::StoreRequest::Scan { quiet: false }));
    wait_until(cx, &h, "the scan", |app, _| app.scans_done > scans);
    wait_until(cx, &h, "the thread among the results", |app, cx| listed_sources(app, cx) == [(live.clone(), true)]);
    let at = h.app.read_with(cx, |app, cx| app.table.read(cx).delegate().hit(&live).and_then(|h| h.at.clone()));
    assert_eq!(at.map(|a| a.item_id), Some("l2-later".to_string()), "the hit carries the item's address");

    let seq = h.app.read_with(cx, |app, _| app.search_seq);
    h.app.update(cx, |app, cx| app.toggle_regex(cx));
    wait_until(cx, &h, "the regex search", |app, _| app.search_seq > seq && app.search_summary.is_some());
    assert_eq!(h.app.read_with(cx, listed_sources), [(live.clone(), true)]);
    wait_until(cx, &h, "the appended text in the selected conversation", |app, _| {
        app.detail.current_place().is_some_and(|at| at.item == 1 && at.part == agent_session_core::model::Part::Step(1))
    });
}

#[gpui_kit::test]
fn codex_search_realigns_after_a_scan_replaces_the_first_address(cx: &mut TestAppContext) {
    use agent_session_core::model::{HitPlace, Part};
    let h = launch_with(cx, copy_codex_history);
    let live = reading_thread(0x49);
    in_window(cx, &h, |window, cx| h.app.update(cx, |app, cx| app.set_query("working", window, cx)));
    wait_until(cx, &h, "the old hit", search_done);
    select(cx, &h, &live);
    wait_until(cx, &h, "the first read", table_detail_ready);
    assert_eq!(h.app.read_with(cx, |app, _| app.detail.current_place().cloned()), Some(HitPlace { item: 1, part: Part::Step(0) }));

    let native = SessionId::from_row_key(&live).native().to_string();
    let mut conn = rusqlite::Connection::open(h._dir.path().join("codex/thread_history_1.sqlite")).unwrap();
    let tx = conn.transaction().unwrap();
    let next: i64 = tx.query_row("SELECT next_rollout_ordinal FROM thread_history_projection_state WHERE thread_id = ?1", [&native], |r| r.get(0)).unwrap();
    tx.execute("UPDATE thread_items SET item_json = replace(item_json, 'working on two', 'finished two'), updated_at_ordinal = ?2 WHERE thread_id = ?1 AND item_id = 'l2-progress'", rusqlite::params![native, next]).unwrap();
    tx.execute(
        "INSERT INTO thread_items (thread_id, turn_id, item_id, rollout_ordinal, created_at_ms, item_json, item_type, updated_at_ordinal)
         VALUES (?1, 'l2', 'l2-new', ?2, 1790000009000, '{\"type\":\"agentMessage\",\"id\":\"l2-new\",\"text\":\"still working\",\"phase\":\"commentary\"}', 'agentMessage', ?2)",
        rusqlite::params![native, next + 1],
    ).unwrap();
    tx.execute("UPDATE thread_history_projection_state SET next_rollout_ordinal = ?2 WHERE thread_id = ?1", rusqlite::params![native, next + 2]).unwrap();
    tx.commit().unwrap();

    let scans = h.app.read_with(cx, |app, _| app.scans_done);
    h.app.update(cx, |app, _| app.store.request(crate::store::StoreRequest::Scan { quiet: false }));
    wait_until(cx, &h, "the new address and re-read", |app, cx| {
        app.scans_done > scans
            && app.table.read(cx).delegate().hit(&live).and_then(|h| h.at.as_ref()).is_some_and(|at| at.item_id == "l2-new")
            && app.detail.current_place() == Some(&HitPlace { item: 1, part: Part::Step(1) })
    });
    assert_eq!(selected_id(cx, &h).as_deref(), Some(live.as_str()));

    // The first address and count can also stay the same while the content of a match changes.
    let conn = rusqlite::Connection::open(h._dir.path().join("codex/thread_history_1.sqlite")).unwrap();
    conn.execute("UPDATE thread_items SET item_json = replace(item_json, 'still working', 'back to working'), updated_at_ordinal = ?2 WHERE thread_id = ?1 AND item_id = 'l2-new'", rusqlite::params![native, next + 2]).unwrap();
    conn.execute("UPDATE thread_history_projection_state SET next_rollout_ordinal = ?2 WHERE thread_id = ?1", rusqlite::params![native, next + 3]).unwrap();
    let scans = h.app.read_with(cx, |app, _| app.scans_done);
    h.app.update(cx, |app, _| app.store.request(crate::store::StoreRequest::Scan { quiet: false }));
    wait_until(cx, &h, "the changed text at the same hit", |app, _| {
        app.scans_done > scans && app.detail.view.as_ref().is_some_and(|view| {
            let crate::conversation::Card::Turn(turn) = &view.cards[1] else { return false };
            matches!(&turn.steps[1].body, crate::conversation::StepBody::Text(text) if text.text.contains("back to working"))
        })
    });
}

#[gpui_kit::test]
fn changing_the_selected_codex_thread_and_query_during_a_scan_keeps_the_new_jump(cx: &mut TestAppContext) {
    use agent_session_core::model::{HitPlace, Part};
    let h = launch_with(cx, copy_codex_history);
    let live = reading_thread(0x49);
    let main = reading_thread(0x41);
    in_window(cx, &h, |window, cx| h.app.update(cx, |app, cx| app.set_query("working", window, cx)));
    wait_until(cx, &h, "the live thread's hit", search_done);
    assert_eq!(selected_id(cx, &h).as_deref(), Some(live.as_str()));
    let writer = rusqlite::Connection::open(h._dir.path().join("index.sqlite")).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();

    let scans = h.app.read_with(cx, |app, _| app.scans_done);
    h.app.update(cx, |app, cx| app.rescan(false, cx));
    in_window(cx, &h, |window, cx| h.app.update(cx, |app, cx| {
        app.set_query("解析器", window, cx);
    }));
    wait_until(cx, &h, "the new results during the scan", search_done);
    select(cx, &h, &main);
    wait_until(cx, &h, "the new conversation during the scan", table_detail_ready);
    assert!(h.app.read_with(cx, |app, _| app.scan_in_flight));
    writer.execute_batch("ROLLBACK").unwrap();
    wait_until(cx, &h, "the scan and current conversation", |app, _| app.scans_done > scans && app.detail_settled());

    h.app.read_with(cx, |app, cx| {
        assert_eq!(app.selected.as_ref().map(|row| row.id.as_ref()), Some(main.as_str()));
        let table = app.table.read(cx);
        let hit = table.delegate().hit(&main).unwrap();
        assert_eq!(app.detail.current_place(), Some(&HitPlace { item: 0, part: Part::Prompt }));
        assert_eq!(app.detail.hit_position(), Some((1, hit.count as usize)));
    });
}

/// A `state.json` from before the Source filter restores as All, the rest as it was; a saved
/// pick comes back.
#[gpui_kit::test]
fn a_state_saved_before_the_source_filter_restores_both_sources(cx: &mut TestAppContext) {
    use crate::model::Source;
    let old = r#"{"mode":"Title","show_empty":false,"kinds":{"cli":true,"sdk":true,"bg":true,"history":true},"detail_visible":true,"view":"Sessions"}"#;
    let h = launch_codex_with(cx, |dir| std::fs::write(dir.join("state.json"), old).unwrap());
    h.app.read_with(cx, |app, cx| {
        assert_eq!(app.current_filter(cx).source, Source::All);
        assert_eq!(app.table.read(cx).delegate().mode, crate::model::DisplayMode::Title);
        let shown = listed_sources(app, cx);
        assert!(shown.iter().any(|(_, codex)| *codex) && shown.iter().any(|(_, codex)| !codex), "the kinds it did not know are on");
    });
}

#[gpui_kit::test]
fn a_saved_source_comes_back(cx: &mut TestAppContext) {
    use crate::model::Source;
    let state = crate::settings::ViewState { source: Source::Codex, ..Default::default() };
    let h = launch_codex_with(cx, |dir| state.save(&dir.join("state.json")).unwrap());
    h.app.read_with(cx, |app, cx| {
        assert_eq!(app.current_filter(cx).source, Source::Codex);
        let shown = listed_sources(app, cx);
        assert!(!shown.is_empty() && shown.iter().all(|(_, codex)| *codex), "{shown:?}");
    });
}

/// S3: the detail header, the context menu and the Usage drawer offer the same actions on every
/// row of both sources, each worked out by `actions::check`.
#[gpui_kit::test]
fn the_header_the_context_menu_and_the_drawer_agree_on_every_row(cx: &mut TestAppContext) {
    let h = launch_codex(cx);
    shows_empty(cx, &h);
    let ids: Vec<String> = h.app.read_with(cx, listed_sources).into_iter().map(|(id, _)| id).collect();
    assert!(ids.contains(&codex_key(&h_gone())) && ids.contains(&S1.to_string()));
    for id in &ids {
        select(cx, &h, id);
        let (header, menu) = h.app.read_with(cx, |app, cx| {
            let delegate = app.table.read(cx).delegate();
            (app.detail.actions.clone(), delegate.menu_actions(delegate.position_of(id).unwrap()))
        });
        assert_eq!(header, menu, "{id}");
        open_in_drawer(cx, &h, id);
        assert_eq!(h.app.read_with(cx, |app, _| app.usage_drawer.detail.actions.clone()), header, "{id} in the drawer");
    }
}

/// S3: why each Codex thread that cannot be resumed cannot, in the header (its tooltip) and in
/// the context menu's line under Copy resume; Claude's rows as before.
#[gpui_kit::test]
fn a_codex_thread_that_cannot_be_resumed_says_why_and_its_other_actions_still_work(cx: &mut TestAppContext) {
    use agent_session_core::model::ResumeBlocker;
    use crate::actions::{CODEX_DELETED, CODEX_NO_CWD, CODEX_NO_ROLLOUT, NO_FOLDER};
    let h = launch_codex(cx);
    shows_empty(cx, &h);
    let actions = |cx: &mut TestAppContext, native: &str| {
        select(cx, &h, &codex_key(native));
        h.app.read_with(cx, |app, _| app.detail.actions.clone())
    };
    let no = |text: String| Err::<(), gpui_kit::SharedString>(text.into());

    let cli = actions(cx, &c_cli());
    assert_eq!(cli.copy_resume, no(ResumeBlocker::DirectoryGone.reason()));
    assert_eq!((cli.copy_id.clone(), cli.reveal.clone()), (Ok(()), Ok(())), "its id and its rollout are still there");
    assert_eq!(cli.open_folder, no(NO_FOLDER.into()));
    assert_eq!((cli.export, cli.favorite), (Ok(()), Ok(())));

    let nofile = actions(cx, &c_nofile());
    assert_eq!((nofile.copy_resume, nofile.reveal), (no(ResumeBlocker::NoRecord.reason()), no(CODEX_NO_ROLLOUT.into())));
    let orphan = actions(cx, &c_orphan());
    assert_eq!(orphan.copy_resume, no(ResumeBlocker::ForkAncestorMissing { ancestor: cid(99) }.reason()));
    let nocwd = actions(cx, &c_nocwd());
    assert_eq!((nocwd.copy_resume, nocwd.open_folder), (no(ResumeBlocker::NoDirectory.reason()), no(CODEX_NO_CWD.into())));
    let gone = actions(cx, &h_gone());
    assert_eq!((gone.copy_resume, gone.reveal), (no(ResumeBlocker::Deleted.reason()), no(CODEX_DELETED.into())));
    assert_eq!(gone.copy_id, Ok(()));

    // Claude's session: what it was before Codex
    select(cx, &h, S1);
    let s1 = h.app.read_with(cx, |app, _| app.detail.actions.clone());
    assert_eq!(s1.resume.as_deref(), Some(format!("claude --resume {S1}").as_str()));
    assert!([&s1.favorite, &s1.copy_resume, &s1.copy_id, &s1.reveal, &s1.export].iter().all(|a| a.is_ok()));
}

/// S3: `⌘C` copies a Codex thread's own id (no `codex:`), `⇧⌘C` its resume command in its
/// working directory, a space and a quote in it quoted; on a thread that cannot be resumed
/// `⇧⌘C` copies nothing and says why. Reveal finds the rollout where it is now.
#[gpui_kit::test]
fn command_c_and_shift_command_c_on_a_codex_thread(cx: &mut TestAppContext) {
    let h = launch_codex(cx);
    let root = h._dir.path().join("codex");
    let quoted = h._dir.path().join("My Code").join("O'Brien");
    let quote = |p: &std::path::Path| format!("'{}'", p.display().to_string().replace('\'', r"'\''"));

    select(cx, &h, &codex_key(&c_quote()));
    assert_eq!(focus(cx, &h), (false, true));
    press(cx, &h, "cmd-c");
    assert_eq!(clipboard(cx), Some(c_quote()), "the thread's own id");
    press(cx, &h, "cmd-shift-c");
    let command = format!("CODEX_HOME={} codex resume -C {} {}", quote(&root), quote(&quoted), c_quote());
    assert_eq!(clipboard(cx), Some(command.clone()));
    assert!(command.contains(r"/My Code/O'\''Brien'"), "{command}");

    select(cx, &h, &codex_key(&c_cli()));
    press(cx, &h, "cmd-shift-c");
    assert_eq!(clipboard(cx), Some(command), "nothing copied");
    assert_eq!(notices(cx, &h).last().map(String::as_str), Some(agent_session_core::model::ResumeBlocker::DirectoryGone.reason().as_str()));
    press(cx, &h, "cmd-c");
    assert_eq!(clipboard(cx), Some(c_cli()));

    // Finder: the rollout as it is now; a thread without one says why
    let app = h.app.clone();
    in_window(cx, &h, |window, cx| app.update(cx, |app, cx| app.reveal_transcript(None, window, cx)));
    let (path, reveal) = h.app.read_with(cx, |app, _| app.handed_to_finder.last().cloned().unwrap());
    assert!(reveal && path.starts_with(&root) && path.to_string_lossy().contains(&c_cli()), "{path:?}");
    select(cx, &h, &codex_key(&c_quote()));
    in_window(cx, &h, |window, cx| app.update(cx, |app, cx| app.open_project_folder(None, window, cx)));
    assert_eq!(h.app.read_with(cx, |app, _| app.handed_to_finder.last().cloned()), Some((quoted, false)), "the project folder is its working directory");
}

/// S4: Codex threads a scan brings in (here the Codex home showing up) are added around the
/// selected session; it stays selected, on its row.
#[gpui_kit::test]
fn codex_rows_a_scan_brings_in_do_not_take_the_selection(cx: &mut TestAppContext) {
    let h = launch(cx);
    select(cx, &h, S4);
    let before = h.app.read_with(cx, |app, cx| app.table.read(cx).delegate().rows.len());
    copy_codex(h._dir.path());
    h.app.update(cx, |app, _| app.store.request(crate::store::StoreRequest::Scan { quiet: false }));
    wait_until(cx, &h, "the Codex threads", |app, cx| app.table.read(cx).delegate().rows.iter().any(|r| r.is_codex()) && !app.scan_in_flight);
    h.app.read_with(cx, |app, cx| {
        let table = app.table.read(cx);
        assert!(table.delegate().rows.len() > before);
        assert_eq!(app.selected.as_ref().map(|r| r.id.as_ref()), Some(S4));
        assert_eq!(table.selected_row(), table.delegate().position_of(S4), "on its row");
    });
}

/// A thread Codex deleted (no prompt of it in `history.jsonl`) leaves the table with the next
/// scan, though nothing of Claude's changed: only the reload after the scan takes a row away.
#[gpui_kit::test]
fn a_thread_codex_deleted_leaves_the_table_after_a_scan(cx: &mut TestAppContext) {
    let h = launch_codex(cx);
    shows_empty(cx, &h);
    let exec = codex_key(&cid(5));
    assert!(h.app.read_with(cx, |app, cx| app.table.read(cx).delegate().row_by_id(&exec).is_some()));
    let root = h._dir.path().join("codex");
    let conn = rusqlite::Connection::open(root.join("state_5.sqlite")).unwrap();
    let rollout: String = conn.query_row("SELECT rollout_path FROM threads WHERE id = ?1", [cid(5)], |r| r.get(0)).unwrap();
    conn.execute("DELETE FROM threads WHERE id = ?1", [cid(5)]).unwrap();
    drop(conn);
    std::fs::remove_file(rollout).unwrap();
    let scans = h.app.read_with(cx, |app, _| app.scans_done);
    h.app.update(cx, |app, _| app.store.request(crate::store::StoreRequest::Scan { quiet: false }));
    wait_until(cx, &h, "the scan", |app, _| app.scans_done > scans);
    wait_until(cx, &h, "the reload", |app, cx| app.table.read(cx).delegate().row_by_id(&exec).is_none());
}

/// Codex's usage is not read yet: no cost, token, context or hit cell of a Codex thread says
/// `$0.00` or `0`, and sorting by cost puts them with the sessions without one.
#[gpui_kit::test]
fn codex_threads_show_no_zeros_for_usage_they_do_not_have(cx: &mut TestAppContext) {
    use gpui_kit::component::table::ColumnSort;
    let h = launch_codex(cx);
    h.app.read_with(cx, |app, cx| {
        for row in app.table.read(cx).delegate().rows.iter().filter(|r| r.is_codex()) {
            let cells = [&row.cost_fmt, &row.context_fmt, &row.input_fmt, &row.cache_read_fmt, &row.cache_hit_fmt, &row.output_fmt];
            assert!(cells.iter().all(|c| c.as_ref() == "—"), "{}: {cells:?}", row.id);
            assert_eq!((row.cost, row.cache_hit), (None, None));
        }
        // the subagent: its Kind, the raw values it came from, where its facts are from
        let sub = app.table.read(cx).delegate().row_by_id(&codex_key(&c_sub())).unwrap();
        assert_eq!(sub.kind, crate::model::Kind::Subagent);
        let meta: std::collections::HashMap<&str, &str> = sub.codex_meta.iter().map(|(k, v)| (*k, v.as_ref())).collect();
        assert!(meta["source"].starts_with(r#"{"subagent""#), "{meta:?}");
        assert_eq!((meta["thread_source"], meta["Facts from"]), ("subagent", "Codex's state database"));
    });
    h.app.update(cx, |app, cx| app.table.update(cx, |table, _| table.delegate_mut().set_sort("cost", ColumnSort::Descending)));
    cx.run_until_parked();
    h.app.read_with(cx, |app, cx| {
        let delegate = app.table.read(cx).delegate();
        let costs: Vec<Option<f64>> = (0..delegate.ix.len()).map(|i| delegate.row(i).cost).collect();
        let first_missing = costs.iter().position(Option::is_none).unwrap();
        assert!(costs[first_missing..].iter().all(Option::is_none), "missing costs sort last: {costs:?}");
    });
}

/// Choosing Codex with a conversation-only fixture leaves Usage empty and the global Today alone.
#[gpui_kit::test]
fn usage_with_only_codex_picked_and_no_response_usage_shows_the_empty_ledger(cx: &mut TestAppContext) {
    use crate::model::Source;
    use crate::usage_view::Empty;
    let h = launch_codex(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    usage_on(cx, &h, september());
    let (today, cost) = h.app.read_with(cx, |app, _| (app.today_label.clone(), app.usage_view.snapshot.totals.known_cost()));
    assert!(cost > 0.0);
    set_source(cx, &h, Source::Codex);
    h.app.read_with(cx, |app, _| {
        assert_eq!(app.usage_view.snapshot.empty, Empty::NoUsage);
        assert_eq!(app.usage_view.snapshot.empty.message(), "No usage recorded yet");
        assert_eq!(app.today_label, today, "Today is everything");
    });
    set_source(cx, &h, Source::All);
    assert_eq!(h.app.read_with(cx, |app, _| app.usage_view.snapshot.totals.known_cost()), cost);
}

#[gpui_kit::test]
fn codex_usage_drawer_reads_cost_and_its_title_relaxes_only_the_source(cx: &mut TestAppContext) {
    use crate::detail::DetailTab;
    use crate::model::{MainView, Source};
    let h = launch_with(cx, |dir| { copy_codex_usage(dir); });
    let native = cid(0x64);
    let id = codex_key(&native);
    wait_until(cx, &h, "Codex owner hours", |app, _| app.codex_usage.sessions.get(&native).is_some_and(|s| !s.hours.is_empty()));
    shows_empty(cx, &h);
    usage_on(cx, &h, (local_day("2026-10-11T06:00:00Z"), local_day("2026-10-11T22:00:00Z")));
    set_source(cx, &h, Source::Codex);
    assert!(h.app.read_with(cx, |app, _| app.usage_view.snapshot.sessions.iter().any(|s| s.id == id)));
    open_in_drawer(cx, &h, &id);
    assert_eq!(drawer_session(cx, &h).as_deref(), Some(id.as_str()));
    h.app.update(cx, |app, cx| app.set_detail_tab(DetailTab::Cost, cx));
    wait_until(cx, &h, "the Codex Cost request", |app, _| app.api_cost_settled());
    h.app.read_with(cx, |app, _| assert!(app.shown_detail().codex_cost.as_ref().is_some_and(|read| read.comparison().is_some())));
    set_source(cx, &h, Source::Claude);
    let before = h.app.read_with(cx, |app, cx| app.current_filter(cx));
    click_on(cx, &h, crate::usage_drawer::DRAWER_TITLE_SELECTOR);
    assert_eq!(view(cx, &h), MainView::Sessions);
    assert_eq!(selected_id(cx, &h).as_deref(), Some(id.as_str()));
    assert_eq!(view_focus(cx, &h), (false, true));
    let mut after = h.app.read_with(cx, |app, cx| app.current_filter(cx));
    assert_eq!(after.source, Source::All);
    after.source = before.source;
    assert_eq!(after, before);
}

pub(crate) fn copy_codex_usage(dir: &std::path::Path) -> rusqlite::Connection {
    let root = dir.join("codex");
    copy_fixture(std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../core/tests/fixtures/codex_usage")), &root);
    let conn = rusqlite::Connection::open(root.join("state_5.sqlite")).unwrap();
    conn.execute("UPDATE threads SET rollout_path = replace(rollout_path, '/CODEX_HOME', ?1)", [root.to_string_lossy()]).unwrap();
    conn
}

#[gpui_kit::test]
fn codex_app_r1_table_compares_unknown_subtotal_and_known_zero(cx: &mut TestAppContext) {
    use crate::model::tests::{builtin_row, codex_summary};
    use agent_session_core::model::{CodexSessionCost, CostCoverage};
    let h = launch_with(cx, |dir| { copy_codex_usage(dir); });
    let key = codex_key(&cid(0x6b));
    let scalar = h.app.read_with(cx, |app, cx| app.table.read(cx).delegate().row_by_id(&key).unwrap().clone());
    assert_eq!(scalar.cost_fmt, "—");
    let mut session = codex_summary("observed", Some("/p/alpha"), 10_000);
    let mut observed = |usd| {
        session.cost_usd = Some(usd);
        session.codex_usage = Some(Box::new(CodexSessionCost { cost: CostCoverage { estimated_usd: Some(usd), complete: 1, ..Default::default() }, ..Default::default() }));
        std::sync::Arc::new(builtin_row(&session))
    };
    let mut set_rows = |rows| {
        h.app.update(cx, |app, cx| app.table.update(cx, |table, _| table.delegate_mut().set_rows(rows)));
        h.app.read_with(cx, |app, cx| app.status_counts(cx))
    };
    let actual = [set_rows(vec![scalar.clone()]), set_rows(vec![scalar.clone(), observed(1.25)]), set_rows(vec![observed(0.0)]), set_rows(vec![scalar, observed(0.0)])];
    assert_eq!(actual, ["1 / 1 sessions · —", "2 / 2 sessions · $1.25*", "1 / 1 sessions · $0.00", "2 / 2 sessions · —"]);
}

#[gpui_kit::test]
fn codex_app_r2_visible_scalar_child_makes_the_parent_subtotal_incomplete(cx: &mut TestAppContext) {
    let parent_id = cid(0x64);
    let child_id = cid(0x65);
    let parent_key = codex_key(&parent_id);
    let child_key = codex_key(&child_id);
    let h = launch_with(cx, |dir| {
        let conn = copy_codex_usage(dir);
        let rollout: String = conn.query_row("SELECT rollout_path FROM threads WHERE id = ?1", [&child_id], |r| r.get(0)).unwrap();
        std::fs::remove_file(format!("{rollout}.zst")).unwrap();
    });
    let (parent, child) = h.app.read_with(cx, |app, cx| {
        let table = app.table.read(cx).delegate();
        (table.row_by_id(&parent_key).unwrap().clone(), table.row_by_id(&child_key).unwrap().clone())
    });
    let parent_cost = parent.cost.unwrap();
    assert!((parent_cost - 0.0047).abs() < 1e-9);
    assert_eq!(parent.codex.as_ref().unwrap().codex_usage.as_ref().unwrap().cost.complete, 2);
    let child_summary = child.codex.as_ref().unwrap();
    assert_eq!(child_summary.usage_owner.as_ref().unwrap().row_key(), parent_key);
    assert_eq!(child_summary.codex.as_ref().unwrap().tokens_used, Some(1000));
    assert!(child_summary.codex_usage.is_none());
    assert_eq!(child.cost_fmt, "—");
    shows_empty(cx, &h);

    let mut status = |rows| {
        h.app.update(cx, |app, cx| app.table.update(cx, |table, _| table.delegate_mut().set_rows(rows)));
        h.app.read_with(cx, |app, cx| (app.table.read(cx).delegate().shown_cost, app.status_counts(cx)))
    };
    let actual = [status(vec![parent.clone()]), status(vec![child.clone()]), status(vec![parent, child])];
    assert_eq!(actual, [
        (parent_cost, "1 / 1 sessions · $0.00".into()),
        (0.0, "1 / 1 sessions · —".into()),
        (parent_cost, "2 / 2 sessions · <$0.01*".into()),
    ]);
}

#[gpui_kit::test]
fn codex_app_r1_cost_model_reports_the_fixture_cache_read_as_a_lower_bound(cx: &mut TestAppContext) {
    use crate::detail::DetailTab;
    use crate::model::Source;
    let h = launch_with(cx, |dir| { copy_codex_usage(dir); });
    let native = cid(0x61);
    let id = codex_key(&native);
    wait_until(cx, &h, "Codex hours", |app, _| app.codex_usage.sessions.contains_key(&native));
    usage_on(cx, &h, (local_day("2026-10-10T04:00:00Z"), local_day("2026-10-10T20:00:00Z")));
    set_source(cx, &h, Source::Codex);
    open_in_drawer(cx, &h, &id);
    h.app.update(cx, |app, cx| app.set_detail_tab(DetailTab::Cost, cx));
    wait_until(cx, &h, "the Codex Cost request", |app, _| app.api_cost_settled());
    h.app.read_with(cx, |app, _| {
        let read = app.shown_detail().codex_cost.as_ref().unwrap();
        let totals = read.usage().unwrap().models.iter().find(|m| m.model.as_deref() == Some("gpt-6-astra")).unwrap().totals;
        assert_eq!((totals.cache_read, totals.unsplit), (2900, 2));
        assert!(crate::cost_tab::codex_model_tokens(totals).contains("Cache read ≥2.9k"));
    });
}

#[gpui_kit::test]
fn codex_app_r1_usage_breakdown_does_not_price_an_unknown_cache_write_as_zero(cx: &mut TestAppContext) {
    use crate::model::Source;
    use crate::usage_view::Part;
    let when = "2026-10-10T03:59:00Z";
    let h = start_on(cx, |dir| { copy_codex_usage(dir); }, |claude| {
        let ts = chrono::DateTime::parse_from_rfc3339(when).unwrap().timestamp_millis();
        append_response(claude, S1, "r1-no-write", "claude-haiku-4-5-20251001", ts);
        let path = claude.join("projects/-Users-me-Code-alpha").join(format!("{S1}.jsonl"));
        let original = std::fs::read_to_string(&path).unwrap();
        let mut lines: Vec<_> = original.lines().map(str::to_owned).collect();
        let line = lines.last_mut().unwrap();
        let mut response: serde_json::Value = serde_json::from_str(line).unwrap();
        let usage = &mut response["message"]["usage"];
        usage["cache_creation_input_tokens"] = 0.into();
        usage["cache_creation"]["ephemeral_1h_input_tokens"] = 0.into();
        *line = response.to_string();
        std::fs::write(path, format!("{}\n", lines.join("\n"))).unwrap();
    }, |dir| dir.join("index.sqlite"));
    wait_until(cx, &h, "both ledgers", |app, cx| usage_loaded(app, cx) && app.codex_usage.sessions.contains_key(&cid(0x61)));
    let day = local_day(when);
    usage_on(cx, &h, (day, local_day("2026-10-10T04:00:01Z")));
    let cache_write = |app: &AppRoot, _: &App| app.usage_view.snapshot.parts.iter().find(|r| r.part == Part::CacheWrite).unwrap().clone();
    let mixed = h.app.read_with(cx, cache_write);
    assert!(mixed.tokens.contains("200"), "{mixed:?}");
    assert_eq!((mixed.cost.as_ref(), mixed.share.as_ref()), ("—", "—"));
    assert!(mixed.missing_prices > 0, "the breakdown must explain the missing amount and share");
    h.app.read_with(cx, |app, _| {
        let read = app.usage_view.snapshot.parts.iter().find(|r| r.part == Part::CacheRead).unwrap();
        assert!(read.cost.ends_with('*'), "the known portion must be marked: {read:?}");
        assert_eq!(read.share, "—");
    });
    set_source(cx, &h, Source::Claude);
    let claude = h.app.read_with(cx, cache_write);
    assert_eq!((claude.tokens.as_ref(), claude.cost.as_ref(), claude.share.as_ref()), ("0", "$0.00", "0.0%"));
    set_source(cx, &h, Source::Codex);
    let codex = h.app.read_with(cx, cache_write);
    assert_eq!((codex.cost.as_ref(), codex.share.as_ref()), ("—", "—"));
    assert!(codex.missing_prices > 0);
}

#[gpui_kit::test]
fn codex_app_r1_parent_metadata_keeps_its_client_total_alongside_child_calls(cx: &mut TestAppContext) {
    use crate::model::Source;
    let native = cid(0x64);
    let id = codex_key(&native);
    let h = launch_with(cx, |dir| {
        let conn = copy_codex_usage(dir);
        let rollout: String = conn.query_row("SELECT rollout_path FROM threads WHERE id = ?1", [&native], |r| r.get(0)).unwrap();
        std::fs::remove_file(rollout).unwrap();
        conn.execute("UPDATE threads SET tokens_used = 4321 WHERE id = ?1", [&native]).unwrap();
    });
    wait_until(cx, &h, "the child calls", |app, _| app.codex_usage.sessions.get(&native).is_some_and(|s| !s.hours.is_empty()));
    h.app.read_with(cx, |app, cx| {
        let row = app.table.read(cx).delegate().row_by_id(&id).unwrap();
        assert!(row.cost.is_some());
        assert_eq!((row.input_tokens, row.output_tokens), (1700, 170));
        let owner = &app.codex_usage.sessions[&native];
        assert_eq!(owner.hours.iter().map(|h| h.totals.responses).sum::<u64>(), 2);
        assert!(owner.hours.iter().all(|h| h.sub));
        assert!(app.codex_usage.sessions.get(&cid(0x65)).is_none_or(|s| s.hours.is_empty()));
        assert_eq!(row.codex_meta.iter().find(|(label, _)| *label == "Codex tokens").map(|(_, v)| v.as_ref()), Some("4k · this thread’s client total from state database"));
    });
    let range = (local_day("2026-10-11T09:10:00Z"), local_day("2026-10-11T10:05:00Z"));
    usage_on(cx, &h, range);
    set_source(cx, &h, Source::Codex);
    h.app.update(cx, |app, cx| app.set_model_filter(Some("gpt-6-astra".into()), cx));
    h.app.read_with(cx, |app, _| {
        let snapshot = &app.usage_view.snapshot;
        assert_eq!(snapshot.totals.responses, 3);
        assert!(snapshot.sessions.iter().any(|s| s.id == id));
        let at = chrono::DateTime::parse_from_rfc3339("2026-10-11T10:06:00Z").unwrap().timestamp_millis();
        let today = crate::usage_data::today_totals(&app.usage, &app.codex_usage, &app.agy_usage, range.1, at, &chrono::Local);
        assert_eq!(today.codex.responses, 3, "only the two child responses and the edgeless thread");
    });
}

#[gpui_kit::test]
fn codex_app_r1_legacy_claude_model_restored_from_state_checks_the_counted_item(cx: &mut TestAppContext) {
    let h = launch_with(cx, |dir| {
        std::fs::write(dir.join("state.json"), r#"{"model":"claude-haiku-4-5-20251001"}"#).unwrap();
    });
    assert_eq!(h.app.read_with(cx, listed), [S2]);
    usage_on(cx, &h, september());
    assert_eq!(h.app.read_with(cx, |app, _| app.usage_view.snapshot.totals.responses), 1);
    for source in [crate::model::Source::All, crate::model::Source::Claude] {
        set_source(cx, &h, source);
        click_on(cx, &h, "toolbar-usage-model");
        let mut window = gpui_kit::VisualTestContext::from_window(h.window, cx);
        assert!(window.debug_bounds("model-option:claude-haiku-4-5:1 calls:true").is_some());
        assert!(window.debug_bounds("model-option:claude-haiku-4-5:0 calls:true").is_none());
        assert!(window.debug_bounds("model-option:claude-haiku-4-5-20251001:0 calls:true").is_none());
        press(cx, &h, "escape");
    }
}

#[gpui_kit::test]
fn codex_app_r1_model_menu_keeps_codex_native_keys_and_separates_the_sources(cx: &mut TestAppContext) {
    use crate::model::Source;
    let h = launch_with(cx, |dir| {
        let conn = copy_codex_usage(dir);
        for (thread, model) in [(0x63, "claude-haiku-4-5-20251001"), (0x62, "gpt-6.2-sol-20251001")] {
            conn.execute("UPDATE threads SET model = ?1 WHERE id = ?2", [model, &cid(thread)]).unwrap();
        }
        let path: String = conn.query_row("SELECT rollout_path FROM threads WHERE id = ?1", [cid(0x62)], |r| r.get(0)).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<_> = text.lines().take_while(|line| !line.contains("2026-10-10T06:02:00")).collect();
        std::fs::write(path, format!("{}\n", lines.join("\n"))).unwrap();
    });
    let state = cid(0x63);
    wait_until(cx, &h, "Codex hours", |app, _| app.codex_usage.sessions.contains_key(&state));
    usage_on(cx, &h, (september().0, local_day("2026-10-14T12:00:00Z")));
    set_source(cx, &h, Source::Codex);
    click_on(cx, &h, "toolbar-usage-model");
    click_on(cx, &h, "model-option:claude-haiku-4-5-20251001:1 calls:false");
    assert_eq!(h.app.read_with(cx, |app, _| app.usage_view.snapshot.totals.responses), 1);
    press(cx, &h, "ctrl-1");
    assert_eq!(h.app.read_with(cx, listed), [codex_key(&state)]);
    click_on(cx, &h, "toolbar-model");
    click_on(cx, &h, "model-option:gpt-6.2-sol-20251001:1:false");
    assert_eq!(h.app.read_with(cx, listed), [codex_key(&cid(0x62))]);
    click_on(cx, &h, "toolbar-model");
    let mut window = gpui_kit::VisualTestContext::from_window(h.window, cx);
    assert!(window.debug_bounds("model-option:gpt-6.2-sol-20251001:1:true").is_some());
    press(cx, &h, "escape");
    h.app.update(cx, |app, cx| app.set_model_filter(None, cx));
    set_source(cx, &h, Source::All);
    press(cx, &h, "ctrl-2");
    click_on(cx, &h, "toolbar-usage-model");
    let mut window = gpui_kit::VisualTestContext::from_window(h.window, cx);
    assert!(window.debug_bounds("model-option:claude-haiku-4-5:1 calls:false").is_some());
    assert!(window.debug_bounds("model-option:claude-haiku-4-5-20251001:1 calls:false").is_some());
    click_on(cx, &h, "model-option:claude-haiku-4-5-20251001:1 calls:false");
    h.app.read_with(cx, |app, _| assert_eq!((app.usage_view.snapshot.totals.claude.responses, app.usage_view.snapshot.totals.codex.responses), (0, 1)));
    press(cx, &h, "ctrl-1");
    assert_eq!(h.app.read_with(cx, listed), [codex_key(&state)]);
}

#[gpui_kit::test]
fn active_keeps_source_keys_and_a_codex_owner_without_a_row_has_a_usage_drawer(cx: &mut TestAppContext) {
    use agent_session_core::model::{CodexHourly, CodexTotals, CostCoverage};
    use agent_session_core::usage::{CodexSessionUsage, CodexUsageUpdate};
    use crate::model::{ActiveRange, MainView, Source};
    let h = launch(cx);
    wait_until(cx, &h, "Claude usage", usage_loaded);
    let hour = h.app.read_with(cx, |app, _| app.usage.sessions[S1].hours[0].hour);
    let day = agent_session_core::usage::usage_day(hour * 3_600_000, &chrono::Local);
    let owner = CodexSessionUsage {
        id: S1.into(), hours: vec![CodexHourly { hour, model: "gpt-6.2-sol".into(),
            totals: CodexTotals { responses: 1, input: 100, unsplit: 1, cost: CostCoverage { unknown: 1, ..Default::default() }, ..Default::default() },
            ..Default::default()
        }], ..Default::default()
    };
    let app = h.app.clone();
    in_window(cx, &h, |window, cx| app.update(cx, |app, cx| app.on_store_events(vec![
        crate::store::StoreEvent::Usage { sessions: Vec::new(), full: false, codex: Some(CodexUsageUpdate { sessions: vec![owner.clone()], full: true }), agy: None }
    ], window, cx)));
    let key = codex_key(S1);
    h.app.read_with(cx, |app, _| {
        let range = ActiveRange { first: day, last: day };
        let all = app.active_ids_in(range, None, None, Source::All);
        assert!(all.contains(S1) && all.contains(key.as_str()));
        assert!(!app.active_ids_in(range, None, None, Source::Claude).contains(key.as_str()));
        assert!(!app.active_ids_in(range, None, None, Source::Codex).contains(S1));
    });
    usage_on(cx, &h, (day, day));
    set_source(cx, &h, Source::Codex);
    h.app.read_with(cx, |app, _| assert_eq!(app.usage_view.snapshot.cards[0].value, "—"));
    click_on(cx, &h, crate::usage_view::SESSION_LINE_SELECTOR);
    h.app.read_with(cx, |app, _| {
        assert!(app.usage_drawer.open && app.usage_drawer.session.is_none());
        assert_eq!(app.usage_drawer.row_key(), Some(key.as_str()));
    });
    let id = SessionId::codex(S1);
    let missing = h.app.read_with(cx, |app, _| AppRoot::ledger_drawer_tokens(app.ledger_drawer_totals(&id)));
    let mut known = owner;
    known.hours[0].totals.unsplit = 0;
    let app = h.app.clone();
    in_window(cx, &h, |window, cx| app.update(cx, |app, cx| app.on_store_events(vec![
        crate::store::StoreEvent::Usage { sessions: Vec::new(), full: false, codex: Some(CodexUsageUpdate { sessions: vec![known], full: false }), agy: None }
    ], window, cx)));
    let confirmed_zero = h.app.read_with(cx, |app, _| AppRoot::ledger_drawer_tokens(app.ledger_drawer_totals(&id)));
    assert!(missing.contains("Cache read —") && confirmed_zero.contains("Cache read 0"), "{missing} / {confirmed_zero}");
    click_on(cx, &h, crate::usage_drawer::DRAWER_TITLE_SELECTOR);
    assert_eq!(view(cx, &h), MainView::Usage);
    assert_eq!(notices(cx, &h).last().map(String::as_str), Some(crate::drilldown::GONE_NOTICE));
    click_on(cx, &h, crate::usage_view::SESSIONS_JUMP_SELECTOR);
    assert_eq!(view(cx, &h), MainView::Sessions);
    assert!(h.app.read_with(cx, listed).is_empty());
    assert!(notices(cx, &h).last().unwrap().contains("1 个"));
}

/// A state database that cannot be read: the status bar says Codex's records are not all read,
/// until a scan reads them again.
#[gpui_kit::test]
fn the_status_bar_says_while_codex_records_cannot_all_be_read(cx: &mut TestAppContext) {
    let h = launch_codex_with(cx, |dir| std::fs::write(dir.join("codex/state_5.sqlite"), b"not a database").unwrap());
    let notice = h.app.read_with(cx, |app, _| app.codex_notice.clone());
    assert!(notice.as_ref().is_some_and(|n| n.contains("rollout files only")), "{notice:?}");

    copy_codex(h._dir.path());
    h.app.update(cx, |app, _| app.store.request(crate::store::StoreRequest::Scan { quiet: false }));
    wait_until(cx, &h, "a scan that reads the state database", |app, _| app.codex_notice.is_none() && !app.scan_in_flight);
}

/// With Claude's data only (no Codex home), the app is what it was, plus the Source filter:
/// no Codex row, mark or kind, no notice; the Kind button reads All over Claude's four kinds.
#[gpui_kit::test]
fn with_claude_data_only_the_app_only_gains_the_source_filter(cx: &mut TestAppContext) {
    use crate::model::{Kind, Source, offered_kinds};
    let h = launch(cx);
    h.app.read_with(cx, |app, cx| {
        let delegate = app.table.read(cx).delegate();
        assert!(delegate.rows.iter().all(|r| !r.is_codex() && !r.archived && r.codex_meta.is_empty()));
        assert_eq!(app.source_counts[2], 0);
        assert_eq!(app.source_counts[0], app.source_counts[1]);
        let filter = app.current_filter(cx);
        assert_eq!(filter.source, Source::All);
        assert_eq!(offered_kinds(&filter.kinds, &app.kind_counts), Kind::CLAUDE);
        assert_eq!(filter.kinds.label(&Kind::CLAUDE), "All");
        assert_eq!(app.codex_notice, None);
    });
    // the one new control
    let mut window = gpui_kit::VisualTestContext::from_window(h.window, cx);
    window.simulate_resize(gpui_kit::size(gpui_kit::px(1440.), gpui_kit::px(900.)));
    window.run_until_parked();
    assert!(window.debug_bounds("toolbar-source").is_some());
}

// ---- Codex P1 rework r1 (cdx-p1-app-r1) ----------------------------------------------------

/// Codex threads only: delta's three.
const DELTA_PATH: &str = "/Users/me/Code/delta";
const DELTA: &str = "-Users-me-Code-delta";
/// A second path whose directory name is alpha's (`/` and `.` both encode to `-`): one delta
/// thread moved there by `copy_codex_with_a_second_alpha`.
const ALPHA_DOT_PATH: &str = "/Users/me/Code.alpha";

fn copy_codex_with_a_second_alpha(dir: &std::path::Path) {
    copy_codex(dir);
    let conn = rusqlite::Connection::open(dir.join("codex/state_5.sqlite")).unwrap();
    conn.execute("UPDATE threads SET cwd = ?1 WHERE id = ?2", [ALPHA_DOT_PATH.to_string(), cid(0xa)]).unwrap();
}

/// The app restarted on a saved state that may list nothing (a pick no row answers to): waits
/// for the start-up scan and the Codex rows, listed or not.
fn restart_codex(cx: &mut TestAppContext, state: &crate::settings::ViewState) -> Harness {
    let h = start(
        cx,
        |dir| {
            copy_codex_with_a_second_alpha(dir);
            state.save(&dir.join("state.json")).unwrap();
        },
        |dir| dir.join("index.sqlite"),
    );
    wait_until(cx, &h, "the start-up scan", |app, cx| {
        matches!(app.index_status, IndexStatus::Idle(_)) && app.table.read(cx).delegate().rows.iter().any(|r| r.is_codex())
    });
    h
}

/// The listed rows by project path: (project key, is a Codex thread).
fn listed_projects(app: &AppRoot, cx: &App) -> Vec<(String, bool)> {
    let delegate = app.table.read(cx).delegate();
    (0..delegate.ix.len()).map(|i| (delegate.row(i).project_key.to_string(), delegate.row(i).is_codex())).collect()
}

/// A1 (S1), two launches: the first hides alpha (Claude and Codex) and delta (Codex only) from
/// the dropdown and writes `state.json` by directory name, as 1.0 reads it; the second reads it
/// and hides the Codex threads of both as it hides Claude's, under Source = Codex too, along with
/// the second path the name alpha is saved by covers. The dropdown lists them as hidden.
#[gpui_kit::test]
fn hidden_projects_hide_their_codex_threads_after_a_restart(cx: &mut TestAppContext) {
    use crate::model::Source;
    let first = launch_codex_with(cx, copy_codex_with_a_second_alpha);
    shows_empty(cx, &first);
    first.app.update(cx, |app, cx| {
        app.hide_project(ALPHA_PATH.into(), cx);
        app.hide_project(DELTA_PATH.into(), cx);
    });
    cx.run_until_parked();
    let state = saved_state(&first);
    assert_eq!(state.hidden_projects, [ALPHA, DELTA], "by directory name");

    let second = restart_codex(cx, &state);
    for source in [Source::All, Source::Codex] {
        set_source(cx, &second, source);
        let shown = second.app.read_with(cx, listed_projects);
        assert!(!shown.is_empty(), "{source:?}");
        let leaked: Vec<_> = shown.iter().filter(|(p, _)| [ALPHA_PATH, DELTA_PATH, ALPHA_DOT_PATH].contains(&p.as_str())).collect();
        assert!(leaked.is_empty(), "{source:?}: {leaked:?}");
    }
    second.app.read_with(cx, |app, _| {
        let hidden: Vec<&str> = app.hidden_projects.iter().map(|e| e.key.as_ref()).collect();
        for path in [ALPHA_PATH, DELTA_PATH, ALPHA_DOT_PATH] {
            assert!(hidden.contains(&path), "{path} in {hidden:?}");
        }
    });
}

/// The state file cdx-p1-verify started the app on (F1, `cdx-p1-verify/ui-state-hidden.json`),
/// as 1.0 writes it: `kinds` without Codex's four, `hidden_projects` one directory name, given
/// here as `{HIDDEN}`.
const STATE_1_0: &str = r#"{
  "mode": "FirstPrompt", "sort": null, "project_key": null, "range": "Any", "custom_range": null,
  "show_empty": false,
  "kinds": { "cli": true, "sdk": true, "bg": false, "history": false },
  "model": null, "compare_model": "claude-fable-5-2", "favorites_only": false,
  "hidden_projects": [{HIDDEN}],
  "hidden_columns": [], "detail_visible": true, "selected_id": null,
  "search": { "mode": "Text", "case_sensitive": false, "scope": { "user": true, "assistant": true, "tools": false }, "labels": [] },
  "resident_notice_shown": true, "view": "Sessions", "usage_range": "Today", "usage_custom_range": null, "usage_metric": "Cost",
  "source": "All"
}"#;

/// A1 as cdx-p1-verify met it on real data (F1): the app started on a state file written as
/// 1.0 writes it, hiding a project by its directory name, where that project's path holds both
/// Claude sessions and Codex threads (alpha). Its Codex threads go with its Claude sessions,
/// under Source = Codex too, where the count drops by them. Against the same file hiding
/// nothing, so the hidden rows are there to hide.
#[gpui_kit::test]
fn a_1_0_state_hiding_a_project_by_directory_name_hides_its_codex_threads(cx: &mut TestAppContext) {
    use crate::model::Source;
    let launch = |cx: &mut TestAppContext, hidden: &str| {
        let state = STATE_1_0.replace("{HIDDEN}", hidden);
        launch_codex_with(cx, move |dir| std::fs::write(dir.join("state.json"), state).unwrap())
    };
    let alpha = |shown: &[(String, bool)], codex: bool| shown.iter().filter(|(p, c)| p == ALPHA_PATH && *c == codex).count();

    let open = launch(cx, "");
    let all = open.app.read_with(cx, listed_projects);
    let (claude_alpha, codex_alpha) = (alpha(&all, false), alpha(&all, true));
    assert!(claude_alpha > 0 && codex_alpha > 0, "alpha lists both sources: {all:?}");
    set_source(cx, &open, Source::Codex);
    let codex_all = open.app.read_with(cx, listed_projects).len();

    let hidden = launch(cx, &format!("\"{ALPHA}\""));
    let shown = hidden.app.read_with(cx, listed_projects);
    assert_eq!((alpha(&shown, false), alpha(&shown, true)), (0, 0), "{shown:?}");
    assert_eq!(shown.len(), all.len() - claude_alpha - codex_alpha);
    set_source(cx, &hidden, Source::Codex);
    let codex_shown = hidden.app.read_with(cx, listed_projects);
    assert_eq!(codex_shown.len(), codex_all - codex_alpha, "Source = Codex: {codex_shown:?}");
}

/// A7: Claude's directory of alpha under a name alpha's path does not encode to, as Claude
/// keeps a long path (truncated, a hash added).
const ALPHA_ALIAS: &str = "-Users-me-Code-alph-1a2b3c";

/// The app on the Codex fixture with alpha's Claude directory renamed to `ALPHA_ALIAS`, started
/// on `state` (a state file's text); waits for the start-up scan, rows listed or not.
fn launch_alpha_renamed(cx: &mut TestAppContext, state: String) -> Harness {
    let h = start_on(
        cx,
        |dir| {
            copy_codex(dir);
            std::fs::write(dir.join("state.json"), state).unwrap();
        },
        |claude| std::fs::rename(claude.join("projects").join(ALPHA), claude.join("projects").join(ALPHA_ALIAS)).unwrap(),
        |dir| dir.join("index.sqlite"),
    );
    wait_until(cx, &h, "the start-up scan", |app, cx| {
        matches!(app.index_status, IndexStatus::Idle(_)) && app.table.read(cx).delegate().rows.iter().any(|r| r.is_codex())
    });
    h
}

/// A7 (A1 where the name is not the path encoded): a 1.0 state file hides, or picks, alpha by
/// Claude's directory name of it, which alpha's Codex threads (named by their path encoded) do
/// not carry. They go with alpha's Claude sessions all the same, under Source = Codex too, and
/// the dropdown lists alpha as hidden; picked, alpha lists both sources. Against the same tree
/// with nothing hidden.
#[gpui_kit::test]
fn a_1_0_state_naming_a_project_by_a_claude_directory_its_path_does_not_encode_to_covers_its_codex_threads(cx: &mut TestAppContext) {
    use crate::model::Source;
    let alpha = |shown: &[(String, bool)], codex: bool| shown.iter().filter(|(p, c)| p == ALPHA_PATH && *c == codex).count();
    let open = launch_alpha_renamed(cx, STATE_1_0.replace("{HIDDEN}", ""));
    let all = open.app.read_with(cx, listed_projects);
    let (claude_alpha, codex_alpha) = (alpha(&all, false), alpha(&all, true));
    assert!(claude_alpha > 0 && codex_alpha > 0, "alpha lists both sources: {all:?}");
    open.app.read_with(cx, |app, cx| {
        let rows = &app.table.read(cx).delegate().rows;
        let of_alpha = |codex: bool| rows.iter().filter(move |r| r.is_codex() == codex && r.project_key.as_ref() == ALPHA_PATH);
        assert!(of_alpha(false).any(|r| r.dir_name.as_deref() == Some(ALPHA_ALIAS)), "Claude's rows carry the other name");
        assert!(of_alpha(true).all(|r| r.dir_name.as_deref() == Some(ALPHA)), "Codex's their path encoded");
    });
    set_source(cx, &open, Source::Codex);
    let codex_all = open.app.read_with(cx, listed_projects).len();

    let hidden = launch_alpha_renamed(cx, STATE_1_0.replace("{HIDDEN}", &format!("\"{ALPHA_ALIAS}\"")));
    let shown = hidden.app.read_with(cx, listed_projects);
    assert_eq!((alpha(&shown, false), alpha(&shown, true)), (0, 0), "{shown:?}");
    assert_eq!(shown.len(), all.len() - claude_alpha - codex_alpha);
    hidden.app.read_with(cx, |app, _| {
        assert!(app.hidden_projects.iter().any(|e| e.key.as_ref() == ALPHA_PATH && e.covers(ALPHA_ALIAS)), "listed as hidden");
        assert!(!app.projects.iter().any(|e| e.key.as_ref() == ALPHA_PATH), "and not among the listed");
    });
    set_source(cx, &hidden, Source::Codex);
    assert_eq!(hidden.app.read_with(cx, listed_projects).len(), codex_all - codex_alpha, "Source = Codex");

    let picked = launch_alpha_renamed(cx, STATE_1_0.replace("{HIDDEN}", "").replace("\"project_key\": null", &format!("\"project_key\": \"{ALPHA_ALIAS}\"")));
    let shown = picked.app.read_with(cx, listed_projects);
    assert_eq!((alpha(&shown, false), alpha(&shown, true), shown.len()), (claude_alpha, codex_alpha, claude_alpha + codex_alpha), "{shown:?}");
    picked.app.read_with(cx, |app, cx| {
        let entry = crate::model::entry_for(&app.projects, app.current_filter(cx).project.as_deref().unwrap());
        assert_eq!(entry.map(|e| e.key.as_ref()), Some(ALPHA_PATH), "the dropdown checks alpha");
    });
    set_source(cx, &picked, Source::Codex);
    assert_eq!(picked.app.read_with(cx, listed_projects).len(), codex_alpha, "Source = Codex");
}

/// The app on the fixture of Claude data only, alpha's path in two Claude directories: S2 moved
/// to `ALPHA_ALIAS`, its other sessions left in `ALPHA` (their `cwd` is alpha's path all the
/// same); started on `state` (a state file's text), after the start-up scan.
fn launch_alpha_split(cx: &mut TestAppContext, state: String) -> Harness {
    let h = start_on(
        cx,
        |dir| std::fs::write(dir.join("state.json"), state).unwrap(),
        |claude| {
            let (projects, file) = (claude.join("projects"), format!("{S2}.jsonl"));
            std::fs::create_dir_all(projects.join(ALPHA_ALIAS)).unwrap();
            std::fs::rename(projects.join(ALPHA).join(&file), projects.join(ALPHA_ALIAS).join(&file)).unwrap();
        },
        |dir| dir.join("index.sqlite"),
    );
    wait_until(cx, &h, "the start-up scan", |app, cx| {
        matches!(app.index_status, IndexStatus::Idle(_)) && app.table.read(cx).delegate().row_by_id(S2).is_some()
    });
    h
}

/// The listed sessions' ids, sorted.
fn listed_ids(app: &AppRoot, cx: &App) -> Vec<String> {
    let delegate = app.table.read(cx).delegate();
    let mut ids: Vec<String> = (0..delegate.ix.len()).map(|i| delegate.row(i).id.to_string()).collect();
    ids.sort();
    ids
}

/// A9: with Claude data only, a 1.0 state file naming one of the two Claude directories of a
/// path covers that directory's sessions alone, as 1.0, P0 and 89b95f8 do: hidden, the
/// sessions of the other directory stay listed and the saved selection (S1) with them; picked,
/// S2 is the only session listed. A7's names of a whole project are Codex's only. Against
/// the same tree with nothing hidden. Every kind is on in the file (S2 is an SDK session in
/// the background, S4 alpha's History row).
#[gpui_kit::test]
fn a_1_0_state_naming_one_of_two_claude_directories_of_a_path_covers_that_directory_alone(cx: &mut TestAppContext) {
    let state_1_0 = STATE_1_0.replace(r#""bg": false, "history": false"#, r#""bg": true, "history": true"#);
    assert_ne!(state_1_0, STATE_1_0, "every kind on");
    let open = launch_alpha_split(cx, state_1_0.replace("{HIDDEN}", ""));
    let all = open.app.read_with(cx, listed_ids);
    open.app.read_with(cx, |app, cx| {
        let rows = &app.table.read(cx).delegate().rows;
        assert!(rows.iter().all(|r| !r.is_codex()), "Claude data only");
        let s2 = app.table.read(cx).delegate().row_by_id(S2).unwrap();
        assert_eq!((s2.project_key.as_ref(), s2.dir_name.as_deref()), (ALPHA_PATH, Some(ALPHA_ALIAS)));
        let s1 = app.table.read(cx).delegate().row_by_id(S1).unwrap();
        assert_eq!((s1.project_key.as_ref(), s1.dir_name.as_deref()), (ALPHA_PATH, Some(ALPHA)), "one path, two directories");
    });
    assert!(all.contains(&S1.to_string()) && all.contains(&S2.to_string()), "{all:?}");

    let hidden_state = state_1_0.replace("{HIDDEN}", &format!("\"{ALPHA_ALIAS}\"")).replace("\"selected_id\": null", &format!("\"selected_id\": \"{S1}\""));
    let hidden = launch_alpha_split(cx, hidden_state);
    let without_s2: Vec<String> = all.iter().filter(|id| id.as_str() != S2).cloned().collect();
    assert_eq!(hidden.app.read_with(cx, listed_ids), without_s2, "hidden: only S2 goes");
    assert_eq!(selected_id(cx, &hidden).as_deref(), Some(S1), "the saved selection stays");

    let picked = launch_alpha_split(cx, state_1_0.replace("{HIDDEN}", "").replace("\"project_key\": null", &format!("\"project_key\": \"{ALPHA_ALIAS}\"")));
    assert_eq!(picked.app.read_with(cx, listed_ids), [S2], "picked: S2 alone");
}

/// A1 (S1), two launches: a project picked in the first (delta, Codex only; then alpha, both
/// sources) is saved by directory name; the second picks its Codex threads too, under Source =
/// Codex as under All, and the dropdown checks the project.
#[gpui_kit::test]
fn a_picked_project_keeps_its_codex_threads_after_a_restart(cx: &mut TestAppContext) {
    use crate::model::{Source, entry_for};
    for (path, name, sources) in [(DELTA_PATH, DELTA, vec![true]), (ALPHA_PATH, ALPHA, vec![false, true])] {
        let first = launch_codex_with(cx, copy_codex_with_a_second_alpha);
        shows_empty(cx, &first);
        first.app.update(cx, |app, cx| app.set_project(Some(path.into()), cx));
        cx.run_until_parked();
        let state = saved_state(&first);
        assert_eq!(state.project_key.as_deref(), Some(name));

        let second = restart_codex(cx, &state);
        let all = second.app.read_with(cx, listed_projects);
        let mut kinds: Vec<bool> = all.iter().map(|(_, codex)| *codex).collect();
        kinds.sort();
        kinds.dedup();
        assert_eq!(kinds, sources, "{name}: {all:?}");
        assert!(all.iter().all(|(p, _)| p == path || (name == ALPHA && p == ALPHA_DOT_PATH)), "{name}: {all:?}");
        set_source(cx, &second, Source::Codex);
        let codex = second.app.read_with(cx, listed_projects);
        assert_eq!(codex.len(), all.iter().filter(|(_, c)| *c).count(), "{name} under Codex");
        second.app.read_with(cx, |app, cx| {
            let picked = app.current_filter(cx).project.clone().unwrap();
            assert!(entry_for(&app.projects, &picked).is_some_and(|e| e.key.as_ref() == path || e.covers(&picked)), "{name}: checked in the dropdown");
        });
    }
}

/// A2: Codex records each thread's model; with no usage to rank models by, that is its main
/// model. The Model dropdown counts the Codex threads under it, picking it lists them (and only
/// them). The fixture has thread metadata alone, so Usage has no calls for that model.
#[gpui_kit::test]
fn the_model_filter_finds_codex_threads_by_the_model_codex_recorded(cx: &mut TestAppContext) {
    use crate::model::{MainView, Source};
    use crate::usage_view::Empty;
    let h = launch_codex(cx);
    shows_empty(cx, &h);
    let codex = h.app.read_with(cx, |app, cx| app.table.read(cx).delegate().rows.iter().filter(|r| r.is_codex() && r.models.as_ref() == "gpt-5.5").count());
    assert!(codex > 0);
    let count = h.app.read_with(cx, |app, _| app.models.iter().find(|m| m.model.as_ref() == "gpt-5.5").map(|m| m.count));
    assert_eq!(count, Some(codex), "the dropdown counts them");
    h.app.update(cx, |app, cx| app.set_model_filter(Some("gpt-5.5".into()), cx));
    cx.run_until_parked();
    let shown = h.app.read_with(cx, listed_sources);
    assert_eq!(shown.len(), codex);
    assert!(shown.iter().all(|(_, is_codex)| *is_codex));
    wait_until(cx, &h, "the ledger", usage_loaded);
    in_window(cx, &h, |window, cx| h.app.update(cx, |app, cx| app.set_view(MainView::Usage, window, cx)));
    cx.run_until_parked();
    assert_eq!(h.app.read_with(cx, |app, _| app.usage_view.snapshot.empty.clone()), Empty::NoCalls);
    set_source(cx, &h, Source::Codex);
    assert_eq!(h.app.read_with(cx, |app, _| app.usage_view.snapshot.empty.clone()), Empty::NoUsage);
}

// ---- Antigravity CLI (agy) P1 (agy-p1-app) ------------------------------------------------

/// The conversation ids of core's agy fixture (`gen_fixtures.py::aid`).
fn aid(n: u32) -> String {
    format!("a100{n:04x}-a999-4000-8000-{n:012x}")
}
/// In alpha (`/Users/me/Code/alpha`, not a folder here), its log and database there.
fn a_plain() -> String { aid(1) }
/// A subagent of `a_plain`.
fn a_sub() -> String { aid(4) }
/// No title, no prompt, no step: an empty conversation.
fn a_empty() -> String { aid(5) }
/// Its first prompt, no transcript log.
fn a_nolog() -> String { aid(6) }
/// Its log, no `conversations/<id>.db`.
fn a_noconv() -> String { aid(7) }
/// Working in `My Code/O'Brien`, a real folder here (`copy_agy`).
fn a_quoted() -> String { aid(8) }
/// No workspace recorded.
fn a_nocwd() -> String { aid(10) }
/// Gone from agy: only its prompts in `history.jsonl`.
fn a_gone() -> String { aid(0x20) }
fn agy_key(native: &str) -> String {
    format!("agy:{native}")
}

/// A copy of core's agy fixture at `root` (WAL on, as agy keeps it); `a_quoted` works in a real
/// folder `My Code/O'Brien` under `dir`, returned.
pub(crate) fn copy_agy_to(dir: &std::path::Path, root: &std::path::Path) -> std::path::PathBuf {
    copy_fixture(std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../core/tests/fixtures/agy")), root);
    let quoted = dir.join("My Code").join("O'Brien");
    std::fs::create_dir_all(&quoted).unwrap();
    let uri = format!("file://{}", quoted.to_string_lossy().replace(' ', "%20").replace('\'', "%27"));
    let conn = rusqlite::Connection::open(root.join("conversation_summaries.db")).unwrap();
    conn.execute("UPDATE conversation_summaries SET workspace_uris = ?1 WHERE conversation_id = ?2", [serde_json::json!([uri]).to_string(), a_quoted()]).unwrap();
    let _: String = conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0)).unwrap();
    quoted
}

/// The fixture at the harness's default agy root (`default_agy`), Codex's too.
fn copy_agy(dir: &std::path::Path) -> std::path::PathBuf {
    copy_codex(dir);
    copy_agy_to(dir, default_agy(dir).root())
}

/// The app on the fixture's Claude sessions, Codex threads and agy conversations, once all
/// three are listed (or, with a saved pick, read).
fn launch_agy_with(cx: &mut TestAppContext, prepare: impl FnOnce(&std::path::Path)) -> Harness {
    let h = start(
        cx,
        |dir| {
            copy_agy(dir);
            prepare(dir);
        },
        |dir| dir.join("index.sqlite"),
    );
    wait_until(cx, &h, "the agy conversations", |app, cx| {
        let rows = &app.table.read(cx).delegate().rows;
        matches!(app.index_status, IndexStatus::Idle(_)) && rows.iter().any(|r| r.is_agy()) && rows.iter().any(|r| r.is_codex())
    });
    h
}

fn launch_agy(cx: &mut TestAppContext) -> Harness {
    launch_agy_with(cx, |_| {})
}

/// The listed rows: (row key, its source).
fn listed_providers(app: &AppRoot, cx: &App) -> Vec<(String, agent_session_core::model::Provider)> {
    let delegate = app.table.read(cx).delegate();
    (0..delegate.ix.len()).map(|i| (delegate.row(i).id.to_string(), delegate.row(i).provider())).collect()
}

/// Source = Antigravity lists agy's conversations alone; the pick is saved in `state.json` and
/// comes back after a restart. The Source dropdown offers Antigravity, counted.
#[gpui_kit::test]
fn the_source_filter_shows_antigravity_alone_and_a_restart_keeps_the_pick(cx: &mut TestAppContext) {
    use crate::model::{Source, offered_sources};
    use agent_session_core::model::Provider;
    let h = launch_agy(cx);
    let all = h.app.read_with(cx, listed_providers);
    let count = |p: Provider| all.iter().filter(|(_, of)| *of == p).count();
    assert!(count(Provider::Claude) > 0 && count(Provider::Codex) > 0 && count(Provider::Agy) > 0, "{all:?}");
    let counts = h.app.read_with(cx, |app, _| app.source_counts);
    assert_eq!(counts, [all.len(), count(Provider::Claude), count(Provider::Codex), count(Provider::Agy)], "All, Claude, Codex, Antigravity");
    let offered: Vec<&str> = offered_sources(Source::All, &counts).into_iter().map(|(_, s)| s.label()).collect();
    assert_eq!(offered, ["All", "Claude", "Codex", "Antigravity"]);

    set_source(cx, &h, Source::Agy);
    let only = h.app.read_with(cx, listed_providers);
    assert_eq!(only.len(), count(Provider::Agy));
    assert!(only.iter().all(|(_, of)| *of == Provider::Agy), "{only:?}");
    let saved = std::fs::read_to_string(h._dir.path().join("state.json")).unwrap();
    assert!(saved.contains(r#""source": "Agy""#), "{saved}");

    let state = saved_state(&h);
    let again = launch_agy_with(cx, |dir| state.save(&dir.join("state.json")).unwrap());
    again.app.read_with(cx, |app, cx| {
        assert_eq!(app.current_filter(cx).source, Source::Agy);
        let shown = listed_providers(app, cx);
        assert_eq!(shown.len(), only.len());
        assert!(shown.iter().all(|(_, of)| *of == Provider::Agy), "{shown:?}");
    });
}

/// A state file written before Antigravity (1.0's, and one with a source this version does not
/// know) loads: all three sources listed, its other picks kept.
#[gpui_kit::test]
fn a_state_file_from_before_antigravity_loads_with_all_three_sources(cx: &mut TestAppContext) {
    use crate::model::Source;
    use agent_session_core::model::Provider;
    for state in [STATE_1_0.replace("{HIDDEN}", ""), STATE_1_0.replace("{HIDDEN}", "").replace(r#""source": "All""#, r#""source": "Gemini""#)] {
        let h = launch_agy_with(cx, move |dir| std::fs::write(dir.join("state.json"), state).unwrap());
        h.app.read_with(cx, |app, cx| {
            let filter = app.current_filter(cx);
            assert_eq!(filter.source, Source::All);
            assert!(filter.kinds.contains(crate::model::Kind::Cli) && !filter.kinds.contains(crate::model::Kind::Background), "the file's kinds");
            let shown = listed_providers(app, cx);
            for p in [Provider::Claude, Provider::Codex, Provider::Agy] {
                assert!(shown.iter().any(|(_, of)| *of == p), "{p:?} in {shown:?}");
            }
        });
    }
}

/// One project (alpha, by its path) lists its Claude sessions, Codex threads and agy
/// conversations; a conversation in another folder named alpha (`/Users/me/Work/alpha`) is not
/// in it. Kind stays apart from the source: an agy subagent is a Subagent, a conversation agy
/// deleted is History.
#[gpui_kit::test]
fn one_project_lists_all_three_sources_and_agy_rows_keep_their_own_kind(cx: &mut TestAppContext) {
    use crate::model::{Kind, Source, offered_kinds};
    use agent_session_core::model::Provider;
    let h = launch_agy(cx);
    h.app.update(cx, |app, cx| app.set_project(Some(ALPHA_PATH.into()), cx));
    cx.run_until_parked();
    let shown = h.app.read_with(cx, listed_providers);
    for p in [Provider::Claude, Provider::Codex, Provider::Agy] {
        assert!(shown.iter().any(|(_, of)| *of == p), "{p:?} in {shown:?}");
    }
    let ids: Vec<&str> = shown.iter().map(|(id, _)| id.as_str()).collect();
    assert!(ids.contains(&agy_key(&a_plain()).as_str()) && !ids.contains(&agy_key(&a_nolog()).as_str()), "{ids:?}");

    h.app.update(cx, |app, cx| app.set_project(None, cx));
    set_source(cx, &h, Source::Agy);
    h.app.read_with(cx, |app, cx| {
        let rows = &app.table.read(cx).delegate().rows;
        let kind = |native: &str| rows.iter().find(|r| r.id.as_ref() == agy_key(native)).map(|r| r.kind);
        assert_eq!((kind(&a_plain()), kind(&a_sub()), kind(&a_gone())), (Some(Kind::Cli), Some(Kind::Subagent), Some(Kind::History)));
        let offered = offered_kinds(&app.current_filter(cx).kinds, &app.kind_counts);
        assert!(offered.contains(&Kind::Subagent), "{offered:?}");
        assert_eq!(app.kind_counts[Kind::Sdk as usize], 0, "agy has no SDK sessions");
    });
}

/// The empty, favorites and time filters treat agy's rows as the others: an empty conversation
/// shows only with Show empty; one with only its first prompt (no log) is listed, that prompt
/// counted (C11; C4, a first prompt alone making a row not empty, is the model test
/// `an_agy_conversation_with_only_a_first_prompt_is_not_empty`); no agy row is a favorite; a
/// range before every conversation lists none.
#[gpui_kit::test]
fn the_empty_favorites_and_time_filters_hold_for_agy_rows(cx: &mut TestAppContext) {
    use crate::model::Source;
    let h = launch_agy(cx);
    set_source(cx, &h, Source::Agy);
    let ids = |cx: &mut TestAppContext| h.app.read_with(cx, |app, cx| listed(app, cx));
    let shown = ids(cx);
    assert!(!shown.contains(&agy_key(&a_empty())) && shown.contains(&agy_key(&a_nolog())), "{shown:?}");
    shows_empty(cx, &h);
    assert!(ids(cx).contains(&agy_key(&a_empty())));

    h.app.update(cx, |app, cx| app.toggle_favorites_only(cx));
    cx.run_until_parked();
    assert!(ids(cx).is_empty(), "no agy favorite");
    h.app.update(cx, |app, cx| app.toggle_favorites_only(cx));
    cx.run_until_parked();

    let mut filter = h.app.read_with(cx, |app, cx| app.current_filter(cx));
    filter.since_ms = Some(0);
    filter.until_ms = Some(1_000);
    h.app.update(cx, |app, cx| app.apply_filter(filter, cx));
    cx.run_until_parked();
    assert!(ids(cx).is_empty(), "{:?}", ids(cx));
}

/// A project hidden by directory name (as `state.json` saves alpha) hides its agy conversations
/// too, after a restart and under Source = Antigravity, as it hides the Claude and Codex ones.
#[gpui_kit::test]
fn a_hidden_project_hides_its_agy_conversations_after_a_restart(cx: &mut TestAppContext) {
    use crate::model::Source;
    let first = launch_agy(cx);
    first.app.update(cx, |app, cx| app.hide_project(ALPHA_PATH.into(), cx));
    cx.run_until_parked();
    let state = saved_state(&first);
    assert_eq!(state.hidden_projects, [ALPHA], "by directory name");

    let second = launch_agy_with(cx, |dir| state.save(&dir.join("state.json")).unwrap());
    for source in [Source::All, Source::Agy] {
        set_source(cx, &second, source);
        let shown = second.app.read_with(cx, listed_projects);
        assert!(!shown.is_empty(), "{source:?}");
        assert!(shown.iter().all(|(p, _)| p != ALPHA_PATH), "{source:?}: {shown:?}");
    }
    second.app.read_with(cx, |app, cx| {
        assert!(app.hidden_projects.iter().any(|e| e.key.as_ref() == ALPHA_PATH));
        let agy_alpha = app.table.read(cx).delegate().rows.iter().filter(|r| r.is_agy() && r.project_key.as_ref() == ALPHA_PATH).count();
        assert!(agy_alpha > 0, "there were agy rows to hide");
    });
}

/// What each agy conversation allows, in Antigravity's words, the same in the header, the
/// context menu and the Usage drawer: resumable at agy's default root; no conversation database;
/// gone from agy; no workspace; no log. One with its log exports it and can be a favorite; one
/// without a log cannot, and says why.
#[gpui_kit::test]
fn each_agy_conversation_offers_what_its_facts_allow(cx: &mut TestAppContext) {
    use crate::actions::{AGY_NO_CWD, NO_FOLDER};
    use agent_session_core::model::{Provider, ResumeBlocker, Unreadable};
    let h = launch_agy(cx);
    shows_empty(cx, &h);
    let actions = |cx: &mut TestAppContext, native: &str| {
        select(cx, &h, &agy_key(native));
        h.app.read_with(cx, |app, _| app.detail.actions.clone())
    };
    let no = |text: String| Err::<(), gpui_kit::SharedString>(text.into());
    let agy = Provider::Agy;

    let plain = actions(cx, &a_plain());
    assert_eq!(plain.resume.as_deref(), Some(format!("agy --resume {}", a_plain()).as_str()), "no cd: alpha is not a folder here");
    assert_eq!((plain.copy_resume.clone(), plain.copy_id.clone(), plain.reveal.clone()), (Ok(()), Ok(()), Ok(())));
    assert_eq!(plain.open_folder, no(NO_FOLDER.into()));
    assert_eq!(plain.export, Ok(()), "its log is there");
    assert_eq!(plain.favorite, Ok(()), "saved from its log");

    let noconv = actions(cx, &a_noconv());
    assert_eq!(noconv.copy_resume, no(ResumeBlocker::NoRecord.reason_for(agy)));
    assert_eq!(noconv.reveal, Ok(()), "its log is there");
    let gone = actions(cx, &a_gone());
    assert_eq!((gone.copy_resume, gone.reveal), (no(ResumeBlocker::Deleted.reason_for(agy)), no(Unreadable::Deleted.reason_for(agy))));
    assert_eq!(gone.copy_id, Ok(()));
    let nocwd = actions(cx, &a_nocwd());
    assert_eq!(nocwd.open_folder, no(AGY_NO_CWD.into()));
    assert_eq!(nocwd.resume.as_deref(), Some(format!("agy --resume {}", a_nocwd()).as_str()));
    let nolog = actions(cx, &a_nolog());
    assert_eq!((nolog.reveal, nolog.export), (no(Unreadable::NoTranscript.reason_for(agy)), no(Unreadable::NoTranscript.reason_for(agy))));
    assert_eq!(nolog.favorite, no(Unreadable::NoTranscript.reason_for(agy)), "nothing to save it from");

    let ids: Vec<String> = h.app.read_with(cx, listed_providers).into_iter().filter(|(_, p)| *p == agy).map(|(id, _)| id).collect();
    for id in &ids {
        select(cx, &h, id);
        let (header, menu) = h.app.read_with(cx, |app, cx| {
            let delegate = app.table.read(cx).delegate();
            (app.detail.actions.clone(), delegate.menu_actions(delegate.position_of(id).unwrap()))
        });
        assert_eq!(header, menu, "{id}");
        open_in_drawer(cx, &h, id);
        assert_eq!(h.app.read_with(cx, |app, _| app.usage_drawer.detail.actions.clone()), header, "{id} in the drawer");
    }
}

/// agy keeps its conversations under one root and `agy --resume` has no way to name another:
/// at any other root, no conversation can be resumed, and each says so.
#[gpui_kit::test]
fn agy_conversations_outside_the_default_root_cannot_be_resumed(cx: &mut TestAppContext) {
    use agent_session_core::model::{Provider, ResumeBlocker};
    let h = start_at(
        cx,
        |dir| {
            copy_agy_to(dir, &dir.join("agy"));
        },
        |_| {},
        |dir| dir.join("index.sqlite"),
        |dir| agent_session_core::agy::AgyDir::new(dir.join("agy")).with_home(&dir.join("home")),
    );
    wait_until(cx, &h, "the agy conversations", |app, cx| matches!(app.index_status, IndexStatus::Idle(_)) && app.table.read(cx).delegate().rows.iter().any(|r| r.is_agy()));
    for native in [a_plain(), a_quoted()] {
        select(cx, &h, &agy_key(&native));
        let a = h.app.read_with(cx, |app, _| app.detail.actions.clone());
        assert_eq!(a.copy_resume, Err(ResumeBlocker::NotDefaultRoot.reason_for(Provider::Agy).into()), "{native}");
        assert_eq!((a.copy_id, a.reveal), (Ok(()), Ok(())));
    }
    press(cx, &h, "cmd-shift-c");
    assert_eq!(clipboard(cx), None, "nothing copied");
    assert_eq!(notices(cx, &h).last().cloned(), Some(ResumeBlocker::NotDefaultRoot.reason_for(Provider::Agy)));
}

/// `⌘C` copies an agy conversation's own id (no `agy:`), `⇧⌘C` its resume command in its
/// workspace, quoted; on one that cannot be resumed `⇧⌘C` copies nothing and says why. Finder
/// shows its transcript log, never agy's shared conversation database; the project folder is its
/// workspace. `⌘D` keeps it as a favorite, and takes it out again at once while agy has its log.
#[gpui_kit::test]
fn command_c_shift_command_c_finder_and_command_d_on_an_agy_conversation(cx: &mut TestAppContext) {
    use agent_session_core::model::{Provider, ResumeBlocker};
    let h = launch_agy(cx);
    let dir = h._dir.path().to_path_buf();
    let root = default_agy(&dir).root().to_path_buf();
    let quoted = dir.join("My Code").join("O'Brien");
    let quote = |p: &std::path::Path| format!("'{}'", p.display().to_string().replace('\'', r"'\''"));

    select(cx, &h, &agy_key(&a_quoted()));
    assert_eq!(focus(cx, &h), (false, true));
    press(cx, &h, "cmd-c");
    assert_eq!(clipboard(cx), Some(a_quoted()), "the conversation's own id");
    press(cx, &h, "cmd-shift-c");
    let command = format!("cd {} && agy --resume {}", quote(&quoted), a_quoted());
    assert_eq!(clipboard(cx), Some(command.clone()));
    assert!(command.contains(r"/My Code/O'\''Brien'"), "{command}");

    let app = h.app.clone();
    in_window(cx, &h, |window, cx| app.update(cx, |app, cx| app.reveal_transcript(None, window, cx)));
    let (path, reveal) = h.app.read_with(cx, |app, _| app.handed_to_finder.last().cloned().unwrap());
    assert!(reveal, "shown in Finder, not opened");
    assert_eq!(path, root.join("brain").join(a_quoted()).join(".system_generated/logs/transcript_full.jsonl"));
    in_window(cx, &h, |window, cx| app.update(cx, |app, cx| app.open_project_folder(None, window, cx)));
    assert_eq!(h.app.read_with(cx, |app, _| app.handed_to_finder.last().cloned()), Some((quoted, false)), "its workspace");

    press(cx, &h, "cmd-d");
    wait_until(cx, &h, "the agy favorite", |app, _| app.selected.as_ref().is_some_and(|r| r.favorite));
    let package = h.app.read_with(cx, |app, _| app.detail.actions.reveal_path.clone().unwrap());
    assert_eq!(package, dir.join("favorites/agy").join(a_quoted()).canonicalize().unwrap(), "Finder shows the favorite's package");
    press(cx, &h, "cmd-d");
    wait_until(cx, &h, "out of the favorites", |app, _| app.selected.as_ref().is_some_and(|r| !r.favorite));
    assert!(!cx.has_pending_prompt(), "agy still has its log: no confirmation");
    assert!(!package.exists());
    assert_eq!(std::fs::read_dir(dir.join("trash")).unwrap().count(), 1);

    select(cx, &h, &agy_key(&a_noconv()));
    press(cx, &h, "cmd-shift-c");
    assert_eq!(clipboard(cx), Some(command), "nothing copied");
    assert_eq!(notices(cx, &h).last().cloned(), Some(ResumeBlocker::NoRecord.reason_for(Provider::Agy)));
    press(cx, &h, "cmd-c");
    assert_eq!(clipboard(cx), Some(a_noconv()));
    // the transcript log as it is now: none here, none to show
    for name in ["transcript_full.jsonl", "transcript.jsonl"] {
        let _ = std::fs::remove_file(root.join("brain").join(a_noconv()).join(".system_generated/logs").join(name));
    }
    select(cx, &h, &agy_key(&a_plain()));
    select(cx, &h, &agy_key(&a_noconv()));
    let reveal = h.app.read_with(cx, |app, _| app.detail.actions.reveal.clone());
    assert!(reveal.is_err(), "{reveal:?}");
    let finder = h.app.read_with(cx, |app, _| app.handed_to_finder.clone());
    assert!(finder.iter().all(|(p, _)| p.file_name().is_none_or(|n| n != "conversation_summaries.db")), "{finder:?}");
}

/// agy's database cannot be read: the rows come from the transcript logs, and the status bar
/// says Antigravity's records are not fully read, until a scan reads the database again.
#[gpui_kit::test]
fn the_status_bar_says_while_agy_records_cannot_all_be_read(cx: &mut TestAppContext) {
    let h = start(
        cx,
        |dir| {
            copy_agy(dir);
            std::fs::write(default_agy(dir).summary_db(), b"not a database").unwrap();
        },
        |dir| dir.join("index.sqlite"),
    );
    wait_until(cx, &h, "the agy rows from the logs", |app, cx| matches!(app.index_status, IndexStatus::Idle(_)) && app.table.read(cx).delegate().rows.iter().any(|r| r.is_agy()));
    let notice = h.app.read_with(cx, |app, _| app.agy_notice.clone());
    assert!(notice.as_ref().is_some_and(|n| n.starts_with("Antigravity records not fully read") && n.contains("transcript logs only")), "{notice:?}");
    assert_eq!(h.app.read_with(cx, |app, _| app.codex_notice.clone()), None, "Codex is read");

    let dir = h._dir.path().to_path_buf();
    copy_agy_to(&dir, default_agy(&dir).root());
    h.app.update(cx, |app, _| app.store.request(crate::store::StoreRequest::Scan { quiet: false }));
    wait_until(cx, &h, "a scan that reads agy's database", |app, _| app.agy_notice.is_none() && !app.scan_in_flight);
}

/// Decision 40: an agy root that holds none of agy's records (here only an empty `brain/`, as
/// agy can leave behind) is no agy root: no notice and no Antigravity row, as on a Mac without
/// agy.
#[gpui_kit::test]
fn an_agy_root_without_any_records_says_nothing(cx: &mut TestAppContext) {
    let h = start(cx, |dir| std::fs::create_dir_all(default_agy(dir).brain_dir()).unwrap(), |dir| dir.join("index.sqlite"));
    wait_until(cx, &h, "the start-up scan", |app, cx| matches!(app.index_status, IndexStatus::Idle(_)) && !app.scan_in_flight && shown_rows(app, cx) > 0);
    h.app.read_with(cx, |app, cx| {
        assert_eq!(app.agy_notice, None);
        assert!(app.table.read(cx).delegate().rows.iter().all(|r| !r.is_agy()));
        assert_eq!(app.source_counts[3], 0);
    });
}

/// The status bar and `asm index` give the same reason for agy's records not read in full:
/// core's `AgyState::unread_reason` (a lock on agy's database or on the agy ledger is one case).
#[test]
fn the_agy_notice_gives_core_s_reason() {
    use agent_session_core::index::{AgyScanReport, AgyState, ScanReport};
    let notice = |state: AgyState| crate::agy_notice(&ScanReport { agy: Some(AgyScanReport { state, ..Default::default() }), ..Default::default() });
    assert_eq!(notice(AgyState::Locked).as_deref(), Some("Antigravity records not fully read (its database or the agy ledger is locked)"));
    assert_eq!(notice(AgyState::Degraded("no summary database".into())).as_deref(),
        Some("Antigravity records not fully read (read from transcript logs only: no summary database)"));
    assert_eq!(notice(AgyState::Unreachable("denied".into())).as_deref(), Some("Antigravity records not fully read (its folder cannot be read: denied)"));
    assert_eq!((notice(AgyState::Read), notice(AgyState::NoRoot)), (None, None));
    for state in [AgyState::Locked, AgyState::Degraded("x".into()), AgyState::Unreachable("y".into())] {
        assert_eq!(notice(state.clone()).map(|n| n.to_string()), state.unread_reason().map(|why| format!("Antigravity records not fully read ({why})")));
    }
}

/// S4 in the app: an automatic scan in which only agy changed (it deleted a conversation, started
/// one, and the prompts of a history-only one left `history.jsonl`), nothing of Claude's or
/// Codex's, still reloads the table: the deleted one turns into History, the new one is listed,
/// and the one with nothing left leaves (only the reload takes a row away). The selected session
/// stays selected, on its new row; the table stays where the user scrolled to; the status bar
/// reports the scan instead of keeping the last one's summary.
#[gpui_kit::test]
fn an_automatic_scan_in_which_only_agy_changed_reloads_the_table_and_keeps_the_selection(cx: &mut TestAppContext) {
    use crate::model::Kind;
    let h = launch_agy(cx);
    let (deleted, gone, started) = (agy_key(&a_quoted()), agy_key(&a_gone()), aid(0x30));
    // a few rows tall: the table scrolls
    cx.simulate_window_resize(h.window, gpui_kit::size(gpui_kit::px(1000.), gpui_kit::px(260.)));
    let (selected, last) = h.app.update(cx, |app, cx| {
        app.select_row(0, cx);
        (app.selected.as_ref().unwrap().id.clone(), app.table.read(cx).delegate().ix.len() - 1)
    });
    assert!(selected.as_ref() != deleted && selected.as_ref() != gone, "{selected}");
    h.app.read_with(cx, |app, cx| {
        let rows = app.table.read(cx).delegate();
        assert_eq!(rows.row_by_id(&deleted).map(|r| r.kind), Some(Kind::Cli));
        assert_eq!(rows.row_by_id(&gone).map(|r| r.kind), Some(Kind::History));
    });
    h.app.update(cx, |app, cx| app.table.update(cx, |table, cx| table.scroll_to_row(last, cx)));
    cx.run_until_parked();
    let offset = |cx: &mut TestAppContext| h.app.read_with(cx, |app, cx| app.table.read(cx).vertical_scroll_handle.0.borrow().base_handle.offset());
    let scrolled = offset(cx);
    assert!(scrolled.y < gpui_kit::px(0.), "the table scrolled down, away from the selected first row: {scrolled:?}");

    let root = default_agy(h._dir.path()).root().to_path_buf();
    let conn = rusqlite::Connection::open(root.join("conversation_summaries.db")).unwrap();
    conn.execute("DELETE FROM conversation_summaries WHERE conversation_id = ?1", [a_quoted()]).unwrap();
    let now = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S%.6f+00:00").to_string();
    conn.execute(
        "INSERT INTO conversation_summaries (conversation_id, title, preview, step_count, last_modified_time, workspace_uris, status, last_user_input_time)
         VALUES (?1, 'Started meanwhile', 'A new prompt', 1, ?2, ?3, 'CASCADE_RUN_STATUS_IDLE', ?2)",
        [started.as_str(), &now, &format!(r#"["file://{ALPHA_PATH}"]"#)],
    )
    .unwrap();
    drop(conn);
    let _ = std::fs::remove_file(root.join("conversations").join(format!("{}.db", a_quoted())));
    let _ = std::fs::remove_dir_all(root.join("brain").join(a_quoted()));
    let _ = std::fs::remove_file(root.join("annotations").join(format!("{}.pbtxt", a_quoted())));
    let history = root.join("history.jsonl");
    let kept: String = std::fs::read_to_string(&history).unwrap().lines().filter(|l| !l.contains(&a_gone())).map(|l| format!("{l}\n")).collect();
    std::fs::write(&history, kept).unwrap();

    h.app.update(cx, |app, _| app.index_status = IndexStatus::Idle("previous summary".into()));
    cx.executor().advance_clock(crate::AUTO_SCAN_MIN_GAP);
    let scans = h.app.update(cx, |app, cx| {
        assert!(app.auto_scan("test", cx));
        app.scans_done
    });
    wait_until(cx, &h, "the automatic scan", |app, _| app.scans_done > scans);
    wait_until(cx, &h, "the reload taking the history-only row away", |app, cx| app.table.read(cx).delegate().row_by_id(&gone).is_none());
    cx.run_until_parked();
    h.app.read_with(cx, |app, cx| {
        let table = app.table.read(cx);
        let rows = table.delegate();
        assert_eq!(rows.row_by_id(&deleted).map(|r| r.kind), Some(Kind::History), "agy deleted it: kept as History");
        assert!(rows.row_by_id(&agy_key(&started)).is_some(), "the conversation agy started meanwhile");
        assert_eq!(app.selected.as_ref().unwrap().id, selected, "the same session stays selected");
        assert_eq!(table.selected_row(), rows.position_of(&selected), "on its new row");
        assert!(matches!(&app.index_status, IndexStatus::Idle(s) if s.starts_with("indexed ")), "the status bar reports the scan: {:?}", app.index_status);
    });
    assert_eq!(offset(cx), scrolled, "the table stays where the user scrolled to");
}

/// An agy conversation without a call ASM read (`agy_conv`'s plain one has no usage in its
/// log; P1 said all were unread) has an unknown cost, as its row shows (`—`): agy rows alone
/// total `—`, not `$0.00`; with Claude sessions the total is marked incomplete. Codex's rule.
#[gpui_kit::test]
fn the_status_bar_total_of_shown_agy_conversations_is_not_known(cx: &mut TestAppContext) {
    use agent_session_core::format::fmt_usd;
    let h = launch_agy(cx);
    let (claude, agy) = h.app.read_with(cx, |app, cx| {
        let rows = &app.table.read(cx).delegate().rows;
        let claude = rows.iter().filter(|r| r.is_claude()).max_by(|a, b| a.cost.unwrap_or_default().total_cmp(&b.cost.unwrap_or_default())).unwrap().clone();
        (claude, rows.iter().find(|r| r.id.as_ref() == agy_key(&a_plain())).unwrap().clone())
    });
    let paid = claude.cost.unwrap();
    assert!(paid >= 0.01 && claude.unpriced.is_empty(), "a Claude session with a known cost: {paid}");
    let mut status = |rows| {
        h.app.update(cx, |app, cx| app.table.update(cx, |table, _| table.delegate_mut().set_rows(rows)));
        h.app.read_with(cx, |app, cx| app.status_counts(cx))
    };
    let actual = [status(vec![claude.clone()]), status(vec![agy.clone()]), status(vec![claude, agy])];
    assert_eq!(actual, [
        format!("1 / 1 sessions · {}", fmt_usd(paid)),
        "1 / 1 sessions · —".to_string(),
        format!("2 / 2 sessions · {}*", fmt_usd(paid)),
    ]);
}

/// Without an agy root (as on a Mac with Claude and Codex only), nothing of Antigravity shows:
/// no row, no Source entry, no notice.
#[gpui_kit::test]
fn without_agy_the_source_filter_offers_claude_and_codex_only(cx: &mut TestAppContext) {
    use crate::model::offered_sources;
    let h = launch_codex(cx);
    h.app.read_with(cx, |app, cx| {
        assert!(app.table.read(cx).delegate().rows.iter().all(|r| !r.is_agy() && r.agy_meta.is_empty()));
        assert_eq!(app.source_counts[3], 0);
        let offered: Vec<&str> = offered_sources(app.current_filter(cx).source, &app.source_counts).into_iter().map(|(_, s)| s.label()).collect();
        assert_eq!(offered, ["All", "Claude", "Codex"]);
        assert_eq!(app.agy_notice, None);
    });
}

/// The agy tour clicks the Labels trigger where the toolbar recorded it; the record is the
/// trigger's own box, and a click there opens the menu (focus leaves the table for it).
#[gpui_kit::test]
fn the_labels_trigger_s_recorded_bounds_are_where_a_click_opens_its_menu(cx: &mut TestAppContext) {
    let h = launch(cx);
    h.app.update(cx, |app, cx| {
        app.search_opts.mode = crate::search::SearchMode::Regex;
        app.labels_bounds = Some(std::rc::Rc::new(std::cell::Cell::new(None)));
        cx.notify();
    });
    let mut window = gpui_kit::VisualTestContext::from_window(h.window, cx);
    window.simulate_resize(gpui_kit::size(gpui_kit::px(1440.), gpui_kit::px(900.)));
    window.run_until_parked();
    let drawn = window.debug_bounds("toolbar-labels").expect("the Labels trigger");
    let recorded = h.app.read_with(cx, |app, _| app.labels_bounds.as_ref().unwrap().get()).expect("recorded");
    assert_eq!(recorded, drawn);
    assert_eq!(focus(cx, &h), (false, true));
    in_window(cx, &h, |window, cx| crate::agy_tour::click(window, recorded.center(), gpui_kit::MouseButton::Left, cx));
    cx.run_until_parked();
    assert_eq!(focus(cx, &h), (false, false), "the menu took focus");
}

/// `ASM_AGY_AUTOPLAY=read` and any other value are one variable for two tours (launch.rs), and
/// each starts its own script: the reading tour records where the Labels trigger is drawn, the
/// menu tour where the rows are, before either script runs. The scripts are dropped unstarted.
#[gpui_kit::test]
fn each_agy_tour_starts_its_own_script(cx: &mut TestAppContext) {
    let h = launch(cx);
    let app = h.app.clone();
    let recorded = |cx: &mut TestAppContext| h.app.read_with(cx, |app, cx| (app.labels_bounds.is_some(), app.table.read(cx).delegate().row_bounds.is_some()));
    assert_eq!(recorded(cx), (false, false), "no tour without the variable");
    in_window(cx, &h, |window, cx| drop(app.update(cx, |app, cx| app.start_tour(crate::launch::Tour::AgyRead, window, cx))));
    assert_eq!(recorded(cx), (true, false), "the reading tour (agy_read_autoplay)");
    in_window(cx, &h, |window, cx| drop(app.update(cx, |app, cx| app.start_tour(crate::launch::Tour::Agy, window, cx))));
    assert_eq!(recorded(cx), (true, true), "then the menu tour (agy_autoplay)");
}

// ---- agy conversations in the detail panel (agy-p2-app) ----------------------------------------

/// gen_fixtures.py, agy_conv_main: `aid(n)`. 0x31 the rich log, 0x34 an empty log, 0x36 only in
/// agy's `history.jsonl`, 0x37 no log but a follow-up prompt in `history.jsonl`.
fn conv_aid(n: u32) -> String {
    format!("a100{n:04x}-a999-4000-8000-{n:012x}")
}

/// The app on the fixture's Claude sessions and core's agy fixture `agy_conv` (conversations whose
/// logs carry every record form) at the harness's default agy root, once they are listed.
fn launch_agy_conv(cx: &mut TestAppContext) -> Harness {
    let h = start(
        cx,
        |dir| copy_fixture(std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../core/tests/fixtures/agy_conv")), default_agy(dir).root()),
        |dir| dir.join("index.sqlite"),
    );
    wait_until(cx, &h, "the agy conversations", |app, cx| {
        matches!(app.index_status, IndexStatus::Idle(_)) && app.table.read(cx).delegate().rows.iter().any(|r| r.is_agy())
    });
    shows_empty(cx, &h);
    h
}

/// The detail panel shows the selected conversation as read for the current search.
fn read_for_search(app: &AppRoot, _: &App) -> bool {
    !app.conversation_pending && !app.search_pending && app.detail.load == crate::detail::Load::Ready
        && app.detail.pattern() == app.matcher.as_ref().map(|m| m.pattern())
}

/// R2: an agy conversation found by a search opens on its first hit, with as many hit places as
/// its row counts, in both modes; `n` / `⇧N` step through them, a call's input and its output
/// apart, and wrap round.
#[gpui_kit::test]
fn an_agy_conversation_found_by_a_search_opens_on_its_first_hit_and_n_steps_through_them(cx: &mut TestAppContext) {
    use crate::model::ScopeSet;
    use crate::search::SearchMode;
    let h = launch_agy_conv(cx);
    let rich = agy_key(&conv_aid(0x31));
    for (mode, query) in [(SearchMode::Text, "parser"), (SearchMode::Regex, "parse"), (SearchMode::Regex, "cargo")] {
        in_window(cx, &h, |window, cx| h.app.update(cx, |app, cx| {
            app.search_opts.mode = mode;
            app.search_opts.scope = ScopeSet { user: true, assistant: true, tools: true };
            app.set_query(query, window, cx);
        }));
        wait_until(cx, &h, "the search", search_done);
        select(cx, &h, &rich);
        wait_until(cx, &h, "the conversation read for the search", read_for_search);
        let count = h.app.read_with(cx, |app, cx| app.table.read(cx).delegate().hit(&rich).map(|hit| hit.count as usize)).expect("a hit");
        h.app.read_with(cx, |app, _| {
            assert_eq!(app.detail.hit_position(), Some((1, count)), "{mode:?} {query}");
            assert_eq!(app.detail.current_place(), app.detail.view.as_ref().unwrap().hits.first(), "the first hit");
        });
        let mut seen = vec![h.app.read_with(cx, |app, _| (app.detail.current_place().cloned(), app.detail.current_tool_part()))];
        for position in 2..=count {
            press(cx, &h, "n");
            assert_eq!(h.app.read_with(cx, |app, _| app.detail.hit_position()), Some((position, count)));
            seen.push(h.app.read_with(cx, |app, _| (app.detail.current_place().cloned(), app.detail.current_tool_part())));
        }
        press(cx, &h, "n");
        assert_eq!(h.app.read_with(cx, |app, _| app.detail.hit_position()), Some((1, count)), "n wraps round");
        press(cx, &h, "shift-n");
        assert_eq!(h.app.read_with(cx, |app, _| app.detail.hit_position()), Some((count, count)), "and ⇧N back");
        if query == "parse" {
            // the read of parse.rs: its `Path` field, then its output `fn parse() {}`
            assert!(seen.windows(2).any(|w| w[0].0 == w[1].0 && w[0].1 == Some(0) && w[1].1 == Some(3)), "{seen:?}");
        }
    }

    // Labels alone (the same pattern) read it again, its marks as narrow as the search
    let wide = h.app.read_with(cx, |app, _| app.detail.hit_position()).unwrap().1;
    in_window(cx, &h, |window, cx| h.app.update(cx, |app, cx| {
        app.search_opts.labels = vec!["tool_use:edit_file".into()];
        app.set_query("cargo", window, cx);
    }));
    wait_until(cx, &h, "the narrower read", |app, cx| {
        read_for_search(app, cx) && app.conversation_scoped_options.as_ref() == Some(&app.search_opts)
    });
    h.app.read_with(cx, |app, cx| {
        let hit = app.table.read(cx).delegate().hit(&rich).expect("the edit of Cargo.toml");
        assert_eq!((app.detail.hit_position(), hit.label.as_ref()), (Some((1, hit.count as usize)), "tool_use:edit_file"));
        assert!((hit.count as usize) < wide);
    });
}

/// `]` / `[` move through an agy conversation's cards as through a Claude session's.
#[gpui_kit::test]
fn brackets_jump_between_the_cards_of_an_agy_conversation(cx: &mut TestAppContext) {
    use crate::conversation::Row::Head;
    let h = launch_agy_conv(cx);
    select(cx, &h, &agy_key(&conv_aid(0x31)));
    wait_until(cx, &h, "the rich conversation", conversation_shown);
    assert!(h.app.read_with(cx, |app, _| app.detail.view.as_ref().unwrap().cards.len()) >= 4);
    cx.simulate_window_resize(h.window, gpui_kit::size(gpui_kit::px(1000.), gpui_kit::px(300.)));
    assert_eq!(h.app.read_with(cx, top_row), Some(Head(0)));
    for expected in [Head(1), Head(2), Head(3)] {
        press(cx, &h, "]");
        assert_eq!(h.app.read_with(cx, top_row), Some(expected));
    }
    press(cx, &h, "[");
    assert_eq!(h.app.read_with(cx, top_row), Some(Head(2)));
}

/// What an agy conversation without a readable log shows, in Antigravity's words, in the detail
/// panel and the Usage drawer alike: an empty log, the prompts `history.jsonl` keeps of one agy
/// deleted, of one without a log. One with its log reads in the drawer too, unmarked.
#[gpui_kit::test]
fn agy_conversations_without_a_readable_log_say_why_in_the_panel_and_the_drawer(cx: &mut TestAppContext) {
    use agent_session_core::model::{Provider, Unreadable};
    use crate::conversation::{AGY_EMPTY_LOG, agy_history_note};
    let h = launch_agy_conv(cx);
    let note = |why: Unreadable| vec![gpui_kit::SharedString::from(agy_history_note(&why.reason_for(Provider::Agy)))];
    let cases = [
        (0x34, 0, None, vec![], Some(AGY_EMPTY_LOG)),
        (0x36, 2, Some(true), note(Unreadable::Deleted), None),
        (0x37, 1, Some(true), note(Unreadable::NoTranscript), None),
        // its one call has nothing to be compared with
        (0x31, 6, Some(false), vec!["Cache diagnostics unavailable: no comparable call pairs.".into()], None),
    ];
    for (n, cards, history, notes, empty) in cases {
        let id = agy_key(&conv_aid(n));
        select(cx, &h, &id);
        wait_until(cx, &h, "the detail panel", |app, cx| table_detail_ready(app, cx) && app.selected.as_ref().is_some_and(|r| r.id == id) && !app.conversation_pending);
        open_in_drawer(cx, &h, &id);
        wait_until(cx, &h, "the drawer", drawer_ready);
        h.app.read_with(cx, |app, _| {
            for (panel, detail) in [("panel", &app.detail), ("drawer", &app.usage_drawer.detail)] {
                let view = detail.view.as_ref().unwrap_or_else(|| panic!("{n:#x} {panel}: {:?}", detail.load));
                assert_eq!(view.cards.len(), cards, "{n:#x} {panel}");
                if let Some(history) = history {
                    assert_eq!(view.history, history, "{n:#x} {panel}");
                }
                assert_eq!(view.notes, notes, "{n:#x} {panel}");
                assert_eq!(view.empty_note.as_deref(), empty, "{n:#x} {panel}");
                assert!(view.hits.is_empty());
            }
        });
    }
}

/// The header's and the context menu's Export TXT of an agy conversation writes what core writes
/// of its log (`asm transcript` reads the same, P4); one without a log says why and writes nothing.
#[gpui_kit::test]
fn exporting_an_agy_conversation_writes_core_s_text_of_its_log(cx: &mut TestAppContext) {
    use agent_session_core::model::{Provider, Unreadable};
    let h = launch_agy_conv(cx);
    let dir = h._dir.path().to_path_buf();
    let native = conv_aid(0x31);
    let log = default_agy(&dir).brain_session_dir(&native).join(".system_generated/logs/transcript_full.jsonl");
    let expected = agent_session_core::agy::conversation::read_transcript(&log, &native).unwrap().text;
    let id = agy_key(&native);
    let dest = dir.join("rich.txt");
    select(cx, &h, &id);
    let app = h.app.clone();
    in_window(cx, &h, |window, cx| app.update(cx, |app, cx| app.export_transcript_to(None, Some(dest.clone()), window, cx)));
    wait_until(cx, &h, "the export", |_, _| std::fs::read_to_string(&dest).is_ok_and(|text| text == expected));
    assert!(expected.contains("Fix the parser"));
    // the context menu names the row
    let menu_dest = dir.join("menu.txt");
    select(cx, &h, &agy_key(&conv_aid(0x38)));
    in_window(cx, &h, |window, cx| app.update(cx, |app, cx| app.export_transcript_to(Some(&id), Some(menu_dest.clone()), window, cx)));
    wait_until(cx, &h, "the menu's export", |_, _| std::fs::read_to_string(&menu_dest).is_ok_and(|text| text == expected));

    let nolog = agy_key(&conv_aid(0x37));
    let none = dir.join("none.txt");
    in_window(cx, &h, |window, cx| app.update(cx, |app, cx| app.export_transcript_to(Some(&nolog), Some(none.clone()), window, cx)));
    cx.run_until_parked();
    assert_eq!(notices(cx, &h).last().cloned(), Some(Unreadable::NoTranscript.reason_for(Provider::Agy)));
    assert!(!none.exists());
}

// ---- agy-p2-app r1 (review agy-p2-review/review-app.md P1, P3) ---------------------------------

/// The log a scan reads of agy conversation `native` in the harness's agy root.
fn agy_full_log(h: &Harness, native: &str) -> std::path::PathBuf {
    default_agy(h._dir.path()).brain_session_dir(native).join(".system_generated/logs/transcript_full.jsonl")
}

/// A scan asked for and done, and the conversations it read again shown.
fn scan_and_settle(cx: &mut TestAppContext, h: &Harness) {
    let scans = h.app.read_with(cx, |app, _| app.scans_done);
    h.app.update(cx, |app, _| app.store.request(crate::store::StoreRequest::Scan { quiet: false }));
    wait_until(cx, h, "the scan", |app, _| app.scans_done > scans && !app.scan_in_flight);
    cx.run_until_parked();
}

/// What the panel and the drawer show: (the selected row's reader, the panel's (history only,
/// cards), the drawer's).
fn agy_shown(app: &AppRoot) -> (Option<agent_session_core::model::Reader>, Option<(bool, usize)>, Option<(bool, usize)>) {
    let of = |d: &crate::detail::DetailState| d.view.as_ref().map(|v| (v.history, v.cards.len()));
    (app.selected.as_ref().map(|r| r.reader), of(&app.detail), of(&app.usage_drawer.detail))
}

/// P1: while a search is shown, a scan that adds matches to the selected agy conversation's log
/// reads it again, so that its places stay as many as its row counts and `n` reaches the new
/// ones; the hit the user had reached stays the current one (agy only appends to a log, so the
/// places before the new ones are where they were). Was: row 6, panel still `2 / 4`.
#[gpui_kit::test]
fn a_scan_that_adds_hits_to_the_selected_agy_conversation_reads_it_again_on_the_same_hit(cx: &mut TestAppContext) {
    use crate::model::ScopeSet;
    use crate::search::SearchMode;
    use std::io::Write as _;
    let h = launch_agy_conv(cx);
    let native = conv_aid(0x31);
    let rich = agy_key(&native);
    in_window(cx, &h, |window, cx| h.app.update(cx, |app, cx| {
        app.search_opts.mode = SearchMode::Regex;
        app.search_opts.scope = ScopeSet { user: true, assistant: true, tools: true };
        app.set_query("cargo", window, cx);
    }));
    wait_until(cx, &h, "the search", search_done);
    select(cx, &h, &rich);
    wait_until(cx, &h, "the conversation read for the search", read_for_search);
    let counts = |app: &AppRoot, cx: &App| (app.table.read(cx).delegate().hit(&rich).map(|hit| hit.count), app.detail.hit_position());
    assert_eq!(h.app.read_with(cx, counts), (Some(4), Some((1, 4))));
    press(cx, &h, "n");
    let reached = h.app.read_with(cx, |app, _| (app.detail.current_place().cloned(), app.detail.current_tool_part()));
    let mut file = std::fs::OpenOptions::new().append(true).open(agy_full_log(&h, &native)).unwrap();
    writeln!(file, r#"{{"step_index":900,"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE","created_at":"2026-11-21T10:00:00Z","content":"<USER_REQUEST>run cargo fmt and cargo clippy</USER_REQUEST>"}}"#).unwrap();
    writeln!(file, r#"{{"step_index":901,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-11-21T10:00:01Z","content":"Ran cargo fmt."}}"#).unwrap();
    drop(file);
    let seq = h.app.read_with(cx, |app, _| app.search_seq);
    scan_and_settle(cx, &h);
    wait_until(cx, &h, "the refreshed search and the read it asked for", |app, cx| {
        app.search_seq > seq && !app.search_pending && search_done(app, cx) && !app.conversation_pending
    });
    assert_eq!(h.app.read_with(cx, counts), (Some(6), Some((2, 6))), "read again, on the hit reached");
    assert_eq!(h.app.read_with(cx, |app, _| (app.detail.current_place().cloned(), app.detail.current_tool_part())), reached);
    for position in [3, 4, 5, 6] {
        press(cx, &h, "n");
        assert_eq!(h.app.read_with(cx, |app, _| app.detail.hit_position()), Some((position, 6)), "n reaches the new ones");
    }
}

/// P3 (mutations A10, A14): a log that turns up for a conversation of which only follow-up
/// prompts were shown (agy wrote it after the last scan): the next scan reads it, in the panel
/// and in the drawer (`reads_elsewhere_than`: the reader changed).
#[gpui_kit::test]
fn a_log_that_turns_up_after_a_scan_is_read_in_the_panel_and_the_drawer(cx: &mut TestAppContext) {
    use agent_session_core::model::Reader;
    let h = launch_agy_conv(cx);
    let native = conv_aid(0x37);
    let id = agy_key(&native);
    select(cx, &h, &id);
    wait_until(cx, &h, "the prompts", |app, cx| table_detail_ready(app, cx) && app.selected.as_ref().is_some_and(|r| r.id == id) && !app.conversation_pending);
    open_in_drawer(cx, &h, &id);
    wait_until(cx, &h, "the drawer", drawer_ready);
    assert_eq!(h.app.read_with(cx, |app, _| agy_shown(app)), (Some(Reader::AgyHistory), Some((true, 1)), Some((true, 1))));
    let log = agy_full_log(&h, &native);
    std::fs::create_dir_all(log.parent().unwrap()).unwrap();
    std::fs::copy(agy_full_log(&h, &conv_aid(0x31)), &log).unwrap();
    scan_and_settle(cx, &h);
    wait_until(cx, &h, "both read again", |app, cx| table_detail_ready(app, cx) && drawer_ready(app, cx) && !app.conversation_pending);
    let after = h.app.read_with(cx, |app, _| agy_shown(app));
    assert_eq!(after.0, Some(Reader::AgyTranscript), "the scan found the log");
    assert!(matches!(after.1, Some((false, n)) if n > 1), "the panel reads the log: {after:?}");
    assert_eq!(after.2, after.1, "and so does the drawer");
}

/// P3 (mutation A11): a conversation whose log moves from `transcript.jsonl` to
/// `transcript_full.jsonl` (agy wrote the full one after the last scan) is read again from it,
/// in the panel and the drawer, though its reader stays the same.
#[gpui_kit::test]
fn a_log_that_moves_to_the_full_file_is_read_from_it_in_the_panel_and_the_drawer(cx: &mut TestAppContext) {
    use agent_session_core::model::Reader;
    let h = launch_agy_conv(cx);
    let native = conv_aid(0x35);
    let id = agy_key(&native);
    let full = agy_full_log(&h, &native);
    let short = full.with_file_name("transcript.jsonl");
    std::fs::rename(&full, &short).unwrap();
    scan_and_settle(cx, &h);
    select(cx, &h, &id);
    wait_until(cx, &h, "the short log", |app, cx| table_detail_ready(app, cx) && app.selected.as_ref().is_some_and(|r| r.id == id) && !app.conversation_pending);
    open_in_drawer(cx, &h, &id);
    wait_until(cx, &h, "the drawer", drawer_ready);
    let before = h.app.read_with(cx, |app, _| (agy_shown(app), app.selected.as_ref().and_then(|r| r.agy_log().map(|p| p.to_path_buf()))));
    assert_eq!(before.1.as_deref(), Some(short.as_path()));
    std::fs::copy(agy_full_log(&h, &conv_aid(0x31)), &full).unwrap();
    scan_and_settle(cx, &h);
    wait_until(cx, &h, "both read again", |app, cx| table_detail_ready(app, cx) && drawer_ready(app, cx) && !app.conversation_pending);
    let after = h.app.read_with(cx, |app, _| (agy_shown(app), app.selected.as_ref().and_then(|r| r.agy_log().map(|p| p.to_path_buf()))));
    assert_eq!(after.1.as_deref(), Some(full.as_path()), "the scan found the full log");
    assert_eq!(after.0.0, Some(Reader::AgyTranscript));
    let rich = agent_session_core::agy::conversation::read_conversation(&full, None).unwrap().items.len();
    assert_ne!(before.0.1, Some((false, rich)), "the two logs differ");
    assert_eq!((after.0.1, after.0.2), (Some((false, rich)), Some((false, rich))), "the panel and the drawer read the full log");
}

/// P3 (mutations A12, A13): a log deleted after the scan: the panel says Antigravity's reason as
/// a note, not as a failure, and so does the drawer.
#[gpui_kit::test]
fn a_log_gone_after_the_scan_is_a_note_in_the_panel_and_the_drawer(cx: &mut TestAppContext) {
    use agent_session_core::model::{Provider, Unreadable};
    let h = launch_agy_conv(cx);
    let native = conv_aid(0x35);
    let id = agy_key(&native);
    std::fs::remove_file(agy_full_log(&h, &native)).unwrap();
    select(cx, &h, &id);
    wait_until(cx, &h, "the panel", |app, _| app.selected.as_ref().is_some_and(|r| r.id == id) && !app.conversation_pending);
    let gone = Unreadable::Gone.reason_for(Provider::Agy);
    h.app.read_with(cx, |app, _| {
        assert!(matches!(&app.detail.load, crate::detail::Load::Unreadable(r) if r.to_string() == gone), "{:?}", app.detail.load);
    });
    open_in_drawer(cx, &h, &id);
    cx.run_until_parked();
    wait_until(cx, &h, "the drawer", |app, _| !matches!(app.usage_drawer.detail.load, crate::detail::Load::Loading));
    h.app.read_with(cx, |app, _| {
        assert!(matches!(&app.usage_drawer.detail.load, crate::detail::Load::Unreadable(r) if r.to_string() == gone), "{:?}", app.usage_drawer.detail.load);
    });
}

/// agy-p2-review (app r1, mutation R2): a scan refresh that leaves the selected agy
/// conversation's count as it was (another conversation's log gained the matches) reads nothing
/// again and keeps the hit reached.
#[gpui_kit::test]
fn review_r1_a_refresh_that_keeps_the_count_does_not_read_again(cx: &mut TestAppContext) {
    use crate::model::ScopeSet;
    use crate::search::SearchMode;
    use std::io::Write as _;
    let h = launch_agy_conv(cx);
    let rich = agy_key(&conv_aid(0x31));
    let other = agy_key(&conv_aid(0x35));
    in_window(cx, &h, |window, cx| h.app.update(cx, |app, cx| {
        app.search_opts.mode = SearchMode::Regex;
        app.search_opts.scope = ScopeSet { user: true, assistant: true, tools: true };
        app.set_query("cargo", window, cx);
    }));
    wait_until(cx, &h, "the search", search_done);
    select(cx, &h, &rich);
    wait_until(cx, &h, "the conversation read for the search", read_for_search);
    press(cx, &h, "n");
    let count_of = |app: &AppRoot, cx: &App, id: &str| app.table.read(cx).delegate().hit(id).map(|hit| hit.count);
    let before = h.app.read_with(cx, |app, cx| (app.conversation_seq, app.detail.hit_position(), count_of(app, cx, &rich), count_of(app, cx, &other)));
    let mut file = std::fs::OpenOptions::new().append(true).open(agy_full_log(&h, &conv_aid(0x35))).unwrap();
    writeln!(file, r#"{{"step_index":900,"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE","created_at":"2026-11-21T10:00:00Z","content":"<USER_REQUEST>run cargo fmt</USER_REQUEST>"}}"#).unwrap();
    drop(file);
    let seq = h.app.read_with(cx, |app, _| app.search_seq);
    scan_and_settle(cx, &h);
    wait_until(cx, &h, "the refreshed search", |app, cx| app.search_seq > seq && !app.search_pending && search_done(app, cx));
    cx.run_until_parked();
    let after = h.app.read_with(cx, |app, cx| (app.conversation_seq, app.detail.hit_position(), count_of(app, cx, &rich), count_of(app, cx, &other)));
    assert_eq!(before.1, Some((2, before.2.unwrap() as usize)), "on the second hit");
    assert_ne!(after.3, before.3, "the other conversation's count changed");
    assert_eq!((after.0, after.1, after.2), (before.0, before.1, before.2), "nothing read again, the same hit");
}

// ---- agy-p2-fav: favorites of agy conversations (R3) -------------------------------------------

/// Wait for the confirmation dialog a store event opens.
fn wait_for_prompt(cx: &mut TestAppContext) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !cx.has_pending_prompt() && std::time::Instant::now() < deadline {
        cx.run_until_parked();
        std::thread::yield_now();
    }
    assert!(cx.has_pending_prompt(), "a confirmation");
}

/// What agy's cleanup leaves of conversation `native` at root `agy`: no summary row, no brain
/// folder, no conversation database (ASM's ledger still has the conversation).
fn agy_cleans_up(agy: &agent_session_core::agy::AgyDir, native: &str, away: &std::path::Path) {
    let conn = rusqlite::Connection::open(agy.summary_db()).unwrap();
    conn.execute("DELETE FROM conversation_summaries WHERE conversation_id = ?1", [native]).unwrap();
    drop(conn);
    std::fs::rename(agy.brain_session_dir(native), away).unwrap();
    std::fs::remove_file(agy.conv_db(native)).unwrap();
}

/// R3: `⌘D` keeps an agy conversation as a favorite, exported word for word as the original while
/// agy has it. Once agy has cleaned it up and a scan has run, the favorite's row is still listed:
/// a text and a regex search find it, its detail opens on the first hit with as many places as
/// the row counts and `n` steps on, and it exports the same text. Taking it out then asks first:
/// cancelled, the package stays; confirmed, it goes to the trash and the row is what agy's ledger
/// keeps of it.
#[gpui_kit::test]
fn command_d_keeps_an_agy_favorite_readable_after_agy_cleans_it_up_and_confirms_trashing_it(cx: &mut TestAppContext) {
    use crate::model::ScopeSet;
    use crate::search::SearchMode;
    use agent_session_core::model::{Carrier, Reader};
    let h = launch_agy_conv(cx);
    let dir = h._dir.path().to_path_buf();
    let agy = default_agy(&dir);
    let native = conv_aid(0x31);
    let key = agy_key(&native);
    let expected = agent_session_core::agy::conversation::read_transcript(&agy_full_log(&h, &native), &native).unwrap().text;
    let app = h.app.clone();
    let export = |cx: &mut TestAppContext, name: &str| {
        let dest = dir.join(name);
        in_window(cx, &h, |window, cx| app.update(cx, |app, cx| app.export_transcript_to(None, Some(dest.clone()), window, cx)));
        wait_until(cx, &h, "the export", |_, _| dest.is_file());
        std::fs::read_to_string(&dest).unwrap()
    };

    select(cx, &h, &key);
    wait_until(cx, &h, "the rich conversation", conversation_shown);
    press(cx, &h, "cmd-d");
    wait_until(cx, &h, "the agy favorite", |app, _| app.selected.as_ref().is_some_and(|r| r.favorite));
    let package = h.app.read_with(cx, |app, _| app.detail.actions.reveal_path.clone().unwrap());
    assert_eq!(package, dir.join("favorites/agy").join(&native).canonicalize().unwrap());
    assert!(package.join("manifest.json").is_file());
    assert_eq!(export(cx, "while-agy-has-it.txt"), expected, "the favorite's copy exports as the original");

    agy_cleans_up(&agy, &native, &dir.join("cleaned-up"));
    scan_and_settle(cx, &h);
    select(cx, &h, &key);
    h.app.read_with(cx, |app, _| {
        let row = app.selected.as_ref().expect("the favorite is still listed");
        assert!(row.favorite);
        assert_eq!(row.reader, Reader::AgyTranscript);
        assert!(app.detail.actions.copy_resume.is_err(), "agy cannot resume it any more");
        assert_eq!(app.detail.actions.reveal_path.as_ref(), Some(&package));
    });
    for (mode, query) in [(SearchMode::Text, "parser"), (SearchMode::Regex, "cargo")] {
        in_window(cx, &h, |window, cx| h.app.update(cx, |app, cx| {
            app.search_opts.mode = mode;
            app.search_opts.scope = ScopeSet { user: true, assistant: true, tools: true };
            app.set_query(query, window, cx);
        }));
        wait_until(cx, &h, "the search", search_done);
        select(cx, &h, &key);
        wait_until(cx, &h, "the favorite read for the search", read_for_search);
        let count = h.app.read_with(cx, |app, cx| app.table.read(cx).delegate().hit(&key).map(|hit| hit.count as usize)).expect("found in the favorite");
        assert!(count > 1, "{mode:?} {query}");
        assert_eq!(h.app.read_with(cx, |app, _| app.detail.hit_position()), Some((1, count)), "{mode:?} {query}: as many places as the row counts");
        press(cx, &h, "n");
        assert_eq!(h.app.read_with(cx, |app, _| app.detail.hit_position()), Some((2, count)), "{mode:?} {query}");
    }
    assert_eq!(export(cx, "only-the-favorite.txt"), expected, "and still once agy has cleaned it up");

    press(cx, &h, "cmd-d");
    wait_for_prompt(cx);
    let (message, detail) = cx.pending_prompt().unwrap();
    assert_eq!(message, "这是此会话的最后一份副本");
    assert!(detail.starts_with("Antigravity 已不再保存这段对话的日志"), "agy's reason, not Codex's: {detail}");
    cx.simulate_prompt_answer("取消");
    cx.run_until_parked();
    assert!(package.join("manifest.json").is_file(), "kept");
    assert_eq!(focus(cx, &h), (false, true));
    press(cx, &h, "cmd-d");
    wait_for_prompt(cx);
    cx.simulate_prompt_answer("移到废纸篓");
    wait_until(cx, &h, "the favorite trashed", |app, _| app.selected.as_ref().is_none_or(|r| !r.favorite));
    assert!(!package.exists());
    assert_eq!(std::fs::read_dir(dir.join("trash")).unwrap().count(), 1);
    let kept = h.app.read_with(cx, |app, cx| app.table.read(cx).delegate().rows.iter().find(|r| r.id == key).map(|r| (r.favorite, r.agy.as_ref().unwrap().locator().carrier)));
    assert_eq!(kept, Some((false, Carrier::History)), "what agy's ledger keeps of it");
}

// ---- agy's usage (agy-p3-app) -------------------------------------------------------------

/// core's agy fixture `name` (`agy_pricing`, `agy_usage`) at the harness's default agy root.
fn copy_agy_fixture(dir: &std::path::Path, name: &str) {
    copy_fixture(&std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../core/tests/fixtures")).join(name), default_agy(dir).root());
}

/// The app on the fixture's Claude sessions and core's agy fixture `name`, once its rows and
/// agy's ledger usage are in.
fn launch_agy_usage(cx: &mut TestAppContext, name: &'static str) -> Harness {
    let h = start(cx, |dir| copy_agy_fixture(dir, name), |dir| dir.join("index.sqlite"));
    wait_until(cx, &h, "agy's rows and ledger usage", |app, cx| {
        matches!(app.index_status, IndexStatus::Idle(_)) && app.table.read(cx).delegate().rows.iter().any(|r| r.is_agy()) && !app.agy_usage.sessions.is_empty()
    });
    h
}

fn agy_cell(cx: &mut TestAppContext, h: &Harness, n: u32, cell: fn(&crate::model::SessionRow) -> String) -> String {
    h.app.read_with(cx, |app, cx| cell(app.table.read(cx).delegate().row_by_id(&agy_key(&aid(n))).unwrap_or_else(|| panic!("row {n:#x}"))))
}

fn agy_rows(cx: &mut TestAppContext, h: &Harness, ns: &[u32]) -> Vec<std::sync::Arc<crate::model::SessionRow>> {
    h.app.read_with(cx, |app, cx| ns.iter().map(|n| app.table.read(cx).delegate().row_by_id(&agy_key(&aid(*n))).unwrap().clone()).collect())
}

/// `agy_pricing`'s days (UTC 2026-11-24 10:00 to 2026-11-25 12:06) as local usage days.
fn agy_pricing_days() -> (chrono::NaiveDate, chrono::NaiveDate) {
    (local_day("2026-11-24T10:00:00Z"), local_day("2026-11-25T12:30:00Z"))
}

/// U1 / U4 on core's `agy_pricing` (hand-priced in its generator; 0x61..0x66): the rows' cost
/// as an estimate (`*`) or unknown (`—`), Ctx by agy's windows; the status bar's total marked;
/// Source = Antigravity, then All with Claude's calls; the Model filter by base name in Usage
/// and back in the session table.
#[gpui_kit::test]
fn agy_usage_shows_in_the_table_and_the_usage_view_priced_and_unpriced(cx: &mut TestAppContext) {
    use crate::model::Source;
    let h = launch_agy_usage(cx, "agy_pricing");
    let cost = |r: &crate::model::SessionRow| r.cost_fmt.to_string();
    // $0.1299 of 2 priced calls, 3 not; $0.03939 all priced; $0.2275, 2 unpriced; none priced
    assert_eq!([0x61, 0x62, 0x63, 0x64, 0x65, 0x66].map(|n| agy_cell(cx, &h, n, cost)), ["$0.13*", "$0.04", "$0.23*", "—", "$0.01", "$0.10"]);
    let ctx = |r: &crate::model::SessionRow| r.context_fmt.to_string();
    assert_eq!([0x61, 0x62, 0x63, 0x64, 0x65, 0x66].map(|n| agy_cell(cx, &h, n, ctx)), ["—", "<1%", "43%", "50%", "—", "50%"]);
    let all = agy_rows(cx, &h, &[0x61, 0x62, 0x63, 0x64, 0x65, 0x66]);
    let mut status = |ns: &[u32]| {
        let rows = ns.iter().map(|n| all[(*n - 0x61) as usize].clone()).collect();
        h.app.update(cx, |app, cx| app.table.update(cx, |table, _| table.delegate_mut().set_rows(rows)));
        h.app.read_with(cx, |app, cx| app.status_counts(cx))
    };
    assert_eq!(status(&[0x61, 0x62]), "2 / 2 sessions · $0.17*");
    assert_eq!(status(&[0x62, 0x65]), "2 / 2 sessions · $0.04", "all priced: the whole amount");
    assert_eq!(status(&[0x64]), "1 / 1 sessions · —", "none priced: not known, not $0.00");
    h.app.update(cx, |app, cx| app.table.update(cx, |table, _| table.delegate_mut().set_rows(Vec::new())));
    // the rows back: a scan reloads them
    h.app.update(cx, |app, _| app.store.request(crate::store::StoreRequest::Rebuild));
    wait_until(cx, &h, "the rows again", |app, cx| matches!(app.index_status, IndexStatus::Idle(_)) && app.table.read(cx).delegate().rows.iter().filter(|r| r.is_agy()).count() == 6);

    usage_on(cx, &h, agy_pricing_days());
    set_source(cx, &h, Source::Agy);
    h.app.read_with(cx, |app, _| {
        let snap = &app.usage_view.snapshot;
        let t = snap.totals;
        // 18 calls, 12 priced at $0.50279 in all, 6 without a price
        assert_eq!((t.responses, t.agy.responses, t.agy.unpriced_responses, t.claude.responses), (18, 18, 6, 0));
        assert!((t.known_cost() - 0.50279).abs() < 1e-9, "{}", t.known_cost());
        assert_eq!(snap.cards[0].value, "$0.50*");
        assert!(snap.cards[0].sub_text().contains("6 calls unpriced"), "{}", snap.cards[0].sub_text());
        let sessions: Vec<&str> = snap.sessions.iter().map(|s| s.id.as_ref()).collect();
        assert_eq!(sessions, [0x63, 0x61, 0x66, 0x62, 0x65, 0x64].map(|n| agy_key(&aid(n))), "by cost, the unpriced one last");
        assert!(snap.models.iter().any(|m| m.name == "gemini-4-neon") && snap.models.iter().any(|m| m.name == "Opus 5.5"), "{:?}", snap.models);
    });

    // All: Claude's September calls beside agy's November ones
    let claude = |cx: &mut TestAppContext| h.app.read_with(cx, |app, _| app.usage_view.snapshot.totals.claude.responses);
    usage_on(cx, &h, (s1_day(), agy_pricing_days().1));
    set_source(cx, &h, Source::Claude);
    let claude_only = claude(cx);
    assert!(claude_only > 0);
    set_source(cx, &h, Source::All);
    h.app.read_with(cx, |app, _| {
        let t = app.usage_view.snapshot.totals;
        assert_eq!((t.claude.responses, t.agy.responses), (claude_only, 18));
        assert!(app.usage_view.snapshot.cards[0].value.ends_with('*'));
    });

    // the Model filter by base name: Neon-high, -low and -medium together
    usage_on(cx, &h, agy_pricing_days());
    click_on(cx, &h, "toolbar-usage-model");
    click_on(cx, &h, "model-option:gemini-4-neon:3 calls:false");
    h.app.read_with(cx, |app, _| {
        let snap = &app.usage_view.snapshot;
        assert_eq!((snap.totals.agy.responses, snap.totals.agy.unpriced_responses), (3, 0));
        assert_eq!(snap.cards[0].value, "$0.23", "0.0735 + 0.0564 + 0.1005, all priced");
    });
    press(cx, &h, "ctrl-1");
    let mut neon = [agy_key(&aid(0x61)), agy_key(&aid(0x66))];
    neon.sort();
    assert_eq!(h.app.read_with(cx, listed), neon, "the rows whose main model is Neon");

    // D3 (agy-p3-app r1): the Active set under a Model filter compares agy's calls by base name,
    // so Neon-high, -low and -medium are Neon and agy's `claude-opus-5-5-high` is Opus 5.5
    let (first, last) = agy_pricing_days();
    h.app.read_with(cx, |app, _| {
        use crate::model::{ActiveRange, Source};
        use agent_session_core::model::Provider;
        let range = ActiveRange { first, last };
        let ids = |model: &str| {
            let mut ids: Vec<String> = app.active_ids_in(range, Some(model), Some(Provider::Agy), Source::Agy).iter().map(|id| id.to_string()).collect();
            ids.sort();
            ids
        };
        assert_eq!(ids("gemini-4-neon"), neon, "0x61 ran Neon-high and -low, 0x66 Neon-medium");
        assert_eq!(ids("claude-opus-5-5"), [agy_key(&aid(0x62))]);
        assert!(ids("gemini-4-neon-high").is_empty(), "a name as agy wrote it is no base name");
    });
}

/// U2 / U4 on core's `agy_usage` (0x51 calls across 04:00 UTC; 0x52 the parent of 0x53, whose
/// child 0x54 counts under 0x52 too; 0x56 and 0x57 name each other): a subagent counted once in
/// the status bar's total, a cycle once; Today from 04:00 by a fixed clock.
#[gpui_kit::test]
fn agy_subagents_count_once_and_today_starts_at_four(cx: &mut TestAppContext) {
    let h = launch_agy_usage(cx, "agy_usage");
    // a subagent's conversation has no prompt of its own: shown with the empty ones
    shows_empty(cx, &h);
    let cost = |r: &crate::model::SessionRow| format!("{:.6}", r.cost.unwrap_or_default());
    // parent: Neon 0.0045 + 0.0192, child's Flash 0.001125 + 0.00039, grandchild's Sonnet 0.0009
    assert_eq!([0x52, 0x53, 0x54].map(|n| agy_cell(cx, &h, n, cost)), ["0.026115", "0.001515", "0.000900"]);
    let all = agy_rows(cx, &h, &[0x51, 0x52, 0x53, 0x54, 0x55, 0x56, 0x57]);
    let mut shown = |ns: &[u32]| {
        let rows = ns.iter().map(|n| all[(*n - 0x51) as usize].clone()).collect();
        h.app.update(cx, |app, cx| app.table.update(cx, |table, _| table.delegate_mut().set_rows(rows)));
        h.app.read_with(cx, |app, cx| app.table.read(cx).delegate().shown_cost)
    };
    assert!((shown(&[0x52, 0x53, 0x54]) - 0.026115).abs() < 1e-9, "the subagents are in the parent's cost");
    let without = shown(&[0x53, 0x54]);
    assert!((without - 0.002415).abs() < 1e-9, "without the parent they count: {without}");
    // each of the two counts the other's calls: once
    assert!((shown(&[0x56, 0x57]) - 0.00135).abs() < 1e-9);

    // Today of 2026-11-20 at 06:00 UTC, the day from 04:00 UTC: steps 5–11 of 0x51, not 1 and 3
    let utc = chrono::FixedOffset::east_opt(0).unwrap();
    let at = chrono::DateTime::parse_from_rfc3339("2026-11-20T06:00:00Z").unwrap().timestamp_millis();
    let day = "2026-11-20".parse().unwrap();
    let today = h.app.read_with(cx, |app, _| crate::usage_data::today_totals(&app.usage, &app.codex_usage, &app.agy_usage, day, at, &utc));
    // Opus-high $0.00314, Flash-low $0.0009; the null and the unnamed model unpriced
    assert_eq!((today.responses, today.agy.responses, today.agy.unpriced_responses), (4, 4, 2));
    assert!((today.known_cost() - 0.00404).abs() < 1e-9, "{}", today.known_cost());
    let menu = crate::resident::ResidentView::new(Some(&today), &crate::resident::ScanRecord::default(), false);
    assert_eq!((menu.title.as_str(), menu.today.as_str()), ("<$1*", "Today  <$0.01* (estimated subtotal · 2 calls unpriced)"));
    let before = h.app.read_with(cx, |app, _| crate::usage_data::today_totals(&app.usage, &app.codex_usage, &app.agy_usage, "2026-11-19".parse().unwrap(), at - 2 * 3_600_000 - 60_000, &utc));
    assert_eq!((before.agy.responses, before.agy.unpriced_responses), (2, 0), "03:59: the day before, steps 1 and 3");
    assert!((before.known_cost() - (0.0045 + 0.001575)).abs() < 1e-9);
}

/// U4: an agy conversation in the drawer from Usage's most expensive sessions, its Cost tab
/// priced from the calls it counts; the drawer's title back to the session table with it
/// selected, `↗` to the conversations with calls; one agy deleted since keeps its usage and says
/// its log is gone; one only agy's ledger has opens in the drawer all the same.
#[gpui_kit::test]
fn an_agy_conversation_opens_in_the_drawer_and_drills_down_even_once_agy_deleted_it(cx: &mut TestAppContext) {
    use crate::detail::DetailTab;
    use crate::model::{MainView, Source};
    let h = launch_agy_usage(cx, "agy_usage");
    let (parent, orphan) = (agy_key(&aid(0x52)), agy_key(&aid(0x55)));
    usage_on(cx, &h, (local_day("2026-11-20T03:00:00Z"), local_day("2026-11-22T12:00:00Z")));
    set_source(cx, &h, Source::Agy);
    let top = h.app.read_with(cx, |app, _| app.usage_view.snapshot.sessions[0].id.to_string());
    assert_eq!(top, parent, "the parent with its subagents' calls costs the most");
    h.app.update(cx, |app, cx| app.set_detail_tab(DetailTab::Cost, cx));
    click_on(cx, &h, crate::usage_view::SESSION_LINE_SELECTOR);
    assert_eq!((view(cx, &h), drawer_session(cx, &h)), (MainView::Usage, Some(parent.clone())));
    wait_until(cx, &h, "the drawer's Cost tab", |app, _| app.usage_drawer.detail.agy_cost.as_ref().is_some_and(|read| read.calls().is_some()));
    h.app.read_with(cx, |app, _| {
        let read = app.usage_drawer.detail.agy_cost.as_ref().unwrap();
        assert_eq!(read.calls().unwrap().len(), 5, "its own calls and its subagents'");
        let c = read.comparison().unwrap();
        assert_eq!((c.source.as_str(), c.target.as_str(), c.switched_responses), ("gemini-4-neon", crate::cost_tab::DEFAULT_AGY_COMPARE_MODEL, 2));
        assert!(app.detail.agy_cost.is_none(), "the session table's panel is not touched");
    });

    click_on(cx, &h, crate::usage_drawer::DRAWER_TITLE_SELECTOR);
    assert_eq!((view(cx, &h), selected_id(cx, &h)), (MainView::Sessions, Some(parent.clone())));
    press(cx, &h, "ctrl-2");
    click_on(cx, &h, crate::usage_view::SESSIONS_JUMP_SELECTOR);
    assert_eq!(view(cx, &h), MainView::Sessions);
    let mut active = [0x51, 0x52, 0x55, 0x56, 0x57].map(|n| agy_key(&aid(n)));
    active.sort();
    assert_eq!(h.app.read_with(cx, listed), active, "the owners of calls in the days; the subagents' are their parent's");
    let app = h.app.clone();
    in_window(cx, &h, |window, cx| app.update(cx, |app, cx| app.clear_active(window, cx)));

    // agy deletes the orphan: a History row with its usage, from ASM's ledger
    let root = default_agy(h._dir.path()).root().to_path_buf();
    let conn = rusqlite::Connection::open(root.join("conversation_summaries.db")).unwrap();
    conn.execute("DELETE FROM conversation_summaries WHERE conversation_id = ?1", [aid(0x55)]).unwrap();
    drop(conn);
    std::fs::remove_dir_all(root.join("brain").join(aid(0x55))).unwrap();
    let _ = std::fs::remove_file(root.join("conversations").join(format!("{}.db", aid(0x55))));
    h.app.update(cx, |app, _| app.store.request(crate::store::StoreRequest::Scan { quiet: false }));
    wait_until(cx, &h, "the deleted row", |app, cx| {
        app.table.read(cx).delegate().row_by_id(&orphan).is_some_and(|r| r.kind == crate::model::Kind::History)
    });
    let row = h.app.read_with(cx, |app, cx| app.table.read(cx).delegate().row_by_id(&orphan).unwrap().clone());
    assert_eq!(row.cost_fmt, "$0.00", "Neon 600 + 60 out: $0.0027");
    let lines = crate::detail::agy_usage_lines(&row);
    assert!(lines.contains(&("Log", crate::detail::AGY_LOG_GONE_NOTE.into())), "{lines:?}");
    assert_eq!(lines[0], ("API estimate", "$0.00".into()), "every call priced: no note");
    press(cx, &h, "ctrl-2");
    open_in_drawer(cx, &h, &orphan);
    assert_eq!(drawer_session(cx, &h), Some(orphan.clone()));
    assert!(h.app.read_with(cx, |app, _| app.usage_view.snapshot.sessions.iter().any(|s| s.id.as_ref() == orphan)), "Usage still has its calls");

    // an owner only agy's ledger has: its usage in the drawer, priced at agy's rates
    let ghost = agy_key(&aid(0x5f));
    let hour = h.app.read_with(cx, |app, _| app.agy_usage.sessions[&parent].hours[0].hour);
    let usage = agent_session_core::model::SessionUsage {
        session: agent_session_core::model::LedgerSession { id: ghost.clone(), title: "Only in the ledger".into(), ..Default::default() },
        hours: vec![agent_session_core::model::HourlyUsage { hour, model: "gemini-4-neon-high".into(), responses: 1, tokens: agent_session_core::model::Tokens { input: 1_000, output: 100, ..Default::default() }, ..Default::default() }],
    };
    let app = h.app.clone();
    in_window(cx, &h, |window, cx| app.update(cx, |app, cx| app.on_store_events(vec![crate::store::StoreEvent::Usage {
        sessions: Vec::new(), full: false, codex: None, agy: Some(crate::store::AgyUsageUpdate { full: false, sessions: vec![usage] }),
    }], window, cx)));
    open_in_drawer(cx, &h, &ghost);
    h.app.read_with(cx, |app, _| {
        assert_eq!(app.usage_drawer.row_key(), Some(ghost.as_str()));
        let totals = app.ledger_drawer_totals(&SessionId::from_row_key(&ghost));
        assert_eq!((totals.agy.responses, totals.marked_cost(agent_session_core::format::fmt_usd)), (1, "$0.00".to_string()));
        assert!((totals.known_cost() - 0.0045).abs() < 1e-9);
    });
}
