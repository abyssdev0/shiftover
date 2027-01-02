//! Finds the chats Claude Code has saved on this PC, so they can be continued or handed over.
use crate::{Account, clip, clip_end, expand, home, text};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

const MOST: usize = 400;
const HEAD: u64 = 400_000;
const TAIL: u64 = 120_000;

#[derive(Clone, Debug, PartialEq)]
pub struct Chat {
    pub id: String,
    pub account: String,
    pub path: PathBuf,
    pub title: String,
    /// The project it belongs to. A chat in one of Claude's own worktrees counts towards the main folder.
    pub project: String,
    /// The folder it actually runs in.
    pub folder: String,
    pub at: f64,
}

impl Chat {
    /// The same shape as a tracked chat, so handing over works the same way for both.
    pub fn session(&self) -> Value {
        let folder = if Path::new(&self.folder).is_dir() { &self.folder } else { &self.project };
        json!({"id": self.id, "account": self.account, "transcript": self.path.to_string_lossy(), "project": folder,
               "state": "closed", "seen": self.at, "prompts": [], "tasks": {}, "files": []})
    }
}

/// Two spellings of one folder compare as equal.
pub fn same_folder(a: &str, b: &str) -> bool {
    let tidy = |p: &str| {
        let p = p.replace('\\', "/");
        let p = p.trim_end_matches('/').to_owned();
        if cfg!(any(windows, target_os = "macos")) { p.to_lowercase() } else { p }
    };
    tidy(a) == tidy(b)
}

fn main_folder(folder: &str) -> String {
    let cut = ["/.claude/worktrees/", "\\.claude\\worktrees\\"].iter().find_map(|m| folder.find(m));
    cut.map_or(folder, |at| &folder[..at]).to_owned()
}

/// What the user typed, or None for tool results and text the app added by itself.
pub(crate) fn typed(line: &Value) -> Option<String> {
    let flagged = |key: &str| line[key].as_bool() == Some(true);
    if text(line, "type") != "user" || flagged("isMeta") || flagged("isSidechain") || flagged("isCompactSummary") {
        return None;
    }
    let content = &line["message"]["content"];
    let said = content.as_str().map(str::to_owned).unwrap_or_else(|| {
        let parts = content.as_array().into_iter().flatten().filter(|p| text(p, "type") == "text");
        parts.map(|p| text(p, "text")).filter(|t| !t.starts_with('<')).collect::<Vec<_>>().join(" ")
    });
    let said = said.trim();
    (!said.is_empty() && !said.starts_with('<')).then(|| said.to_owned())
}

fn part(path: &Path, from_end: bool) -> Option<String> {
    let mut file = File::open(path).ok()?;
    if from_end {
        let size = file.metadata().ok()?.len();
        file.seek(SeekFrom::Start(size.saturating_sub(TAIL))).ok()?;
    }
    let mut bytes = vec![];
    file.take(if from_end { TAIL } else { HEAD }).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn read_chat(path: &Path, account: &str, at: f64) -> Option<Chat> {
    let (mut folder, mut first, mut title) = (String::new(), String::new(), (0, String::new()));
    let mut look = |raw: &str| {
        for line in raw.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()) {
            if folder.is_empty() {
                folder = text(&line, "cwd").to_owned();
            }
            if first.is_empty() {
                first = typed(&line).unwrap_or_default();
            }
            // A name the user chose beats one Claude made up.
            for (rank, key) in [(3, "customTitle"), (2, "aiTitle"), (1, "summary")] {
                if rank >= title.0 && !text(&line, key).is_empty() {
                    title = (rank, text(&line, key).to_owned());
                }
            }
        }
    };
    look(&part(path, false)?);
    look(&part(path, true)?);
    if folder.is_empty() || (first.is_empty() && title.1.is_empty()) {
        return None; // nothing was ever said in it
    }
    let name = if title.1.is_empty() { first } else { title.1 };
    Some(Chat {
        id: path.file_stem()?.to_string_lossy().into_owned(),
        account: account.into(),
        path: path.into(),
        title: clip(&name.split_whitespace().collect::<Vec<_>>().join(" "), 90),
        project: main_folder(&folder),
        folder,
        at,
    })
}

/// Remembers what it has read, so only new or changed chats are opened again.
#[derive(Default)]
pub struct History {
    known: HashMap<PathBuf, (f64, Option<Chat>)>,
}

impl History {
    /// Every account's saved chats, newest first.
    pub fn scan(&mut self, accounts: &[Account]) -> Vec<Chat> {
        let mut files = vec![];
        for account in accounts {
            let base = if account.dir.is_empty() { home().join(".claude") } else { expand(&account.dir) };
            for folder in fs::read_dir(base.join("projects")).into_iter().flatten().flatten() {
                for file in fs::read_dir(folder.path()).into_iter().flatten().flatten() {
                    let path = file.path();
                    let helper = file.file_name().to_string_lossy().starts_with("agent-");
                    if helper || path.extension().is_none_or(|e| e != "jsonl") {
                        continue;
                    }
                    let changed = file.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok());
                    files.push((changed.map_or(0.0, |d| d.as_secs_f64()), path, account.id.clone()));
                }
            }
        }
        files.sort_by(|a, b| b.0.total_cmp(&a.0));
        files.truncate(MOST);
        let mut known = HashMap::new();
        let mut chats = vec![];
        for (at, path, account) in files {
            let chat = match self.known.remove(&path) {
                Some((before, chat)) if before == at && chat.as_ref().is_none_or(|c| c.account == account) => chat,
                _ => read_chat(&path, &account, at),
            };
            chats.extend(chat.clone());
            known.insert(path, (at, chat));
        }
        self.known = known;
        chats
    }
}

/// Fills in what was said in a chat that wasn't tracked, for when Claude can't write the handover sheet itself.
pub fn add_words(session: &mut Value) {
    let Ok(file) = File::open(text(session, "transcript")) else { return };
    let (mut prompts, mut reply) = (Vec::<String>::new(), String::new());
    for line in BufReader::new(file).split(b'\n').map_while(Result::ok) {
        let Ok(line) = serde_json::from_slice::<Value>(&line) else { continue };
        if let Some(said) = typed(&line) {
            prompts.push(clip(&said, 1200));
            if prompts.len() > 8 {
                prompts.remove(1);
            }
        }
        if text(&line, "type") == "assistant" && line["isSidechain"].as_bool() != Some(true) {
            let parts = line["message"]["content"].as_array().into_iter().flatten();
            let said = parts.filter(|p| text(p, "type") == "text").map(|p| text(p, "text")).collect::<Vec<_>>().join("\n");
            if !said.trim().is_empty() {
                reply = said;
            }
        }
    }
    session["prompts"] = json!(prompts);
    session["last_reply"] = json!(clip_end(&reply, 3000));
}
