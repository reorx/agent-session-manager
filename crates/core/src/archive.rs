//! The text of sessions that made commits, kept after the agent deletes its own record:
//! `transcripts/<provider>/<id>.txt` beside the index, exactly the full export of `asm transcript`.
//!
//! `<id>.json` next to each text says which record it was made from and how that looked, so a
//! record that has grown since (the commit comes before the session's last reply) can be told
//! with one stat.

use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::model::Provider;

pub struct Archive {
    root: PathBuf,
}

/// How an agent's record looked when its text was made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    size: u64,
    mtime_ns: i64,
}

impl Stamp {
    /// Take it before reading the record: what is written meanwhile then counts as a change.
    pub fn of(record: &Path) -> Result<Stamp> {
        let meta = fs::metadata(record).with_context(|| format!("read {}", record.display()))?;
        Ok(Stamp { size: meta.size(), mtime_ns: meta.mtime() * 1_000_000_000 + meta.mtime_nsec() })
    }
}

/// One saved session (`<id>.json`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saved {
    pub provider: Provider,
    pub session_id: String,
    /// The agent's record the text was made from.
    pub record: PathBuf,
    pub stamp: Stamp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordState {
    Unchanged,
    Changed,
    Gone,
}

impl Saved {
    pub fn record_state(&self) -> RecordState {
        match Stamp::of(&self.record) {
            Ok(now) if now == self.stamp => RecordState::Unchanged,
            Ok(_) => RecordState::Changed,
            Err(_) => RecordState::Gone,
        }
    }
}

impl Archive {
    pub fn beside(index: &Path) -> Archive {
        Archive { root: index.with_file_name("transcripts") }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn text_path(&self, provider: Provider, id: &str) -> PathBuf {
        self.file(provider, id, "txt")
    }

    fn file(&self, provider: Provider, id: &str, extension: &str) -> PathBuf {
        self.root.join(provider.as_str()).join(format!("{id}.{extension}"))
    }

    /// The text goes first: with an older `.json` beside it, it is only made once more.
    pub fn save(&self, saved: &Saved, text: &str) -> Result<()> {
        let dir = self.root.join(saved.provider.as_str());
        fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
        write_atomically(&self.text_path(saved.provider, &saved.session_id), text.as_bytes())?;
        write_atomically(&self.file(saved.provider, &saved.session_id, "json"), &serde_json::to_vec_pretty(saved)?)
    }

    pub fn text(&self, saved: &Saved) -> Result<String> {
        let path = self.text_path(saved.provider, &saved.session_id);
        fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))
    }

    /// The saved sessions whose ID starts with `prefix`.
    pub fn find(&self, provider: Option<Provider>, prefix: &str) -> Result<Vec<Saved>> {
        Ok(self.list(provider, prefix, None)?)
    }

    /// The sessions saved or brought up to date within `age`. Agents delete records after about a
    /// month, so older ones have nothing new to offer and are not read.
    pub fn recent(&self, age: Duration) -> Result<Vec<Saved>> {
        Ok(self.list(None, "", SystemTime::now().checked_sub(age))?)
    }

    pub fn count(&self) -> Result<usize> {
        let mut n = 0;
        for provider in [Provider::Claude, Provider::Codex, Provider::Agy] {
            n += self.entries(provider)?.len();
        }
        Ok(n)
    }

    /// `(id, path)` of every `.json` of a provider.
    fn entries(&self, provider: Provider) -> std::io::Result<Vec<(String, PathBuf)>> {
        let dir = match fs::read_dir(self.root.join(provider.as_str())) {
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => return Ok(Vec::new()),
            dir => dir?,
        };
        let mut out = Vec::new();
        for entry in dir {
            let path = entry?.path();
            if path.extension().is_some_and(|e| e == "json") && let Some(id) = path.file_stem().and_then(|s| s.to_str()) {
                out.push((id.to_string(), path));
            }
        }
        Ok(out)
    }

    /// A `.json` that cannot be read counts as not saved.
    fn list(&self, only: Option<Provider>, prefix: &str, since: Option<SystemTime>) -> std::io::Result<Vec<Saved>> {
        let mut out = Vec::new();
        for provider in [Provider::Claude, Provider::Codex, Provider::Agy] {
            if only.is_some_and(|p| p != provider) {
                continue;
            }
            for (id, path) in self.entries(provider)? {
                let wanted = id.starts_with(prefix)
                    && since.is_none_or(|since| fs::metadata(&path).and_then(|m| m.modified()).is_ok_and(|at| at >= since));
                if wanted && let Some(saved) = fs::read(&path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()) {
                    out.push(saved);
                }
            }
        }
        Ok(out)
    }
}

/// Two commits may save one session at the same time, so each writes its own temporary file.
fn write_atomically(path: &Path, bytes: &[u8]) -> Result<()> {
    let temp = path.with_extension(format!("tmp-{}", std::process::id()));
    fs::write(&temp, bytes).with_context(|| format!("write {}", temp.display()))?;
    fs::rename(&temp, path).with_context(|| format!("write {}", path.display()))
}
