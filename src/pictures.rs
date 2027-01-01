//! Finds pictures a chat made or looked at, from the paths it mentions.
use crate::{list, num, text};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const ENDINGS: [&str; 6] = ["png", "jpg", "jpeg", "gif", "webp", "bmp"];
/// A chat's own log can hold whole encoded files. Paths are never that long.
const LONGEST: usize = 200_000;
const MOST: usize = 24;
/// Each name can take a few looks at the disk, so a line naming thousands of files stops here.
const LOOKS: usize = 300;
const LONGEST_PATH: usize = 600;
/// Pictures shown beside a chat. The newest is last.
const SHOWN: usize = 12;
/// How much of a chat's log is read at a time, so a long one can't hold up the window.
const PART: u64 = 8 << 20;

pub fn is_picture(path: &Path) -> bool {
    path.extension().is_some_and(|e| ENDINGS.iter().any(|known| e.eq_ignore_ascii_case(known)))
}

/// When a picture was last changed. None if it's gone.
pub fn changed(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok().filter(|m| m.is_file())?.modified().ok()
}

fn locate(words: &str, folder: &Path) -> Option<PathBuf> {
    let words = words.strip_prefix(if cfg!(windows) { "file:///" } else { "file://" }).unwrap_or(words);
    if crate::on_network(words) {
        return None;
    }
    let bytes = words.as_bytes();
    // Git Bash writes C:\ as /c/.
    let drive = cfg!(windows) && bytes.len() > 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b'/';
    let path = if drive { PathBuf::from(format!("{}:{}", &words[1..2], &words[2..])) } else { folder.join(words) };
    changed(&path)?;
    let tidy: PathBuf = path.components().collect();
    Some(tidy)
}

/// Every picture named in some text that exists on this PC, in the order they appear.
pub fn find(text: &str, folder: &Path) -> Vec<PathBuf> {
    find_within(text, folder, &mut { LOOKS })
}

fn find_within(text: &str, folder: &Path, looks: &mut usize) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = vec![];
    if text.len() > LONGEST {
        return found;
    }
    let mut from = 0;
    while let Some(dot) = text[from..].find('.').map(|at| from + at) {
        from = dot + 1;
        let ending: &str = &text[from..from + text[from..].bytes().take_while(u8::is_ascii_alphanumeric).count()];
        if !ENDINGS.iter().any(|known| ending.eq_ignore_ascii_case(known)) {
            continue;
        }
        let end = from + ending.len();
        let earliest = text.floor_char_boundary(dot.saturating_sub(LONGEST_PATH));
        let start = text[earliest..dot]
            .rfind(['"', '\'', '`', '\n', '\r', '\t', '<', '>', '|', '*', '?', '(', '[', '='])
            .map_or(earliest, |at| earliest + at + text[earliest + at..].chars().next().map_or(1, char::len_utf8));
        // A folder can have spaces in its name, so the longest path that exists wins.
        let part = &text[start..end];
        let starts = std::iter::once(0).chain(part.match_indices(' ').map(|(at, _)| at + 1));
        let starts: Vec<usize> = starts.collect();
        let near = starts.len().saturating_sub(12);
        let mut look = |&at: &usize| {
            *looks = looks.checked_sub(1)?;
            locate(&part[at..], folder)
        };
        if let Some(path) = starts[near..].iter().find_map(&mut look) {
            found.retain(|p| *p != path);
            found.push(path);
        }
        if found.len() >= MOST || *looks == 0 {
            break;
        }
        from = end;
    }
    found
}

fn strings<'a>(value: &'a Value, each: &mut dyn FnMut(&'a str)) {
    match value {
        Value::String(s) => each(s),
        Value::Array(items) => items.iter().for_each(|v| strings(v, each)),
        Value::Object(map) => map.values().for_each(|v| strings(v, each)),
        _ => {}
    }
}

/// Pictures in what a tool was given or answered. A folder listing can name hundreds of old ones, so ones that are only in
/// the answer count if they were new `at` that moment.
pub fn from_tool(input: &Value, answer: &Value, folder: &Path, at: SystemTime) -> Vec<PathBuf> {
    let (mut named, mut listed, mut looks) = (vec![], vec![], LOOKS);
    strings(input, &mut |s| named.extend(find_within(s, folder, &mut looks)));
    strings(answer, &mut |s| listed.extend(find_within(s, folder, &mut looks)));
    listed.retain(|p| recent(p, at) && !named.contains(p));
    listed.extend(named);
    listed
}

fn recent(path: &Path, at: SystemTime) -> bool {
    changed(path).is_some_and(|changed| at.duration_since(changed).unwrap_or_default() < Duration::from_secs(3600))
}

/// Pictures in what a tool did, unless it only searches.
pub fn from_step(tool: &str, input: &Value, answer: &Value, folder: &Path, at: SystemTime) -> Vec<PathBuf> {
    if matches!(tool, "Grep" | "Glob") { vec![] } else { from_tool(input, answer, folder, at) }
}

/// Adds pictures to a chat's list. One seen again moves to the end.
pub fn add(state: &mut Value, new: &[PathBuf]) {
    if new.is_empty() {
        return;
    }
    let new: Vec<_> = new.iter().map(|p| p.to_string_lossy().into_owned()).collect();
    let mut all: Vec<_> = list(state, "pictures").iter().filter_map(Value::as_str).map(str::to_owned).collect();
    all.retain(|p| !new.contains(p));
    all.extend(new);
    state["pictures"] = json!(all[all.len().saturating_sub(SHOWN)..]);
}

/// The moment in a log line, such as 2026-12-31T04:02:28.221Z.
fn moment(line: &Value) -> Option<SystemTime> {
    let stamp = text(line, "timestamp");
    let part = |from: usize, to: usize| stamp.get(from..to)?.parse::<u64>().ok();
    let (year, month, day) = (part(0, 4)?, part(5, 7)?, part(8, 10)?);
    // Counted from March, so a leap day comes last.
    let (year, month) = if month > 2 { (year, month - 3) } else { (year.checked_sub(1)?, month + 9) };
    let days = (year * 365 + year / 4 - year / 100 + year / 400 + (month * 153 + 2) / 5 + day).checked_sub(719_469)?;
    SystemTime::UNIX_EPOCH
        .checked_add(Duration::from_secs(days * 86_400 + part(11, 13)? * 3600 + part(14, 16)? * 60 + part(17, 19)?))
}

#[derive(Default)]
struct Log {
    read: u64,
    /// Tools that have started but not answered yet.
    asked: HashMap<String, (String, Value)>,
    found: Value,
}

impl Log {
    /// Reads up to `most` more bytes, and the rest of the line it stops in.
    fn read_on(&mut self, path: &Path, most: u64) -> std::io::Result<()> {
        let size = std::fs::metadata(path)?.len();
        if size < self.read {
            *self = Self::default();
        }
        if size == self.read {
            return Ok(());
        }
        let mut file = std::fs::File::open(path)?;
        file.seek(SeekFrom::Start(self.read))?;
        let (mut file, mut raw, stop) = (BufReader::new(file), vec![], self.read + most);
        while self.read < stop {
            raw.clear();
            let n = file.read_until(b'\n', &mut raw)?;
            if !raw.ends_with(b"\n") {
                break; // still being written
            }
            self.read += n as u64;
            if let Ok(line) = serde_json::from_slice(&raw) {
                self.take(&line);
            }
        }
        Ok(())
    }

    /// Follows the same rules as the hooks: tools that worked, and what Claude said at the end of a turn.
    fn take(&mut self, line: &Value) {
        let (folder, at) = (Path::new(text(line, "cwd")), moment(line).unwrap_or_else(SystemTime::now));
        let message = &line["message"];
        for part in list(message, "content") {
            let new = match (text(line, "type"), text(part, "type")) {
                ("assistant", "tool_use") => {
                    self.asked.insert(text(part, "id").into(), (text(part, "name").into(), part["input"].clone()));
                    continue;
                }
                ("assistant", "text") if text(message, "stop_reason") == "end_turn" => {
                    from_tool(&Value::Null, &part["text"], folder, at)
                }
                ("user", "tool_result") => {
                    let Some((tool, input)) = self.asked.remove(text(part, "tool_use_id")) else { continue };
                    if part["is_error"].as_bool() == Some(true) {
                        continue;
                    }
                    let answer = if line["toolUseResult"].is_null() { &part["content"] } else { &line["toolUseResult"] };
                    from_step(&tool, &input, answer, folder, at)
                }
                _ => continue,
            };
            add(&mut self.found, &new);
        }
    }
}

/// Reads pictures from the chat's own log when its hooks never saved any, as in chats opened by an older version.
#[derive(Default)]
pub struct Logs(HashMap<String, Log>);

impl Logs {
    pub fn fill(&mut self, sessions: &mut [Value]) {
        let ids: HashSet<_> = sessions.iter().map(|s| text(s, "id")).collect();
        self.0.retain(|id, _| ids.contains(id.as_str()));
        let mut room = PART; // shared, so many long logs can't hold up the window
        for session in sessions.iter_mut().filter(|s| s["pictures"].is_null() && num(s, "seen") > 0.0) {
            let (id, path) = (text(session, "id").to_owned(), text(session, "transcript").to_owned());
            // Only chats in a tab show pictures. A closed one keeps what was found while it was open.
            let open = !text(session, "window").is_empty() && text(session, "state") != "closed";
            if path.is_empty() || crate::on_network(&path) || !(open || self.0.contains_key(&id)) {
                continue;
            }
            let log = self.0.entry(id).or_default();
            let before = log.read;
            let _ = log.read_on(Path::new(&path), room); // tried again next time
            room = room.saturating_sub(log.read.saturating_sub(before));
            if !log.found["pictures"].is_null() {
                session["pictures"] = log.found["pictures"].clone();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn finds_only_pictures_that_exist() {
        let folder = std::env::temp_dir().join(format!("shiftover pictures {}", crate::unique()));
        std::fs::create_dir_all(folder.join("out dir")).unwrap();
        let (a, b) = (folder.join("a.png"), folder.join("out dir").join("b é.JPG"));
        std::fs::write(&a, "x").unwrap();
        std::fs::write(&b, "x").unwrap();
        let full = a.display().to_string();
        assert_eq!(find(&format!("Saved to {full}."), Path::new("/")), std::slice::from_ref(&a));
        assert_eq!(find(&format!("wrote \"{full}\" and `a.png`"), &folder), std::slice::from_ref(&a));
        assert_eq!(find("see out dir/b é.JPG, a.png and missing.png", &folder), [b.clone(), a.clone()]);
        assert_eq!(find("--out=a.png", &folder), std::slice::from_ref(&a));
        assert!(
            find(
                "a.pngs a.txt .png 漢字.png \\\\host\\share\\a.png //host/share/a.png /\\host\\s\\a.png \\/host/s/a.png",
                &folder
            )
            .is_empty()
        );
        assert!(find(&"é.png ".repeat(LONGEST), &folder).is_empty());
        let started = std::time::Instant::now();
        find(&"gone.png ".repeat(20_000), &folder);
        assert!(started.elapsed() < Duration::from_secs(2));
        if cfg!(windows) {
            let unix = format!("/{}{}", full[..1].to_lowercase(), full[2..].replace('\\', "/"));
            assert_eq!(find(&unix, Path::new("C:/")).len(), 1);
        }
        let old = std::fs::File::options().write(true).open(&a).unwrap();
        old.set_modified(SystemTime::now() - Duration::from_secs(9000)).unwrap();
        assert_eq!(
            from_tool(&json!({"command": "ls"}), &json!({"stdout": "a.png\nout dir/b é.JPG"}), &folder, SystemTime::now()),
            [b]
        );
        assert_eq!(from_tool(&json!({"file_path": full}), &json!([]), &folder, SystemTime::now()), [a]);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn reads_the_time_in_a_log() {
        let seconds =
            |stamp: &str| Some(moment(&json!({"timestamp": stamp}))?.duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs());
        assert_eq!(seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(seconds("2024-02-29T12:00:00.000Z"), Some(1_709_208_000));
        assert_eq!(seconds("2026-12-31T04:02:28.221Z"), Some(1_798_689_748));
        assert_eq!(seconds("soon"), None);
    }
}
