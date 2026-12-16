//! `asm git`: commits carry the agent session that made them, and its text outlives the agent's
//! own record. Every test drives real `git commit`s in a throw-away repository whose global
//! configuration and home are in the sandbox.
mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use common::*;

const CODEX_THREAD: &str = "019a0041-c0de-7000-8000-000000000041";
const SESSION_VARS: [&str; 5] = ["CLAUDE_CODE_SESSION_ID", "CODEX_THREAD_ID", "ANTIGRAVITY_CONVERSATION_ID", "PI_SESSION_ID", "CLAUDE_PID"];

struct Repo {
    sb: Sandbox,
    codex: PathBuf,
    dir: PathBuf,
}

impl Repo {
    /// A repository with one commit of a person, the hooks installed.
    fn new() -> Repo {
        let sb = sandbox();
        let codex = sb.tmp.path().join("codex");
        codex_copy("codex_history", &codex);
        let dir = sb.tmp.path().join("repo with space");
        fs::create_dir_all(&dir).unwrap();
        let repo = Repo { sb, codex, dir };
        repo.ok(repo.git(&["config", "--global", "user.name", "t"]));
        repo.ok(repo.git(&["config", "--global", "user.email", "t@example.com"]));
        repo.ok(repo.git(&["init", "-q", "-b", "master"]));
        repo.ok(repo.asm(&["git", "install"]));
        repo.commit("root", None);
        repo
    }

    fn env(&self, cmd: &mut Command) {
        for var in SESSION_VARS {
            cmd.env_remove(var);
        }
        for (var, _) in std::env::vars_os() {
            if var.to_string_lossy().starts_with("GIT_") {
                cmd.env_remove(var);
            }
        }
        cmd.current_dir(&self.dir)
            .env("HOME", self.sb.tmp.path())
            .env("GIT_CONFIG_GLOBAL", self.sb.tmp.path().join("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("ASM_CLAUDE_DIR", self.sb.root())
            .env("ASM_CODEX_DIR", &self.codex)
            .env("ASM_AGY_DIR", NO_AGY)
            .env("ASM_DB", self.sb.db_path())
            .env_remove("CODEX_SQLITE_HOME")
            .env_remove("ASM_FAVORITES_DIR");
    }

    fn git(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new("git");
        self.env(&mut cmd);
        cmd.args(args);
        cmd
    }

    fn asm(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_asm"));
        self.env(&mut cmd);
        cmd.args(args);
        cmd
    }

    fn run(&self, mut cmd: Command) -> Output {
        cmd.output().unwrap()
    }

    fn ok(&self, cmd: Command) -> String {
        let shown = format!("{cmd:?}");
        let out = self.run(cmd);
        assert!(out.status.success(), "{shown}\n{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    }

    /// Commit a new file with message `msg`, as the agent whose variable is given.
    fn commit(&self, msg: &str, agent: Option<(&str, &str)>) {
        fs::write(self.dir.join(format!("{}.txt", msg.len())), msg).unwrap();
        self.ok(self.git(&["add", "-A"]));
        self.ok(self.as_agent(&["commit", "-q", "--allow-empty", "-m", msg], agent));
    }

    fn as_agent(&self, args: &[&str], agent: Option<(&str, &str)>) -> Command {
        let mut cmd = self.git(args);
        cmd.envs(agent);
        cmd
    }

    fn message(&self, rev: &str) -> String {
        self.ok(self.git(&["log", "-1", "--format=%B", rev])).trim_end().to_string()
    }

    fn sessions(&self, rev: &str) -> String {
        self.ok(self.git(&["log", "-1", "--format=%(trailers:key=Agent-Session,valueonly,separator=%x2C)", rev])).trim().to_string()
    }

    fn saved(&self, provider: &str, id: &str) -> PathBuf {
        self.sb.tmp.path().join("transcripts").join(provider).join(format!("{id}.txt"))
    }

    fn claude_record(&self) -> PathBuf {
        self.sb.transcript(ALPHA, S1)
    }
}

fn claude(id: &str) -> Option<(&'static str, &str)> {
    Some(("CLAUDE_CODE_SESSION_ID", id))
}

fn say(path: &Path, prompt: &str, reply: &str) {
    let user = serde_json::json!({"type":"user", "uuid": prompt, "message":{"content":prompt}});
    let agent = serde_json::json!({"type":"assistant", "uuid": reply, "parentUuid": prompt, "message":{"content":[{"type":"text","text":reply}], "stop_reason":"end_turn"}});
    append(path, &format!("{user}\n{agent}\n"));
}

#[test]
fn an_agent_s_commit_names_its_session_and_how_to_read_it() {
    let r = Repo::new();
    r.commit("fix it\n\nwhy\n---\nmore", claude(S1));
    assert_eq!(
        r.message("HEAD"),
        format!(
            "fix it\n\nwhy\n---\nmore\n\nAgent-Session: claude {S1}\nAgent-Session-Via: asm (https://github.com/reorx/agent-session-manager), read with `asm transcript --provider claude {S1}`"
        )
    );
    r.commit("with codex", Some(("CODEX_THREAD_ID", CODEX_THREAD)));
    assert_eq!(r.sessions("HEAD"), format!("codex {CODEX_THREAD}"));
    r.commit("with pi", Some(("PI_SESSION_ID", "019a-pi")));
    assert_eq!(r.sessions("HEAD"), "pi 019a-pi");
    assert!(r.message("HEAD").contains("`pi --session 019a-pi`"));
}

#[test]
fn a_person_s_commit_and_an_empty_message_are_left_alone() {
    let r = Repo::new();
    assert_eq!(r.message("HEAD"), "root");
    assert!(!r.sb.tmp.path().join("transcripts").exists());
    let out = r.run(r.as_agent(&["commit", "--allow-empty", "-m", ""], claude(S1)));
    assert!(!out.status.success(), "Git still refuses an empty message");
    assert_eq!(r.message("HEAD"), "root");
}

#[test]
fn an_id_that_is_not_a_plain_name_is_ignored() {
    let r = Repo::new();
    for id in ["../../evil", "a b", "x\ny", ""] {
        r.commit("odd id", claude(id));
        assert_eq!(r.message("HEAD"), "odd id", "{id:?}");
    }
    assert!(!r.sb.tmp.path().join("transcripts").exists());
}

#[test]
fn amending_adds_another_session_once_and_replays_add_none() {
    let r = Repo::new();
    r.commit("work", claude(S1));
    r.ok(r.as_agent(&["commit", "-q", "--amend", "--no-edit"], claude(S1)));
    assert_eq!(r.sessions("HEAD"), format!("claude {S1}"));
    r.ok(r.as_agent(&["commit", "-q", "--amend", "--no-edit"], claude(S2)));
    assert_eq!(r.sessions("HEAD"), format!("claude {S1},claude {S2}"));

    r.ok(r.git(&["checkout", "-q", "-b", "topic", "HEAD~1"]));
    r.commit("on the topic", claude(S1));
    r.ok(r.as_agent(&["rebase", "-q", "master"], claude(S3)));
    assert_eq!(r.sessions("HEAD"), format!("claude {S1}"), "rebase");
    r.ok(r.git(&["checkout", "-q", "-b", "pick", "master~1"]));
    r.ok(r.as_agent(&["cherry-pick", "topic"], claude(S3)));
    assert_eq!(r.sessions("HEAD"), format!("claude {S1}"), "cherry-pick");
    r.ok(r.as_agent(&["revert", "--no-edit", "HEAD"], claude(S3)));
    assert_eq!(r.sessions("HEAD"), format!("claude {S3}"), "a revert is work of its own");
}

#[test]
fn the_saved_text_is_the_export_and_outlives_the_agent_s_record() {
    let r = Repo::new();
    let live = r.ok(r.asm(&["transcript", S1]));
    r.commit("work", claude(S1));
    assert_eq!(fs::read_to_string(r.saved("claude", S1)).unwrap(), live);

    fs::remove_file(r.claude_record()).unwrap();
    assert_eq!(r.ok(r.asm(&["transcript", S1])), live);
    assert_eq!(r.ok(r.asm(&["transcript", "--provider", "claude", S1])), live);
    assert_eq!(r.ok(r.asm(&["transcript", "11111111"])), live, "a prefix");
    assert!(!r.run(r.asm(&["transcript", "--provider", "codex", S1])).status.success());

    let out = r.run(r.asm(&["transcript", S1, "--tools"]));
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(err.contains("only the saved text is left") && err.contains(r.saved("claude", S1).to_str().unwrap()), "{err}");
}

#[test]
fn a_codex_thread_is_saved_like_a_claude_session() {
    let r = Repo::new();
    let live = r.ok(r.asm(&["transcript", "--provider", "codex", CODEX_THREAD]));
    r.commit("work", Some(("CODEX_THREAD_ID", CODEX_THREAD)));
    assert_eq!(fs::read_to_string(r.saved("codex", CODEX_THREAD)).unwrap(), live);
    fs::remove_dir_all(&r.codex).unwrap();
    assert_eq!(r.ok(r.asm(&["transcript", CODEX_THREAD])), live);
}

#[test]
fn what_is_said_after_the_commit_is_saved_when_read_and_by_later_commits() {
    let r = Repo::new();
    r.commit("work", claude(S1));
    say(&r.claude_record(), "one more thing", "done, by reading");
    assert!(r.ok(r.asm(&["transcript", S1])).contains("done, by reading"));
    assert!(fs::read_to_string(r.saved("claude", S1)).unwrap().contains("done, by reading"));

    say(&r.claude_record(), "and another", "done, by a later commit");
    r.commit("other work", claude(S2));
    assert!(fs::read_to_string(r.saved("claude", S1)).unwrap().contains("done, by a later commit"));
}

#[test]
fn the_saved_text_is_read_before_the_agent_s_record() {
    let r = Repo::new();
    r.commit("work", claude(S1));
    fs::write(r.saved("claude", S1), "the saved copy\n").unwrap();
    assert_eq!(r.ok(r.asm(&["transcript", S1])), "the saved copy\n");
    assert!(r.ok(r.asm(&["transcript", S1, "--outline"])) != "the saved copy\n", "reading options use the record");
}

#[test]
fn a_prefix_shared_by_a_record_and_a_saved_text_is_ambiguous() {
    let r = Repo::new();
    fs::remove_file(r.sb.root().join("history.jsonl")).unwrap();
    r.commit("work", claude(S1));
    fs::rename(r.claude_record(), r.sb.transcript(ALPHA, "11111111-ffff-4bbb-8ccc-000000000009")).unwrap();
    let out = r.run(r.asm(&["transcript", "11111111"]));
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains(S1), "names the saved one: {}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn a_session_asm_cannot_find_still_gets_its_trailer_and_the_commit_goes_through() {
    let r = Repo::new();
    r.commit("work", claude("99999999-aaaa-4bbb-8ccc-000000000009"));
    assert_eq!(r.sessions("HEAD"), "claude 99999999-aaaa-4bbb-8ccc-000000000009");
    // the directory for the texts cannot be made
    fs::write(r.sb.tmp.path().join("transcripts"), "in the way").unwrap();
    r.commit("more work", claude(S1));
    assert_eq!(r.sessions("HEAD"), format!("claude {S1}"));
}

#[test]
fn a_repository_can_opt_out_and_back_in_with_its_worktrees() {
    let r = Repo::new();
    let status = || r.ok(r.asm(&["git", "status"]));
    assert!(status().contains("installed:  yes") && status().contains("repository: on ("), "{}", status());
    r.ok(r.asm(&["git", "disable"]));
    assert!(status().contains("repository: off ("), "{}", status());
    r.commit("quiet", claude(S1));
    assert_eq!(r.sessions("HEAD"), "");
    assert!(!r.saved("claude", S1).exists());
    let wt = r.sb.tmp.path().join("wt");
    r.ok(r.git(&["worktree", "add", "-q", wt.to_str().unwrap()]));
    assert!(r.ok(r.asm(&["git", "status", wt.to_str().unwrap()])).contains("repository: off ("));

    r.ok(r.asm(&["git", "enable", wt.to_str().unwrap()]));
    r.commit("loud again", claude(S1));
    assert_eq!(r.sessions("HEAD"), format!("claude {S1}"));
    assert!(status().contains("1 transcript in "), "{}", status());
    assert!(r.ok(r.asm(&["git", "status", r.sb.tmp.path().to_str().unwrap()])).contains("repository: none"));
}

#[test]
fn installing_keeps_other_settings_and_repository_hooks_and_uninstalling_removes_only_its_own() {
    let r = Repo::new();
    r.ok(r.asm(&["git", "install"])); // twice: no duplicate entries
    assert_eq!(r.ok(r.git(&["config", "--global", "--get-all", "hook.asm-trailer.event"])), "prepare-commit-msg\n");
    let hooks = r.dir.join(".husky");
    fs::create_dir(&hooks).unwrap();
    fs::write(hooks.join("pre-commit"), "#!/bin/sh\ntouch ran-husky\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(hooks.join("pre-commit"), fs::Permissions::from_mode(0o755)).unwrap();
    r.ok(r.git(&["config", "core.hooksPath", ".husky"]));
    r.commit("both", claude(S1));
    assert!(r.dir.join("ran-husky").exists());
    assert_eq!(r.sessions("HEAD"), format!("claude {S1}"));

    r.ok(r.asm(&["git", "uninstall"]));
    r.ok(r.asm(&["git", "uninstall"])); // nothing left to remove is fine
    assert!(r.ok(r.asm(&["git", "status"])).contains("installed:  no"));
    assert_eq!(r.ok(r.git(&["config", "--global", "user.name"])), "t\n");
    r.commit("plain", claude(S1));
    assert_eq!(r.sessions("HEAD"), "");
}

#[test]
fn a_missing_asm_does_not_stop_commits() {
    let r = Repo::new();
    let command = r.ok(r.git(&["config", "--global", "hook.asm-trailer.command"]));
    let gone = command.trim_end().replace(env!("CARGO_BIN_EXE_asm"), "/nonexistent/asm");
    assert_ne!(gone, command.trim_end());
    r.ok(r.git(&["config", "--global", "hook.asm-trailer.command", &gone]));
    let out = r.run(r.as_agent(&["commit", "-q", "--allow-empty", "-m", "still works"], claude(S1)));
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
    assert_eq!(r.message("HEAD"), "still works");
}
