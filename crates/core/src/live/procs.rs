//! The processes behind running sessions: Claude Code's pid files, whether those processes are
//! alive, and the terminal application a `herdr` client runs in.
//!
//! `~/.claude/sessions/<pid>.json` is not a documented format. Everything here is read leniently:
//! a file that does not parse, or lacks the pid or the session id, is skipped.

use std::collections::HashMap;
use std::ffi::c_void;
use std::path::Path;

use serde::Deserialize;

/// What a session is doing, as its process says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveStatus {
    /// The turn is over and it waits for the user (`idle`; `shell`: a background shell still runs).
    Idle,
    /// Stopped at a permission prompt or a question.
    Waiting,
    /// Answering or running tools: the cache stays warm by itself.
    Busy,
    /// No status, or one this version does not know.
    Unknown,
}

impl LiveStatus {
    fn parse(status: Option<&str>) -> LiveStatus {
        match status {
            Some("idle" | "shell") => LiveStatus::Idle,
            Some("waiting") => LiveStatus::Waiting,
            Some("busy") => LiveStatus::Busy,
            _ => LiveStatus::Unknown,
        }
    }
}

/// One `sessions/<pid>.json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PidFile {
    pub pid: u32,
    pub session_id: String,
    /// Empty when the file does not say.
    pub cwd: String,
    pub started_at_ms: i64,
    pub name: Option<String>,
    pub status: LiveStatus,
}

#[derive(Deserialize)]
struct RawPidFile {
    pid: Option<u32>,
    #[serde(rename = "sessionId")]
    session_id: Option<String>,
    cwd: Option<String>,
    #[serde(rename = "startedAt")]
    started_at: Option<i64>,
    kind: Option<String>,
    entrypoint: Option<String>,
    name: Option<String>,
    status: Option<String>,
}

/// The interactive command-line sessions in `dir`, by pid. An SDK process (`entrypoint` other
/// than `cli`) or a background one (`kind` other than `interactive`) is not a session a person
/// comes back to; a missing field is not held against it.
pub fn read_pid_files(dir: &Path) -> Vec<PidFile> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut files: Vec<PidFile> = entries
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            (path.extension()? == "json").then(|| std::fs::read(path).ok()).flatten()
        })
        .filter_map(|bytes| parse_pid_file(&bytes))
        .collect();
    files.sort_by_key(|file| file.pid);
    files
}

fn parse_pid_file(bytes: &[u8]) -> Option<PidFile> {
    let raw: RawPidFile = serde_json::from_slice(bytes).ok()?;
    if raw.kind.as_deref().is_some_and(|kind| kind != "interactive") || raw.entrypoint.as_deref().is_some_and(|entry| entry != "cli") {
        return None;
    }
    Some(PidFile {
        pid: raw.pid?,
        session_id: raw.session_id.filter(|id| !id.is_empty())?,
        cwd: raw.cwd.unwrap_or_default(),
        started_at_ms: raw.started_at.unwrap_or(0),
        name: raw.name.filter(|name| !name.is_empty()),
        status: LiveStatus::parse(raw.status.as_deref()),
    })
}

/// How far a process's start may be from the pid file's `startedAt` and still be that process:
/// the file is written a moment after the process starts, and a crash leaves it behind, so a
/// pid reused by another program must not count.
const START_SLACK_MS: i64 = 120_000;

/// The process `pid` exists and started when the pid file says (within two minutes). When its
/// start time cannot be read, it only has to exist.
pub fn is_alive(pid: u32, started_at_ms: i64) -> bool {
    match start_time_ms(pid) {
        Some(started) => (started - started_at_ms).abs() <= START_SLACK_MS,
        None => exists(pid),
    }
}

fn exists(pid: u32) -> bool {
    // SAFETY: signal 0 only checks that the process exists and may be signalled.
    let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
    rc == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// When the process started (Unix ms), `None` when it does not exist or cannot be asked.
pub fn start_time_ms(pid: u32) -> Option<i64> {
    let info = bsd_info(pid)?;
    Some(info.pbi_start_tvsec as i64 * 1000 + info.pbi_start_tvusec as i64 / 1000)
}

fn bsd_info(pid: u32) -> Option<libc::proc_bsdinfo> {
    // SAFETY: `proc_bsdinfo` is plain data; proc_pidinfo fills at most the size we give it.
    unsafe {
        let mut info: libc::proc_bsdinfo = std::mem::zeroed();
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
        let got = libc::proc_pidinfo(pid as i32, libc::PROC_PIDTBSDINFO, 0, &mut info as *mut _ as *mut c_void, size);
        (got == size).then_some(info)
    }
}

/// The application to bring forward after `herdr agent focus`: the terminal the `herdr` client
/// the user looks at runs in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalHint {
    /// A process of the application (its pid).
    Pid(u32),
    /// An application by bundle id, when its window belongs to a helper process.
    Bundle(String),
}

/// One process, for `terminal_of`.
#[derive(Clone, Debug)]
pub struct ProcInfo {
    pub pid: u32,
    pub ppid: u32,
    /// Last component of the executable's path.
    pub name: String,
    pub path: String,
}

/// iTerm2 runs the shell of a window under `iTermServer`, whose parent is launchd: the walk up
/// from the shell never reaches `iTerm2.app`, so this one is told by its path.
const ITERM_BUNDLE: &str = "com.googlecode.iterm2";
/// A `herdr` client run through one of these shows on another machine: its window is not here.
const REMOTE_PARENTS: [&str; 3] = ["etterminal", "sshd", "mosh-server"];

/// The terminal of the first (lowest pid) `herdr` client that runs under an application of this
/// Mac. Clients under a remote session are passed over; the server (a daemon without a terminal)
/// finds nothing.
pub fn terminal_of(procs: &[ProcInfo]) -> Option<TerminalHint> {
    let by_pid: HashMap<u32, &ProcInfo> = procs.iter().map(|p| (p.pid, p)).collect();
    let mut clients: Vec<&ProcInfo> = procs.iter().filter(|p| p.name == "herdr").collect();
    clients.sort_by_key(|p| p.pid);
    clients.into_iter().find_map(|client| terminal_above(client, &by_pid))
}

fn terminal_above(client: &ProcInfo, by_pid: &HashMap<u32, &ProcInfo>) -> Option<TerminalHint> {
    let mut at = by_pid.get(&client.ppid).copied();
    // a loop in the table (a pid reused while we read it) ends here
    for _ in 0..64 {
        let proc = at?;
        if REMOTE_PARENTS.contains(&proc.name.as_str()) {
            return None;
        }
        if proc.path.contains("/iTerm2/iTermServer") {
            return Some(TerminalHint::Bundle(ITERM_BUNDLE.into()));
        }
        if proc.path.contains(".app/Contents/MacOS/") {
            return Some(TerminalHint::Pid(proc.pid));
        }
        at = by_pid.get(&proc.ppid).copied();
    }
    None
}

/// The terminal of a `herdr` client on this Mac, from the live process table.
pub fn local_terminal() -> Option<TerminalHint> {
    terminal_of(&process_table())
}

/// Every process of this Mac, whoever owns it: a terminal that starts its shells through `login`
/// has a process of root's between the shell and the application, so the full BSD info
/// (`bsd_info`, refused for other users' processes) cannot be used here.
pub fn process_table() -> Vec<ProcInfo> {
    // SAFETY: the buffer holds `count` pids and proc_listallpids writes at most that many.
    let pids = unsafe {
        let count = libc::proc_listallpids(std::ptr::null_mut(), 0);
        if count <= 0 {
            return Vec::new();
        }
        let mut pids = vec![0 as libc::pid_t; count as usize + 64];
        let got = libc::proc_listallpids(pids.as_mut_ptr() as *mut c_void, (pids.len() * std::mem::size_of::<libc::pid_t>()) as i32);
        pids.truncate(got.max(0) as usize);
        pids
    };
    pids.into_iter()
        .filter(|pid| *pid > 0)
        .filter_map(proc_info)
        .collect()
}

/// The parents of process `pid`, nearest first. Also works inside the sandbox Codex runs commands
/// in, where `ps` does not.
pub fn ancestors(pid: u32) -> Vec<ProcInfo> {
    let mut out: Vec<ProcInfo> = Vec::new();
    let mut next = short_info(pid as libc::pid_t).map(|info| info.pbsi_ppid);
    while let Some(pid) = next.filter(|pid| *pid > 1 && out.iter().all(|p| p.pid != *pid)) {
        let Some(process) = proc_info(pid as libc::pid_t) else { break };
        next = Some(process.ppid);
        out.push(process);
    }
    out
}

fn proc_info(pid: libc::pid_t) -> Option<ProcInfo> {
    let info = short_info(pid)?;
    let path = exe_path(pid).unwrap_or_default();
    let name = path.rsplit('/').next().filter(|n| !n.is_empty()).map(str::to_owned).unwrap_or_else(|| comm_name(&info));
    Some(ProcInfo { pid: pid as u32, ppid: info.pbsi_ppid, name, path })
}

/// Parent and short name: what macOS tells of any user's process.
fn short_info(pid: libc::pid_t) -> Option<libc::proc_bsdshortinfo> {
    // SAFETY: `proc_bsdshortinfo` is plain data; proc_pidinfo fills at most the size we give it.
    unsafe {
        let mut info: libc::proc_bsdshortinfo = std::mem::zeroed();
        let size = std::mem::size_of::<libc::proc_bsdshortinfo>() as i32;
        let got = libc::proc_pidinfo(pid, libc::PROC_PIDT_SHORTBSDINFO, 0, &mut info as *mut _ as *mut c_void, size);
        (got == size).then_some(info)
    }
}

fn comm_name(info: &libc::proc_bsdshortinfo) -> String {
    let bytes: Vec<u8> = info.pbsi_comm.iter().take_while(|c| **c != 0).map(|c| *c as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn exe_path(pid: libc::pid_t) -> Option<String> {
    let mut buf = vec![0u8; 4096];
    // SAFETY: proc_pidpath writes at most `buf.len()` bytes.
    let got = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr() as *mut c_void, buf.len() as u32) };
    (got > 0).then(|| String::from_utf8_lossy(&buf[..got as usize]).into_owned())
}
