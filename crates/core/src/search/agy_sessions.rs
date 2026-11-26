//! Session-level scan over Antigravity CLI (`agy`) conversation logs (`asm search` with
//! `--regex` or tool kinds). Reads each log whole into memory (`agy::conversation::read_log`,
//! never mmap: decision 20 S3), applies the byte prefilter with escape/wrapper guards, and
//! walks the same card assembly (`agy::conversation::session_items`) as the detail panel and
//! selective export so hit counts and turn numbers agree across CLI and GUI.

use std::path::Path;

use rayon::prelude::*;

use super::agy::{joining_wrapper, unusual_escape};
use super::prefilter::Prefilter;
use super::query::{Query, indexes};
use super::sessions::{
    Hit, ItemRef, Kind, KindSet, SNIPPET_AFTER, SNIPPET_BEFORE, SearchOptions, SessionHits, pick, tally,
};
use crate::agy::conversation::{read_log, session_items};
use crate::model::{Provider, SessionSummary};

/// Scan selected agy sessions in parallel. Returns `(results, opened_files, skipped_files)`.
pub(super) fn scan(sessions: &[SessionSummary], query: &Query, kinds: &KindSet, opts: &SearchOptions) -> (Vec<SessionHits>, usize, usize) {
    let has_tools = kinds.contains(Kind::ToolInput) || kinds.contains(Kind::ToolOutput);
    let prefilter = opts.prefilter.then(|| Prefilter::for_agy_cli(query, has_tools));
    let mut files: Vec<(&SessionSummary, &Path)> = sessions
        .iter()
        .filter(|s| s.id.provider() == Provider::Agy)
        .filter_map(|s| Some((s, s.locator().agy_log()?)))
        .collect();
    files.sort_by_key(|(s, _)| std::cmp::Reverse(s.file_size.unwrap_or(0)));
    let outcomes: Vec<Outcome> = files
        .par_iter()
        .map(|(s, path)| scan_one(s, path, query, kinds, prefilter.as_ref(), opts.snippets))
        .collect();
    let mut results = Vec::new();
    let (mut opened, mut skipped) = (0, 0);
    for o in outcomes {
        if o.opened {
            opened += 1;
        }
        if o.skipped {
            skipped += 1;
        }
        results.extend(o.hits);
    }
    (results, opened, skipped)
}

#[derive(Default)]
struct Outcome {
    opened: bool,
    skipped: bool,
    hits: Option<SessionHits>,
}

fn scan_one(
    s: &SessionSummary,
    path: &Path,
    query: &Query,
    kinds: &KindSet,
    prefilter: Option<&Prefilter>,
    snippets: usize,
) -> Outcome {
    let mut out = Outcome::default();
    let Ok(bytes) = read_log(path) else { return out };
    out.opened = true;
    if let Some(prefilter) = prefilter
        && !prefilter.file_may_match(&bytes)
        && !unusual_escape(&bytes)
        && !joining_wrapper(&bytes)
    {
        out.skipped = true;
        return out;
    }
    let mut items = Vec::new();
    let mut hits = Vec::new();
    let turns = session_items(&bytes, &mut |item| {
        if !kinds.contains(item.kind) {
            return;
        }
        if matches!(item.kind, Kind::ToolInput | Kind::ToolOutput)
            && !item.tool.is_some_and(|name| kinds.tool_matches(name))
        {
            return;
        }
        let mask = query.mask(&item.text);
        if mask == 0 {
            return;
        }
        items.push(ItemRef { kind: item.kind, offset: item.offset, sub: item.sub, mask });
        hits.push(Hit {
            kind: item.kind,
            tool: item.tool.map(str::to_string),
            turn: item.turn,
            ts: item.ts,
            offset: item.offset,
            terms: indexes(mask),
            text: query.matcher().snippet(&item.text, SNIPPET_BEFORE, SNIPPET_AFTER),
        });
    });
    let Some((counts, term_hits)) = tally(&items, query, kinds) else { return out };
    let picked: Vec<Hit> = pick(&items, snippets).into_iter().map(|i| hits[i].clone()).collect();
    out.hits = Some(SessionHits {
        session_id: s.id.clone(),
        updated_at: s.updated_at,
        counts,
        term_hits,
        turns,
        snippets: picked,
    });
    out
}
