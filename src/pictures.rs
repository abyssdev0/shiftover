//! Finds pictures a chat made or looked at, from the paths it mentions.
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const ENDINGS: [&str; 6] = ["png", "jpg", "jpeg", "gif", "webp", "bmp"];
/// A chat's own log can hold whole encoded files. Paths are never that long.
const LONGEST: usize = 200_000;
const MOST: usize = 24;
/// Each name can take a few looks at the disk, so a line naming thousands of files stops here.
const LOOKS: usize = 300;
const LONGEST_PATH: usize = 600;

pub fn is_picture(path: &Path) -> bool {
    path.extension().is_some_and(|e| ENDINGS.iter().any(|known| e.eq_ignore_ascii_case(known)))
}

/// When a picture was last changed. None if it's gone.
pub fn changed(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok().filter(|m| m.is_file())?.modified().ok()
}

fn locate(words: &str, folder: &Path) -> Option<PathBuf> {
    let words = words.strip_prefix("file:///").unwrap_or(words);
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
/// the answer count if they're new.
pub fn from_tool(input: &Value, answer: &Value, folder: &Path) -> Vec<PathBuf> {
    let (mut named, mut listed, mut looks) = (vec![], vec![], LOOKS);
    strings(input, &mut |s| named.extend(find_within(s, folder, &mut looks)));
    strings(answer, &mut |s| listed.extend(find_within(s, folder, &mut looks)));
    listed.retain(|p| recent(p) && !named.contains(p));
    listed.extend(named);
    listed
}

pub fn recent(path: &Path) -> bool {
    changed(path).is_some_and(|at| at.elapsed().is_ok_and(|age| age < Duration::from_secs(3600)))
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
        assert_eq!(from_tool(&json!({"command": "ls"}), &json!({"stdout": "a.png\nout dir/b é.JPG"}), &folder), [b]);
        assert_eq!(from_tool(&json!({"file_path": full}), &json!([]), &folder), [a]);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
