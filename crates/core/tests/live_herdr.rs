//! `live::herdr` against a fake `herdr` script: only that is run here, never the real herdr.
//! The recorded output is `tests/fixtures/live/herdr_agent_list.json`.

use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use agent_session_core::live::herdr::{AgentKind, Herdr, parse_agents};

fn recorded() -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/live/herdr_agent_list.json")).unwrap()
}

/// A script named `herdr` in `dir`.
fn fake(dir: &Path, body: &str) -> PathBuf {
    let path = dir.join("herdr");
    std::fs::write(&path, format!("#!/bin/bash\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

#[test]
fn the_recorded_list_tells_the_agents_apart_by_their_own_field() {
    let agents = parse_agents(&recorded()).unwrap();
    let kinds: Vec<_> = agents.iter().map(|a| (a.kind.clone(), a.status.as_str(), a.session_id.is_some())).collect();
    assert_eq!(
        kinds,
        [
            (AgentKind::Claude, "idle", true),
            (AgentKind::Claude, "working", true),
            (AgentKind::Claude, "done", true),
            (AgentKind::Codex, "done", true),
            // a Codex and an Antigravity pane herdr does not know the session of: no `agent_session`
            (AgentKind::Codex, "idle", false),
            (AgentKind::Agy, "done", false),
        ]
    );
    assert_eq!(agents[0].pane_id, "w1:p1");
    assert_eq!(agents[0].session_id.as_deref(), Some("aaaaaaaa-0000-4000-8000-000000001001"));
    assert!(agents[0].focused && !agents[1].focused);
}

#[test]
fn the_parser_is_lenient() {
    assert!(parse_agents("not json").is_err());
    assert!(parse_agents(r#"{"result":{}}"#).is_err());
    let agents = parse_agents(r#"{"result":{"agents":[{"pane_id":"a"},{"agent":"claude"},{"pane_id":"b","agent_session":{"agent":"claude","value":"x"},"focused":"yes"},{"pane_id":"c","agent":"gemini"}]}}"#).unwrap();
    // the one without a pane id is gone; the rest take what there is
    assert_eq!(agents.len(), 3);
    assert_eq!(agents[0].kind, AgentKind::Other(String::new()));
    assert_eq!(agents[1].kind, AgentKind::Claude, "the session's own `agent` when the top level has none");
    assert_eq!((agents[1].session_id.as_deref(), agents[1].focused), (Some("x"), false));
    assert_eq!(agents[2].kind, AgentKind::Other("gemini".into()));
}

#[test]
fn agents_come_from_the_list_command() {
    let dir = tempfile::tempdir().unwrap();
    let list = dir.path().join("list.json");
    std::fs::write(&list, recorded()).unwrap();
    let path = fake(dir.path(), &format!("[ \"$1 $2\" = \"agent list\" ] && cat '{}' || exit 3", list.display()));
    let agents = Herdr::new(path).agents().unwrap();
    assert_eq!(agents.len(), 6);
}

#[test]
fn focus_passes_the_pane_and_reports_a_refusal() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.log");
    let path = fake(dir.path(), &format!("echo \"$@\" >> '{}'\n[ \"$3\" = gone ] && {{ echo 'no such pane' >&2; exit 1; }}\nexit 0", log.display()));
    let herdr = Herdr::new(path);
    herdr.focus("w1:p3").unwrap();
    let err = herdr.focus("gone").unwrap_err().to_string();
    assert!(err.contains("no such pane"), "{err}");
    assert_eq!(std::fs::read_to_string(log).unwrap(), "agent focus w1:p3\nagent focus gone\n");
}

#[test]
fn a_command_that_hangs_is_given_up_on() {
    let dir = tempfile::tempdir().unwrap();
    let path = fake(dir.path(), "exec sleep 30");
    let herdr = Herdr::new(path).with_timeout(Duration::from_millis(150));
    let started = std::time::Instant::now();
    let err = herdr.agents().unwrap_err().to_string();
    assert!(err.contains("timed out"), "{err}");
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn a_process_left_holding_the_output_does_not_hang_the_call() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("background.pid");
    // herdr exits at once, but what it started keeps its stdout open
    let body = format!("sleep 20 &\necho $! > '{}'\necho '{{\"result\":{{\"agents\":[]}}}}'\nexit 0", pid_file.display());
    let herdr = Herdr::new(fake(dir.path(), &body)).with_timeout(Duration::from_secs(2));
    let started = std::time::Instant::now();
    let result = herdr.agents();
    let took = started.elapsed();
    let pid = std::fs::read_to_string(&pid_file).unwrap();
    std::process::Command::new("kill").arg(pid.trim()).status().unwrap();
    assert!(took < Duration::from_secs(10), "the 20 s sleep is not waited for: {took:?}");
    let err = result.unwrap_err().to_string();
    assert!(err.contains("timed out"), "{err}");
}

#[test]
fn output_larger_than_a_pipe_does_not_block_the_child() {
    let dir = tempfile::tempdir().unwrap();
    let path = fake(dir.path(), "head -c 300000 /dev/zero | tr '\\0' 'x'; exit 0");
    let err = Herdr::new(path).agents().unwrap_err().to_string();
    assert!(err.contains("not JSON"), "{err}");
}

#[test]
fn the_binary_is_found_in_the_configured_place_or_the_usual_ones() {
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    // nothing anywhere
    assert!(Herdr::locate_in(None, Some(&OsString::from(a.path())), &[b.path().to_path_buf()]).is_none());
    let in_b = fake(b.path(), "exit 0");
    assert!(Herdr::locate_in(None, Some(&OsString::from(a.path())), &[b.path().to_path_buf()]).is_some(), "an extra place");
    // PATH comes first
    let in_a = fake(a.path(), "exit 0");
    let found = Herdr::locate_in(None, Some(&OsString::from(a.path())), &[b.path().to_path_buf()]).unwrap();
    assert!(format!("{found:?}").contains(&in_a.display().to_string()));
    // a configured path is used as it is, and only if it exists
    assert!(Herdr::locate_in(Some(&in_b), None, &[]).is_some());
    assert!(Herdr::locate_in(Some(&a.path().join("missing")), Some(&OsString::from(a.path())), &[]).is_none(), "no fallback to others");
}
