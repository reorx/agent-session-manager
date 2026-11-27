//! `index`, `stats` and the favorites commands: keeping the index and the favorite copies.

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};

use agent_session_core::agy::snapshot as agy_snapshot;
use agent_session_core::codex::snapshot;
use agent_session_core::format::human_size;
use agent_session_core::index::{AgyState, Db, ListFilter, Progress, ScanReport};
use agent_session_core::model::{Provider, Reader, SessionSummary};
use agent_session_core::favorites::{self, Trash};
use anyhow::{Result, anyhow, bail};

use crate::App;
use crate::agent::{ProviderArgs, resolve_id, usage};

impl App {
    pub(crate) fn favorite(&mut self, id: &str, source: ProviderArgs, remove: bool, yes: bool) -> Result<()> {
        use agent_session_core::config;
        let mut db = self.open_db(true)?;
        let scope = source.scope(&db)?;
        if scope.show_provider && id.trim().is_empty() { return Err(usage("ID is empty")); }
        let found = db.find_by_prefix_in(scope.provider, id)?;
        if !scope.show_provider && found.len() != 1 {
            bail!("session ID must match exactly one session");
        }
        let s = resolve_id(id, found, scope.show_provider, scope.show_agy)?;
        let root = config::favorites_dir(&self.db_path)?;
        match s.id.provider() {
            Provider::Claude => self.favorite_claude(&root, &s, remove, yes)?,
            Provider::Codex => self.favorite_codex(&db, &root, &s, remove, yes)?,
            Provider::Agy => self.favorite_agy(&root, &s, remove, yes)?,
        }
        self.refresh_with(&self.indexer_with_favorites(root), &mut db)?;
        writeln!(self.out, "{} {}", if remove { "Unfavorited" } else { "Favorited" }, scope.id_line(&s.id))?;
        Ok(())
    }

    fn favorite_claude(&self, root: &Path, s: &SessionSummary, remove: bool, yes: bool) -> Result<()> {
        let dir = s.encoded_dir.as_deref().unwrap_or_default();
        if remove {
            if !yes && !favorites::original_exists(&self.claude, dir, &s.id) { bail!("original is gone; use --yes to trash the last copy"); }
            favorites::remove(root, dir, &s.id, &Trash::from_env())?;
        } else {
            match s.locator().reader() {
                Reader::History => bail!("cannot favorite a history-only session"),
                Reader::Unsupported | Reader::CodexHistory | Reader::AgyTranscript | Reader::AgyHistory => bail!("favorites of {} sessions are not supported", s.id.provider().as_str()),
                Reader::Transcript => {}
            }
            favorites::save(root, s.locator().record_file().ok_or_else(|| anyhow!("no transcript"))?, dir, &s.id)?;
        }
        Ok(())
    }

    fn favorite_codex(&self, db: &Db, root: &Path, s: &SessionSummary, remove: bool, yes: bool) -> Result<()> {
        if !remove {
            let threads = db.list_sessions(&ListFilter { provider: Some(Provider::Codex), ..Default::default() })?;
            return snapshot::save(root, &self.codex, s, &threads).map(|_| ());
        }
        let view = s.history_view().ok_or_else(|| anyhow!("not a Codex favorite"))?;
        let favorite = view.snapshot.as_ref().ok_or_else(|| anyhow!("not a Codex favorite"))?;
        if !yes && !snapshot::original_exists(&self.codex, &view) {
            bail!("original is gone; use --yes to trash the last copy");
        }
        snapshot::remove_generation(root, &s.id, &favorite.generation, &Trash::from_env())
    }

    /// An agy conversation's package: its log and the media the log names (`agy::snapshot`, as
    /// the app saves it). The last copy is the package once agy no longer has the log it was
    /// saved from.
    fn favorite_agy(&self, root: &Path, s: &SessionSummary, remove: bool, yes: bool) -> Result<()> {
        if !remove {
            return agy_snapshot::save(root, &self.agy, s);
        }
        let saved = s.locator().snapshot().cloned().ok_or_else(|| anyhow!("not an agy favorite"))?;
        if !yes && !agy_snapshot::original_exists(&self.agy, &saved, &s.id) {
            bail!("original is gone; use --yes to trash the last copy");
        }
        agy_snapshot::remove_generation(root, &s.id, &saved.generation, &Trash::from_env())
    }

    pub(crate) fn favorites_dir(&mut self, path: Option<PathBuf>, reset: bool) -> Result<()> {
        use agent_session_core::{config, favorites};
        let old = config::favorites_dir(&self.db_path)?;
        if path.is_none() && !reset { writeln!(self.out, "{}", old.display())?; return Ok(()); }
        anyhow::ensure!(!config::environment_override(), "Favorites directory is controlled by ASM_FAVORITES_DIR");
        let new = config::canonical_root(&path.clone().unwrap_or_else(|| config::default_favorites_dir(&self.db_path)))?;
        let mut db = self.open_db(true)?;
        let report = favorites::migrate_with_commit(&old, &new, &self.claude, || db.transaction(|db| {
            db.set_meta("favorites_root", &config::canonical_root(&new.join("claude"))?.to_string_lossy())?;
            config::set_favorites_dir(&self.db_path, if reset { None } else { Some(&new) })
        }))?;
        self.refresh_with(&self.indexer_with_favorites(new.clone()), &mut db)?;
        writeln!(self.out, "{} (moved {}, skipped {})", new.display(), report.moved, report.skipped)?; Ok(())
    }

    /// Unlike the other commands, `index` fails when the app holds the write lock: writing the
    /// index is all it is for. It waits for another process's build like they do, though, except
    /// with `--rebuild`, which would drop that build.
    pub(crate) fn index(&mut self, rebuild: bool) -> Result<()> {
        let mut db = self.open_index()?;
        let indexer = self.indexer()?;
        let stderr_tty = std::io::stderr().is_terminal();
        let mut progress = |p: &Progress| {
            if stderr_tty {
                eprint!("\r{} {}/{}", p.phase, p.done, p.total);
                if p.phase == "done" {
                    eprintln!();
                }
            }
        };
        let report = match rebuild {
            true => indexer.rebuild(&mut db, &mut progress)?,
            false => crate::scan_after_any_build(&indexer, &mut db, &self.db_path, crate::BUILD_TIMEOUT, &mut progress)?,
        };
        let _snapshot = db.conn().unchecked_transaction()?;
        let has_codex = db.has_sessions_for(Provider::Codex)?;
        let has_agy = db.has_sessions_for(Provider::Agy)?;
        let agy_note = agy_state_note(&report, has_agy, self.agy.root());
        let show_agy = has_agy || agy_note.is_some();
        let mixed = has_codex || show_agy;
        let stats = match (has_codex, show_agy) {
            (_, true) => db.stats_for_providers(&[Provider::Claude, Provider::Codex, Provider::Agy])?,
            (true, false) => db.stats_for_providers(&[Provider::Claude, Provider::Codex])?,
            (false, false) => db.stats_for(crate::CLI_PROVIDER)?,
        };
        let stale = match report.files_stale {
            0 => String::new(),
            n => format!(", {n} indexed meanwhile by another process"),
        };
        writeln!(
            self.out,
            "{} files ({} new, {} appended, {} rebuilt, {} unchanged, {} missing{}), {} history sessions, {} parsed in {:.3}s (parse {:.3}s, write {:.3}s, history {:.3}s)",
            report.files_seen,
            report.files_parsed,
            report.files_appended,
            report.files_rebuilt,
            report.files_unchanged,
            report.files_missing,
            stale,
            report.history_sessions,
            human_size(report.bytes_parsed),
            report.elapsed.as_secs_f64(),
            report.elapsed_parse.as_secs_f64(),
            report.elapsed_write.as_secs_f64(),
            report.elapsed_history.as_secs_f64()
        )?;
        writeln!(self.out, "index: {} sessions, {} messages, {} projects, {} ({})", stats.sessions, stats.messages, stats.projects, human_size(stats.db_bytes), self.db_path.display())?;
        if mixed {
            self.provider_stats(&db, Provider::Claude, None)?;
            if has_codex {
                self.provider_stats(&db, Provider::Codex, None)?;
            }
            if show_agy {
                self.provider_stats(&db, Provider::Agy, agy_note.as_deref())?;
            }
        }
        Ok(())
    }

    pub(crate) fn stats(&mut self, source: ProviderArgs) -> Result<()> {
        let db = self.open_index()?;
        let _snapshot = db.conn().unchecked_transaction()?;
        let scope = source.scope(&db)?;
        let mut providers = vec![Provider::Claude];
        if scope.show_codex {
            providers.push(Provider::Codex);
        }
        if scope.show_agy {
            providers.push(Provider::Agy);
        }
        let s = match (scope.show_provider, scope.provider) {
            (true, None) => db.stats_for_providers(&providers)?,
            (true, Some(p)) => db.stats_for(Some(p))?,
            (false, _) => db.stats_for(crate::CLI_PROVIDER)?,
        };
        writeln!(self.out, "db: {}", self.db_path.display())?;
        writeln!(self.out, "sessions: {}", s.sessions)?;
        writeln!(self.out, "history only: {}", s.history_only)?;
        writeln!(self.out, "messages: {}", s.messages)?;
        writeln!(self.out, "projects: {}", s.projects)?;
        let files = match scope.provider {
            Some(provider) => provider_files(&db, provider, s.files)?,
            None if scope.show_provider => {
                let mut files = s.files;
                for provider in providers.iter().filter(|p| **p != Provider::Claude) {
                    files += provider_files(&db, *provider, 0)?;
                }
                files
            }
            None => s.files,
        };
        writeln!(self.out, "files: {files}")?;
        writeln!(self.out, "size: {}", human_size(s.db_bytes))?;
        if scope.show_provider {
            for provider in providers {
                if scope.provider.is_none_or(|selected| selected == provider) {
                    self.provider_stats(&db, provider, None)?;
                }
            }
        }
        Ok(())
    }

    /// One source's counts; `note`: how this refresh read agy's records, when not in full.
    fn provider_stats(&mut self, db: &Db, provider: Provider, note: Option<&str>) -> Result<()> {
        let s = db.stats_for(Some(provider))?;
        let missing = db.missing_records(provider)?;
        let files = provider_files(db, provider, s.files)?;
        let note = note.map(|n| format!(" · {n}")).unwrap_or_default();
        writeln!(self.out, "{}: {} sessions, {} history only, {} missing records, {} messages, {} projects, {} files{note}",
            provider.as_str(), s.sessions, s.history_only, missing, s.messages, s.projects, files)?;
        Ok(())
    }
}

/// A source's indexed record files: Claude's transcripts (`claude_files`, `IndexStats::files`),
/// Codex's rollouts, agy's conversation logs.
fn provider_files(db: &Db, provider: Provider, claude_files: usize) -> Result<usize> {
    match provider {
        Provider::Claude => Ok(claude_files),
        Provider::Codex => db.codex_rollout_count(),
        Provider::Agy => db.agy_log_count(),
    }
}

/// What `asm index` says on agy's line when this refresh could not read agy's records in full,
/// with the reason the app's status bar gives (`AgyState::unread_reason`). No root to read only
/// matters with agy rows: its folder gone, or (decision 40) left without any of agy's records.
fn agy_state_note(report: &ScanReport, has_agy: bool, root: &Path) -> Option<String> {
    let state = &report.agy.as_ref()?.state;
    if *state == AgyState::NoRoot {
        let what = if root.is_dir() { "its folder holds no agy records" } else { "its folder is missing" };
        return has_agy.then(|| format!("{what}; agy rows kept as they were"));
    }
    let why = state.unread_reason()?;
    let kept = match state {
        AgyState::Degraded(_) => "rows kept, new conversations added from brain/",
        _ => "agy rows kept as they were",
    };
    Some(format!("not fully read ({why}); {kept}"))
}
