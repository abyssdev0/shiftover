//! Brings the open tabs back after **Restart now**.
use super::*;
use std::path::Path;

/// A list older than this is left alone, because its chats may be open somewhere else by now.
const FRESH: f64 = 600.0;

#[derive(Clone, Debug, PartialEq)]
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
        View::Overview => ("overview", ""),
        View::Dash => ("dash", ""),
        View::Projects => ("projects", ""),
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
        "project" => View::Project(id.into()),
        "account" => View::Account(id.into()),
        "helper" => View::Helper(id.into()),
        "settings" => View::Settings,
        _ => View::Overview,
    }
}

fn write(path: &Path, tabs: &[Saved], view: &View, at: f64) -> Res<()> {
    let tabs: Vec<_> = tabs
        .iter()
        .map(|t| {
            json!({"owner": t.owner, "helper": t.helper, "project": t.project, "chat": t.chat, "transcript": t.transcript,
                   "folder": t.folder, "chosen": t.chosen, "hidden": t.hidden})
        })
        .collect();
    let (kind, id) = view_parts(view);
    write_json(path, &json!({"at": at, "view": kind, "view_id": id, "tabs": tabs}))
}

/// Reads the list once. It's removed first, so a tab that crashes the app can't do it at every start.
fn take(path: &Path, at: f64) -> Option<(Vec<Saved>, View)> {
    let saved = read_json(path)?;
    std::fs::remove_file(path).ok()?;
    if !(0.0..FRESH).contains(&(at - num(&saved, "at"))) {
        return None;
    }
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

impl App {
    /// Notes the open tabs, so the next start can bring them back.
    pub(super) fn remember_tabs(&self) -> Res<()> {
        // The list on screen leaves out chats that were quiet for a day.
        let older = load_sessions(31.0 * 86_400.0, now());
        let mut open: Vec<_> = self.windows.iter().filter(|(_, t)| t.exited.is_none()).collect();
        // One that was handed over and is about to close stays closed.
        open.retain(|(id, _)| !self.closing.iter().any(|c| text(&c.chat, "window") == id.as_str()));
        open.sort_by_key(|(_, t)| (t.helper, t.owner.clone(), t.number));
        let tabs: Vec<_> = open
            .into_iter()
            .map(|(id, t)| {
                let live = |s: &&Value| !t.helper && text(s, "state") != "closed";
                let chat = chat_in_window(&self.snap.sessions, id).or_else(|| chat_in_window(&older, id)).filter(live);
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
            .collect();
        write(&file(), &tabs, &self.view, now())
    }

    /// Opens the tabs that were open before a restart, each with its own chat.
    pub(super) fn bring_back_tabs(&mut self) {
        let Some((tabs, view)) = take(&file(), now()) else { return };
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
fn open_tabs_come_back_once_after_a_restart() {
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
    for view in [View::Dash, View::Overview, View::Projects, View::Settings, View::Account("one".into())] {
        write(&path, &tabs, &view, 1000.0).unwrap();
        assert_eq!(take(&path, 1005.0), Some((tabs.clone(), view)));
        assert_eq!(take(&path, 1005.0), None, "only once");
    }
    write(&path, &tabs, &View::Helper("codex".into()), 1000.0).unwrap();
    assert_eq!(take(&path, 1000.0 + FRESH), None, "an old list is left alone");
    assert!(!path.exists());
}
