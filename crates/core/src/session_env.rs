//! Which agent session runs the current process, from the variables agents set for their shells.

use crate::live::procs::{self, ProcInfo};
use crate::model::Provider;

/// An agent that names its session in the environment of the commands it runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agent {
    Claude,
    Codex,
    Agy,
    Pi,
}

/// In the order they win when the parent processes do not tell which is nearest.
const AGENTS: [(Agent, &str); 4] = [
    (Agent::Codex, "CODEX_THREAD_ID"),
    (Agent::Pi, "PI_SESSION_ID"),
    (Agent::Agy, "ANTIGRAVITY_CONVERSATION_ID"),
    (Agent::Claude, "CLAUDE_CODE_SESSION_ID"),
];

impl Agent {
    pub fn as_str(self) -> &'static str {
        match self.provider() {
            Some(provider) => provider.as_str(),
            None => "pi",
        }
    }

    /// The source asm reads its sessions from; `None` when it cannot.
    pub fn provider(self) -> Option<Provider> {
        match self {
            Agent::Claude => Some(Provider::Claude),
            Agent::Codex => Some(Provider::Codex),
            Agent::Agy => Some(Provider::Agy),
            Agent::Pi => None,
        }
    }

    /// Whether `process` is this agent's. Claude Code's executable is named after its version, so
    /// it also goes by the pid it exports (`CLAUDE_PID`) and its install path; pi runs in node.
    fn is(self, process: &ProcInfo, claude_pid: Option<u32>) -> bool {
        match self {
            Agent::Claude => claude_pid == Some(process.pid) || process.name == "claude" || process.path.contains("/claude/versions/"),
            Agent::Codex => process.name == "codex",
            Agent::Agy => process.name == "agy",
            Agent::Pi => matches!(process.name.as_str(), "pi" | "node" | "bun"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentSession {
    pub agent: Agent,
    pub id: String,
}

/// The session this process runs in, `None` when a person runs it.
pub fn current() -> Option<AgentSession> {
    detect(&|name| std::env::var(name).ok(), &|| procs::ancestors(std::process::id()))
}

/// An agent started by another one inherits its variables, so with several set the agent nearest
/// among `ancestors` (parent first) is the one running this process.
fn detect(var: &dyn Fn(&str) -> Option<String>, ancestors: &dyn Fn() -> Vec<ProcInfo>) -> Option<AgentSession> {
    let set: Vec<AgentSession> = AGENTS
        .into_iter()
        .filter_map(|(agent, name)| var(name).filter(|id| is_plain(id)).map(|id| AgentSession { agent, id }))
        .collect();
    if set.len() < 2 {
        return set.into_iter().next();
    }
    let claude_pid = var("CLAUDE_PID").and_then(|pid| pid.parse().ok());
    let nearest = ancestors().iter().find_map(|process| set.iter().find(|s| s.agent.is(process, claude_pid)).cloned());
    nearest.or_else(|| set.into_iter().next())
}

/// IDs end up in file names, commit messages and shell commands.
fn is_plain(id: &str) -> bool {
    !id.is_empty() && !id.starts_with('-') && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(pid: u32, path: &str) -> ProcInfo {
        ProcInfo { pid, ppid: 0, name: path.rsplit('/').next().unwrap().into(), path: path.into() }
    }

    fn found(vars: &[(&str, &str)], ancestors: &[ProcInfo]) -> Option<(Agent, String)> {
        let var = |name: &str| vars.iter().find(|(n, _)| *n == name).map(|(_, v)| v.to_string());
        detect(&var, &|| ancestors.to_vec()).map(|s| (s.agent, s.id))
    }

    const CLAUDE: (&str, &str) = ("CLAUDE_CODE_SESSION_ID", "c1");
    const CODEX: (&str, &str) = ("CODEX_THREAD_ID", "x1");
    const PI: (&str, &str) = ("PI_SESSION_ID", "p1");

    #[test]
    fn one_variable_is_enough() {
        assert_eq!(found(&[], &[]), None);
        assert_eq!(found(&[CLAUDE], &[]), Some((Agent::Claude, "c1".into())));
        assert_eq!(found(&[("ANTIGRAVITY_CONVERSATION_ID", "a1")], &[]), Some((Agent::Agy, "a1".into())));
        assert_eq!(found(&[("CLAUDE_CODE_SESSION_ID", "../x"), CODEX], &[]), Some((Agent::Codex, "x1".into())));
    }

    #[test]
    fn nested_agents_go_by_the_nearest_parent() {
        let shell = process(9, "/bin/zsh");
        let codex = process(8, "/opt/codex/bin/codex");
        let claude = process(7, "/Users/me/.local/share/claude/versions/2.1.347");
        let node = process(6, "/opt/node/bin/node");
        let claude_in_codex = [shell.clone(), claude.clone(), shell.clone(), codex.clone()];
        let codex_in_claude = [shell.clone(), codex.clone(), shell.clone(), claude.clone()];
        assert_eq!(found(&[CLAUDE, CODEX], &claude_in_codex).unwrap().0, Agent::Claude);
        assert_eq!(found(&[CLAUDE, CODEX], &codex_in_claude).unwrap().0, Agent::Codex);
        assert_eq!(found(&[CLAUDE, PI], &[shell.clone(), node.clone(), claude.clone()]).unwrap().0, Agent::Pi);
        assert_eq!(found(&[CLAUDE, PI], &[shell.clone(), claude, node]).unwrap().0, Agent::Claude);
        // Claude Code under another name, known by its pid
        assert_eq!(found(&[CLAUDE, CODEX, ("CLAUDE_PID", "5")], &[shell.clone(), process(5, "/x/cli"), codex]).unwrap().0, Agent::Claude);
        assert_eq!(found(&[CLAUDE, CODEX], &[shell]).unwrap().0, Agent::Codex, "parents that tell nothing");
    }
}
