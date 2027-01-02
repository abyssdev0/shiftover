//! State, usage, launching and handover logic. No interface code in here.
pub mod helpers;
pub mod history;
pub mod jobs;
#[cfg(target_os = "linux")]
pub mod linux;
pub mod local;
#[cfg(target_os = "macos")]
pub mod mac;
pub mod pictures;
pub mod tokens;
pub mod update;

use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub type Res<T> = Result<T, String>;

/// These would override each account's own login, so both accounts would become the same one.
pub const LOGIN_OVERRIDES: [&str; 3] = ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "CLAUDE_CODE_OAUTH_TOKEN"];
pub const LIST_TOOL: &str = "mcp__shiftover__show_tasks";
const DAY: f64 = 86_400.0;
const SHEET_LIMIT: usize = 9_000;

/// What to call this computer.
pub const PC: &str = if cfg!(target_os = "macos") { "Mac" } else { "PC" };

pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

pub fn unique() -> String {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    format!("{nanos:x}-{:x}-{:x}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed))
}

pub fn home() -> PathBuf {
    std::env::home_dir().unwrap_or_default()
}

/// This program's own file. Remembered from the first call, because Linux reports another name once an update replaces it.
pub fn my_exe() -> Res<PathBuf> {
    static EXE: OnceLock<Res<PathBuf>> = OnceLock::new();
    EXE.get_or_init(|| std::env::current_exe().map_err(|e| e.to_string())).clone()
}

pub fn data_dir() -> PathBuf {
    #[cfg(target_os = "linux")]
    let usual = linux::user_data;
    #[cfg(not(target_os = "linux"))]
    let usual = || {
        let place = if cfg!(target_os = "macos") { "Library/Application Support" } else { ".local/share" };
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| home().join(place))
    };
    let base = std::env::var_os("SHIFTOVER_HOME").map(PathBuf::from).unwrap_or_else(|| usual().join("Shiftover"));
    for sub in ["sessions", "jobs", "handovers"] {
        let _ = fs::create_dir_all(base.join(sub));
    }
    base
}

/// Just asking whether a network path exists can send this PC's login to whoever is named in it.
pub fn on_network(path: &str) -> bool {
    path.chars().take(2).filter(|c| matches!(c, '/' | '\\')).count() == 2
}

pub fn log_error(what: &str) {
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(data_dir().join("errors.log")) {
        let _ = writeln!(file, "{:.0} {what}", now());
    }
}

pub fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

pub fn write_json(path: &Path, value: &Value) -> Res<()> {
    let temp = path.with_extension(format!("{}.tmp", unique()));
    fs::write(&temp, value.to_string()).map_err(|e| e.to_string())?;
    let mut result = Ok(());
    for _ in 0..20 {
        result = fs::rename(&temp, path);
        if result.is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(20)); // Windows: another process is reading it right now
    }
    let _ = fs::remove_file(&temp);
    result.map_err(|e| e.to_string())
}

pub fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or("")
}

pub fn num(value: &Value, key: &str) -> f64 {
    value[key].as_f64().unwrap_or(0.0)
}

pub fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value[key].as_array().map_or(&[], Vec::as_slice)
}

pub fn clip(text: &str, most: usize) -> String {
    text.chars().take(most).collect()
}

pub fn clip_end(text: &str, most: usize) -> String {
    text.chars().skip(text.chars().count().saturating_sub(most)).collect()
}

// ---------- settings ----------

/// The effort, model, compaction window and Ultracode settings for new chats.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Style {
    pub effort: String,
    pub model: String,
    pub compact_at: String,
    pub ultracode: bool,
}

impl Style {
    fn append_args(self, args: &mut Vec<String>) {
        for (flag, value) in [("--effort", self.effort), ("--model", self.model), ("--autocompact", self.compact_at)] {
            if !value.is_empty() {
                args.extend([flag.to_owned(), value]);
            }
        }
    }

    fn from_saved(saved: &Value) -> Self {
        let known = |key: &str, all: &[(&str, &str)]| {
            all.iter().find(|(id, _)| *id == text(saved, key)).map_or("", |(id, _)| id).to_owned()
        };
        // Earlier versions saved Ultracode as an effort level, which also meant extra high.
        let old_style = text(saved, "effort") == "ultracode";
        Self {
            effort: if old_style { "xhigh".into() } else { known("effort", &EFFORTS) },
            model: known("model", &MODELS),
            compact_at: known("compact_at", &COMPACT_WINDOWS),
            ultracode: saved["ultracode"].as_bool().unwrap_or(old_style),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    pub id: String,
    pub name: String,
    pub dir: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Helper {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub edit: bool,
    pub command: Vec<String>,
    /// For local models: the server, which kind it is, and the default model (empty means the first one).
    pub url: String,
    pub api: String,
    pub model: String,
}

impl Helper {
    fn new(id: &str, name: &str, kind: &str) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            kind: kind.into(),
            edit: false,
            command: vec![],
            url: String::new(),
            api: String::new(),
            model: String::new(),
        }
    }
}

/// What Claude Code calls each level, and what the app calls it.
pub const EFFORTS: [(&str, &str); 6] =
    [("", "Default"), ("low", "Low"), ("medium", "Medium"), ("high", "High"), ("xhigh", "Extra high"), ("max", "Max")];
pub const COMPACT_WINDOWS: [(&str, &str); 5] =
    [("", "Default"), ("200000", "200k"), ("400000", "400k"), ("600000", "600k"), ("1000000", "1M")];
pub const MODELS: [(&str, &str); 5] =
    [("", "Default"), ("fable", "Fable"), ("opus", "Opus"), ("sonnet", "Sonnet"), ("haiku", "Haiku")];

#[derive(Clone, Debug)]
pub struct Config {
    pub accounts: Vec<Account>,
    pub helpers: Vec<Helper>,
    pub project: String,
    /// Folders the user has saved, in the order they added them.
    pub projects: Vec<String>,
    pub limit_at: f64,
    /// A Windows notification when an account gets this full.
    pub alerts: bool,
    pub alert_at: f64,
    /// For chats opened from here. Empty leaves the choice to Claude Code.
    pub effort: String,
    pub model: String,
    pub compact_at: String,
    /// Lets Claude split big tasks across many agents. Works alongside any effort level.
    pub ultracode: bool,
    /// Accounts with their own choices instead of the shared ones.
    pub styles: HashMap<String, Style>,
    pub auto_fresh: bool,
    pub context_at: f64,
    /// Closes the old chat's window after a handover.
    pub close_old: bool,
    /// Closes it even if background jobs are still running in it.
    pub close_busy: bool,
    pub close_idle: bool,
    pub idle_hours: f64,
    /// Looks for a newer Shiftover now and then.
    pub updates: bool,
    pub theme: String,
}

impl Default for Config {
    fn default() -> Self {
        let account = |id: &str, name: &str, dir: &str| Account { id: id.into(), name: name.into(), dir: dir.into() };
        Self {
            accounts: vec![account("one", "Account 1", ""), account("two", "Account 2", "~/.claude-second")],
            helpers: vec![Helper::new("chatgpt", "ChatGPT", "codex"), Helper::new("gemini", "Gemini", "gemini")],
            projects: vec![],
            project: String::new(),
            limit_at: 90.0,
            alerts: true,
            alert_at: 85.0,
            effort: String::new(),
            model: String::new(),
            compact_at: String::new(),
            ultracode: false,
            styles: HashMap::new(),
            auto_fresh: false,
            context_at: 60.0,
            close_old: false,
            close_busy: false,
            close_idle: true,
            idle_hours: 2.0,
            updates: true,
            theme: "classic".into(),
        }
    }
}

impl Config {
    pub fn load() -> Self {
        let path = data_dir().join("config.json");
        for _ in 0..5 {
            if let Some(saved) = read_json(&path) {
                return Self::from_saved(&saved);
            }
            if !path.exists() {
                return Self::default();
            }
            std::thread::sleep(Duration::from_millis(20)); // it may be in the middle of being replaced
        }
        // The next change would overwrite it, so keep what's there.
        let _ = fs::copy(&path, path.with_file_name("config.bad.json"));
        Self::default()
    }

    pub fn from_saved(saved: &Value) -> Self {
        let mut config = Self::default();
        let s = |v: &Value, k: &str| text(v, k).to_owned();
        if saved["accounts"].as_array().is_some_and(|a| !a.is_empty()) {
            config.accounts = list(saved, "accounts")
                .iter()
                .map(|a| Account { id: s(a, "id"), name: s(a, "name"), dir: s(a, "dir") })
                .collect();
        }
        if saved["helpers"].is_array() {
            config.helpers = list(saved, "helpers")
                .iter()
                .map(|h| Helper {
                    id: s(h, "id"),
                    name: s(h, "name"),
                    kind: s(h, "kind"),
                    edit: h["edit"].as_bool().unwrap_or(false),
                    url: s(h, "url"),
                    api: s(h, "api"),
                    model: s(h, "model"),
                    command: list(h, "command").iter().filter_map(|c| c.as_str().map(str::to_owned)).collect(),
                })
                .collect();
        }
        config.project = s(saved, "project");
        config.projects = list(saved, "projects").iter().filter_map(|p| p.as_str().map(str::to_owned)).collect();
        if !config.project.is_empty() {
            let current = config.project.clone();
            config.save_project(&current);
        }
        let shared = Style::from_saved(saved);
        (config.effort, config.model, config.compact_at, config.ultracode) =
            (shared.effort, shared.model, shared.compact_at, shared.ultracode);
        for account in list(saved, "accounts").iter().filter(|a| a["style"].is_object()) {
            config.styles.insert(s(account, "id"), Style::from_saved(&account["style"]));
        }
        config.limit_at = saved["limit_at"].as_f64().unwrap_or(config.limit_at);
        config.alerts = saved["alerts"].as_bool().unwrap_or(config.alerts);
        config.alert_at = saved["alert_at"].as_f64().unwrap_or(config.alert_at);
        config.close_old = saved["close_old"].as_bool().unwrap_or(false);
        config.close_busy = saved["close_busy"].as_bool().unwrap_or(false);
        config.close_idle = saved["close_idle"].as_bool().unwrap_or(config.close_idle);
        config.idle_hours = saved["idle_hours"].as_f64().unwrap_or(config.idle_hours);
        config.updates = saved["updates"].as_bool().unwrap_or(config.updates);
        config.theme = s(saved, "theme");
        config.context_at = saved["context_at"].as_f64().unwrap_or(config.context_at);
        config.auto_fresh = saved["auto_fresh"].as_bool().unwrap_or(false);
        config
    }

    pub fn save(&self) -> Res<()> {
        let accounts: Vec<_> = self
            .accounts
            .iter()
            .map(|a| {
                let mut saved = json!({"id": a.id, "name": a.name, "dir": a.dir});
                if let Some(style) = self.styles.get(&a.id) {
                    saved["style"] = json!({"effort": style.effort, "model": style.model, "compact_at": style.compact_at, "ultracode": style.ultracode});
                }
                saved
            })
            .collect();
        let helpers: Vec<_> = self
            .helpers
            .iter()
            .map(|h| {
                json!({"id": h.id, "name": h.name, "kind": h.kind, "edit": h.edit, "command": h.command,
                             "url": h.url, "api": h.api, "model": h.model})
            })
            .collect();
        write_json(
            &data_dir().join("config.json"),
            &json!({
            "accounts": accounts, "helpers": helpers, "projects": self.projects, "effort": self.effort, "model": self.model, "compact_at": self.compact_at, "ultracode": self.ultracode, "alerts": self.alerts, "alert_at": self.alert_at, "project": self.project, "limit_at": self.limit_at,
            "auto_fresh": self.auto_fresh, "context_at": self.context_at, "close_old": self.close_old, "close_busy": self.close_busy, "close_idle": self.close_idle, "idle_hours": self.idle_hours, "updates": self.updates, "theme": self.theme}),
        )
    }

    /// What new chats on this account start with.
    pub fn style_for(&self, account: &str) -> Style {
        let shared = || Style {
            effort: self.effort.clone(),
            model: self.model.clone(),
            compact_at: self.compact_at.clone(),
            ultracode: self.ultracode,
        };
        self.styles.get(account).cloned().unwrap_or_else(shared)
    }

    /// Changes one account's own choices, or the shared ones if no account is given.
    pub fn set_style(&mut self, account: Option<&str>, style: Style) {
        match account {
            Some(id) => drop(self.styles.insert(id.to_owned(), style)),
            None => {
                (self.effort, self.model, self.compact_at, self.ultracode) =
                    (style.effort, style.model, style.compact_at, style.ultracode)
            }
        }
    }

    pub fn save_project(&mut self, folder: &str) {
        if !self.projects.iter().any(|p| history::same_folder(p, folder)) {
            self.projects.push(folder.to_owned());
        }
    }

    /// Folders a new terminal can open in, as a name and a path. The default comes first.
    pub fn places(&self) -> Vec<(String, String)> {
        let mut folders: Vec<&String> = vec![];
        for folder in std::iter::once(&self.project).chain(&self.projects).filter(|f| !f.is_empty()) {
            if !folders.iter().any(|f| history::same_folder(f, folder)) {
                folders.push(folder);
            }
        }
        let name = |path: &str| path.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or(path).to_owned();
        folders
            .iter()
            .map(|folder| {
                let mut words = name(folder);
                // Two folders can share a name, so those also say where they are.
                if folders.iter().filter(|f| name(f).eq_ignore_ascii_case(&words)).count() > 1
                    && let Some(parent) = Path::new(folder).parent()
                {
                    words += &format!(" in {}", name(&parent.to_string_lossy()));
                }
                if history::same_folder(folder, &self.project) {
                    words += " (default)";
                }
                (words, (*folder).clone())
            })
            .collect()
    }

    fn taken(&self, id: &str) -> bool {
        id == "all" || self.accounts.iter().any(|a| a.id == id) || self.helpers.iter().any(|h| h.id == id)
    }

    pub fn add_account(&mut self, name: &str) {
        let number =
            (3..).find(|n| !self.taken(&format!("acc{n}")) && !expand(&format!("~/.claude-shiftover-{n}")).exists()).unwrap_or(3);
        self.accounts.push(Account {
            id: format!("acc{number}"),
            name: clip(name.trim(), 30),
            dir: format!("~/.claude-shiftover-{number}"),
        });
    }

    pub fn add_helper(&mut self, name: &str, kind: &str) -> &mut Helper {
        let slug: String = name.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_lowercase();
        let slug = if slug.is_empty() { "helper".to_owned() } else { slug };
        let id =
            std::iter::once(slug.clone()).chain((2..).map(|n| format!("{slug}{n}"))).find(|id| !self.taken(id)).unwrap_or(slug);
        let place = self.helpers.len();
        self.helpers.push(Helper::new(&id, &clip(name.trim(), 30), kind));
        &mut self.helpers[place]
    }
}

pub fn expand(path: &str) -> PathBuf {
    path.strip_prefix("~/").map_or_else(|| PathBuf::from(path), |rest| home().join(rest))
}

/// Splits a typed command into words, keeping "quoted parts" together. Backslashes stay as they are for Windows paths.
pub fn split_command(line: &str) -> Vec<String> {
    let (mut words, mut word, mut quoted, mut started) = (vec![], String::new(), false, false);
    for c in line.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                started = true
            }
            c if c.is_whitespace() && !quoted => {
                if started {
                    words.push(std::mem::take(&mut word))
                }
                started = false;
            }
            c => {
                word.push(c);
                started = true
            }
        }
    }
    if started {
        words.push(word)
    }
    words
}

// ---------- session state, written by Claude Code hooks and the status line ----------

fn lock(path: &Path) -> Res<File> {
    let file = OpenOptions::new().create(true).truncate(false).write(true).open(path).map_err(|e| e.to_string())?;
    for _ in 0..200 {
        if file.try_lock().is_ok() {
            return Ok(file); // released when the file is dropped
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Err("the state file is busy".into())
}

/// Tells hooks which window a chat runs in, so the app can close the right one.
const WINDOW: &str = "SHIFTOVER_WINDOW";

/// Forgets the chat this app was started from, if any. Otherwise that chat's tab would be written into other chats' records,
/// and new chats would think they're running inside it. Call it first, before any threads.
pub fn start_clean() {
    for name in [WINDOW, "CLAUDECODE", "CLAUDE_CODE_ENTRYPOINT", "CLAUDE_CODE_SESSION_ID", "CLAUDE_PROJECT_DIR"] {
        // Safety: nothing else is running yet that could read it.
        unsafe { std::env::remove_var(name) };
    }
}

fn record(account: &str, data: &Value, apply: impl FnOnce(&mut Value)) -> Res<()> {
    let id = text(data, "session_id");
    if id.is_empty() || id.len() > 100 || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Ok(());
    }
    let folder = data_dir().join("sessions");
    let path = folder.join(format!("{id}.json"));
    let _guard = lock(&folder.join(format!("{id}.lock")))?;
    let mut state = read_json(&path).filter(Value::is_object).unwrap_or_else(|| {
        json!({
        "id": id, "tasks": {}, "prompts": [], "files": [], "state": "idle", "doing": "", "state_at": 0.0})
    });
    state["account"] = json!(account);
    if let Ok(window) = std::env::var(WINDOW) {
        state["window"] = json!(window);
    }
    if !text(data, "transcript_path").is_empty() {
        state["transcript"] = data["transcript_path"].clone();
    }
    apply(&mut state);
    write_json(&path, &state)
}

pub fn on_statusline(account: &str, data: &Value, at: f64) -> Res<()> {
    record(account, data, |state| {
        let limits = &data["rate_limits"];
        // Only a changed reading counts as news: an idle old chat keeps repeating stale numbers.
        if limits.is_object() && *limits != state["limits"] {
            state["limits"] = limits.clone();
            state["limits_at"] = json!(at);
        }
        if let Some(used) = data["context_window"]["used_percentage"].as_f64() {
            state["context"] = json!(used);
        }
        let project = [text(&data["workspace"], "project_dir"), text(data, "cwd")].into_iter().find(|p| !p.is_empty());
        if let Some(project) = project {
            state["project"] = json!(project);
        }
        state["seen"] = json!(at);
    })
}

fn describe(tool: &str, args: &Value) -> String {
    let path = [text(args, "file_path"), text(args, "notebook_path")].concat();
    let name = path.rsplit(['/', '\\']).next().unwrap_or("");
    match tool {
        "Edit" | "Write" | "NotebookEdit" => format!("Editing {name}"),
        "Read" => format!("Reading {name}"),
        "Bash" | "PowerShell" => {
            let shown = if text(args, "description").is_empty() { text(args, "command") } else { text(args, "description") };
            clip(shown, 120)
        }
        "Grep" | "Glob" => format!("Searching for {}", clip(text(args, "pattern"), 60)),
        "Agent" | "Task" => format!("Subagent: {}", clip(text(args, "description"), 80)),
        t if t.ends_with("__ask_helper") => format!("Asking {}", text(args, "helper")),
        t if is_task_tool(t) => "Updating the task list".into(),
        t => format!("Using {t}"),
    }
}

fn is_task_tool(tool: &str) -> bool {
    matches!(tool, "TaskCreate" | "TaskUpdate" | "TodoWrite") || tool == LIST_TOOL
}

fn apply_task(state: &mut Value, tool: &str, args: &Value, response: &Value, at: f64) {
    if tool == "TodoWrite" || tool == LIST_TOOL {
        if at < num(state, "tasks_at") {
            return; // hooks can finish out of order
        }
        state["tasks_at"] = json!(at);
        let items = if tool == LIST_TOOL { list(args, "tasks") } else { list(args, "todos") };
        let tasks: Map<String, Value> = items
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let title = [text(t, "content"), text(t, "title")].concat();
                let status = if text(t, "status").is_empty() { "pending" } else { text(t, "status") };
                (format!("{i:03}"), json!({"title": title, "status": status, "at": at}))
            })
            .collect();
        state["tasks"] = Value::Object(tasks);
        return;
    }
    let plain = |v: &Value| v.as_str().map(str::to_owned).or_else(|| v.as_u64().map(|n| n.to_string()));
    let from_text = || {
        let raw = response.to_string();
        let digits: String = raw.split_once('#')?.1.chars().take_while(char::is_ascii_digit).collect();
        (!digits.is_empty()).then_some(digits)
    };
    let Some(id) = plain(&args["taskId"]).or_else(|| plain(&response["task"]["id"])).or_else(from_text) else { return };
    let Some(tasks) = state["tasks"].as_object_mut() else { return };
    let id = format!("{id:0>4}");
    if text(args, "status") == "deleted" {
        tasks.remove(&id);
        return;
    }
    let task = tasks
        .entry(id.clone())
        .or_insert_with(|| json!({"title": format!("Task {}", id.trim_start_matches('0')), "status": "pending", "at": 0.0}));
    if !text(args, "subject").is_empty() {
        task["title"] = args["subject"].clone();
    }
    if !text(args, "status").is_empty() && at >= num(task, "at") {
        task["status"] = args["status"].clone();
        task["at"] = json!(at);
    }
}

/// What each background job is running. Null if Claude Code didn't say.
fn background_jobs(jobs: &Value) -> Value {
    let name = |job: &Value| {
        let words = ["command", "description", "type"].map(|key| text(job, key));
        clip(words.into_iter().find(|w| !w.is_empty()).unwrap_or("a job"), 300)
    };
    json!(jobs.as_array().map(|jobs| jobs.iter().filter(|job| unfinished(job)).map(name).collect::<Vec<_>>()))
}

/// Watchers only report and may never end, so they don't count as work.
fn unfinished(job: &Value) -> bool {
    !matches!(text(job, "type"), "monitor" | "hook") && !ended(job)
}

fn ended(job: &Value) -> bool {
    matches!(text(job, "status"), "completed" | "failed" | "killed" | "cancelled")
}

/// How many watchers could still wake the chat. They don't hold up a handover, but a chat nobody handed over still needs them.
fn watchers(jobs: &Value) -> usize {
    jobs.as_array().map_or(0, |jobs| jobs.iter().filter(|job| text(job, "type") == "monitor" && !ended(job)).count())
}

fn nothing_to_wake_it(chat: &Value) -> bool {
    nothing_running(chat) && num(chat, "watchers") == 0.0
}

fn nothing_running(chat: &Value) -> bool {
    chat["background"].as_array().is_some_and(Vec::is_empty)
}

fn push_capped(state: &mut Value, key: &str, value: String, keep_first: usize, most: usize) {
    if let Some(items) = state[key].as_array_mut() {
        items.push(json!(value));
        if items.len() > most {
            items.remove(keep_first);
        }
    }
}

fn pictures_in(event: &str, tool: &str, data: &Value) -> Vec<PathBuf> {
    let folder = Path::new(text(data, "cwd"));
    let at = SystemTime::now();
    match event {
        "PostToolUse" => pictures::from_step(tool, &data["tool_input"], &data["tool_response"], folder, at),
        "Stop" => pictures::from_tool(&Value::Null, &data["last_assistant_message"], folder, at),
        _ => vec![],
    }
}

pub fn on_hook(account: &str, data: &Value, at: f64) -> Res<()> {
    let (event, tool, args) = (text(data, "hook_event_name"), text(data, "tool_name"), &data["tool_input"]);
    let pictures = pictures_in(event, tool, data); // looks at the disk, so it's done before taking the lock
    record(account, data, |state| {
        let previous = (text(state, "state").to_owned(), text(state, "doing").to_owned());
        state["seen"] = json!(at.max(num(state, "seen")));
        if text(state, "project").is_empty() {
            state["project"] = data["cwd"].clone();
        }
        pictures::add(state, &pictures);
        let next: Option<(&str, String)> = match event {
            "UserPromptSubmit" => {
                let prompt = text(data, "prompt").trim();
                if !prompt.is_empty() {
                    push_capped(state, "prompts", clip(prompt, 1200), 1, 8);
                }
                if !automatic(prompt) {
                    state["handed_over"] = Value::Null; // it's in use again
                    state["asked"] = json!(num(state, "asked") + 1.0);
                }
                state["limit_hit"] = json!(false);
                Some(("working", "Thinking".into()))
            }
            "PreToolUse" if tool == "AskUserQuestion" => Some(("waiting", "Asked you a question".into())),
            "PreToolUse" => Some(("working", describe(tool, args))),
            "PostToolUse" => {
                if is_task_tool(tool) {
                    apply_task(state, tool, args, &data["tool_response"], at);
                }
                if matches!(tool, "Edit" | "Write" | "NotebookEdit") {
                    let name = [text(args, "file_path"), text(args, "notebook_path")].concat();
                    if let Some(files) = state["files"].as_array_mut() {
                        files.retain(|f| f.as_str() != Some(&name));
                    }
                    push_capped(state, "files", name, 0, 40);
                }
                Some(("working", if previous.0 == "working" { previous.1 } else { "Thinking".into() }))
            }
            "PermissionRequest" => Some(("waiting", format!("Needs your OK: {}", describe(tool, args)))),
            "Stop" => {
                state["crons"] = json!(list(data, "session_crons").len());
                state["background"] = background_jobs(&data["background_tasks"]);
                state["watchers"] = json!(watchers(&data["background_tasks"]));
                state["last_reply"] = json!(clip_end(text(data, "last_assistant_message"), 3000));
                Some(("idle", "Finished, your turn".into()))
            }
            "StopFailure" => {
                let hit = [text(data, "error"), text(data, "error_type")].concat().contains("rate_limit");
                state["limit_hit"] = json!(hit);
                if data["background_tasks"].is_array() {
                    state["background"] = background_jobs(&data["background_tasks"]);
                    state["watchers"] = json!(watchers(&data["background_tasks"]));
                }
                Some(("idle", if hit { "Stopped: usage limit reached" } else { "Stopped by an error" }.into()))
            }
            "SessionEnd" => Some(("closed", "Closed".into())),
            _ => None,
        };
        // Background hooks can finish out of order, so an older event never replaces a newer one.
        if let Some((name, doing)) = next
            && at >= num(state, "state_at")
        {
            state["state"] = json!(name);
            state["doing"] = json!(doing);
            state["state_at"] = json!(at);
        }
    })
}

fn load_folder(sub: &str) -> Vec<Value> {
    let Ok(entries) = fs::read_dir(data_dir().join(sub)) else { return vec![] };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .filter_map(|p| read_json(&p))
        .filter(Value::is_object)
        .collect()
}

fn newest_first(items: &mut [Value], key: &str) {
    items.sort_by(|a, b| num(b, key).total_cmp(&num(a, key)));
}

pub fn load_sessions(max_age: f64, at: f64) -> Vec<Value> {
    let mut found = load_folder("sessions");
    found.retain(|s| at - num(s, "seen") < max_age);
    newest_first(&mut found, "seen");
    found
}

/// The chat a tab is showing. A tab can have had several, so the newest one that's still open wins.
pub fn chat_in_window<'a>(sessions: &'a [Value], window: &str) -> Option<&'a Value> {
    let rank = |s: &Value| ((text(s, "state") != "closed", in_background(s)), num(s, "seen"));
    sessions.iter().filter(|s| text(s, "window") == window).max_by(|a, b| {
        let (a, b) = (rank(a), rank(b));
        a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))
    })
}

pub fn in_background(chat: &Value) -> bool {
    chat["in_background"].as_bool() == Some(true)
}

/// A prompt no person typed: a finished job, or a message from another chat.
fn automatic(prompt: &str) -> bool {
    prompt.starts_with("<task-notification") || prompt.starts_with("<cross-session-message")
}

fn used(chat: &Value) -> bool {
    !list(chat, "prompts").is_empty()
}

/// What Claude Code's background service is running.
#[derive(Clone, Default)]
pub struct Background {
    /// Each background chat, and whether someone is looking at it.
    pub watched: HashMap<String, bool>,
    /// What Claude Code calls each one, for opening it again.
    pub jobs: HashMap<String, String>,
    /// Chats that were moved to the background, and the job that carries each one on as a copy.
    pub parked: HashMap<String, String>,
}

impl Background {
    /// What to open for a saved chat that's running in the background now: its own id or that of the copy carrying it on, and
    /// what Claude Code calls it.
    pub fn live(&self, id: &str) -> Option<(&str, &str)> {
        let found = self.jobs.get_key_value(id).or_else(|| {
            let parked = self.parked.get(id)?;
            self.jobs.iter().find(|(copy, job)| *job == parked || copy.starts_with(parked.as_str()))
        });
        found.map(|(id, job)| (id.as_str(), job.as_str()))
    }
}

pub fn background_chats(accounts: &[Account]) -> Background {
    let mut found = Background::default();
    let mut own: HashMap<String, (f64, String)> = HashMap::new();
    for account in accounts {
        let base = if account.dir.is_empty() { home().join(".claude") } else { expand(&account.dir) };
        for entry in fs::read_dir(base.join("sessions")).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let Some(chat) = read_json(&path) else { continue };
            let id = text(&chat, "sessionId").to_owned();
            if text(&chat, "kind") == "bg" {
                // It goes on a command line, so anything that could pass for an option is left out.
                let job = text(&chat, "jobId");
                if job.starts_with(|c: char| c.is_ascii_alphanumeric())
                    && job.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                {
                    found.jobs.insert(id.clone(), job.to_owned());
                }
                found.watched.insert(id, chat["unwatched"].as_bool() != Some(true));
            } else {
                // The same chat may have been opened again since, so the newest program counts.
                let newest = own.entry(id).or_default();
                if num(&chat, "startedAt") >= newest.0 {
                    *newest = (num(&chat, "startedAt"), text(&chat, "parkedJobId").to_owned());
                }
            }
        }
    }
    found.parked = own.into_iter().filter(|(_, (_, job))| !job.is_empty()).map(|(id, (_, job))| (id, job)).collect();
    found
}

/// An open tab.
pub struct Tab {
    pub window: String,
    pub account: String,
    pub project: String,
    /// The background chat it was opened to show, if any.
    pub job: String,
}

/// A background chat names the tab its service was started from, which is often another one or long gone. Claude Code doesn't
/// say which tab shows it, so it's matched here, best clue first. When that isn't clear it has no tab. `showing` remembers
/// each match, so a new tab in the same project can't confuse it.
pub fn place_background_chats(
    sessions: &mut [Value],
    background: &Background,
    tabs: &[Tab],
    showing: &mut HashMap<String, String>,
) {
    for s in sessions.iter_mut() {
        if let Some(watched) = background.watched.get(text(s, "id")) {
            s["in_background"] = json!(true);
            s["unwatched"] = json!(!watched);
            s["window"] = Value::Null;
        } else if background.parked.contains_key(text(s, "id")) {
            s["state"] = json!("closed"); // its copy in the background carries on instead
            s["parked"] = json!(true);
        }
    }
    struct View<'a> {
        tab: &'a Tab,
        /// The tab's own chat has ended or moved, so it can only be showing a background one.
        sure: bool,
        job: String,
    }
    let mut views: Vec<View> = vec![];
    for tab in tabs {
        let own: Vec<&Value> = sessions.iter().filter(|s| text(s, "window") == tab.window).collect();
        let ended = own.iter().all(|s| text(s, "state") == "closed");
        let moved = own.iter().find_map(|s| background.parked.get(text(s, "id"))).unwrap_or(&tab.job);
        let job = moved.clone();
        if (!own.is_empty() || !job.is_empty()) && own.iter().all(|s| text(s, "state") == "closed" || !used(s)) {
            views.push(View { tab, sure: ended || !job.is_empty(), job });
        }
    }
    let mut chats: Vec<&Value> =
        sessions.iter().filter(|s| background.watched.get(text(s, "id")) == Some(&true) && used(s)).collect();
    let account = |v: &View, s: &Value| v.tab.account == text(s, "account");
    let project = |v: &View, s: &Value| account(v, s) && history::same_folder(&v.tab.project, text(s, "project"));
    let before = |v: &View, s: &Value| showing.get(text(s, "id")) == Some(&v.tab.window);
    let named = |s: &Value, job: &String| background.jobs.get(text(s, "id")) == Some(job) || text(s, "id").starts_with(job);
    let moved = |v: &View, s: &Value| !v.job.is_empty() && named(s, &v.job);
    type Clue<'a> = &'a dyn Fn(&View, &Value) -> bool;
    let clues: [Clue; 5] = [&before, &moved, &|v, s| v.sure && project(v, s), &project, &|v, s| v.sure && account(v, s)];
    let mut found: HashMap<String, String> = HashMap::new();
    for clue in clues {
        let hits: Vec<(&str, &str)> = views
            .iter()
            .flat_map(|v| chats.iter().filter(|s| clue(v, s)).map(|s| (v.tab.window.as_str(), text(s, "id"))))
            .collect();
        for (window, chat) in &hits {
            if hits.iter().filter(|h| h.0 == *window || h.1 == *chat).count() == 1 {
                found.insert((*chat).to_owned(), (*window).to_owned());
            }
        }
        views.retain(|v| !found.values().any(|w| *w == v.tab.window));
        chats.retain(|s| !found.contains_key(text(s, "id")));
    }
    for s in sessions.iter_mut() {
        if let Some(window) = found.get(text(s, "id")) {
            s["window"] = json!(window);
        }
    }
    *showing = found;
}

/// Whether a chat ends when this tab closes. One in the background carries on without it.
pub fn ends_with_tab(chat: &Value, window: &str) -> bool {
    let open = text(chat, "state") != "closed" || chat["parked"].as_bool() == Some(true);
    text(chat, "window") == window && open && !in_background(chat)
}

/// Whether a tab holds another chat in use, so closing the tab would end that one too.
pub fn shares_window(chat: &Value, sessions: &[Value]) -> bool {
    let window = text(chat, "window");
    sessions.iter().any(|s| s["id"] != chat["id"] && text(s, "window") == window && text(s, "state") != "closed" && used(s))
}

pub fn load_jobs(at: f64) -> Vec<Value> {
    let mut found = load_folder("jobs");
    let folder = data_dir().join("jobs");
    found.retain(|j| at - num(j, "started") < DAY);
    for job in &mut found {
        let id = text(job, "id");
        job["has_log"] = json!(jobs::valid_id(id) && folder.join(format!("{id}.log")).is_file());
        if text(job, "status") == "running" && at - num(job, "beat") > 30.0 {
            job["status"] = json!("stopped");
            job["error"] = json!("The helper ended without finishing.");
        }
    }
    newest_first(&mut found, "started");
    found
}

/// Removes this app's own records once they are 30 days old.
pub fn tidy() {
    let log = data_dir().join("errors.log");
    if let Ok(words) = fs::read(&log)
        && words.len() > 1_000_000
    {
        let _ = fs::write(&log, &words[words.len() - 200_000..]);
    }
    for sub in ["sessions", "jobs", "handovers"] {
        for entry in fs::read_dir(data_dir().join(sub)).into_iter().flatten().flatten() {
            let age = entry.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
            if age.is_some_and(|a| a.as_secs_f64() > 30.0 * DAY) {
                let path = entry.path();
                if fs::remove_file(&path).is_ok() && sub == "jobs" && path.extension().is_some_and(|e| e == "json") {
                    let _ = fs::remove_file(path.with_extension("log"));
                }
            }
        }
    }
}

// ---------- usage ----------

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
    pub used: f64,
    pub resets: f64,
}

#[derive(Clone, Debug, Default)]
pub struct Usage {
    pub models: Vec<(String, Window)>,
    pub five: Option<Window>,
    pub week: Option<Window>,
    /// When this was read, or 0 if it never has been.
    pub at: f64,
}

impl Usage {
    pub fn highest(&self) -> f64 {
        [self.five, self.week].into_iter().flatten().map(|w| w.used).fold(0.0, f64::max)
    }
}

fn window(used: Option<f64>, resets: f64, at: f64) -> Option<Window> {
    let used = used?;
    Some(if resets > 0.0 && resets <= at { Window { used: 0.0, resets: 0.0 } } else { Window { used, resets } })
}

/// The newest reading, whether it came from a chat's status line or from asking Claude Code directly.
pub fn account_usage(account: &str, sessions: &[Value], at: f64) -> Usage {
    let asked = read_json(&reading_path(account)).filter(|r| r["limits"].is_object());
    let seen = sessions.iter().filter(|s| text(s, "account") == account && s["limits"].is_object());
    let Some(best) = seen.chain(asked.as_ref()).max_by(|a, b| num(a, "limits_at").total_cmp(&num(b, "limits_at"))) else {
        return Usage::default();
    };
    let view = |key: &str| window(best["limits"][key]["used_percentage"].as_f64(), num(&best["limits"][key], "resets_at"), at);
    // Status lines don't carry the individual weekly limits.
    let mut models = Vec::new();
    if let Some(saved) = asked.as_ref().and_then(|r| r["limits"]["models"].as_object()) {
        for (name, limit) in saved {
            if let Some(w) = window(limit["used_percentage"].as_f64(), num(limit, "resets_at"), at) {
                models.push((name.clone(), w));
            }
        }
    }
    Usage { models, five: view("five_hour"), week: view("seven_day"), at: num(best, "limits_at") }
}

fn reading_path(account: &str) -> PathBuf {
    data_dir().join(format!("reading-{account}.json"))
}

/// Reads the "Current session: 48% used" and "Current week (all models): 94% used" lines. Returns (5-hour, weekly).
/// How much of a limit is used and when it resets, which is 0 if the report didn't say.
type Reported = (f64, f64);

/// The 5-hour limit, if there is one, and the weekly one.
pub fn parse_usage(report: &str, at: f64, behind_utc: Option<f64>) -> Option<(Option<Reported>, Reported)> {
    let reading = parse_report(report, at, behind_utc)?;
    Some((reading.five, reading.week))
}

struct Report {
    five: Option<Reported>,
    week: Reported,
    models: Vec<(String, Reported)>,
}

fn parse_report(report: &str, at: f64, behind_utc: Option<f64>) -> Option<Report> {
    let lines: Vec<String> = report.lines().map(|l| l.trim().to_lowercase()).collect();
    let find = |wanted: &dyn Fn(&str) -> bool, longest: f64| {
        lines.iter().enumerate().filter(|(_, l)| wanted(l)).find_map(|(i, first)| {
            // The number and the reset time can each be on the next line instead of this one.
            let rest = lines[i + 1..].iter().take(3).take_while(|l| !l.starts_with("current "));
            let words = rest.fold(first.clone(), |all, l| all + " " + l);
            let before = words.split_once('%')?.0;
            let digits = before.rsplit(|c: char| !c.is_ascii_digit() && c != '.').next()?;
            let value: f64 = digits.parse().ok()?;
            let left = words.contains("% left") || words.contains("% remaining");
            let resets = words.split_once("resets").and_then(|(_, when)| parse_reset(when, at, behind_utc));
            let resets = resets.filter(|t| (at..at + longest).contains(t)).unwrap_or(0.0);
            (0.0..=100.0).contains(&value).then_some((if left { 100.0 - value } else { value }, resets))
        })
    };
    // Some plans have extra weekly limits for one model, which aren't the main one.
    let week =
        find(&|l| l.starts_with("current week") && (l.contains("all models") || !l.starts_with("current week (")), 7.1 * DAY)?;
    let five = find(&|l| l.starts_with("current session"), 5.1 * 3600.0);
    let mut models = Vec::new();
    for line in &lines {
        let Some((name, _)) = line.strip_prefix("current week (").and_then(|s| s.split_once(')')) else { continue };
        let name = name.trim_end_matches(" only").trim();
        if name.is_empty() || name == "all models" {
            continue;
        }
        if let Some(limit) = find(&|l| l == line, 7.1 * DAY) {
            let mut label = name.to_owned();
            if let Some(first) = label.get_mut(..1) {
                first.make_ascii_uppercase();
            }
            models.push((label, limit));
        }
    }
    Some(Report { five, week, models })
}

#[test]
fn separate_model_limits() {
    let report = "Current session: 11% used\nCurrent week (Fable): 21% used · resets in 2d 3h\n\
        Current week (Opus only)\n45% used\nCurrent week (all models): 32% used";
    let reading = parse_report(report, 100.0, None).unwrap();
    assert_eq!(reading.five, Some((11.0, 0.0)));
    assert_eq!(reading.week, (32.0, 0.0));
    assert_eq!(reading.models, [("Fable".into(), (21.0, 100.0 + 51.0 * 3600.0)), ("Opus".into(), (45.0, 0.0))]);
    assert!(parse_usage("Current week (Fable): 21% used", 100.0, None).is_none());
}

/// Reads "12:40am (UTC)", "jan 4 at 1pm (europe/london)" or "in 3h 5m". `behind_utc` is this PC's own offset in seconds,
/// for times that aren't in UTC.
fn parse_reset(when: &str, at: f64, behind_utc: Option<f64>) -> Option<f64> {
    let (clock, zone) = when.split_once('(').unwrap_or((when, ""));
    let words: Vec<&str> = clock.split(|c: char| !c.is_ascii_alphanumeric() && c != ':').filter(|w| !w.is_empty()).collect();
    if words.first() == Some(&"in") {
        let parts = words[1..].iter().map_while(|w| {
            let unit = match w.chars().last()? {
                'd' => DAY,
                'h' => 3600.0,
                'm' => 60.0,
                _ => return None,
            };
            Some(w[..w.len() - 1].parse::<f64>().ok()? * unit)
        });
        return Some(parts.sum::<f64>()).filter(|t| *t > 0.0).map(|t| at + t);
    }
    let zone = zone.split(')').next().unwrap_or_default();
    let behind = if matches!(zone, "utc" | "etc/utc" | "gmt" | "etc/gmt") { 0.0 } else { behind_utc? };
    let seconds = words.iter().enumerate().find_map(|(i, w)| {
        // In "Dec 31, 5:30am", the meridiem belongs to the clock, never to the day.
        let (digits, half) = if let Some(hour) = w.strip_suffix("am") {
            (hour, Some(0))
        } else if let Some(hour) = w.strip_suffix("pm") {
            (hour, Some(12))
        } else {
            let half = match words.get(i + 1) {
                Some(&"am") => Some(0),
                Some(&"pm") => Some(12),
                _ => None,
            };
            (*w, half)
        };
        if !digits.contains(':') && half.is_none() {
            return None;
        }
        let (hour, minute) = digits.split_once(':').unwrap_or((digits, "0"));
        let (hour, minute): (u32, u32) = (hour.parse().ok()?, minute.parse().ok()?);
        let hour = half.map_or(hour, |add| hour % 12 + add);
        (hour < 24 && minute < 60).then_some(f64::from(hour * 3600 + minute * 60))
    })?;
    const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    let month = words.iter().find_map(|w| MONTHS.iter().position(|m| w.starts_with(m)));
    let today = ((at - behind) / DAY).floor();
    let Some(month) = month else {
        let next = today * DAY + seconds + behind;
        return Some(if next > at { next } else { next + DAY });
    };
    let day = words.iter().find_map(|w| w.parse::<i64>().ok().filter(|d| (1..=31).contains(d)))?;
    // The year may be missing. A limit always resets within days, so it's the first such date from today on.
    (0..366)
        .map(|ahead| today + f64::from(ahead))
        .find(|d| month_and_day(*d as i64) == (month as i64 + 1, day))
        .map(|d| d * DAY + seconds + behind)
}

/// The month and day of a date given as days since 1970.
fn month_and_day(days: i64) -> (i64, i64) {
    let day_of_era = (days + 719_468).rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    (if shifted < 10 { shifted + 3 } else { shifted - 9 }, day_of_year - (153 * shifted + 2) / 5 + 1)
}

/// How far this PC's clock is behind UTC now, in seconds.
fn behind_utc() -> Option<f64> {
    #[cfg(windows)]
    {
        let key = winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE)
            .open_subkey("SYSTEM\\CurrentControlSet\\Control\\TimeZoneInformation")
            .ok()?;
        let minutes: u32 = key.get_value("ActiveTimeBias").ok()?;
        Some(f64::from(minutes as i32) * 60.0)
    }
    #[cfg(unix)]
    {
        let at = now() as _;
        // SAFETY: both pointers are to values that live through the call, and all zeros is a valid `tm`.
        let local = unsafe {
            let mut local: libc::tm = std::mem::zeroed();
            (!libc::localtime_r(&at, &mut local).is_null()).then_some(local)
        };
        local.map(|l| -(l.tm_gmtoff as f64))
    }
}

/// Asks Claude Code for the account's usage. This is a report, not a message to Claude, so it uses none of the limit.
pub fn ask_usage(account: &Account, known: Usage) -> Res<()> {
    let mut command = quiet(find_program("claude")?);
    command.args(["--strict-mcp-config", "--no-session-persistence", "-p", "/usage"]).current_dir(data_dir()).env("TZ", "UTC");
    use_account(&mut command, account);
    let done = run_with_input(command, "", for_seconds(45)).map_err(|e| e.to_string())?;
    let at = now();
    let Some(Report { five, week, models }) = parse_report(&done.out, at, behind_utc()) else {
        // Only the start of each line, to learn its wording without copying anything personal.
        let lines: Vec<_> =
            done.out.lines().chain(done.err.lines()).filter(|l| l.contains('%')).map(|l| clip(l, 40)).take(4).collect();
        return Err(format!("Claude Code's usage report had no plan limits in it {lines:?}"));
    };
    let limit = |(used, resets): Reported, before: Option<Window>| {
        let known = before.map_or(0.0, |w| w.resets);
        json!({"used_percentage": used, "resets_at": if resets > 0.0 { resets } else { known }})
    };
    if five.is_some_and(|(used, resets)| used > 0.0 && resets == 0.0) && known.five.is_none_or(|w| w.resets == 0.0) {
        let wording = done.out.to_lowercase().split_once("resets").map(|(_, when)| clip(when.trim(), 40));
        log_error(&format!("usage: couldn't read when the 5-hour limit resets {wording:?}"));
    }
    let mut limits = json!({"seven_day": limit(week, known.week)});
    if let Some(five) = five {
        limits["five_hour"] = limit(five, known.five);
    }
    for (name, reading) in models {
        let before = known.models.iter().find(|(n, _)| n == &name).map(|(_, w)| *w);
        limits["models"][&name] = limit(reading, before);
    }
    write_json(&reading_path(&account.id), &json!({"limits": limits, "limits_at": at}))
}

/// How far each limit's alerts have got, by account and whether it's the weekly one.
pub type Told = HashMap<(String, bool), u8>;

/// Alerts already shown, so a restart doesn't repeat them. Ones older than their limit's own length no longer count.
pub fn load_told(at: f64) -> Told {
    let saved = read_json(&data_dir().join("alerts.json")).unwrap_or_default();
    let fresh = |a: &&Value| at - num(a, "at") < if a["weekly"] == true { 7.0 * 86_400.0 } else { 5.0 * 3600.0 };
    let entry = |a: &Value| ((text(a, "account").to_owned(), a["weekly"] == true), num(a, "level") as u8);
    list(&saved, "alerts").iter().filter(fresh).map(entry).collect()
}

pub fn save_told(told: &Told, at: f64) -> Res<()> {
    let entry = |((account, weekly), level): (&(String, bool), &u8)| json!({"account": account, "weekly": weekly, "level": level, "at": at});
    write_json(&data_dir().join("alerts.json"), &json!({"alerts": told.iter().map(entry).collect::<Vec<_>>()}))
}

/// Which accounts to alert about now, as (title, message). `told` remembers how far each limit's alerts have got:
/// 1 for nearly full and 2 for used up. A limit that resets can alert again.
pub fn alerts_due(config: &Config, usage: &dyn Fn(&str) -> Usage, told: &mut Told, at: f64) -> Vec<(String, String)> {
    let mut due = vec![];
    for account in &config.accounts {
        let now = usage(&account.id);
        for (weekly, reading) in [(false, now.five), (true, now.week)] {
            let Some(reading) = reading else { continue };
            let level = if reading.used >= 99.5 { 2 } else { u8::from(reading.used >= config.alert_at) };
            let before = told.insert((account.id.clone(), weekly), level).unwrap_or(0);
            if !config.alerts || level <= before {
                continue;
            }
            let limit = if weekly { "weekly" } else { "5-hour" };
            let title = if level == 2 {
                format!("{} has used its {limit} limit", account.name)
            } else {
                format!("{} is at {:.0}% of its {limit} limit", account.name, reading.used)
            };
            let resets = if reading.resets > at { format!("Resets in {}. ", span(reading.resets - at)) } else { String::new() };
            due.push((title, format!("{resets}Open Shiftover to hand over.")));
        }
    }
    due
}

/// "2d 21h", "1h 49m" or "5m".
pub fn span(seconds: f64) -> String {
    let minutes = (seconds.max(0.0) / 60.0) as u64;
    match minutes {
        1440.. => format!("{}d {}h", minutes / 1440, minutes % 1440 / 60),
        60.. => format!("{}h {}m", minutes / 60, minutes % 60),
        _ => format!("{minutes}m"),
    }
}

fn find_limits(value: &Value) -> Option<&Value> {
    if value["rate_limits"].is_object() {
        return Some(&value["rate_limits"]);
    }
    match value {
        Value::Object(map) => map.values().find_map(find_limits),
        Value::Array(items) => items.iter().find_map(find_limits),
        _ => None,
    }
}

/// Codex has no official usage feed, so this reads the newest numbers in its own session logs.
pub fn codex_usage(root: Option<PathBuf>, at: f64) -> Usage {
    let root = root.or_else(|| std::env::var_os("CODEX_HOME").map(PathBuf::from)).unwrap_or_else(|| home().join(".codex"));
    let children = |dir: PathBuf| fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path());
    let mut logs: Vec<_> = children(root.join("sessions"))
        .flat_map(children)
        .flat_map(children)
        .flat_map(children)
        .filter(|p| p.extension().is_some_and(|e| e == "jsonl"))
        .filter_map(|p| Some((fs::metadata(&p).ok()?.modified().ok()?, p)))
        .collect();
    logs.sort_by(|a, b| b.cmp(a));
    for (_, path) in logs.into_iter().take(5) {
        let Ok(mut file) = File::open(&path) else { continue };
        let size = file.metadata().map_or(0, |m| m.len());
        let mut tail = vec![];
        if file.seek(SeekFrom::Start(size.saturating_sub(400_000))).is_err() || file.read_to_end(&mut tail).is_err() {
            continue;
        }
        let tail = String::from_utf8_lossy(&tail);
        for line in tail.lines().rev().filter(|l| l.contains("\"rate_limits\"")) {
            let Ok(event) = serde_json::from_str::<Value>(line) else { continue };
            let Some(limits) = find_limits(&event).and_then(Value::as_object) else { continue };
            let mut usage = Usage::default();
            for w in limits.values().filter(|w| w["used_percent"].is_number()) {
                let view = window(w["used_percent"].as_f64(), num(w, "resets_at"), at);
                if num(w, "window_minutes") <= 720.0 { usage.five = view } else { usage.week = view }
            }
            if usage.five.is_some() || usage.week.is_some() {
                return usage;
            }
        }
    }
    Usage::default()
}

// ---------- launching ----------

pub fn find_program(name: &str) -> Res<PathBuf> {
    if Path::new(name).is_absolute() && Path::new(name).is_file() {
        return Ok(name.into());
    }
    // Windows: npm also installs a file with no ending, which is a Unix script and can't be started.
    let complete = [".exe", ".cmd", ".bat", ".com"].iter().any(|e| name.to_ascii_lowercase().ends_with(e));
    let endings: &[&str] = if cfg!(windows) && !complete { &[".exe", ".cmd", ".bat"] } else { &[""] };
    #[cfg(target_os = "linux")]
    let usable = linux::can_run;
    #[cfg(not(target_os = "linux"))]
    let usable = Path::is_file;
    let paths = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&paths)
        .flat_map(|dir| endings.iter().map(move |e| dir.join(format!("{name}{e}"))))
        .find(|p| p.is_absolute() && usable(p))
        .ok_or_else(|| format!("Couldn't find \"{name}\". Is it installed?"))
}

/// Starts background programs without a console window flashing up.
pub fn quiet(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    command
}

/// A Windows GUI process doesn't own a pseudoconsole. Start a console host in the tab,
/// passing both variable values as data, never interpolated into the script. PowerShell's own `&` doesn't wait for a GUI
/// program, so the tab would end at once.
pub fn interactive_command(exe: &str, helper: &str) -> portable_pty::CommandBuilder {
    #[cfg(windows)]
    {
        let system = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        let host = PathBuf::from(system).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        let mut cmd = portable_pty::CommandBuilder::new(host);
        cmd.args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "$q = [char]34; $i = New-Object Diagnostics.ProcessStartInfo $env:SHIFTOVER_APP, \
             ('interactive ' + $q + $env:SHIFTOVER_HELPER + $q); $i.UseShellExecute = $false; \
             $p = [Diagnostics.Process]::Start($i); $p.WaitForExit(); exit $p.ExitCode",
        ]);
        cmd.env("SHIFTOVER_APP", exe);
        cmd.env("SHIFTOVER_HELPER", helper);
        cmd
    }
    #[cfg(not(windows))]
    {
        let mut cmd = portable_pty::CommandBuilder::new(exe);
        cmd.args(["interactive", helper]);
        cmd
    }
}

/// Claude runs this same executable with a mode and account instead of opening the window.
pub fn tool_path() -> Res<String> {
    let exe = my_exe()?;
    let shown = exe.to_string_lossy().replace('\\', "/");
    // macOS runs a downloaded app from a hidden copy until it's moved. That copy is gone once the app closes.
    if shown.contains("/AppTranslocation/") {
        return Err("Quit Shiftover, move it to your Applications folder in Finder, then open it from there.".into());
    }
    if cfg!(windows) && shown.contains(' ') {
        return Err("Move the Shiftover folder somewhere without spaces in its path, such as C:\\Shiftover.".into());
    }
    Ok(shown)
}

/// The status line goes through a shell, so a path with spaces needs quotes. On Windows such a path is refused earlier.
fn shell_word(path: &str) -> String {
    let plain = |c: char| c.is_alphanumeric() || "/._-:".contains(c);
    if cfg!(windows) || path.chars().all(plain) { path.to_owned() } else { format!("'{}'", path.replace('\'', r"'\''")) }
}

fn write_launch_files(account: &str) -> Res<(PathBuf, PathBuf)> {
    let tool = tool_path()?;
    let hook = |background: bool| {
        let mut item = json!({"type": "command", "command": tool, "args": ["hook", account], "timeout": 20});
        if background {
            item["async"] = json!(true);
        }
        json!([{"hooks": [item]}])
    };
    let mut hooks = Map::new();
    for event in ["UserPromptSubmit", "Stop", "StopFailure", "SessionEnd"] {
        hooks.insert(event.into(), hook(false));
    }
    for event in ["PreToolUse", "PostToolUse", "PermissionRequest"] {
        hooks.insert(event.into(), hook(true));
    }
    let mut settings = json!({"statusLine": {"type": "command", "command": format!("{} statusline {account}", shell_word(&tool))}, "hooks": hooks});
    if Config::load().style_for(account).ultracode {
        settings["ultracode"] = json!(true);
        settings["enableWorkflows"] = json!(true); // off by default on Pro, and Ultracode needs it
    }
    // Without a timeout of its own, Claude Code gives up on a helper that's quiet for half an hour. In milliseconds.
    let mcp = json!({"mcpServers": {"shiftover": {"command": tool, "args": ["helpers", account], "alwaysLoad": true,
                                                  "timeout": 86_400_000}}});
    let paths = (data_dir().join(format!("settings-{account}.json")), data_dir().join(format!("mcp-{account}.json")));
    write_json(&paths.0, &settings)?;
    write_json(&paths.1, &mcp)?;
    Ok(paths)
}

/// Points a command at one account's own login folder.
pub fn use_account(command: &mut Command, account: &Account) {
    for name in LOGIN_OVERRIDES {
        command.env_remove(name);
    }
    if account.dir.is_empty() {
        command.env_remove("CLAUDE_CONFIG_DIR");
    } else {
        command.env("CLAUDE_CONFIG_DIR", expand(&account.dir));
    }
}

/// Keep free-form instructions in a file so quotes and shell characters are literal.
fn instructions_path() -> PathBuf {
    data_dir().join("instructions.json")
}

pub fn instructions() -> String {
    read_json(&instructions_path()).and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_else(|| "".to_owned())
}

pub fn save_instructions(value: &str) -> Res<()> {
    write_json(&instructions_path(), &json!(value))
}

fn with_instructions(sheet: &str, instructions: &str) -> String {
    if instructions.trim().is_empty() {
        return sheet.to_owned();
    }
    format!("# User instructions\n{}\n\n{sheet}", instructions.trim())
}

pub fn claude_args(account: &Account, sheet: Option<&Path>) -> Res<Vec<String>> {
    let (settings, mcp) = write_launch_files(&account.id)?;
    let show = |p: &Path| p.to_string_lossy().into_owned();
    let mut args = vec![
        show(&find_program("claude")?),
        "--allowedTools".into(),
        LIST_TOOL.into(),
        "--mcp-config".into(),
        show(&mcp),
        "--settings".into(),
        show(&settings),
    ];
    let style = Config::load().style_for(&account.id);
    style.append_args(&mut args);
    if let Some(sheet) = sheet {
        args.extend(["--append-system-prompt-file".into(), show(sheet), "Continue the work from the handover sheet".into()]);
    } else {
        let words = instructions();
        if !words.trim().is_empty() {
            let file = data_dir().join(format!("session-{}.md", account.id));
            fs::write(&file, with_instructions("", &words)).map_err(|e| e.to_string())?;
            args.extend(["--append-system-prompt-file".into(), show(&file)]);
        }
    }
    Ok(args)
}

/// Reopens a saved chat where it left off. Claude Code won't resume one that's still running in its background, so that one is
/// shown in the tab instead.
pub fn continue_args(account: &Account, chat: &history::Chat, job: &str) -> Res<Vec<String>> {
    if !job.is_empty() {
        return Ok(vec![find_program("claude")?.to_string_lossy().into_owned(), "attach".into(), job.to_owned()]);
    }
    let mut args = claude_args(account, None)?;
    args.extend(["--resume".into(), chat.path.to_string_lossy().into_owned()]);
    Ok(args)
}

/// Opens a window and returns it with the name its chat reports back. Holding on to it keeps its process number from
/// being reused, so closing it later can't hit another program.
pub fn open_console(args: &[String], project: &str, account: Option<&Account>) -> Res<(String, Child)> {
    if !Path::new(project).is_dir() {
        return Err("Choose a project folder first.".into());
    }
    #[cfg(windows)]
    let mut command = {
        use std::os::windows::process::CommandExt;
        let quoted: Vec<_> = args.iter().map(|a| format!("\"{a}\"")).collect();
        let mut command = Command::new("cmd.exe");
        // /k keeps the window open afterwards, so any error message stays readable.
        command.raw_arg(format!("/s /k \"{}\"", quoted.join(" "))).creation_flags(0x0000_0010); // CREATE_NEW_CONSOLE
        command
    };
    #[cfg(not(windows))]
    let mut command = {
        let mut command = Command::new("x-terminal-emulator");
        command.arg("-e").args(args);
        command
    };
    command.current_dir(project);
    if let Some(account) = account {
        use_account(&mut command, account);
    }
    let window = unique();
    command.env(WINDOW, &window);
    let child = command.spawn().map_err(|e| format!("Couldn't open a window: {e}"))?;
    Ok((window, child))
}

/// Stops a program and everything it started. The system doesn't do the second part by itself.
#[cfg(windows)]
pub fn stop_all_of(process: u32) {
    let _ =
        quiet("taskkill").args(["/F", "/T", "/PID", &process.to_string()]).stdout(Stdio::null()).stderr(Stdio::null()).status();
}

#[cfg(target_os = "linux")]
pub use linux::stop_all_of;

#[cfg(all(unix, not(target_os = "linux")))]
pub fn stop_all_of(process: u32) {
    let listed = quiet("/bin/ps").args(["-axo", "pid=,ppid="]).stdin(Stdio::null()).stderr(Stdio::null()).output();
    let listed = listed.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    for one in family(process, &listed) {
        // SAFETY: this only sends a signal. 0 and 1 are never in the list.
        unsafe { libc::kill(one as libc::pid_t, libc::SIGKILL) };
    }
}

/// A process and everything below it, parents first, from lines of "pid parent".
#[cfg(any(all(unix, not(target_os = "linux")), test))]
fn family(process: u32, listed: &str) -> Vec<u32> {
    let pairs: Vec<(u32, u32)> = listed
        .lines()
        .filter_map(|l| {
            let mut numbers = l.split_whitespace().map(str::parse);
            Some((numbers.next()?.ok()?, numbers.next()?.ok()?))
        })
        .collect();
    let mut all: Vec<u32> = Some(process).filter(|p| *p > 1).into_iter().collect();
    let mut at = 0;
    while at < all.len() {
        for (one, parent) in &pairs {
            if *parent == all[at] && !all.contains(one) {
                all.push(*one);
            }
        }
        at += 1;
    }
    all
}

#[test]
fn a_process_family_is_found_without_strangers() {
    let listed = "  1 0\n 10 1\n 11 10\n 12 11\n 13 1\n 14 10\nbad line\n";
    assert_eq!(family(10, listed), [10, 11, 14, 12]);
    assert_eq!(family(13, listed), [13]);
    assert!(family(1, listed).is_empty() && family(0, listed).is_empty());
}

pub fn stop_tree(child: &mut Child) {
    stop_all_of(child.id());
    let _ = child.kill();
}

pub struct Finished {
    pub ok: bool,
    pub out: String,
    pub err: String,
}

/// Runs a program with `input` on stdin. `tick` runs about every half second and returns false to stop the program.
pub fn run_with_input(command: Command, input: &str, mut tick: impl FnMut() -> bool) -> io::Result<Finished> {
    run_watched(command, input, |_| tick())
}

/// The same, but `tick` also hears how many bytes the program has printed so far.
pub fn run_watched(command: Command, input: &str, mut tick: impl FnMut(usize) -> bool) -> io::Result<Finished> {
    run_logged(command, input, None, |n, _| tick(n))
}

pub fn run_logged(
    mut command: Command,
    input: &str,
    log: Option<jobs::Log>,
    mut tick: impl FnMut(usize, &str) -> bool,
) -> io::Result<Finished> {
    let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let (mut stdin, input) = (child.stdin.take(), input.to_owned());
    std::thread::spawn(move || stdin.take().map(|mut s| s.write_all(input.as_bytes())));
    type Output = (Arc<Mutex<Vec<u8>>>, std::sync::mpsc::Receiver<()>);
    const MOST: usize = 32 << 20; // bytes kept, so a runaway program can't fill the memory
    fn drain(mut from: impl Read + Send + 'static, log: Option<jobs::Log>) -> Output {
        let (send, receive) = std::sync::mpsc::channel();
        let all = Arc::new(Mutex::new(vec![]));
        let shared = Arc::downgrade(&all);
        std::thread::spawn(move || {
            let mut part = [0; 8192];
            loop {
                let n = match from.read(&mut part) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                };
                if let Some(log) = &log {
                    log.append(&part[..n]);
                }
                // Nobody is waiting for the rest once the other end is gone.
                let Some(all) = shared.upgrade() else { break };
                if let Ok(mut all) = all.lock() {
                    // Keep one extra byte to detect overflow, but always drain the pipe.
                    let keep = n.min(MOST + 1 - all.len());
                    all.extend_from_slice(&part[..keep]);
                }
            }
            let _ = send.send(());
        });
        (all, receive)
    }
    let (out, err) = (child.stdout.take().map(|p| drain(p, log.clone())), child.stderr.take().map(|p| drain(p, log.clone())));
    let mut last = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if last.elapsed() > Duration::from_millis(500) {
            last = Instant::now();
            let size = |o: &Option<Output>| o.as_ref().map_or(0, |(all, _)| all.lock().map_or(0, |all| all.len()));
            let header = log
                .as_ref()
                .and_then(|_| err.as_ref()?.0.lock().ok().map(|v| v[..v.len().min(8192)].to_vec()))
                .unwrap_or_default();
            if !tick(size(&out) + size(&err), &String::from_utf8_lossy(&header)) {
                stop_tree(&mut child);
            }
        }
        std::thread::sleep(Duration::from_millis(30));
    };
    // A leftover grandchild can hold the pipe open, so after a moment take what has been printed so far.
    let collect = |r: Option<Output>| {
        r.map_or_else(
            || Ok(String::new()),
            |(all, done)| {
                let _ = done.recv_timeout(Duration::from_secs(5));
                let bytes = std::mem::take(&mut *all.lock().unwrap());
                if bytes.len() > MOST {
                    return Err(io::Error::other("Program output exceeded 32 MiB."));
                }
                Ok(String::from_utf8_lossy(&bytes).into_owned())
            },
        )
    };
    Ok(Finished { ok: status.success(), out: collect(out)?, err: collect(err)? })
}

fn for_seconds(seconds: u64) -> impl FnMut() -> bool {
    let start = Instant::now();
    move || start.elapsed().as_secs() < seconds
}

/// Asks Claude Code itself who is signed in, so the login file is never opened. Returns (plan, email).
pub fn account_status(account: &Account) -> (String, String) {
    let unknown = (String::new(), String::new());
    let Ok(program) = find_program("claude") else { return unknown };
    let mut command = quiet(program);
    command.args(["auth", "status", "--json"]);
    use_account(&mut command, account);
    let Ok(done) = run_with_input(command, "", for_seconds(30)) else { return unknown };
    let Ok(info) = serde_json::from_str::<Value>(&done.out) else { return unknown };
    if info["loggedIn"].as_bool() != Some(true) {
        return ("Not signed in".into(), String::new());
    }
    let mut plan = text(&info, "subscriptionType").to_owned();
    if let Some(first) = plan.get_mut(0..1) {
        first.make_ascii_uppercase();
    }
    (plan, text(&info, "email").to_owned())
}

// ---------- handover ----------

const ASK_FOR_SHEET: &str = "Write a handover sheet for a new chat that will carry on this work and cannot see this one.
Reply with the sheet only and don't use any tools. Keep it to the minimum needed to continue correctly, under 500 words,
but never drop a requirement, a decision, an exact name, path, command or value that still matters.
Use these headings and skip any that would be empty:
Goal / Must follow (what the user asked for or ruled out) / Decisions and why / Done / In progress, exactly where it stopped /
Next steps / Known problems and things that already failed
Don't include chat history, file contents or anything the new chat can see by reading the project.";

fn git_summary(project: &str) -> String {
    let mut command = quiet("git");
    command.args(["status", "--short", "--branch"]).current_dir(project);
    match run_with_input(command, "", for_seconds(15)) {
        Ok(done) if done.ok => done.out.lines().take(40).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

/// Asks the old chat for a sheet. Empty if it can't answer, for example because its limit is used up.
fn ask_for_sheet(account: &Account, session: &Value) -> String {
    let (Ok(program), Ok((_, mcp))) = (find_program("claude"), write_launch_files(&account.id)) else { return String::new() };
    let mut command = quiet(program);
    command
        .arg("--mcp-config")
        .arg(mcp)
        .args([
            "-p",
            "--resume",
            text(session, "transcript"),
            "--fork-session",
            "--no-session-persistence",
            "--output-format",
            "json",
        ])
        .current_dir(text(session, "project"));
    use_account(&mut command, account);
    let Ok(done) = run_with_input(command, ASK_FOR_SHEET, for_seconds(180)) else { return String::new() };
    let answer = serde_json::from_str::<Value>(&done.out).unwrap_or_default();
    if !done.ok || answer["is_error"].as_bool() == Some(true) {
        return String::new();
    }
    text(&answer, "result").trim().to_owned()
}

pub fn build_sheet(session: &Value, summary: &str, git: &str) -> String {
    let mut parts = vec![
        "# Handover sheet".to_owned(),
        "This work was started in another chat. Continue it from here. Check the current state of the files before \
         changing anything, because they are more reliable than this sheet."
            .to_owned(),
    ];
    let running: Vec<_> = list(session, "background").iter().filter_map(Value::as_str).map(|j| format!("- {j}")).collect();
    if !running.is_empty() {
        parts.push(format!(
            "**Background jobs in the old chat's window**\n{}\nThey were running when this sheet was written. Check each one \
             first: is its process still alive, and is its output or log still growing? If it is, don't start it again; use \
             its results when it ends. If it has stopped, failed or made no progress for a few minutes, say so and don't \
             wait for it. Start it again only once its old process is gone. You can't control these jobs from here.",
            running.join("\n")
        ));
    }
    let bullets = |items: Vec<String>| items.iter().map(|i| format!("- {i}")).collect::<Vec<_>>().join("\n");
    if summary.is_empty() {
        let prompts: Vec<_> = list(session, "prompts").iter().filter_map(Value::as_str).map(|p| clip(p, 500)).collect();
        if !prompts.is_empty() {
            parts.push(format!("## What the user asked, oldest first\n{}", bullets(prompts)));
        }
        if !text(session, "last_reply").is_empty() {
            parts.push(format!("## Where the last chat got to\n{}", clip_end(text(session, "last_reply"), 1500)));
        }
    } else {
        parts.push(clip(summary, 6000));
    }
    let tasks: Vec<_> = tasks_of(session)
        .into_iter()
        .filter(|(_, status)| status != "completed")
        .take(25)
        .map(|(title, status)| format!("[{status}] {title}"))
        .collect();
    if !tasks.is_empty() {
        parts.push(format!("## Unfinished tasks\n{}", bullets(tasks)));
    }
    let files: Vec<_> = list(session, "files").iter().rev().take(25).filter_map(|f| f.as_str().map(str::to_owned)).collect();
    if !files.is_empty() {
        parts.push(format!("## Files the last chat changed\n{}", bullets(files)));
    }
    if !git.is_empty() {
        parts.push(format!("## Git status\n{git}"));
    }
    format!(
        "{}\n\n## If something is missing\nThe full old chat is saved at {}. Don't read it all: search it for the one \
             detail you need, or ask the user.\n",
        clip(&parts.join("\n\n"), SHEET_LIMIT),
        text(session, "transcript")
    )
}

/// (title, status) in the order Claude listed them.
pub fn tasks_of(session: &Value) -> Vec<(String, String)> {
    session["tasks"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(_, t)| (text(t, "title").to_owned(), text(t, "status").to_owned()))
        .collect()
}

/// Returns the sheet's path and whether the old chat wrote it itself.
pub fn make_handover(account: &Account, session: &Value, used: f64) -> Res<(PathBuf, bool)> {
    if text(session, "project").is_empty() {
        return Err("That chat has no project folder to continue in.".into());
    }
    let can_ask = session["limit_hit"].as_bool() != Some(true) && used < 99.0;
    let summary = if can_ask { ask_for_sheet(account, session) } else { String::new() };
    let mut session = session.clone();
    if summary.is_empty() && list(&session, "prompts").is_empty() {
        history::add_words(&mut session);
    }
    let session = &session;
    let sheet = build_sheet(session, &summary, &git_summary(text(session, "project")));
    let path = data_dir().join("handovers").join(format!("{}.md", unique()));
    fs::write(&path, with_instructions(&sheet, &instructions())).map_err(|e| e.to_string())?;
    Ok((path, !summary.is_empty()))
}

pub fn latest_session<'a>(account: &str, sessions: &'a [Value]) -> Option<&'a Value> {
    sessions
        .iter()
        .find(|s| text(s, "account") == account && (!list(s, "prompts").is_empty() || !text(s, "last_reply").is_empty()))
}

/// The other account with the most room left, skipping any that aren't signed in or are nearly full.
pub fn best_target<'a>(
    config: &'a Config,
    from: &str,
    usage: &dyn Fn(&str) -> f64,
    ready: &dyn Fn(&str) -> bool,
) -> Option<&'a Account> {
    config
        .accounts
        .iter()
        .filter(|a| a.id != from && ready(&a.id) && usage(&a.id) < config.limit_at)
        .min_by(|a, b| usage(&a.id).total_cmp(&usage(&b.id)))
}

/// Where **Hand over** sends a chat: another account if one has room, or else a new chat on the same one.
pub fn handover_target<'a>(
    config: &'a Config,
    from: &str,
    usage: &dyn Fn(&str) -> f64,
    ready: &dyn Fn(&str) -> bool,
) -> Option<&'a Account> {
    let same = || config.accounts.iter().find(|a| a.id == from && usage(&a.id) < config.limit_at);
    best_target(config, from, usage, ready).or_else(same)
}

/// The chat worth offering to move and where to, if an account is nearly out.
pub fn limit_offer(
    config: &Config,
    sessions: &[Value],
    usage: &dyn Fn(&str) -> f64,
    ready: &dyn Fn(&str) -> bool,
    skip: &dyn Fn(&str) -> bool,
) -> Option<(Value, Account)> {
    // Nobody is looking at a background copy, so it can't hide the chat that's on screen.
    let on_screen = |s: &&Value| text(s, "state") != "closed" && s["unwatched"].as_bool() != Some(true);
    let open: Vec<_> = sessions.iter().filter(on_screen).cloned().collect();
    config.accounts.iter().find_map(|account| {
        let session = latest_session(&account.id, &open)?;
        let nearly_out = usage(&account.id) >= config.limit_at || session["limit_hit"].as_bool() == Some(true);
        if skip(text(session, "id")) || !nearly_out {
            return None;
        }
        Some((session.clone(), best_target(config, &account.id, usage, ready)?.clone()))
    })
}

fn fresh_allowed(config: &Config, s: &Value, usage: &dyn Fn(&str) -> f64, skip: &dyn Fn(&str) -> bool) -> bool {
    let account = text(s, "account");
    config.auto_fresh
        && num(s, "context") >= config.context_at
        && s["unwatched"] != true
        && s["limit_hit"] != true
        && !skip(text(s, "id"))
        && config.accounts.iter().any(|a| a.id == account)
        && usage(account) < config.limit_at
}

pub fn fresh_waiting(config: &Config, s: &Value, usage: &dyn Fn(&str) -> f64, skip: &dyn Fn(&str) -> bool) -> bool {
    matches!(text(s, "state"), "working" | "waiting") && fresh_allowed(config, s, usage, skip)
}

/// The long, idle chat that should restart from a sheet on the same account.
pub fn fresh_due(
    config: &Config,
    sessions: &[Value],
    usage: &dyn Fn(&str) -> f64,
    skip: &dyn Fn(&str) -> bool,
    at: f64,
) -> Option<Value> {
    sessions
        .iter()
        .find(|s| {
            let quiet_for = at - num(s, "state_at");
            text(s, "state") == "idle" && (5.0..600.0).contains(&quiet_for) && fresh_allowed(config, s, usage, skip)
        })
        .cloned()
}

/// An old chat whose window should close after a handover.
#[derive(Clone)]
pub struct Closing {
    pub chat: Value,
    pub new_window: String,
}

#[derive(Debug, PartialEq)]
pub enum Close {
    Wait,
    Now,
    Keep,
}

/// Closing ends everything in the window, so it waits for the new chat to start and, unless the user said not to, for
/// background jobs to finish.
pub fn close_step(closing: &Closing, sessions: &[Value], even_if_busy: bool) -> Close {
    let (id, window) = (text(&closing.chat, "id"), text(&closing.chat, "window"));
    // Its file can be unreadable for a moment.
    let Some(old) = sessions.iter().find(|s| text(s, "id") == id) else { return Close::Wait };
    let real = |p: &&Value| !automatic(p.as_str().unwrap_or(""));
    let last = |s: &Value| list(s, "prompts").iter().rev().find(real).cloned().unwrap_or_default();
    let typed_again = num(old, "asked") != num(&closing.chat, "asked") || last(old) != last(&closing.chat);
    let shared = shares_window(&closing.chat, sessions);
    if window.is_empty() || text(old, "state") == "closed" || typed_again || shared {
        return Close::Keep;
    }
    if text(old, "window") != window {
        // It can be unclear for a moment which tab shows a background chat.
        return if in_background(old) && text(old, "window").is_empty() { Close::Wait } else { Close::Keep };
    }
    let live = |s: &Value| text(s, "window") == closing.new_window && text(s, "state") != "closed";
    let started = sessions.iter().any(|s| live(s) && list(s, "prompts").iter().any(|p| real(&p)));
    // No count at all means Claude Code didn't say, so the window is left alone.
    // A background chat's jobs don't belong to the tab, so they carry on without it.
    let free = even_if_busy || in_background(old) || nothing_running(old);
    if started && text(old, "state") == "idle" && free { Close::Now } else { Close::Wait }
}

/// Of these windows, the ones whose chats have ended or are sitting idle. The chat used last is never included.
pub fn unused_windows(windows: &[String], sessions: &[Value]) -> Vec<String> {
    let open = |s: &&Value| text(s, "state") != "closed";
    let last_used = sessions.iter().filter(open).max_by(|a, b| num(a, "state_at").total_cmp(&num(b, "state_at")));
    let spare = |s: &Value| {
        text(s, "state") == "closed"
            || (text(s, "state") == "idle" && nothing_to_wake_it(s) && last_used.is_none_or(|l| text(l, "id") != text(s, "id")))
    };
    let unused = |window: &&String| {
        let mut chats = sessions.iter().filter(|s| text(s, "window") == window.as_str()).peekable();
        chats.peek().is_some() && chats.all(spare)
    };
    windows.iter().filter(unused).cloned().collect()
}

/// Of these tabs, each with when it was last typed into, the ones nobody has used for this long. One is left alone while its
/// chat works, waits for an answer, has jobs, watchers or reminders of its own, or was stopped by a limit.
pub fn idle_tabs(tabs: &[(String, f64)], sessions: &[Value], hours: f64, at: f64) -> Vec<String> {
    let quiet = |since: f64| at - since >= hours * 3600.0;
    let spare = |s: &Value| {
        let free = in_background(s) || !used(s) || nothing_to_wake_it(s) && num(s, "crons") == 0.0;
        text(s, "state") == "closed"
            || text(s, "state") == "idle" && free && s["limit_hit"].as_bool() != Some(true) && quiet(num(s, "state_at"))
    };
    let unused = |(window, typed): &&(String, f64)| {
        let mut chats = sessions.iter().filter(|s| text(s, "window") == window).peekable();
        quiet(*typed) && chats.peek().is_some() && chats.all(spare)
    };
    tabs.iter().filter(unused).map(|t| t.0.clone()).collect()
}

/// Leaves out chats that have ended, and ones opened a while ago but never used. Projects still lists saved chats.
pub fn worth_showing(session: &Value, at: f64) -> bool {
    text(session, "state") != "closed" && (!list(session, "prompts").is_empty() || at - num(session, "seen") < 600.0)
}

/// The jobs keeping an old window open, once its new chat has started.
pub fn waiting_for(closing: &Closing, sessions: &[Value]) -> Vec<String> {
    let old = sessions.iter().find(|s| text(s, "id") == text(&closing.chat, "id"));
    old.map(|s| list(s, "background").iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default()
}

/// Remembers that a chat was handed over or declined, so it isn't offered again after a restart.
pub fn settle(session: &Value, handed_over: Option<f64>) -> Res<()> {
    record(text(session, "account"), &json!({"session_id": session["id"]}), |state| {
        state["settled"] = json!(true);
        if let Some(at) = handed_over {
            state["handed_over"] = json!(at);
            if num(state, "seen") == 0.0 {
                state["seen"] = json!(at); // it was never opened from here, so nothing else has set this
            }
        }
    })
}

/// Chats that carry on somewhere else now, so they don't need to be offered again.
pub fn handed_over(sessions: &[Value]) -> HashSet<String> {
    sessions.iter().filter(|s| num(s, "handed_over") > 0.0).map(|s| text(s, "id").to_owned()).collect()
}

/// A window closed with its X, or before a restart, never reports it. An idle chat with no window known to be open counts
/// as closed once it's been handed over or quiet for an hour. Any new activity brings it back.
pub fn presume_closed(sessions: &mut [Value], open: &dyn Fn(&str) -> bool, at: f64) {
    for s in sessions {
        let moved = num(s, "handed_over") > 0.0 && num(s, "state_at") <= num(s, "handed_over");
        let (window, quiet_for) = (text(s, "window"), at - num(s, "seen"));
        // Tabs end with the app. One that was stopped mid-task never got to say so.
        let cut_off = !window.is_empty() && matches!(text(s, "state"), "working" | "waiting") && quiet_for > 600.0;
        if !open(window) && (cut_off || text(s, "state") == "idle" && (moved || quiet_for > 3600.0)) {
            s["state"] = json!("closed");
            s["presumed"] = json!(true);
        }
    }
}

#[test]
fn session_instructions_are_literal_and_precede_both_sheet_types() {
    let words = "Read \"A&B\"\nCheck %PATH%";
    for summary in ["", "work so far"] {
        let sheet = build_sheet(&json!({}), summary, "");
        assert_eq!(with_instructions(&sheet, "  "), sheet);
        assert_eq!(with_instructions(&sheet, words), format!("# User instructions\n{words}\n\n{sheet}"));
    }
    assert!(with_instructions("", words).contains(words));
}

#[test]
fn compact_windows_pass_only_supported_token_counts() {
    for tokens in ["200000", "400000", "600000", "1000000"] {
        let mut args = vec![];
        Style::from_saved(&json!({"compact_at":tokens})).append_args(&mut args);
        assert_eq!(args, ["--autocompact", tokens]);
    }
    for saved in [json!({}), json!({"compact_at":""}), json!({"compact_at":"999"})] {
        let mut args = vec![];
        Style::from_saved(&saved).append_args(&mut args);
        assert!(args.is_empty());
    }
}
