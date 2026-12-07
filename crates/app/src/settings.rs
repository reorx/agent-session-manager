//! View state that survives restarts: filters, sort, preview mode, selection. Stored as JSON
//! next to the index (`state.json`); anything unreadable falls back to the defaults.

use std::path::{Path, PathBuf};

use agent_session_core::claude::paths::default_db_path;
use agent_session_core::model::Provider;
use anyhow::Result;
use chrono::NaiveDate;
use gpui_kit::component::table::ColumnSort;
use serde::{Deserialize, Serialize};

use agent_session_core::usage::{Metric, UsageRange};

use crate::model::{DisplayMode, KindSet, MainView, RangePreset, Source};
use crate::search::SearchOptions;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum SortDir {
    Asc,
    Desc,
}

impl SortDir {
    pub fn from_column(sort: ColumnSort) -> Option<SortDir> {
        match sort {
            ColumnSort::Ascending => Some(SortDir::Asc),
            ColumnSort::Descending => Some(SortDir::Desc),
            ColumnSort::Default => None,
        }
    }

    pub fn to_column(self) -> ColumnSort {
        match self {
            SortDir::Asc => ColumnSort::Ascending,
            SortDir::Desc => ColumnSort::Descending,
        }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewState {
    pub mode: DisplayMode,
    /// Column key + direction; `None` is the default order (Updated, newest first).
    pub sort: Option<(String, SortDir)>,
    pub project_key: Option<String>,
    pub range: RangePreset,
    /// Start and end day of the Custom range, both included (`YYYY-MM-DD` on disk); `None` until
    /// one is picked.
    pub custom_range: Option<(NaiveDate, NaiveDate)>,
    pub show_empty: bool,
    pub kinds: KindSet,
    /// Main model the table is limited to (`claude-opus-5-5`).
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_source: Option<Provider>,
    /// What the Cost tab prices the selected session as.
    pub compare_model: Option<String>,
    pub favorites_only: bool,
    /// `project_key`s hidden from the table.
    pub hidden_projects: Vec<String>,
    /// Keys of the table columns hidden from the header menu.
    pub hidden_columns: Vec<String>,
    pub detail_visible: bool,
    pub selected_id: Option<String>,
    /// Scope, mode, case and labels of the search box; the query itself starts empty.
    pub search: SearchOptions,
    /// The first close of the window explained that the app stays in the menu bar.
    pub resident_notice_shown: bool,
    /// The session table or the Usage view.
    pub view: MainView,
    /// The Usage view's range; a day clicked on its chart is saved as the range it came from.
    pub usage_range: UsageRange,
    /// Start and end day of the Usage view's Custom range, both included; `None` until one is
    /// picked (Custom is then this month so far).
    pub usage_custom_range: Option<(NaiveDate, NaiveDate)>,
    /// What the Usage view's chart shows.
    pub usage_metric: Metric,
    /// The Source filter (both views). An older version ignores it; a file it wrote restores
    /// as `All`. A source this version does not know (a newer version's) also restores as `All`
    /// and keeps the rest of the file (`lenient_source`).
    #[serde(deserialize_with = "lenient_source")]
    pub source: Source,
    /// The Friday evening notification of the week's report. On by default, also for a file
    /// written before it existed (the user's decision, weekly report brief decision 5).
    pub weekly_report_reminder: bool,
    /// The ISO week (`2026-W49`) the Friday notification was last sent for: once a week.
    pub last_weekly_reminder_week: Option<String>,
    /// Reports made by the app replace project names and session titles (`--redact`).
    pub weekly_report_redact: bool,
}

/// `source` as saved, or `All` for a value this version has no source for: one unknown name
/// must not throw the whole view state away (`load` falls back to the defaults on any error).
fn lenient_source<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Source, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(Source::deserialize(value).unwrap_or_default())
}

impl Default for ViewState {
    fn default() -> Self {
        ViewState {
            mode: DisplayMode::default(),
            sort: None,
            project_key: None,
            range: RangePreset::default(),
            custom_range: None,
            show_empty: false,
            kinds: KindSet::default(),
            model: None,
            model_source: None,
            compare_model: None,
            favorites_only: false,
            hidden_projects: Vec::new(),
            hidden_columns: Vec::new(),
            detail_visible: true,
            selected_id: None,
            search: SearchOptions::default(),
            resident_notice_shown: false,
            view: MainView::default(),
            usage_range: UsageRange::default(),
            usage_custom_range: None,
            usage_metric: Metric::default(),
            source: Source::default(),
            weekly_report_reminder: true,
            last_weekly_reminder_week: None,
            weekly_report_redact: false,
        }
    }
}

/// `$ASM_STATE`, else `state.json` next to the index.
pub fn default_state_path() -> PathBuf {
    match std::env::var_os("ASM_STATE").filter(|v| !v.is_empty()) {
        Some(path) => PathBuf::from(path),
        None => default_db_path().with_file_name("state.json"),
    }
}

impl ViewState {
    pub fn load(path: &Path) -> ViewState {
        std::fs::read_to_string(path).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, serde_json::to_string_pretty(self)?)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Kind, ScopeSet};
    use crate::search::SearchMode;
    use agent_session_core::usage::{Metric, UsageRange};

    #[test]
    fn a_saved_state_comes_back_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/state.json");
        let mut kinds = KindSet::default();
        kinds.toggle(Kind::History);
        let state = ViewState {
            mode: DisplayMode::LastMessage,
            sort: Some(("prompts".into(), SortDir::Desc)),
            project_key: Some("-Users-me-Code-alpha".into()),
            range: RangePreset::Custom,
            custom_range: Some((NaiveDate::from_ymd_opt(2026, 9, 10).unwrap(), NaiveDate::from_ymd_opt(2026, 9, 20).unwrap())),
            show_empty: true,
            kinds,
            model: Some("claude-opus-5-5".into()),
            model_source: Some(Provider::Claude),
            compare_model: Some("claude-sonnet-5-5".into()),
            favorites_only: true,
            hidden_projects: vec!["-Users-me-Code-probe".into()],
            hidden_columns: vec!["kind".into(), "started".into()],
            detail_visible: false,
            selected_id: Some("11111111-aaaa-4bbb-8ccc-000000000001".into()),
            search: SearchOptions {
                mode: SearchMode::Regex,
                case_sensitive: true,
                scope: ScopeSet { user: false, assistant: true, tools: true },
                labels: vec!["tool_use:Bash".into()],
            },
            resident_notice_shown: true,
            view: MainView::Usage,
            usage_range: UsageRange::Custom,
            usage_custom_range: Some((NaiveDate::from_ymd_opt(2026, 11, 2).unwrap(), NaiveDate::from_ymd_opt(2026, 11, 8).unwrap())),
            usage_metric: Metric::HitRate,
            source: Source::Codex,
            weekly_report_reminder: false,
            last_weekly_reminder_week: Some("2026-W49".into()),
            weekly_report_redact: true,
        };
        state.save(&path).unwrap();
        assert_eq!(ViewState::load(&path), state);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"2026-09-10\""), "dates are stored as YYYY-MM-DD: {text}");
        assert!(!ViewState::load(&path).kinds.contains(Kind::History));
        assert!(text.contains(r#""source": "Codex""#), "{text}");
    }

    #[test]
    fn a_missing_or_corrupt_file_gives_the_defaults() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(ViewState::load(&dir.path().join("nope.json")), ViewState::default());
        let path = dir.path().join("state.json");
        std::fs::write(&path, "{ not json").unwrap();
        assert_eq!(ViewState::load(&path), ViewState::default());
    }

    #[test]
    fn fields_added_later_default_when_an_old_file_lacks_them() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        std::fs::write(&path, r#"{"mode":"Title","some_future_field":1}"#).unwrap();
        let state = ViewState::load(&path);
        assert_eq!(state.mode, DisplayMode::Title);
        assert!(state.detail_visible);
        assert_eq!(state.range, RangePreset::Any);
        assert_eq!(state.custom_range, None, "a file written before custom ranges has none");
        assert_eq!(state.kinds, KindSet::default(), "a file written before the Kind filter shows every kind");
        assert_eq!(state.kinds.label(&Kind::ALL), "All");
        assert!(state.hidden_projects.is_empty(), "a file written before projects could be hidden hides none");
        assert_eq!(state.search, SearchOptions::default(), "a file written before search: text mode, prompts and replies");
        assert_eq!(state.search.scope.label(), "Both");
        assert!(!state.resident_notice_shown, "a file written before the menu bar item: the first close still explains it");
        assert_eq!(state.view, MainView::Sessions, "a file written before the Usage view opens on the session table");
        assert_eq!(state.usage_range, UsageRange::Today);
        assert_eq!(state.usage_custom_range, None);
        assert_eq!(state.usage_metric, Metric::Cost);
        assert_eq!(state.source, Source::All, "a file written before the Source filter shows both sources");
        assert!(state.weekly_report_reminder, "a file written before the weekly report: the Friday reminder is on");
        assert_eq!(state.last_weekly_reminder_week, None);
        assert!(!state.weekly_report_redact);
    }

    /// Decision 5: the reminder is on unless the file says off; an explicit `false` stays off.
    #[test]
    fn the_weekly_reminder_is_on_unless_turned_off() {
        assert!(ViewState::default().weekly_report_reminder);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        // the 1.3.0 file as it is on disk
        std::fs::write(&path, r#"{"mode":"Title","view":"Usage","usage_range":"Days7","source":"Codex","resident_notice_shown":true}"#).unwrap();
        let old = ViewState::load(&path);
        assert!(old.weekly_report_reminder && !old.weekly_report_redact && old.last_weekly_reminder_week.is_none());
        assert_eq!((old.source, old.view, old.resident_notice_shown), (Source::Codex, MainView::Usage, true), "the rest of the file as before");
        std::fs::write(&path, r#"{"weekly_report_reminder":false,"last_weekly_reminder_week":"2026-W50","weekly_report_redact":true}"#).unwrap();
        let off = ViewState::load(&path);
        assert!(!off.weekly_report_reminder && off.weekly_report_redact);
        assert_eq!(off.last_weekly_reminder_week.as_deref(), Some("2026-W50"));
        off.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains(r#""last_weekly_reminder_week": "2026-W50""#), "{text}");
    }

    /// The `state.json` of 1.0 as it is on disk: everything else it saved restores as before, the
    /// Source filter as All, and Codex's kinds, which it does not mention, are on.
    #[test]
    fn a_state_saved_before_codex_restores_as_before_with_both_sources() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        let old = r#"{"mode":"LastPrompt","sort":["cost","Desc"],"project_key":"-Users-me-Code-alpha","range":"Days7",
            "custom_range":null,"show_empty":true,"kinds":{"cli":true,"sdk":false,"bg":true,"history":true},"model":"claude-opus-5-5",
            "compare_model":null,"favorites_only":false,"hidden_projects":["-Users-me-Code-probe"],"hidden_columns":["kind"],
            "detail_visible":true,"selected_id":"11111111-aaaa-4bbb-8ccc-000000000001","resident_notice_shown":true,"view":"Usage",
            "usage_range":"Days7","usage_custom_range":null,"usage_metric":"In"}"#;
        std::fs::write(&path, old).unwrap();
        let state = ViewState::load(&path);
        assert_eq!(state.source, Source::All);
        assert_eq!(state.kinds.label(&Kind::CLAUDE), "CLI, BG, History");
        assert!([Kind::Subagent, Kind::Exec, Kind::AppServer, Kind::Other].iter().all(|k| state.kinds.contains(*k)));
        assert_eq!((state.mode, state.range, state.view), (DisplayMode::LastPrompt, RangePreset::Days7, MainView::Usage));
        assert_eq!(state.sort, Some(("cost".into(), SortDir::Desc)));
        assert_eq!(state.project_key.as_deref(), Some("-Users-me-Code-alpha"));
        assert_eq!(state.hidden_projects, ["-Users-me-Code-probe"]);
        assert_eq!(state.selected_id.as_deref(), Some("11111111-aaaa-4bbb-8ccc-000000000001"));
        assert_eq!((state.usage_range, state.usage_metric), (UsageRange::Days7, Metric::In));
        // an older version reading the new file skips what it does not know (serde's default)
        let saved = serde_json::to_value(&ViewState { source: Source::Codex, ..state.clone() }).unwrap();
        assert_eq!(saved["source"], "Codex");
    }

    /// S1: Source = Antigravity is saved as `"Agy"` and comes back; a file of the Codex version
    /// (`"Codex"`) still loads as it was; a source this version does not know restores as All
    /// and keeps the rest of the file.
    #[test]
    fn source_antigravity_is_saved_as_agy_and_an_unknown_source_restores_as_all() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        let state = ViewState { source: Source::Agy, model_source: Some(Provider::Agy), model: Some("gemini-3-pro".into()), ..ViewState::default() };
        state.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains(r#""source": "Agy""#), "{text}");
        assert_eq!(ViewState::load(&path), state);

        std::fs::write(&path, r#"{"mode":"Title","source":"Codex","hidden_projects":["/p/x"]}"#).unwrap();
        assert_eq!(ViewState::load(&path).source, Source::Codex);
        for unknown in [r#""Gemini""#, "3", "null"] {
            std::fs::write(&path, format!(r#"{{"mode":"Title","source":{unknown},"hidden_projects":["/p/x"]}}"#)).unwrap();
            let state = ViewState::load(&path);
            assert_eq!((state.source, state.mode, state.hidden_projects.as_slice()), (Source::All, DisplayMode::Title, &["/p/x".to_string()][..]), "{unknown}");
        }
    }

    #[test]
    fn a_kind_the_file_does_not_mention_stays_selected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        std::fs::write(&path, r#"{"kinds":{"history":false}}"#).unwrap();
        assert_eq!(ViewState::load(&path).kinds.label(&Kind::CLAUDE), "CLI, SDK, BG");
    }

    #[test]
    fn sort_directions_map_to_the_table_and_back() {
        assert_eq!(SortDir::from_column(ColumnSort::Default), None);
        assert_eq!(SortDir::from_column(SortDir::Asc.to_column()), Some(SortDir::Asc));
        assert_eq!(SortDir::from_column(SortDir::Desc.to_column()), Some(SortDir::Desc));
    }
}
