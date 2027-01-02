//! Helper job output and the model information reported by a helper.
use super::*;
use std::io::{BufRead, BufReader};
use std::sync::mpsc::SyncSender;

const LIMIT: usize = 4 << 20;

pub fn valid_id(id: &str) -> bool {
    id.split('-').count() == 3 && id.split('-').all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The pipe readers only append to memory. Even a stalled disk can't hold up a helper.
#[derive(Clone)]
pub struct Log {
    pending: Arc<Mutex<(Vec<u8>, usize)>>,
    wake: SyncSender<()>,
}

impl Log {
    pub fn start(path: PathBuf) -> Self {
        let (wake, read) = std::sync::mpsc::sync_channel(1);
        let pending = Arc::new(Mutex::new((Vec::new(), LIMIT)));
        let shared = pending.clone();
        let _ = std::thread::Builder::new().spawn(move || {
            let Ok(mut file) = File::create(path) else { return };
            while read.recv().is_ok() {
                let bytes = std::mem::take(&mut shared.lock().unwrap().0);
                if file.write_all(&bytes).is_err() {
                    break;
                }
            }
        });
        Self { pending, wake }
    }

    pub fn append(&self, bytes: &[u8]) {
        let mut pending = self.pending.lock().unwrap();
        let (buffer, left) = &mut *pending;
        if *left == 0 {
            return;
        }
        let n = bytes.len().min(*left);
        buffer.extend_from_slice(&bytes[..n]);
        *left -= n;
        if *left == 0 {
            buffer.extend_from_slice(b"\n[output too long - logging stopped]\n");
        }
        let _ = self.wake.try_send(());
    }
}

pub fn uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| if matches!(i, 8 | 13 | 18 | 23) { b == b'-' } else { b.is_ascii_hexdigit() })
}

/// Plain text for both the header reader and Watch. Discard terminal colours, titles and cursor commands.
pub fn clean(raw: &str) -> String {
    let mut chars = raw.chars();
    let mut out = String::new();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.next() {
                Some('[') => {
                    chars.find(|c| ('@'..='~').contains(c));
                }
                Some(']' | 'P' | '^' | '_') => {
                    let mut esc = false;
                    for c in chars.by_ref() {
                        if c == '\x07' || (esc && c == '\\') {
                            break;
                        }
                        esc = c == '\x1b';
                    }
                }
                _ => {}
            },
            '\n' | '\t' => out.push(c),
            '\r' if !chars.as_str().starts_with('\n') => out.push('\n'),
            _ if !c.is_control() => out.push(c),
            _ => {}
        }
    }
    out
}

fn codex_home() -> PathBuf {
    std::env::var_os("CODEX_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".codex"))
}

pub fn defaults() -> Value {
    File::open(codex_home().join("config.toml")).map(|f| config(BufReader::new(f))).unwrap_or_default()
}

fn config(reader: impl BufRead) -> Value {
    let mut defaults = json!({});
    let mut multiline = None;
    for line in reader.lines().map_while(Result::ok) {
        let line = line.trim();
        if let Some(delimiter) = multiline {
            if line.contains(delimiter) {
                multiline = None;
            }
            continue;
        }
        if line.starts_with('[') {
            break;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        let value = value.trim();
        if let Some(delimiter) = ["\"\"\"", "'''"].into_iter().find(|q| value.starts_with(q)) {
            if !value[3..].contains(delimiter) {
                multiline = Some(delimiter);
            }
            continue;
        }
        let field = match key.trim() {
            "model" => "model",
            "model_reasoning_effort" => "effort",
            _ => continue,
        };
        if let Some(quote @ ('"' | '\'')) = value.chars().next()
            && let Some((value, rest)) = value[1..].split_once(quote)
            && (rest.trim().is_empty() || rest.trim_start().starts_with('#'))
        {
            defaults[field] = json!(value);
        }
    }
    defaults
}

fn missing(job: &Value) -> bool {
    text(job, "model").is_empty() || text(job, "effort").is_empty()
}

fn session(job: &mut Value, root: &Path) {
    let id = text(job, "session");
    if !uuid(id) || !missing(job) {
        return;
    }
    let suffix = format!("-{id}.jsonl");
    let children = |dir: PathBuf| fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path());
    let Some(path) = children(root.join("sessions"))
        .flat_map(children)
        .flat_map(children)
        .flat_map(children)
        .find(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("rollout-") && n.ends_with(&suffix)))
    else {
        return;
    };
    let Ok(file) = File::open(path) else { return };
    for line in BufReader::new(file).lines().map_while(Result::ok) {
        if !line.contains("turn_context") {
            continue;
        }
        if let Ok(row) = serde_json::from_str::<Value>(&line)
            && row["type"] == "turn_context"
        {
            for field in ["model", "effort"] {
                if text(job, field).is_empty()
                    && let Some(value) = row["payload"][field].as_str()
                {
                    job[field] = json!(value);
                }
            }
            if !missing(job) {
                break;
            }
        }
    }
}

/// Only accept Codex's opening block, or explicit leading diagnostic fields on other tools' stderr.
pub fn reported(job: &mut Value, stderr: &str, codex: bool, ended: bool) -> bool {
    let mut changed = false;
    let had_session = uuid(text(job, "session"));
    let mut inside = false;
    let prefix = &stderr[..stderr.floor_char_boundary(stderr.len().min(8192))];
    for line in clean(prefix).split_inclusive('\n').take(20) {
        if !line.ends_with('\n') && (!ended || prefix.len() != stderr.len()) {
            break;
        }
        let line = line.trim();
        if codex && line == "--------" {
            if inside {
                break;
            }
            inside = true;
            continue;
        }
        if codex && !inside {
            let banner = line.to_ascii_lowercase();
            if line.is_empty() || banner.starts_with("openai codex") || banner.starts_with("reading prompt from stdin") {
                continue;
            }
            break;
        }
        let Some((key, value)) = line.split_once(':') else { break };
        let value = value.trim();
        let field = match key.trim().to_ascii_lowercase().as_str() {
            "model" => "model",
            "reasoning effort" | "effort" => "effort",
            "session id" if codex && uuid(value) => "session",
            _ if codex => continue,
            _ => break,
        };
        if !value.is_empty() && value.len() <= 128 && text(job, field).is_empty() {
            job[field] = json!(value);
            changed = true;
        }
    }
    if codex && (ended || (!had_session && changed)) {
        session(job, &codex_home());
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "01234567-89ab-cdef-0123-456789abcdef";

    #[test]
    fn header_only() {
        let mut job = json!({});
        let header = format!(
            "OpenAI Codex v0.180.0\n--------\nworkdir: .\nmodel: demo\nreasoning effort: medium\nsession id: {ID}\n--------\nuser\nmodel: fake"
        );
        assert!(reported(&mut job, &header, true, true));
        assert_eq!(job, json!({"model":"demo","effort":"medium","session":ID}));
        let mut job = json!({});
        reported(
            &mut job,
            "\x1b[32m--------\x1b[0m\r\nREASONING Effort: \x1b[1mhigh\x1b[0m\r\nsession ID: bad\n--------\nmodel: fake",
            true,
            true,
        );
        assert_eq!(job, json!({"effort":"high"}));
        assert!(!reported(&mut job, "user\n--------\nmodel: fake\n", true, true));
        assert!(!reported(&mut job, "--------\nmodel: incom", true, false));
        assert!(reported(&mut job, "Model: example\n", false, false));
        assert_eq!(job["model"], "example");
        assert_eq!(clean("\x1b]0;title\x07ok\x00\x1b[K"), "ok");
    }

    #[test]
    fn only_the_matching_session_fills_gaps() {
        let root = std::env::temp_dir().join(unique());
        let dir = root.join("sessions/2026/01/01");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(format!("rollout-test-{ID}.jsonl")),
            "{\"type\":\"other\",\"payload\":{\"model\":\"wrong\"}}\n{\"type\":\"turn_context\",\"payload\":{\"model\":\"demo\",\"effort\":\"low\"}}\n").unwrap();
        let mut job = json!({"session":ID,"effort":"high"});
        session(&mut job, &root);
        assert_eq!(job, json!({"session":ID,"model":"demo","effort":"high"}));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn only_top_level_defaults() {
        assert_eq!(config(&b"notes = '''\nmodel='wrong'\n'''\n"[..]), json!({}));
        let data = b"other = 'ignored'\nmodel = \"demo\" # comment\nmodel_reasoning_effort='low'\n [profile]\nmodel='wrong'\n";
        assert_eq!(config(&data[..]), json!({"model":"demo","effort":"low"}));
        assert_eq!(config(&b"[profile]\nmodel='wrong'\n"[..]), json!({}));
    }

    #[test]
    fn identifiers_are_not_paths_or_options() {
        assert!(valid_id(&unique()));
        assert!(uuid(ID));
        for s in [
            "",
            "../one",
            "a-b-c/..",
            r"a-b-c\file",
            "a-b-c:stream",
            "--last",
            "0123456789abcdef0123456789abcdef",
            "01234567-89ab-cdef-0123-456789abcdeg",
        ] {
            assert!(!valid_id(s));
            assert!(!uuid(s));
        }
        assert!(!uuid(&format!("{ID} ")));
    }

    #[test]
    fn log_fixture() {
        let Some(path) = std::env::var_os("SHIFTOVER_TEST_LOG") else { return };
        for (error, mark) in [(false, "first-out"), (true, "second-err"), (false, "third-out")] {
            if error {
                eprintln!("{mark}");
            } else {
                println!("{mark}");
                io::stdout().flush().unwrap();
            }
            // The child cannot proceed until the parent has actually logged this chunk.
            let start = Instant::now();
            while !fs::read_to_string(&path).unwrap_or_default().contains(mark) {
                assert!(start.elapsed() < Duration::from_secs(5));
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }

    #[test]
    fn live_output_in_order() {
        let path = std::env::temp_dir().join(unique());
        let mut cmd = quiet(std::env::current_exe().unwrap());
        cmd.args(["--exact", "jobs::tests::log_fixture", "--nocapture"]).env("SHIFTOVER_TEST_LOG", &path);
        let done = run_logged(cmd, "", Some(Log::start(path.clone())), |_, _| true).unwrap();
        assert!(done.ok, "{}", done.err);
        assert!(done.out.contains("third-out") && done.err.contains("second-err"));
        let words = fs::read_to_string(&path).unwrap();
        assert!(words.find("first-out").unwrap() < words.find("second-err").unwrap());
        assert!(words.find("second-err").unwrap() < words.find("third-out").unwrap());
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn capped_log_and_failed_writer() {
        let path = std::env::temp_dir().join(unique());
        let log = Log::start(path.clone());
        log.append(&vec![b'x'; LIMIT + 1]);
        log.append(b"discard");
        drop(log);
        let start = Instant::now();
        loop {
            if fs::metadata(&path).is_ok_and(|m| m.len() > LIMIT as u64) {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(10));
        }
        let words = fs::read_to_string(&path).unwrap();
        assert!(words[LIMIT..].starts_with("\n[output too long") && !words.contains("discard"));
        fs::remove_file(path).unwrap();
        let mut cmd = quiet(std::env::current_exe().unwrap());
        cmd.arg("--list");
        let done = run_logged(cmd, "", Some(Log::start(std::env::temp_dir())), |_, _| true).unwrap();
        assert!(done.ok && !done.out.is_empty());
    }
}
