//! `live::procs`: pid files, whether their processes are alive, and the terminal of a herdr client.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use agent_session_core::live::procs::{LiveStatus, PidFile, ProcInfo, TerminalHint, is_alive, process_table, read_pid_files, start_time_ms, terminal_of};

fn fixture_sessions() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/live/sessions")
}

fn by_pid(files: &[PidFile], pid: u32) -> Option<&PidFile> {
    files.iter().find(|f| f.pid == pid)
}

#[test]
fn only_interactive_command_line_sessions_are_read() {
    let files = read_pid_files(&fixture_sessions());
    let pids: Vec<u32> = files.iter().map(|f| f.pid).collect();
    // 1002 is an SDK process, 1004 a daemon, 1008 has no session id, broken.json and the .key file are not pid files
    assert_eq!(pids, [1001, 1003, 1005, 1006, 1007, 1009, 1010]);
}

#[test]
fn the_status_is_what_the_file_says_and_unknown_when_it_does_not() {
    let files = read_pid_files(&fixture_sessions());
    let status = |pid| by_pid(&files, pid).unwrap().status;
    assert_eq!(status(1001), LiveStatus::Idle);
    assert_eq!(status(1003), LiveStatus::Idle, "shell: the turn is over, a background shell runs");
    assert_eq!(status(1005), LiveStatus::Waiting);
    assert_eq!(status(1006), LiveStatus::Busy);
    assert_eq!(status(1007), LiveStatus::Unknown, "an older Claude Code reports none");
    assert_eq!(status(1009), LiveStatus::Unknown, "a status this version does not know");
}

#[test]
fn missing_kind_entrypoint_and_cwd_are_not_held_against_a_file() {
    let files = read_pid_files(&fixture_sessions());
    let f = by_pid(&files, 1003).unwrap();
    assert_eq!(f.session_id, "aaaaaaaa-0000-4000-8000-000000001003");
    assert_eq!(f.name.as_deref(), Some("session-1003"));
    assert_eq!(f.started_at_ms, 1_795_576_207_534);
    assert_eq!(by_pid(&files, 1010).unwrap().cwd, "");
}

#[test]
fn a_directory_that_is_not_there_has_no_sessions() {
    assert!(read_pid_files(Path::new("/nonexistent/sessions")).is_empty());
}

#[test]
fn this_process_is_alive_only_by_its_own_start_time() {
    let pid = std::process::id();
    let started = start_time_ms(pid).expect("the start time of this process");
    assert!(is_alive(pid, started));
    assert!(is_alive(pid, started + 100_000), "the file is written a little after the start");
    assert!(!is_alive(pid, started + 3_600_000), "another process that got this pid later");
    assert!(!is_alive(pid, started - 3_600_000));
}

#[test]
fn a_process_that_has_exited_is_not_alive() {
    let mut child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
    let pid = child.id();
    let started = start_time_ms(pid).unwrap();
    assert!(is_alive(pid, started));
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(!is_alive(pid, started));
}

fn proc(pid: u32, ppid: u32, path: &str) -> ProcInfo {
    ProcInfo { pid, ppid, name: path.rsplit('/').next().unwrap().to_owned(), path: path.to_owned() }
}

const ITERM_SERVER: &str = "/Users/me/Library/Application Support/iTerm2/iTermServer-3.7.7";

#[test]
fn a_herdr_client_in_an_application_gives_that_application() {
    let procs = [
        proc(1, 0, "/sbin/launchd"),
        proc(50, 1, "/Applications/Ghostty.app/Contents/MacOS/ghostty"),
        proc(60, 50, "/usr/bin/login"),
        proc(61, 60, "/bin/zsh"),
        proc(62, 61, "/Users/me/.local/bin/herdr"),
    ];
    assert_eq!(terminal_of(&procs), Some(TerminalHint::Pid(50)));
}

#[test]
fn iterm_is_found_through_its_server_and_by_bundle_id() {
    // iTermServer's parent is launchd: the walk never reaches iTerm2.app
    let procs = [
        proc(1, 0, "/sbin/launchd"),
        proc(2555, 1, ITERM_SERVER),
        proc(2600, 2555, "/usr/bin/login"),
        proc(2601, 2600, "/bin/zsh"),
        proc(2602, 2601, "/Users/me/.local/bin/herdr"),
    ];
    assert_eq!(terminal_of(&procs), Some(TerminalHint::Bundle("com.googlecode.iterm2".into())));
}

#[test]
fn a_client_behind_a_remote_session_is_passed_over() {
    let procs = [
        proc(1, 0, "/sbin/launchd"),
        proc(25530, 1, "/opt/homebrew/bin/etterminal"),
        proc(25531, 25530, "/bin/zsh"),
        proc(25532, 25531, "/Users/me/.local/bin/herdr"),
        proc(2555, 1, ITERM_SERVER),
        proc(2601, 2555, "/bin/zsh"),
        proc(2602, 2601, "/Users/me/.local/bin/herdr"),
    ];
    // the ET client has the lower pid number... the other one is the one that has a window here
    assert_eq!(terminal_of(&procs), Some(TerminalHint::Bundle("com.googlecode.iterm2".into())));
    for remote in ["sshd", "mosh-server"] {
        let only_remote = [proc(1, 0, "/sbin/launchd"), proc(10, 1, &format!("/usr/sbin/{remote}")), proc(11, 10, "/Users/me/.local/bin/herdr")];
        assert_eq!(terminal_of(&only_remote), None, "{remote}");
    }
}

#[test]
fn the_server_and_other_programs_called_something_like_herdr_are_not_clients() {
    let procs = [
        proc(1, 0, "/sbin/launchd"),
        // the server: a daemon, its parent is launchd
        proc(4469, 1, "/Users/me/.local/bin/herdr"),
        proc(49859, 1, "/Users/me/Applications/Herdr.app/Contents/MacOS/Herdr"),
        proc(54480, 49859, "/Users/me/.local/bin/herdr-core"),
    ];
    assert_eq!(terminal_of(&procs), None);
}

// The real process table. A terminal that starts its shells through `login` (iTerm2,
// Terminal.app) has a process owned by root between the shell and the application.

#[test]
fn the_ancestors_of_this_process_reach_pid_1_unbroken() {
    let table = process_table();
    let by_pid: HashMap<u32, &ProcInfo> = table.iter().map(|p| (p.pid, p)).collect();
    let mut at = std::process::id();
    let mut chain = vec![at];
    while at != 1 {
        let proc = by_pid.get(&at).unwrap_or_else(|| panic!("pid {at} is missing from the table, walked {chain:?}"));
        at = proc.ppid;
        chain.push(at);
        assert!(chain.len() < 64, "{chain:?}");
    }
}

#[test]
fn processes_of_other_users_are_in_the_table() {
    // launchd is root's: the test does not run as root
    let table = process_table();
    let launchd = table.iter().find(|p| p.pid == 1).expect("pid 1");
    assert_eq!((launchd.ppid, launchd.name.as_str(), launchd.path.as_str()), (0, "launchd", "/sbin/launchd"));
}

#[test]
fn no_running_parent_is_missing_from_the_table() {
    let table = process_table();
    let pids: HashSet<u32> = table.iter().map(|p| p.pid).collect();
    // a parent that exited while the table was read does not count
    let running = |pid: u32| start_time_ms(pid).is_some() || Command::new("/bin/ps").args(["-p", &pid.to_string()]).output().unwrap().status.success();
    let broken: Vec<(u32, u32)> = table.iter().filter(|p| p.ppid > 0 && !pids.contains(&p.ppid) && running(p.ppid)).map(|p| (p.pid, p.ppid)).collect();
    assert!(broken.is_empty(), "(child, parent) pairs that break the walk: {broken:?}");
}

#[test]
fn a_process_between_with_nothing_but_its_parent_does_not_stop_the_walk() {
    // no path could be read for it: only its short name and its parent are known
    let mut login = proc(60, 50, "login");
    login.path = String::new();
    let procs = [
        proc(1, 0, "/sbin/launchd"),
        proc(50, 1, "/System/Applications/Utilities/Terminal.app/Contents/MacOS/Terminal"),
        login,
        proc(61, 60, "/bin/zsh"),
        proc(62, 61, "/Users/me/.local/bin/herdr"),
    ];
    assert_eq!(terminal_of(&procs), Some(TerminalHint::Pid(50)));
    // not in the table at all: the walk ends there rather than guess, and another client is tried
    let broken = [procs[0].clone(), procs[1].clone(), procs[3].clone(), procs[4].clone()];
    assert_eq!(terminal_of(&broken), None);
    let mut two = broken.to_vec();
    two.extend([proc(2555, 1, ITERM_SERVER), proc(2601, 2555, "/bin/zsh"), proc(2602, 2601, "/Users/me/.local/bin/herdr")]);
    assert_eq!(terminal_of(&two), Some(TerminalHint::Bundle("com.googlecode.iterm2".into())));
}

#[test]
fn a_loop_in_the_process_table_does_not_hang() {
    let procs = [proc(10, 11, "/bin/zsh"), proc(11, 10, "/bin/zsh"), proc(12, 10, "/Users/me/.local/bin/herdr")];
    assert_eq!(terminal_of(&procs), None);
}
