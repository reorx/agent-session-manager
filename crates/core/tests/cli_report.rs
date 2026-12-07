//! `asm report` as a command: what `--no-scan` may touch, and the weeks it refuses.

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use assert_cmd::Command;

/// A sandbox with one Claude session that spent something in 2026-W49, and nothing else.
struct Sandbox {
    tmp: tempfile::TempDir,
}

impl Sandbox {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("claude/projects/-w-alpha");
        std::fs::create_dir_all(&project).unwrap();
        let id = "11111111-1111-1111-1111-111111111111";
        let lines = [
            format!(r#"{{"type":"user","uuid":"u1","sessionId":"{id}","cwd":"/w/alpha","timestamp":"2026-12-01T10:00:00.000Z","message":{{"role":"user","content":"hello"}}}}"#),
            format!(r#"{{"type":"assistant","uuid":"a1","parentUuid":"u1","sessionId":"{id}","cwd":"/w/alpha","timestamp":"2026-12-01T10:00:05.000Z","message":{{"id":"msg_1","role":"assistant","model":"claude-opus-5-5","content":[{{"type":"text","text":"hi"}}],"usage":{{"input_tokens":1000,"output_tokens":200,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}}}}"#),
        ];
        std::fs::write(project.join(format!("{id}.jsonl")), lines.join("\n") + "\n").unwrap();
        Sandbox { tmp }
    }

    fn data(&self) -> PathBuf {
        self.tmp.path().join("data")
    }

    fn asm(&self, db_dir: &Path, args: &[&str]) -> std::process::Output {
        let mut cmd = Command::cargo_bin("asm").unwrap();
        cmd.env("ASM_CLAUDE_DIR", self.tmp.path().join("claude"))
            .env("ASM_CODEX_DIR", self.tmp.path().join("no-codex"))
            .env("ASM_AGY_DIR", self.tmp.path().join("no-agy"))
            .env("ASM_DB", db_dir.join("index.sqlite"))
            .env_remove("CODEX_SQLITE_HOME")
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("ASM_FAVORITES_DIR")
            .env_remove("ANTIGRAVITY_APP_DATA_DIR")
            .args(args);
        cmd.output().unwrap()
    }

    /// The report's JSON, the command having succeeded.
    fn json(&self, db_dir: &Path, args: &[&str]) -> serde_json::Value {
        let out = self.asm(db_dir, args);
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        serde_json::from_slice(&out.stdout).unwrap()
    }
}

/// Every file under `dir` with its content; `-shm` files are SQLite's shared memory, not data.
fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let Ok(entries) = std::fs::read_dir(dir) else { return BTreeMap::new() };
    entries
        .map(|e| e.unwrap().path())
        .filter(|p| p.is_file() && !p.to_string_lossy().ends_with("-shm"))
        .map(|p| (p.file_name().unwrap().to_string_lossy().into_owned(), std::fs::read(&p).unwrap()))
        .collect()
}

/// A copy of `from`'s files accepted by `keep`, then made read-only, directory included.
fn read_only_copy(from: &Path, to: &Path, keep: impl Fn(&str) -> bool) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_file() && keep(&name) {
            std::fs::copy(&path, to.join(&name)).unwrap();
            std::fs::set_permissions(to.join(&name), std::fs::Permissions::from_mode(0o444)).unwrap();
        }
    }
    std::fs::set_permissions(to, std::fs::Permissions::from_mode(0o555)).unwrap();
}

fn writable(dir: &Path) {
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755)).unwrap();
}

const WEEK: [&str; 5] = ["report", "--week", "2026-W49", "--json", "--no-scan"];

#[test]
fn no_scan_on_a_missing_index_creates_nothing() {
    let sb = Sandbox::new();
    let report = sb.json(&sb.data(), &WEEK);
    assert_eq!(report["meta"]["missing"], serde_json::json!(["claude_ledger", "codex_ledger", "agy_ledger", "index"]));
    assert_eq!(report["overview"]["total_calls"], 0);
    assert!(!sb.data().exists(), "{:?}", files(&sb.data()).keys());

    // writing the page creates the page, and no database
    let page = sb.tmp.path().join("out/page.html");
    let out = sb.asm(&sb.data(), &["report", "--week", "2026-W49", "--no-scan", "--out", page.to_str().unwrap()]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(page.exists() && !sb.data().exists());
}

#[test]
fn no_scan_reads_a_read_only_index_and_changes_no_database() {
    let sb = Sandbox::new();
    // a scan builds the index and the ledgers
    let built = sb.json(&sb.data(), &["report", "--week", "2026-W49", "--json"]);
    assert_eq!(built["overview"]["total_calls"], 1);
    let before = files(&sb.data());
    let again = sb.json(&sb.data(), &WEEK);
    assert_eq!(again["overview"], built["overview"]);
    assert_eq!(files(&sb.data()), before, "--no-scan wrote a database");

    // with whatever SQLite left beside the databases, and without any of it
    let keeps: [(&str, fn(&str) -> bool); 2] = [("all", |_| true), ("bare", |n| n.ends_with(".sqlite"))];
    for (name, keep) in keeps {
        let dir = sb.tmp.path().join(name);
        read_only_copy(&sb.data(), &dir, keep);
        let kept = files(&dir);
        let out = sb.asm(&dir, &WEEK);
        let unchanged = files(&dir);
        writable(&dir);
        assert!(out.status.success(), "{name}: {}", String::from_utf8_lossy(&out.stderr));
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(report["overview"], built["overview"], "{name}");
        assert_eq!(report["meta"]["missing"], built["meta"]["missing"], "{name}");
        assert_eq!(unchanged, kept, "{name}");
    }
}

#[test]
fn a_redacted_report_has_its_own_file_beside_the_plain_one() {
    let sb = Sandbox::new();
    let reports = sb.data().join("reports");
    let printed = |args: &[&str]| {
        let out = sb.asm(&sb.data(), args);
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        PathBuf::from(String::from_utf8_lossy(&out.stdout).lines().next().unwrap())
    };
    assert_eq!(printed(&["report", "--week", "2026-W49"]), reports.join("weekly-2026-W49.html"));
    assert_eq!(printed(&["report", "--week", "2026-W49", "--no-scan", "--redact"]), reports.join("weekly-2026-W49-redacted.html"));
    let plain = std::fs::read_to_string(reports.join("weekly-2026-W49.html")).unwrap();
    assert!(plain.contains("alpha"), "the plain one is not replaced by the redacted one");
    // --out is where it goes, redacted or not
    let page = sb.tmp.path().join("share.html");
    assert_eq!(printed(&["report", "--week", "2026-W49", "--no-scan", "--redact", "--out", page.to_str().unwrap()]), page);
}

#[test]
fn a_week_that_has_not_started_exits_as_an_invalid_option() {
    let sb = Sandbox::new();
    for args in [["--week", "9999-W52"], ["--date", "9999-01-04"]] {
        let out = sb.asm(&sb.data(), &["report", args[0], args[1], "--no-scan", "--json"]);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(error.contains("not started"), "{error}");
        assert!(out.stdout.is_empty());
    }
    // it is refused before the index is touched
    let out = sb.asm(&sb.data(), &["report", "--week", "9999-W52"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(!sb.data().exists());
}
