//! Brings the open tabs back the next time the app opens.
use super::*;
use std::path::Path;
use std::time::Instant;

#[derive(Clone, Debug, Default, PartialEq)]
struct Saved {
    owner: String,
    helper: bool,
    project: String,
    /// Empty when the tab had no chat yet.
    chat: String,
    transcript: String,
    /// The folder the chat ran in.
    folder: String,
    /// Whether it was the chosen tab on its page, and whether the Dash was hiding it.
    chosen: bool,
    hidden: bool,
}

fn view_parts(view: &View) -> (&'static str, &str) {
    match view {
        View::Overview | View::Job(_) => ("overview", ""),
        View::Dash => ("dash", ""),
        View::Projects => ("projects", ""),
        View::Usage => ("usage", ""),
        View::Project(folder) => ("project", folder),
        View::Account(id) => ("account", id),
        View::Helper(id) => ("helper", id),
        View::Settings => ("settings", ""),
    }
}

fn view_from(kind: &str, id: &str) -> View {
    match kind {
        "dash" => View::Dash,
        "projects" => View::Projects,
        "usage" => View::Usage,
        "project" => View::Project(id.into()),
        "account" => View::Account(id.into()),
        "helper" => View::Helper(id.into()),
        "settings" => View::Settings,
        _ => View::Overview,
    }
}

fn write(path: &Path, tabs: &[Saved], view: &View) -> Res<()> {
    let tabs: Vec<_> = tabs
        .iter()
        .map(|t| {
            json!({"owner": t.owner, "helper": t.helper, "project": t.project, "chat": t.chat, "transcript": t.transcript,
                   "folder": t.folder, "chosen": t.chosen, "hidden": t.hidden})
        })
        .collect();
    let (kind, id) = view_parts(view);
    write_json(path, &json!({"view": kind, "view_id": id, "tabs": tabs}))
}

/// Reads the list once. It's removed first, so a tab that crashes the app can't do it at every start.
fn take(path: &Path) -> Option<(Vec<Saved>, View)> {
    let saved = read_json(path)?;
    std::fs::remove_file(path).ok()?;
    let tabs = list(&saved, "tabs").iter().map(|t| Saved {
        owner: text(t, "owner").into(),
        helper: t["helper"] == true,
        project: text(t, "project").into(),
        chat: text(t, "chat").into(),
        transcript: text(t, "transcript").into(),
        folder: text(t, "folder").into(),
        chosen: t["chosen"] == true,
        hidden: t["hidden"] == true,
    });
    Some((tabs.collect(), view_from(text(&saved, "view"), text(&saved, "view_id"))))
}

fn file() -> PathBuf {
    data_dir().join("reopen.json")
}

type Key = (Vec<Saved>, View);

pub(super) struct Autosave {
    start: Instant,
    next: u64,
    previous: Option<Key>,
    saved: Option<Key>,
    attempted: bool,
}

impl Autosave {
    pub(super) fn new() -> Self {
        Self { start: Instant::now(), next: 10, previous: None, saved: None, attempted: false }
    }

    fn due(&mut self, seconds: u64, key: Key) -> bool {
        if seconds < self.next {
            return false;
        }
        self.next = seconds + 10;
        // Windows may stop the terminals just before it stops the app.
        if self.previous.as_ref() != Some(&key) {
            self.previous = Some(key);
            self.attempted = false;
            return false;
        }
        if seconds < 30 || self.attempted || self.saved.as_ref() == Some(&key) {
            return false;
        }
        // Don't repeat the same write error every ten seconds.
        self.attempted = true;
        true
    }

    fn saved(&mut self) {
        self.saved = self.previous.clone();
    }
}

impl App {
    pub(super) fn check_tabs(&mut self) {
        let seconds = self.autosave.start.elapsed().as_secs();
        if seconds >= self.autosave.next {
            let key = (self.tabs_to_save(&[]), self.view.clone());
            if self.autosave.due(seconds, key) {
                match self.remember_tabs() {
                    Ok(()) => self.autosave.saved(),
                    Err(error) => log_error(&format!("remember tabs: {error}")),
                }
            }
        }
    }

    fn tabs_to_save(&self, older: &[Value]) -> Vec<Saved> {
        let mut open: Vec<_> = self.windows.iter().filter(|(_, t)| t.exited.is_none()).collect();
        // One that was handed over and is about to close stays closed.
        open.retain(|(id, _)| !self.closing.iter().any(|c| text(&c.chat, "window") == id.as_str()));
        open.sort_by_key(|(_, t)| (t.helper, t.owner.clone(), t.number));
        open.into_iter()
            .map(|(id, t)| {
                let live = |s: &&Value| !t.helper && text(s, "state") != "closed";
                let chat = chat_in_window(&self.snap.sessions, id).or_else(|| chat_in_window(older, id)).filter(live);
                let of = |key: &str| chat.map_or("", |c| text(c, key)).to_owned();
                Saved {
                    owner: t.owner.clone(),
                    helper: t.helper,
                    project: t.project.clone(),
                    chat: of("id"),
                    transcript: of("transcript"),
                    folder: of("project"),
                    chosen: self.selected.get(&(t.helper, t.owner.clone())) == Some(id),
                    hidden: self.windows_off.contains(id),
                }
            })
            .collect()
    }

    /// Saves stable tabs while running and the final list on exit.
    pub(super) fn remember_tabs(&self) -> Res<()> {
        // The list on screen leaves out chats that were quiet for a day.
        let older = load_sessions(31.0 * 86_400.0, now());
        write(&file(), &self.tabs_to_save(&older), &self.view)
    }

    /// Restores the last saved tabs, each with its own chat.
    pub(super) fn bring_back_tabs(&mut self) {
        let Some((tabs, view)) = take(&file()) else { return };
        let mut chosen = vec![];
        for tab in tabs {
            self.reveal_tab = None;
            if tab.helper {
                let helper = self.config.helpers.iter().find(|h| h.id == tab.owner).cloned();
                if let Some(helper) = helper {
                    self.open_helper(&helper, &tab.project);
                }
            } else if let Some(account) = self.config.accounts.iter().find(|a| a.id == tab.owner).cloned() {
                // A chat nobody has written in yet has no file, so there's nothing to go back to.
                if !tab.chat.is_empty() && Path::new(&tab.transcript).is_file() {
                    self.reopen(&Chat {
                        id: tab.chat,
                        account: account.id,
                        path: tab.transcript.into(),
                        title: String::new(),
                        project: tab.project,
                        folder: tab.folder,
                        at: now(),
                    });
                } else {
                    self.open_account(&account, None, &tab.project);
                }
            }
            let Some(id) = self.reveal_tab.take() else { continue };
            if tab.hidden {
                self.windows_off.insert(id.clone());
            }
            if tab.chosen {
                chosen.push(((tab.helper, tab.owner), id));
            }
        }
        self.selected.extend(chosen);
        self.view = view;
    }
}

#[test]
fn stable_tabs_save_once_after_startup() {
    let mut save = Autosave::new();
    let key = |view| (vec![], view);
    assert!(!save.due(10, key(View::Dash)));
    assert!(!save.due(20, key(View::Dash)));
    assert!(!save.due(29, key(View::Dash)));
    assert!(save.due(30, key(View::Dash)));
    save.saved();
    assert!(!save.due(40, key(View::Settings)));
    assert!(!save.due(50, key(View::Dash)));
    assert!(!save.due(60, key(View::Dash)));
    assert!(!save.due(70, key(View::Usage)));
    assert!(save.due(80, key(View::Usage)));
    // Even if the write failed, wait for a change.
    assert!(!save.due(90, key(View::Usage)));
    assert!(!save.due(100, key(View::Usage)));
    assert!(!save.due(110, key(View::Dash)));
    assert!(!save.due(120, key(View::Dash)));
}

#[test]
fn losing_the_last_tab_must_last_a_full_interval() {
    let mut save = Autosave::new();
    let open = || (vec![Saved::default()], View::Dash);
    assert!(!save.due(30, open()));
    assert!(save.due(40, open()));
    save.saved();
    assert!(!save.due(50, (vec![], View::Dash)));
    assert!(!save.due(59, (vec![], View::Dash)));
    assert!(save.due(60, (vec![], View::Dash)));
}

#[test]
fn open_tabs_come_back_once() {
    let path = std::env::temp_dir().join(format!("shiftover-reopen-{}.json", unique()));
    let tab = |owner: &str, helper, chosen| Saved {
        owner: owner.into(),
        helper,
        project: "C:\\work \u{e9}".into(),
        chat: if helper { "" } else { "abc" }.into(),
        transcript: "C:\\chats\\abc.jsonl".into(),
        folder: "C:\\work\\deep".into(),
        chosen,
        hidden: !chosen,
    };
    let tabs = vec![tab("one", false, false), tab("one", false, true), tab("codex", true, true)];
    write(&path, &tabs, &View::Job(unique())).unwrap();
    assert_eq!(take(&path), Some((tabs.clone(), View::Overview)));
    for view in [
        View::Dash,
        View::Overview,
        View::Projects,
        View::Usage,
        View::Settings,
        View::Account("one".into()),
        View::Helper("codex".into()),
    ] {
        write(&path, &tabs, &view).unwrap();
        assert_eq!(take(&path), Some((tabs.clone(), view)));
        assert_eq!(take(&path), None, "only once");
    }
}
