//! `asm git`: hooks that name the agent session in each commit and save its text (`archive`).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use agent_session_core::archive::{Archive, RecordState, Saved, Stamp};
use agent_session_core::claude::paths::home_dir;
use agent_session_core::model::Provider;
use agent_session_core::session_env::{self, AgentSession};
use agent_session_core::transcript::{TranscriptOptions, resolve_transcript};
use anyhow::{Context, Result, bail, ensure};
use clap::{Subcommand, ValueEnum};
use std::io::Write;

use crate::App;

const HOMEPAGE: &str = "https://github.com/reorx/agent-session-manager";
/// Hooks in the configuration came with this version of Git.
const MIN_GIT: (u32, u32) = (2, 54);
/// The names of the hooks in Git's configuration and the event of each.
const HOOKS: [(&str, Event); 2] = [("asm-trailer", Event::PrepareCommitMsg), ("asm-archive", Event::PostCommit)];
/// Agents keep their records for about this long.
const RECORD_LIFE: Duration = Duration::from_secs(31 * 24 * 3600);
/// How many other sessions one commit brings up to date, to keep commits quick.
const REFRESH_LIMIT: usize = 5;

#[derive(Subcommand)]
pub enum GitCmd {
    /// Turn the hooks on for every repository (global Git configuration)
    Install,
    /// Remove the hooks from the global Git configuration
    Uninstall,
    /// Turn the hooks back on in one repository
    Enable { repo: Option<PathBuf> },
    /// Turn the hooks off in one repository
    Disable { repo: Option<PathBuf> },
    /// Whether the hooks are installed and on in this repository
    Status { repo: Option<PathBuf> },
    /// What the installed hooks run
    #[command(hide = true)]
    Hook {
        event: Event,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Event {
    PrepareCommitMsg,
    PostCommit,
}

impl Event {
    fn as_str(self) -> &'static str {
        match self {
            Event::PrepareCommitMsg => "prepare-commit-msg",
            Event::PostCommit => "post-commit",
        }
    }
}

impl App {
    pub(crate) fn git(&mut self, cmd: GitCmd) -> Result<()> {
        match cmd {
            GitCmd::Install => self.install_hooks(),
            GitCmd::Uninstall => self.uninstall_hooks(),
            GitCmd::Enable { repo } => self.switch_repo(&repo_dir(repo), true),
            GitCmd::Disable { repo } => self.switch_repo(&repo_dir(repo), false),
            GitCmd::Status { repo } => self.hooks_status(&repo_dir(repo)),
            GitCmd::Hook { event, args } => {
                self.quiet = true;
                self.run_hook(event, &args)
            }
        }
    }

    fn install_hooks(&mut self) -> Result<()> {
        let version = git(Path::new("."), &["version"])?;
        ensure!(parse_version(&version).is_some_and(|v| v >= MIN_GIT), "hooks in the Git configuration need Git {}.{} or later, this is {version}", MIN_GIT.0, MIN_GIT.1);
        let exe = std::env::current_exe()?;
        for (name, event) in HOOKS {
            git(Path::new("."), &["config", "--global", "--replace-all", &format!("hook.{name}.event"), event.as_str()])?;
            git(Path::new("."), &["config", "--global", "--replace-all", &format!("hook.{name}.command"), &hook_command(&exe, &home_dir(), event)])?;
        }
        writeln!(self.out, "Installed for every repository. Turn one off with: asm git disable REPO")?;
        Ok(())
    }

    fn uninstall_hooks(&mut self) -> Result<()> {
        for (name, _) in HOOKS {
            if installed(name) {
                git(Path::new("."), &["config", "--global", "--remove-section", &format!("hook.{name}")])?;
            }
        }
        writeln!(self.out, "Uninstalled")?;
        Ok(())
    }

    fn switch_repo(&mut self, repo: &Path, on: bool) -> Result<()> {
        let root = repo_root(repo).with_context(|| format!("not in a Git repository: {}", repo.display()))?;
        for (name, _) in HOOKS {
            let key = format!("hook.{name}.enabled");
            if !on {
                git(repo, &["config", "--local", "--replace-all", &key, "false"])?;
            } else if git(repo, &["config", "--local", "--get-all", &key]).is_ok() {
                git(repo, &["config", "--local", "--unset-all", &key])?;
            }
        }
        writeln!(self.out, "{} in {root}", if on { "On" } else { "Off" })?;
        Ok(())
    }

    fn hooks_status(&mut self, repo: &Path) -> Result<()> {
        let all = HOOKS.iter().all(|(name, _)| installed(name));
        let repository = match repo_root(repo) {
            None => "none".to_string(),
            Some(root) => format!("{} ({root})", if all && HOOKS.iter().all(|(name, _)| enabled(repo, name)) { "on" } else { "off" }),
        };
        let archive = Archive::beside(&self.db_path);
        let n = archive.count()?;
        writeln!(self.out, "installed:  {}", if all { "yes" } else { "no" })?;
        writeln!(self.out, "repository: {repository}")?;
        writeln!(self.out, "saved:      {n} transcript{} in {}", if n == 1 { "" } else { "s" }, archive.root().display())?;
        Ok(())
    }

    fn run_hook(&self, event: Event, args: &[String]) -> Result<()> {
        let Some(session) = session_env::current() else { return Ok(()) };
        if replaying()? {
            return Ok(());
        }
        match event {
            Event::PrepareCommitMsg => add_trailers(Path::new(args.first().context("no message file")?), &session),
            Event::PostCommit => self.save_session(&session),
        }
    }

    fn save_session(&self, session: &AgentSession) -> Result<()> {
        let archive = Archive::beside(&self.db_path);
        if let Some(provider) = session.agent.provider() {
            let saved = self.locate_record(provider, &session.id).and_then(|record| self.save_record(&archive, provider, &session.id, record));
            if let Err(e) = saved {
                eprintln!("asm: the session's transcript is not saved: {e:#}");
            }
        }
        // sessions that went on after their last commit; whatever fails now is tried again later
        let changed = archive.recent(RECORD_LIFE)?.into_iter().filter(|s| s.session_id != session.id && s.record_state() == RecordState::Changed);
        for saved in changed.take(REFRESH_LIMIT) {
            let _ = self.refresh_saved(&archive, &saved);
        }
        Ok(())
    }

    fn locate_record(&self, provider: Provider, id: &str) -> Result<PathBuf> {
        match provider {
            Provider::Claude => resolve_transcript(&self.claude, None, id),
            Provider::Codex => self.codex.locate_rollout(id, None).map(|(path, _)| path).with_context(|| format!("no rollout of Codex thread {id}")),
            Provider::Agy => self.agy.locate_transcript(id).with_context(|| format!("no log of Antigravity conversation {id}")),
        }
    }

    /// Export `record` and save the text; returns it.
    fn save_record(&self, archive: &Archive, provider: Provider, id: &str, record: PathBuf) -> Result<String> {
        let stamp = Stamp::of(&record)?;
        let favorites = agent_session_core::config::favorites_dir(&self.db_path)?;
        let path = record.to_str().context("the record's path is not UTF-8")?;
        let text = self.recorded_transcript(path, Some(provider), &favorites, &TranscriptOptions::default())?.text;
        archive.save(&Saved { provider, session_id: id.to_string(), record, stamp }, &text)?;
        Ok(text)
    }

    pub(crate) fn refresh_saved(&self, archive: &Archive, saved: &Saved) -> Result<String> {
        self.save_record(archive, saved.provider, &saved.session_id, saved.record.clone())
    }
}

/// Git is making commits again that exist already: the session doing that is not their author.
fn replaying() -> Result<bool> {
    let dir = PathBuf::from(git(Path::new("."), &["rev-parse", "--absolute-git-dir"])?);
    Ok(["rebase-merge", "rebase-apply", "CHERRY_PICK_HEAD"].iter().any(|name| dir.join(name).exists()))
}

fn add_trailers(message: &Path, session: &AgentSession) -> Result<()> {
    let text = std::fs::read_to_string(message).with_context(|| format!("read {}", message.display()))?;
    // Trailers would make a commit of a message that is still empty, or refused for being so.
    // Comment lines start with `#` unless configured otherwise.
    if text.lines().all(|line| line.trim().is_empty() || line.starts_with('#')) || text.starts_with('\n') {
        return Ok(());
    }
    let (agent, id) = (session.agent.as_str(), &session.id);
    let read = match session.agent.provider() {
        Some(_) => format!("read with `asm transcript --provider {agent} {id}`"),
        None => format!("open with `{agent} --session {id}`"),
    };
    let message = message.to_str().context("the message file's path is not UTF-8")?;
    git(Path::new("."), &[
        "interpret-trailers", "--in-place", "--no-divider", "--if-exists", "addIfDifferent",
        "--trailer", &format!("Agent-Session: {agent} {id}"),
        "--trailer", &format!("Agent-Session-Via: asm ({HOMEPAGE}), {read}"),
        message,
    ])?;
    Ok(())
}

/// The shell command Git runs, with the hook's arguments in `$@`. It succeeds whatever happens:
/// a failing hook, or an `asm` that is gone, would stop every commit on this machine. A path in
/// the home directory is written with `$HOME`, as Git configurations are shared between machines.
fn hook_command(exe: &Path, home: &Path, event: Event) -> String {
    let quote = |path: &Path| path.display().to_string().replace('\\', "\\\\").replace('"', "\\\"").replace('$', "\\$").replace('`', "\\`");
    let exe = match exe.strip_prefix(home) {
        Ok(rest) => format!("\"$HOME/{}\"", quote(rest)),
        Err(_) => format!("\"{}\"", quote(exe)),
    };
    format!("[ ! -x {exe} ] || {exe} git hook {} \"$@\" || true", event.as_str())
}

fn repo_dir(repo: Option<PathBuf>) -> PathBuf {
    repo.unwrap_or_else(|| PathBuf::from("."))
}

fn repo_root(dir: &Path) -> Option<String> {
    git(dir, &["rev-parse", "--show-toplevel"]).or_else(|_| git(dir, &["rev-parse", "--absolute-git-dir"])).ok()
}

fn installed(name: &str) -> bool {
    git(Path::new("."), &["config", "--global", "--get", &format!("hook.{name}.command")]).is_ok()
}

/// What Git itself goes by: the last `enabled` of any scope, on when there is none.
fn enabled(repo: &Path, name: &str) -> bool {
    git(repo, &["config", "--type=bool", "--get", &format!("hook.{name}.enabled")]).map_or(true, |value| value != "false")
}

fn parse_version(text: &str) -> Option<(u32, u32)> {
    let mut numbers = text.strip_prefix("git version ")?.split('.');
    Some((numbers.next()?.parse().ok()?, numbers.next()?.parse().ok()?))
}

/// What `git` prints, trimmed; its stderr is the error when it fails.
fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().context("run git")?;
    if !out.status.success() {
        bail!("git {}: {}", args[0], String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hook_command_finds_asm_in_any_home_and_survives_odd_paths() {
        let command = hook_command(Path::new("/Users/me/.local/bin/asm"), Path::new("/Users/me"), Event::PostCommit);
        assert_eq!(command, "[ ! -x \"$HOME/.local/bin/asm\" ] || \"$HOME/.local/bin/asm\" git hook post-commit \"$@\" || true");
        let command = hook_command(Path::new("/opt/a \"$b/asm"), Path::new("/Users/me"), Event::PrepareCommitMsg);
        assert!(command.starts_with("[ ! -x \"/opt/a \\\"\\$b/asm\" ] || "), "{command}");
    }

    #[test]
    fn versions_of_git() {
        assert_eq!(parse_version("git version 2.54.0 (Apple Git-157)"), Some((2, 54)));
        assert_eq!(parse_version("git version 3.0.rc1"), Some((3, 0)));
        assert!(parse_version("git version 2.9.1").unwrap() < MIN_GIT);
        assert_eq!(parse_version("something else"), None);
    }
}
