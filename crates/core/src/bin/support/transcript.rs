use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

use agent_session_core::claude::paths::{ClaudeDir, expand_user};
use agent_session_core::codex::{conversation, rollout::transcript_header, snapshot};
use agent_session_core::index::codex_transcript_candidates;
use agent_session_core::model::{HistoryView, Provider, SessionSummary, TranscriptExport};
use agent_session_core::search::query::Query;
use agent_session_core::transcript::{TranscriptOptions, TurnRange, claude_transcript_candidates, read_transcript_with, resolve_transcript};
use anyhow::{Context, Result, bail};
use clap::Args;

use crate::App;
use crate::agent::{ProviderArgs, resolve_id, usage};

#[derive(Args)]
pub struct ReaderArgs {
    /// Claude file, Codex rollout or snapshot path, raw session ID or unique prefix (before --grep)
    pub input: String,
    #[command(flatten)]
    source: ProviderArgs,
    /// Write to a new text file with XML-style tags (.txt) instead of stdout (never overwrite)
    #[arg(short, long)]
    pub output: Option<PathBuf>,
    /// One line per turn: its number, time and the first line of the prompt
    #[arg(long)]
    pub outline: bool,
    /// Only these turns: N, N-M or N- (turns start at 1)
    #[arg(long, value_name = "RANGE", value_parser = TurnRange::parse)]
    pub turns: Option<TurnRange>,
    /// Only turns where any TERM occurs, and in them the items with a hit and one on each side
    /// (tool calls count only with --tools); `|` separates ways of saying one. Takes every
    /// following word up to the next option; attach a TERM that starts with `-`: --grep=-rf
    #[arg(long, value_name = "TERM", num_args = 1..)]
    pub grep: Vec<String>,
    /// The --grep TERMs are regular expressions
    #[arg(long, requires = "grep")]
    pub regex: bool,
    /// With --grep, also N turns before and after each turn with a hit
    #[arg(long, value_name = "N", requires = "grep")]
    pub context: Option<u32>,
    /// Include the agent's thinking (with --grep, a thought with a hit is shown without it)
    #[arg(long)]
    pub thinking: bool,
    /// Each tool call with its input and output instead of the one-line summary
    #[arg(long)]
    pub tools: bool,
}

impl ReaderArgs {
    fn options(&self) -> Result<TranscriptOptions> {
        let grep = match self.grep.is_empty() {
            true => None,
            false => Some(Query::parse(&self.grep, self.regex, false).map_err(usage)?),
        };
        Ok(TranscriptOptions {
            outline: self.outline,
            turns: self.turns,
            grep,
            context: self.context.unwrap_or(0),
            thinking: self.thinking,
            tools: self.tools,
        })
    }
}

impl App {
    pub(crate) fn read_transcript(&mut self, args: ReaderArgs) -> Result<()> {
        let opts = args.options()?;
        for i in opts.grep.iter().flat_map(Query::regex_fallback) {
            eprintln!("term {} is not a valid regular expression, matched as literal text", i + 1);
        }
        let favorites = agent_session_core::config::favorites_dir(&self.db_path)?;
        let export = self.transcript_export(&args.input, args.source.provider(), &favorites, &opts)?;
        if export.tool_hits_hidden > 0 {
            let n = export.tool_hits_hidden;
            let (turns, have) = if n == 1 { ("turn", "has") } else { ("turns", "have") };
            eprintln!("note: {n} {turns} {have} hits only in tool calls; add --tools to read them");
        }
        if let Some(output) = args.output {
            let mut file = OpenOptions::new().write(true).create_new(true).open(&output)
                .with_context(|| format!("create {} (output must not already exist)", output.display()))?;
            file.write_all(export.text.as_bytes())?;
            file.flush()?;
        } else {
            self.out.write_all(export.text.as_bytes())?;
            self.out.flush()?;
        }
        Ok(())
    }

    fn transcript_export(&self, input: &str, provider: Option<Provider>, favorites: &Path, opts: &TranscriptOptions) -> Result<TranscriptExport> {
        let path = expand_user(input);
        if let Some(row) = snapshot::transcript_at(&path)? {
            check_source(provider, Provider::Codex)?;
            return self.codex_export(&row, opts);
        }
        if path.is_file() {
            if let Some((form, meta)) = transcript_header(&path)? {
                check_source(provider, Provider::Codex)?;
                let id = meta.id.clone().filter(|s| !s.is_empty()).context("Codex rollout header has no thread ID")?;
                let (_, rows) = codex_transcript_candidates(&self.codex, favorites, &id, Some((&path, form, meta)))?;
                return self.codex_export(&resolve_id(&id, rows, true)?, opts);
            }
            check_source(provider, Provider::Claude)?;
            return claude_export(&path, opts);
        }
        let claude_favorites = ClaudeDir::new(favorites.join("claude"));
        if input.contains('/') || input.ends_with(".jsonl") {
            bail!("transcript file not found: {}", path.display());
        }
        if input.is_empty() {
            bail!("transcript ID must not be empty");
        }
        let (has_codex, mut rows) = if provider != Some(Provider::Claude) {
            codex_transcript_candidates(&self.codex, favorites, input, None)?
        } else {
            (false, Vec::new())
        };
        if provider.is_none() && !has_codex {
            // The Claude-only ID lookup keeps its original errors and discovery order.
            return claude_export(&resolve_transcript(&self.claude, Some(&claude_favorites), input)?, opts);
        }
        if provider != Some(Provider::Codex) {
            rows.extend(claude_transcript_candidates(&self.claude, &claude_favorites, input)?);
        }
        let row = resolve_id(input, rows, true)?;
        match row.id.provider() {
            Provider::Claude => {
                let path = row.file_path.as_deref().with_context(|| {
                    format!("Claude session '{}' has no transcript (history-only sessions cannot be exported)", row.id.native())
                })?;
                claude_export(path, opts)
            }
            Provider::Codex => self.codex_export(&row, opts),
            Provider::Agy => bail!("Antigravity transcript export is not supported yet"),
        }
    }

    fn codex_export(&self, row: &SessionSummary, opts: &TranscriptOptions) -> Result<TranscriptExport> {
        let view = row.history_view().unwrap_or_else(|| {
            let thread = row.codex.as_ref().expect("Codex metadata");
            HistoryView { thread: row.id.native().to_string(), prefix: thread.history_prefix.clone(), gap: thread.history_gap.clone(), snapshot: None }
        });
        let export = conversation::read_transcript_with(&self.codex, &view, opts)?;
        if export.skipped_lines > 0 {
            eprintln!("warning: {} malformed history items in Codex thread {}", export.skipped_lines, row.id.native());
        }
        Ok(export)
    }
}

fn check_source(requested: Option<Provider>, actual: Provider) -> Result<()> {
    if let Some(requested) = requested.filter(|p| *p != actual) {
        return Err(usage(format!("--provider {} conflicts with the {} transcript path", requested.as_str(), actual.as_str())));
    }
    Ok(())
}

fn claude_export(path: &Path, opts: &TranscriptOptions) -> Result<TranscriptExport> {
    let export = read_transcript_with(path, opts)?;
    if export.skipped_lines > 0 {
        eprintln!("warning: skipped {} malformed/incomplete JSONL records in {}", export.skipped_lines, path.display());
    }
    Ok(export)
}
