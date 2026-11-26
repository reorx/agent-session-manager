//! `projects`: the projects that have sessions, most recently active first, for agents to find
//! the `--project` value when the user names an app or a repository loosely.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::time::Instant;

use agent_session_core::format::fmt_datetime;
use agent_session_core::model::Provider;
use agent_session_core::search::sessions::{SessionFilter, resolve_symlinks, select_sessions};
use anyhow::Result;
use clap::Args;
use serde_json::{Value, json};

use crate::agent::{ProviderArgs, RangeArgs, now_ms, plural, rfc3339};
use crate::App;

#[derive(Args)]
pub struct ProjectsArgs {
    #[command(flatten)]
    source: ProviderArgs,
    #[command(flatten)]
    range: RangeArgs,
    /// At most N projects; 0 for no limit
    #[arg(short = 'n', long, value_name = "N", default_value_t = 50)]
    limit: usize,
    /// Count the active Claude, Codex and Antigravity CLI sessions too
    #[arg(long)]
    include_self: bool,
    /// JSON output
    #[arg(long)]
    json: bool,
    /// Do not refresh the index first
    #[arg(long)]
    no_scan: bool,
}

/// A project with sessions in range.
struct Project {
    key: String,
    path: Option<String>,
    sessions: usize,
    codex_sessions: usize,
    agy_sessions: usize,
    updated_at: i64,
}

impl Project {
    /// The path, else the encoded directory name: what the text line shows and sorts ties by.
    fn shown_path(&self) -> &str {
        self.path.as_deref().unwrap_or(&self.key)
    }

    fn name(&self) -> String {
        let path = self.shown_path().trim_end_matches('/');
        path.rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or(&self.key).to_string()
    }
}

impl App {
    pub(crate) fn list_projects(&mut self, args: ProjectsArgs) -> Result<()> {
        let json = args.json;
        let result = self.list_projects_inner(&args);
        self.fail_as_json(json, result)
    }

    fn list_projects_inner(&mut self, args: &ProjectsArgs) -> Result<()> {
        let started = Instant::now();
        let range = args.range.resolve(now_ms(), None)?;
        let (db, refresh) = self.open_db_refreshed(!args.no_scan)?;
        let scope = args.source.scope(&db)?;
        let excluded = scope.excluded(args.include_self);
        let filter = SessionFilter {
            provider: scope.provider,
            since_ms: range.since_ms,
            until_ms: range.until_ms,
            exclude: excluded.clone(),
            ..SessionFilter::default()
        };
        let mut by_key: BTreeMap<String, Project> = BTreeMap::new();
        let mut real_paths = BTreeMap::new();
        for s in select_sessions(&db, &filter)? {
            let mut path = s.project_path;
            let key = match (&path, scope.show_provider) {
                (Some(project), true) if !project.is_empty() => {
                    let real = real_paths.entry(project.clone()).or_insert_with(|| {
                        resolve_symlinks(Path::new(project)).map_or_else(|| project.clone(), |p| p.to_string_lossy().into_owned())
                    });
                    path = Some(real.clone());
                    real.clone()
                }
                _ => s.encoded_dir.unwrap_or(s.project_key),
            };
            let p = by_key.entry(key.clone()).or_insert_with(|| Project { key, path: None, sessions: 0, codex_sessions: 0, agy_sessions: 0, updated_at: i64::MIN });
            p.sessions += 1;
            p.codex_sessions += usize::from(s.id.provider() == Provider::Codex);
            p.agy_sessions += usize::from(s.id.provider() == Provider::Agy);
            p.updated_at = p.updated_at.max(s.updated_at);
            if p.path.is_none() {
                p.path = path;
            }
        }
        let mut projects: Vec<Project> = by_key.into_values().collect();
        projects.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then_with(|| a.shown_path().cmp(b.shown_path())));
        let total = projects.len();
        if args.limit > 0 {
            projects.truncate(args.limit);
        }
        let shown = projects.len();
        let elapsed_ms = started.elapsed().as_millis();
        if args.json {
            let mut meta = json!({
                "command": "projects",
                "range": range.json(),
                "excluded_session": excluded.iter().find(|id| id.provider() == Provider::Claude),
                "index_refresh": refresh.as_str(),
                "elapsed_ms": elapsed_ms,
                "total": total,
                "shown": shown,
                "truncated": shown < total,
            });
            scope.json_meta(&mut meta, Some(&excluded));
            let results: Vec<Value> = projects
                .iter()
                .map(|p| {
                    let mut value = json!({
                        "project_path": p.path,
                        "project": p.name(),
                        "project_key": p.key,
                        "sessions": p.sessions,
                        "updated_at": rfc3339(p.updated_at),
                    });
                    if scope.show_provider {
                        let claude = p.sessions - p.codex_sessions - p.agy_sessions;
                        value["sessions_by_provider"] = if scope.show_agy {
                            json!({ "claude": claude, "codex": p.codex_sessions, "agy": p.agy_sessions })
                        } else {
                            json!({ "claude": claude, "codex": p.codex_sessions })
                        };
                    }
                    value
                })
                .collect();
            return self.write_json(&json!({ "meta": meta, "results": results }));
        }
        let mut head = plural(total, "project", "projects");
        if shown < total {
            head.push_str(&format!(" (showing {shown})"));
        }
        writeln!(self.out, "{head} · {} · {:.2}s", range.label, elapsed_ms as f64 / 1000.0)?;
        let width = projects.iter().map(|p| p.sessions.to_string().len()).max().unwrap_or(0).max(3);
        for p in &projects {
            let noun = if p.sessions == 1 { "session" } else { "sessions" };
            let sources = if scope.show_provider {
                let claude = p.sessions - p.codex_sessions - p.agy_sessions;
                if scope.show_agy {
                    format!("  (claude {claude}, codex {}, agy {})", p.codex_sessions, p.agy_sessions)
                } else {
                    format!("  (claude {claude}, codex {})", p.codex_sessions)
                }
            } else {
                String::new()
            };
            writeln!(self.out, "{}  {:>width$} {noun:<8}  {}{sources}", fmt_datetime(Some(p.updated_at)), p.sessions, p.shown_path())?;
        }
        if shown < total {
            writeln!(self.out, "showing {shown} of {total} projects, use -n for more")?;
        }
        Ok(())
    }
}
