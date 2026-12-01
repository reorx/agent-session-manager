//! `herdr`, the terminal multiplexer the user's agents run in, through its command line.
//!
//! Only `herdr agent list` (which pane runs which agent) and `herdr agent focus <pane>` are used.
//! The command line is the interface herdr keeps stable; its socket protocol is not. A finished
//! app is started from Finder, whose `PATH` lacks `~/.local/bin`, so the binary is looked up in
//! the usual places instead of trusting `PATH`.

use std::ffi::OsStr;
use std::fs::File;
use std::io::Read;
use std::os::fd::{AsRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde_json::Value;

/// How long a herdr command may take before it is given up on.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(3);

/// Which program an agent in a pane is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentKind {
    Claude,
    Codex,
    Agy,
    Other(String),
}

/// One agent of `herdr agent list`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    pub pane_id: String,
    pub kind: AgentKind,
    /// herdr's own words (`idle`, `working`, `done`, …), kept as they are.
    pub status: String,
    /// The program's session id, when herdr knows it. Codex and Antigravity panes may have none.
    pub session_id: Option<String>,
    /// The pane the user is looking at in some herdr client.
    pub focused: bool,
}

#[derive(Clone, Debug)]
pub struct Herdr {
    path: PathBuf,
    timeout: Duration,
}

impl Herdr {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Herdr { path: path.into(), timeout: DEFAULT_TIMEOUT }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// The configured path if it is a file, else `herdr` in `PATH`, `~/.local/bin`,
    /// `/opt/homebrew/bin` and `/usr/local/bin`. `None` when herdr is not installed.
    pub fn locate(configured: Option<&Path>) -> Option<Herdr> {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        let extra = [home.join(".local/bin"), PathBuf::from("/opt/homebrew/bin"), PathBuf::from("/usr/local/bin")];
        Herdr::locate_in(configured, std::env::var_os("PATH").as_deref(), &extra)
    }

    /// `locate` with the search places given.
    pub fn locate_in(configured: Option<&Path>, path_var: Option<&OsStr>, extra: &[PathBuf]) -> Option<Herdr> {
        if let Some(path) = configured {
            return path.is_file().then(|| Herdr::new(path));
        }
        let from_path = path_var.map(|var| std::env::split_paths(var).collect::<Vec<_>>()).unwrap_or_default();
        from_path.iter().chain(extra).map(|dir| dir.join("herdr")).find(|candidate| candidate.is_file()).map(Herdr::new)
    }

    /// Every agent herdr knows, in its order.
    pub fn agents(&self) -> Result<Vec<Agent>> {
        let out = self.run(&["agent", "list"])?;
        parse_agents(&out)
    }

    /// Shows `pane` in the herdr client the user is on.
    pub fn focus(&self, pane: &str) -> Result<()> {
        self.run(&["agent", "focus", pane]).map(|_| ())
    }

    fn run(&self, args: &[&str]) -> Result<String> {
        let mut child = Command::new(&self.path)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("cannot start {}", self.path.display()))?;
        let finished = collect(&mut child, Instant::now() + self.timeout);
        if !matches!(finished, Ok(Some(_))) {
            let _ = child.kill();
            let _ = child.wait();
        }
        let Some((status, stdout, stderr)) = finished? else { bail!("herdr {} timed out after {:?}", args.join(" "), self.timeout) };
        if !status.success() {
            bail!("herdr {} failed ({status}): {}", args.join(" "), stderr.trim());
        }
        Ok(stdout)
    }
}

/// Waits for the child to exit and both of its pipes to close, reading them meanwhile (a full
/// pipe would block it). `None` at the deadline: also when the child has exited but something it
/// started still holds a pipe, which a plain read would wait for as long as that runs.
fn collect(child: &mut Child, deadline: Instant) -> std::io::Result<Option<(ExitStatus, String, String)>> {
    let mut pipes = [child.stdout.take().map(OwnedFd::from).map(File::from), child.stderr.take().map(OwnedFd::from).map(File::from)];
    let mut read = [Vec::new(), Vec::new()];
    let mut chunk = vec![0u8; 64 * 1024];
    let mut status = None;
    loop {
        if status.is_none() {
            status = child.try_wait()?;
        }
        if let Some(status) = status
            && pipes.iter().all(Option::is_none)
        {
            let [stdout, stderr] = read.map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
            return Ok(Some((status, stdout, stderr)));
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
        // a closed pipe is -1, which poll passes over: with both closed it only sleeps
        let mut fds = pipes.each_ref().map(|pipe| libc::pollfd { fd: pipe.as_ref().map_or(-1, AsRawFd::as_raw_fd), events: libc::POLLIN, revents: 0 });
        // SAFETY: `fds` is an array of that many pollfd, each with an open descriptor or -1.
        unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, 2) };
        for ((fd, pipe), bytes) in fds.iter().zip(&mut pipes).zip(&mut read) {
            // something to read or the writer gone: the read does not block
            let Some(file) = pipe.as_mut().filter(|_| fd.revents != 0) else { continue };
            match file.read(&mut chunk)? {
                0 => *pipe = None,
                n => bytes.extend_from_slice(&chunk[..n]),
            }
        }
    }
}

/// `{"result": {"agents": [...]}}`. An agent without a pane id is left out; any other field may
/// be missing.
pub fn parse_agents(text: &str) -> Result<Vec<Agent>> {
    let value: Value = serde_json::from_str(text).context("herdr agent list: not JSON")?;
    let Some(list) = value.pointer("/result/agents").and_then(Value::as_array) else {
        bail!("herdr agent list: no result.agents");
    };
    Ok(list.iter().filter_map(parse_agent).collect())
}

fn parse_agent(value: &Value) -> Option<Agent> {
    let text = |v: Option<&Value>| v.and_then(Value::as_str).map(str::to_owned);
    let session = value.get("agent_session");
    // the top-level `agent` is there for every pane; `agent_session` only when herdr knows the session
    let kind = match text(value.get("agent")).or_else(|| text(session.and_then(|s| s.get("agent")))) {
        Some(kind) if kind == "claude" => AgentKind::Claude,
        Some(kind) if kind == "codex" => AgentKind::Codex,
        Some(kind) if kind == "agy" => AgentKind::Agy,
        Some(other) => AgentKind::Other(other),
        None => AgentKind::Other(String::new()),
    };
    Some(Agent {
        pane_id: text(value.get("pane_id")).filter(|pane| !pane.is_empty())?,
        kind,
        status: text(value.get("agent_status")).unwrap_or_default(),
        session_id: text(session.and_then(|s| s.get("value"))).filter(|id| !id.is_empty()),
        focused: value.get("focused").and_then(Value::as_bool).unwrap_or(false),
    })
}
