#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]
//! The Shiftover window.
mod dash;
mod gallery;
mod notify;
mod reopen;
mod terminal;
mod themes;
mod tool;
mod workspace;

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Frame, Layout, Margin, RichText, ScrollArea, Sense, Stroke, Ui, vec2,
};
use serde_json::{Value, json};
use shiftover::history::{Chat, History, same_folder};
use shiftover::*;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

const PEOPLE: [Color32; 6] = [rgb(0x5B8DEF), rgb(0xE8795A), rgb(0x3DB08A), rgb(0xA27BEA), rgb(0xD96BA0), rgb(0x3FA9C4)];
const WARN: Color32 = rgb(0xE5A13A);
const DANGER: Color32 = rgb(0xE5534B);
const GOOD: Color32 = rgb(0x3DB08A);
const MAX_ACCOUNTS: usize = 6;

#[derive(Clone, Copy)]
struct Look {
    page: Color32,
    side: Color32,
    card: Color32,
    raised: Color32,
    line: Color32,
    ink: Color32,
    soft: Color32,
}

/// The chosen theme's place in the list. It's the same for the whole window.
static THEME: AtomicUsize = AtomicUsize::new(0);

fn theme() -> &'static themes::Theme {
    static ALL: [themes::Theme; themes::THEMES.len()] = themes::THEMES;
    &ALL[THEME.load(Ordering::Relaxed) % ALL.len()]
}

fn accent() -> Color32 {
    theme().accent
}

fn look(ui: &Ui) -> Look {
    if ui.visuals().dark_mode { theme().dark } else { theme().light }
}

/// Switches the whole window to a theme. An unknown name means the first one.
fn use_theme(ctx: &egui::Context, id: &str) {
    THEME.store(themes::THEMES.iter().position(|t| t.id == id).unwrap_or(0), Ordering::Relaxed);
    paint_window(ctx);
}

fn setup(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    for (name, bytes) in [
        ("inter", include_bytes!("../assets/Inter-Regular.otf").as_slice()),
        ("inter-bold", include_bytes!("../assets/Inter-SemiBold.otf").as_slice()),
    ] {
        fonts.font_data.insert(name.into(), Arc::new(egui::FontData::from_static(bytes)));
    }
    let fallback = fonts.families[&egui::FontFamily::Proportional].clone();
    fonts.families.insert(egui::FontFamily::Proportional, std::iter::once("inter".to_owned()).chain(fallback.clone()).collect());
    fonts
        .families
        .insert(egui::FontFamily::Name("bold".into()), std::iter::once("inter-bold".to_owned()).chain(fallback).collect());
    ctx.set_fonts(fonts);
}

fn paint_window(ctx: &egui::Context) {
    for (theme, look) in [(egui::Theme::Light, theme().light), (egui::Theme::Dark, theme().dark)] {
        ctx.style_mut_of(theme, |style| {
            style.spacing.item_spacing = vec2(8.0, 8.0);
            style.spacing.interact_size.y = 24.0;
            style.spacing.button_padding = vec2(14.0, 6.0);
            style.visuals.panel_fill = look.page;
            style.visuals.window_fill = look.card;
            style.visuals.window_corner_radius = CornerRadius::same(18);
            style.visuals.window_stroke = Stroke::new(1.0, look.line);
            style.visuals.override_text_color = Some(look.ink);
            style.visuals.text_edit_bg_color = Some(look.raised);
            style.visuals.selection.bg_fill = accent().gamma_multiply(0.45);
            for state in
                [&mut style.visuals.widgets.inactive, &mut style.visuals.widgets.hovered, &mut style.visuals.widgets.active]
            {
                state.corner_radius = CornerRadius::same(10);
                state.bg_stroke = Stroke::NONE;
                state.bg_fill = look.raised;
                state.weak_bg_fill = look.raised;
            }
        });
    }
}

fn plain(text: impl Into<String>, size: f32, colour: Color32) -> RichText {
    RichText::new(text).size(size).color(colour)
}

fn bold(text: impl Into<String>, size: f32, colour: Color32) -> RichText {
    plain(text, size, colour).family(egui::FontFamily::Name("bold".into()))
}

fn style_words(style: &Style) -> String {
    let name = |all: &[(&str, &str)], id: &str| all.iter().find(|(i, _)| *i == id).map_or("Default", |(_, n)| n).to_lowercase();
    let ultracode = if style.ultracode { ", Ultracode on" } else { "" };
    let compact = COMPACT_WINDOWS.iter().find(|(id, _)| *id == style.compact_at).map_or("Default", |(_, label)| *label);
    format!("{} effort, {} model, compact at {compact}{ultracode}", name(&EFFORTS, &style.effort), name(&MODELS, &style.model))
}

fn button(ui: &mut Ui, text: &str, fill: Option<Color32>) -> bool {
    let look = look(ui);
    let (back, ink) = fill.map_or((look.raised, look.ink), |c| (c, rgb(0x0E1116)));
    let label = bold(text, 13.0, ink);
    ui.add(egui::Button::new(label).fill(back).corner_radius(10).min_size(vec2(0.0, 32.0)))
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

fn card<R>(ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> R) -> R {
    let look = look(ui);
    Frame::new()
        .fill(look.card)
        .corner_radius(16)
        .stroke(Stroke::new(1.0, look.line))
        .inner_margin(Margin::same(18))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            contents(ui)
        })
        .inner
}

fn toggle(ui: &mut Ui, on: &mut bool, name: &str) -> bool {
    let (rect, mut response) = ui.allocate_exact_size(vec2(40.0, 22.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, *on, name));
    let t = ui.ctx().animate_bool_responsive(response.id, *on);
    ui.painter().rect_filled(rect, 11.0, look(ui).raised.lerp_to_gamma(accent(), t));
    if response.has_focus() {
        ui.painter().rect_stroke(rect.expand(2.0), 13.0, Stroke::new(1.5, accent()), egui::StrokeKind::Outside);
    }
    ui.painter().circle_filled(rect.left_center() + vec2(11.0 + 18.0 * t, 0.0), 8.0, Color32::WHITE);
    response.on_hover_cursor(egui::CursorIcon::PointingHand).changed()
}

fn bar(ui: &mut Ui, used: f64, colour: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 8.0), Sense::hover());
    ui.painter().rect_filled(rect, 4.0, look(ui).raised);
    if used > 0.0 {
        let mut fill = rect;
        fill.set_width((rect.width() * (used as f32 / 100.0).min(1.0)).max(8.0));
        ui.painter().rect_filled(fill, 4.0, colour);
    }
}

fn folder_name(folder: &str) -> &str {
    folder.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or(folder)
}

fn ago(seconds: f64) -> String {
    if seconds < 60.0 { "now".into() } else { format!("{} ago", span(seconds)) }
}

fn usage_line(ui: &mut Ui, label: &str, window: Option<Window>, colour: Color32, warn: f64, big: bool, at: f64) {
    let look = look(ui);
    let percent = window.map_or("--".into(), |w| format!("{:.0}%", w.used));
    let tint = window.map_or(colour, |w| {
        if w.used >= 99.0 {
            DANGER
        } else if w.used >= warn {
            WARN
        } else {
            colour
        }
    });
    ui.horizontal(|ui| {
        ui.label(plain(label, 13.0, look.soft));
        if !big {
            ui.label(bold(&percent, 15.0, look.ink));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let note = match window {
                Some(w) if w.resets > 0.0 => format!("resets in {}", span(w.resets - at)),
                Some(w) if w.used == 0.0 => "ready".into(),
                Some(_) => String::new(),
                None => "no reading yet".into(),
            };
            ui.label(plain(note, 12.0, look.soft));
        });
    });
    if big {
        ui.label(bold(percent, 34.0, look.ink));
    }
    bar(ui, window.map_or(0.0, |w| w.used), tint);
}

/// Done, doing and up next each get a shape as well as a colour.
fn task_mark(ui: &mut Ui, status: &str, colour: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
    let (c, p) = (rect.center(), ui.painter());
    match status {
        "completed" | "done" => {
            p.circle_filled(c, 8.0, GOOD);
            let tick = vec![c + vec2(-3.5, 0.2), c + vec2(-1.0, 2.8), c + vec2(3.7, -2.6)];
            p.line(tick, Stroke::new(1.8, Color32::WHITE));
        }
        "in_progress" | "running" => {
            p.circle_stroke(c, 7.0, Stroke::new(2.0, colour));
            p.circle_filled(c, 3.2, colour);
        }
        "failed" | "stopped" => {
            p.circle_filled(c, 8.0, DANGER);
            for flip in [1.0, -1.0] {
                p.line_segment([c + vec2(-3.0, -3.0 * flip), c + vec2(3.0, 3.0 * flip)], Stroke::new(1.8, Color32::WHITE));
            }
        }
        _ => {
            p.circle_stroke(c, 7.0, Stroke::new(1.5, look(ui).soft));
        }
    }
}

fn pill(ui: &mut Ui, words: &str, ink: Color32, back: Color32) {
    Frame::new().fill(back).corner_radius(9).inner_margin(Margin::symmetric(8, 3)).show(ui, |ui| {
        ui.spacing_mut().interact_size.y = 16.0;
        ui.label(plain(words, 12.0, ink));
    });
}

#[derive(Clone, PartialEq, Hash, Debug)]
enum View {
    Overview,
    Dash,
    Projects,
    Project(String),
    Account(String),
    Helper(String),
    Settings,
}

/// Whether someone could be looking at a tab: the chosen one on an account's page, or any that the Dash shows.
fn on_screen(view: &View, selected: &HashMap<(bool, String), String>, off: &HashSet<String>, tab: &String) -> bool {
    match view {
        View::Account(owner) => selected.get(&(false, owner.clone())) == Some(tab),
        View::Dash => !off.contains(tab),
        _ => false,
    }
}

#[test]
fn tabs_on_the_dash_count_as_on_screen() {
    let chosen = HashMap::from([((false, "one".to_owned()), "a".to_owned())]);
    let off = HashSet::from(["b".to_owned()]);
    let shown = |view: View| ["a", "b", "c"].map(|tab| on_screen(&view, &chosen, &off, &tab.to_owned()));
    assert_eq!(shown(View::Dash), [true, false, true]);
    assert_eq!(shown(View::Account("one".into())), [true, false, false]);
    assert_eq!(shown(View::Account("two".into())), [false; 3]);
    assert_eq!(shown(View::Overview), [false; 3]);
}

#[derive(Default, Clone)]
struct Snapshot {
    sessions: Vec<Value>,
    jobs: Vec<Value>,
    usage: HashMap<String, Usage>,
    codex: Usage,
    /// Chats that carry on somewhere else now.
    moved: HashSet<String>,
    background: Background,
}

#[derive(Clone)]
enum Action {
    CloseWindows(Vec<String>),
    CloseTerminal(String),
    Quit,
    CloseChat(Value),
    Ultracode(Option<String>),
    Continue(Chat),
    ForgetProject(String),
    Handover(Value, Account),
    RemoveAccount(String),
    RemoveHelper(String),
    AddHelper(String, Vec<String>),
}

struct Dialog {
    title: String,
    body: String,
    confirm: Option<(String, Action)>,
}

enum Event {
    Plan(String, (String, String)),
    Handover(Res<(PathBuf, bool)>, Value, Account),
    Folder(String),
    /// Opens a terminal in a folder without changing the default: whether it's a helper, its id and the folder.
    OpenIn(bool, String, String),
    Chats(Vec<Chat>),
    Servers(Res<Vec<local::Server>>),
    Models(String, Res<Vec<String>>),
    Usage(String, Res<()>),
    /// What a look for a newer version found.
    Update(Res<Option<update::Release>>),
    Updated(Res<()>, update::Release),
}

/// How far an update has got.
#[derive(Clone, PartialEq)]
enum Step {
    None,
    Found(update::Release),
    Installing,
    /// In place, and used the next time the app starts.
    Ready(String),
}

struct App {
    config: Config,
    session_instructions: String,
    view: View,
    /// The newest reading, until the window has taken it.
    shared: Arc<Mutex<Option<Snapshot>>>,
    snap: Snapshot,
    plans: HashMap<String, (String, String)>,
    plans_at: f64,
    handled: HashSet<String>,
    /// Windows opened from here, by the name their chat reports.
    windows: HashMap<String, terminal::Terminal>,
    selected: HashMap<(bool, String), String>,
    reveal_tab: Option<String>,
    /// Terminals left out of the Dash.
    windows_off: HashSet<String>,
    details: bool,
    quitting: bool,
    ctx: egui::Context,
    closing: Vec<Closing>,
    /// Which tab shows each background chat.
    showing: HashMap<String, String>,
    gallery: gallery::Gallery,
    /// Whether each helper's program is installed, and when that was checked.
    installed: HashMap<String, (bool, f64)>,
    /// Shows every effort and model button on the Overview.
    choosing: bool,
    offered: Option<String>,
    /// Whose effort and model the Overview is showing. None means the shared ones.
    style_of: Option<String>,
    told: Told,
    busy: bool,
    note: String,
    /// The message on screen and when it appeared, so it can clear itself.
    note_shown: (String, f64),
    /// None until the first look at the saved chats has finished.
    chats: Option<Vec<Chat>>,
    dialog: Option<Dialog>,
    new_account: String,
    new_helper: (String, String),
    address: String,
    looking: bool,
    models: HashMap<String, Res<Vec<String>>>,
    models_at: f64,
    /// Accounts whose usage is being asked for now, and when each was last asked.
    asking: HashSet<String>,
    asked: HashMap<String, f64>,
    step: Step,
    /// Whether there's an update message to show, and whether it's on screen yet.
    update_shown: bool,
    update_open: bool,
    update_note: String,
    updates_at: f64,
    looking_for_update: bool,
    /// When a key or the mouse was last used.
    stirred: f64,
    /// Opens the app again once this copy has closed.
    restart: bool,
    send: Sender<Event>,
    receive: Receiver<Event>,
}

impl App {
    fn new(ctx: &egui::Context) -> Self {
        setup(ctx);
        let config = Config::load();
        use_theme(ctx, &config.theme);
        tidy();
        let shared = Arc::new(Mutex::new(None));
        let (writer, waker) = (shared.clone(), ctx.clone());
        std::thread::spawn(move || {
            let (mut codex, mut codex_at, mut logs) = (Usage::default(), 0.0, pictures::Logs::default());
            loop {
                let at = now();
                let mut sessions = load_sessions(31.0 * 86_400.0, at);
                let moved = handed_over(&sessions);
                sessions.retain(|s| at - num(s, "seen") < 8.0 * 86_400.0);
                logs.fill(&mut sessions);
                let config = Config::load();
                // Its logs are big, and the numbers in them only change after a reply.
                if at - codex_at > 30.0 && config.helpers.iter().any(|h| h.kind == "codex") {
                    (codex, codex_at) = (codex_usage(None, at), at);
                }
                let usage = config.accounts.iter().map(|a| (a.id.clone(), account_usage(&a.id, &sessions, at))).collect();
                let fresh = Snapshot {
                    usage,
                    jobs: load_jobs(at),
                    codex,
                    moved,
                    background: background_chats(&config.accounts),
                    sessions: sessions.into_iter().filter(|s| at - num(s, "seen") < 86_400.0).collect(),
                };
                if let Ok(mut shared) = writer.lock() {
                    *shared = Some(fresh);
                }
                waker.request_repaint();
                std::thread::sleep(Duration::from_millis(1200));
            }
        });
        let (send, receive) = channel();
        let (news, waker) = (send.clone(), ctx.clone());
        std::thread::spawn(move || {
            let mut history = History::default();
            while news.send(Event::Chats(history.scan(&Config::load().accounts))).is_ok() {
                waker.request_repaint();
                std::thread::sleep(Duration::from_secs(5));
            }
        });
        Self {
            config,
            session_instructions: instructions(),
            view: View::Overview,
            shared,
            snap: Snapshot::default(),
            plans: HashMap::new(),
            plans_at: 0.0,
            handled: HashSet::new(),
            windows: HashMap::new(),
            selected: HashMap::new(),
            reveal_tab: None,
            windows_off: HashSet::new(),
            details: false,
            quitting: false,
            ctx: ctx.clone(),
            closing: vec![],
            showing: HashMap::new(),
            gallery: gallery::Gallery::new(ctx),
            installed: HashMap::new(),
            choosing: false,
            offered: None,
            style_of: None,
            told: load_told(now()),
            busy: false,
            note: String::new(),
            note_shown: Default::default(),
            chats: None,
            dialog: None,
            new_account: String::new(),
            new_helper: Default::default(),
            address: String::new(),
            looking: false,
            models: HashMap::new(),
            models_at: 0.0,
            asking: HashSet::new(),
            asked: HashMap::new(),
            step: Step::None,
            update_shown: false,
            update_open: false,
            update_note: String::new(),
            updates_at: 0.0,
            looking_for_update: false,
            stirred: now(),
            restart: false,
            send,
            receive,
        }
    }

    fn save(&mut self) {
        if let Err(error) = self.config.save() {
            self.fail(error);
        }
    }

    fn fail(&mut self, body: impl Into<String>) {
        self.dialog = Some(Dialog { title: "That didn't work".into(), body: body.into(), confirm: None });
    }

    fn ask(&mut self, title: &str, body: String, yes: &str, action: Action) {
        self.dialog = Some(Dialog { title: title.into(), body, confirm: Some((yes.into(), action)) });
    }

    fn colour(&self, id: &str) -> Color32 {
        self.config.accounts.iter().position(|a| a.id == id).map_or(rgb(0x8A93A3), |i| PEOPLE[i % PEOPLE.len()])
    }

    fn name(&self, id: &str) -> String {
        let accounts = self.config.accounts.iter().map(|a| (&a.id, &a.name));
        accounts
            .chain(self.config.helpers.iter().map(|h| (&h.id, &h.name)))
            .find(|(i, _)| *i == id)
            .map_or_else(|| id.to_owned(), |(_, n)| n.clone())
    }

    fn used(&self, id: &str) -> f64 {
        self.snap.usage.get(id).map_or(0.0, Usage::highest)
    }

    fn usage(&self, id: &str) -> Usage {
        self.snap.usage.get(id).copied().unwrap_or_default()
    }

    fn refresh_usage(&mut self, account: &Account, ctx: &egui::Context) {
        let ready = self.plans.get(&account.id).is_some_and(|(plan, _)| !plan.is_empty() && plan != "Not signed in");
        if !ready || !self.asking.insert(account.id.clone()) {
            return;
        }
        self.asked.insert(account.id.clone(), now());
        let (account, known, send, ctx) = (account.clone(), self.usage(&account.id), self.send.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = send.send(Event::Usage(account.id.clone(), ask_usage(&account, known)));
            ctx.request_repaint();
        });
    }

    /// How old the numbers are, with a button to get new ones.
    fn reading_age(&mut self, ui: &mut Ui, account: &Account) {
        let (look, at) = (look(ui), self.usage(&account.id).at);
        ui.horizontal(|ui| {
            let words = if self.asking.contains(&account.id) {
                "Checking".to_owned()
            } else if at > 0.0 {
                format!("Updated {}", ago(now() - at))
            } else {
                "No reading yet".into()
            };
            ui.label(plain(words, 12.0, look.soft));
            let recent = now() - self.asked.get(&account.id).copied().unwrap_or(0.0) < 15.0;
            let link = egui::Label::new(bold("Refresh", 12.0, accent())).sense(Sense::click());
            if ui.add(link).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() && !recent {
                self.refresh_usage(account, &ui.ctx().clone());
            }
        });
    }

    fn signed_in(&self, id: &str) -> bool {
        self.plans.get(id).is_none_or(|p| p.0 != "Not signed in")
    }

    fn open_account(&mut self, account: &Account, sheet: Option<PathBuf>, project: &str) -> Option<String> {
        let result =
            claude_args(account, sheet.as_deref()).and_then(|args| self.launch(&args, project, &account.id, Some(account), None));
        match result {
            Ok(opened) => {
                self.plans_at = 0.0;
                Some(opened)
            }
            Err(error) => {
                self.fail(error);
                None
            }
        }
    }

    fn close_old_windows(&mut self) {
        for closing in std::mem::take(&mut self.closing) {
            let window = text(&closing.chat, "window").to_owned();
            if !self.windows.contains_key(&window) {
                continue;
            }
            match close_step(&closing, &self.snap.sessions, self.config.close_busy) {
                Close::Wait => self.closing.push(closing),
                Close::Keep => {
                    // It ended by itself first, so there's only an empty tab left.
                    if self.windows.get(&window).is_some_and(|t| t.exited.is_some()) {
                        self.close_window(&window);
                    }
                }
                Close::Now => {
                    if self.close_window(&window) {
                        self.note = "The old tab is closed. Its chat is still saved under Projects.".into();
                    }
                }
            }
        }
    }

    /// Closes Claude tabs nobody has used for a while, apart from the one on screen.
    fn close_idle_tabs(&mut self) {
        if !self.config.close_idle {
            return;
        }
        let shown = |id: &String| on_screen(&self.view, &self.selected, &self.windows_off, id);
        let busy = |id: &String| self.closing.iter().any(|c| c.new_window == *id || text(&c.chat, "window") == id);
        let mut tabs = vec![];
        let mut unused = vec![];
        for (id, tab) in self.windows.iter().filter(|(id, t)| !t.helper && !shown(id) && !busy(id)) {
            let quiet = tab.used.get().elapsed().as_secs_f64();
            if tab.exited.is_none() {
                tabs.push((id.clone(), now() - quiet));
            } else if quiet >= self.config.idle_hours * 3600.0 {
                unused.push(id.clone());
            }
        }
        unused.extend(idle_tabs(&tabs, &self.snap.sessions, self.config.idle_hours, now()));
        let closed = unused.iter().filter(|w| self.close_window(w)).count();
        if closed > 0 {
            let tabs = if closed == 1 { "tab" } else { "tabs" };
            self.note = format!("Closed {closed} {tabs} you hadn't used for a while. The chats are saved under Projects.");
        }
    }

    /// Whether a chat is on show in a tab that's still running.
    fn in_tab(&self, id: &str) -> bool {
        let chat = self.snap.sessions.iter().find(|s| text(s, "id") == id);
        chat.and_then(|s| self.windows.get(text(s, "window"))).is_some_and(|t| t.exited.is_none())
    }

    fn close_window(&mut self, window: &str) -> bool {
        let Some(mut term) = self.windows.remove(window) else { return false };
        if term.exited.is_some() {
            return true;
        }
        term.stop();
        self.end_chats(window);
        true
    }
    fn notice_closed_windows(&mut self) {
        let mut gone = vec![];
        for (id, t) in &mut self.windows {
            if t.ended() {
                gone.push(id.clone());
            }
        }
        for id in gone {
            self.end_chats(&id);
        }
    }

    /// A chat whose window was closed can't report it, so it's noted here.
    fn end_chats(&self, window: &str) {
        for chat in self.snap.sessions.iter().filter(|s| ends_with_tab(s, window)) {
            self.end_chat(chat);
        }
    }

    /// Closes an idle chat's window if it was opened from here. Otherwise it only leaves the list, until it's used again.
    fn close_chat(&mut self, chat: &Value) {
        let window = text(chat, "window");
        if !shares_window(chat, &self.snap.sessions) && self.close_window(window) {
            self.note = "Window closed. The chat is still saved under Projects.".into();
            if in_background(chat) {
                self.end_chat(chat); // it still leaves the list, until it's used again
            }
            return;
        }
        self.end_chat(chat);
        self.note = "Removed from the list. If its window is still open, close that yourself.".into();
    }

    fn end_chat(&self, chat: &Value) {
        let ended = json!({"session_id": chat["id"], "hook_event_name": "SessionEnd"});
        if let Err(error) = on_hook(text(chat, "account"), &ended, now()) {
            log_error(&format!("close: {error}"));
        }
    }

    fn unused(&self) -> Vec<String> {
        unused_windows(&self.windows.keys().cloned().collect::<Vec<_>>(), &self.snap.sessions)
    }

    fn open_helper(&mut self, helper: &Helper, project: &str) {
        let mut env = None;
        let args = match helper.kind.as_str() {
            "local" | "custom" => {
                my_exe().map(|p| vec![p.to_string_lossy().into_owned(), "interactive".into(), helper.id.clone()])
            }
            kind => {
                helpers::tool(kind).ok_or_else(|| format!("{} isn't a helper this version knows.", helper.name)).and_then(|t| {
                    let program = find_program(t.program)
                        .map_err(|_| format!("{} isn't installed. Run this, then restart Shiftover:\n\n{}", t.name, t.install))?;
                    env = t.tab_env(helper.edit);
                    let words = t.open[usize::from(helper.edit)].iter().map(|a| (*a).to_owned());
                    Ok(std::iter::once(program.to_string_lossy().into_owned()).chain(words).collect())
                })
            }
        };
        if let Err(error) = args.and_then(|args| self.launch(&args, project, &helper.id, None, env)) {
            self.fail(error);
        }
    }

    fn is_installed(&mut self, program: &str) -> bool {
        let known = self.installed.get(program).copied().filter(|(_, at)| now() - at < 10.0);
        let (found, _) = known.unwrap_or_else(|| (find_program(program).is_ok(), now()));
        if known.is_none() {
            self.installed.insert(program.to_owned(), (found, now()));
        }
        found
    }

    /// Saved chats worth continuing. One that was handed over carries on somewhere else.
    fn open_chats(&self) -> impl Iterator<Item = &Chat> {
        self.chats.iter().flatten().filter(|c| !self.snap.moved.contains(&c.id))
    }

    /// `target` None means the other account with the most room left, or the same one if no other has any.
    fn request_handover(&mut self, session: Option<Value>, target: Option<Account>) {
        if self.busy {
            return;
        }
        let Some(session) = session else {
            return self.fail("There's no recent chat to hand over. Open one from this app first.");
        };
        let target = target.or_else(|| {
            let (used, ready) = (|id: &str| self.used(id), |id: &str| self.signed_in(id));
            handover_target(&self.config, text(&session, "account"), &used, &ready).cloned()
        });
        let Some(target) = target else { return self.fail("No signed-in account has room left. Add or open one first.") };
        if num(&session, "handed_over") > 0.0 {
            return self.ask(
                "You already handed this chat over",
                "Its work carries on in a new chat. Doing it again opens a second one for the same work.".into(),
                "Hand over again",
                Action::Handover(session, target),
            );
        }
        if matches!(text(&session, "state"), "working" | "waiting") {
            return self.ask(
                "That chat is still working",
                "Two chats could end up editing the same files. Press Esc in its window first, then continue.".into(),
                "Hand over",
                Action::Handover(session, target),
            );
        }
        self.start_handover(session, target);
    }

    fn start_handover(&mut self, session: Value, target: Account) {
        let Some(source) = self.config.accounts.iter().find(|a| a.id == text(&session, "account")).cloned() else {
            return self.fail("That chat's account was removed from this app.");
        };
        self.busy = true;
        self.handled.insert(text(&session, "id").to_owned());
        let (send, used) = (self.send.clone(), self.used(&source.id));
        std::thread::spawn(move || {
            let _ = send.send(Event::Handover(make_handover(&source, &session, used), session, target));
        });
    }

    fn choose(&mut self, folder: &str) {
        self.config.project = folder.to_owned();
        self.config.save_project(folder);
        self.save();
    }

    /// Opens one terminal in a folder. The default project stays as it is, unless there isn't one yet.
    fn open_in(&mut self, helper: bool, id: &str, folder: &str) {
        if self.config.project.is_empty() {
            self.config.project = folder.to_owned();
        }
        self.config.save_project(folder);
        self.save();
        let dash = matches!(self.view, View::Dash);
        if let Some(account) = self.config.accounts.iter().find(|a| !helper && a.id == id).cloned() {
            self.open_account(&account, None, folder);
        }
        if let Some(bot) = self.config.helpers.iter().find(|h| helper && h.id == id).cloned() {
            self.open_helper(&bot, folder);
        }
        if dash {
            self.view = View::Dash;
        }
    }

    /// Everything known about a saved chat, including live details if it was opened from here.
    fn session_of(&self, chat: &Chat) -> Value {
        self.snap.sessions.iter().find(|s| text(s, "id") == chat.id).cloned().unwrap_or_else(|| chat.session())
    }

    fn chats_in(&self, project: &str) -> Vec<Chat> {
        let mut chats: Vec<_> = self.chats.iter().flatten().filter(|c| same_folder(&c.project, project)).cloned().collect();
        chats.sort_by_key(|c| self.snap.moved.contains(&c.id));
        chats
    }

    /// Goes to the tab a chat is already on show in.
    fn show_tab(&mut self, id: &str) {
        let chat = self.snap.sessions.iter().find(|s| text(s, "id") == id);
        let Some(window) = chat.map(|s| text(s, "window").to_owned()) else { return };
        let Some(owner) = self.windows.get(&window).map(|t| t.owner.clone()) else { return };
        self.view = View::Account(owner.clone());
        self.details = false;
        self.reveal_tab = Some(window.clone());
        self.selected.insert((false, owner), window);
    }

    fn continue_chat(&mut self, chat: &Chat) {
        let live = |s: &Value| text(s, "id") == chat.id && text(s, "state") != "closed";
        if self.in_tab(&chat.id) && self.snap.sessions.iter().any(live) {
            return self.show_tab(&chat.id);
        }
        // Read now, because resuming a chat that was just moved to the background would open an old copy of it.
        let background = background_chats(&self.config.accounts);
        if let Some((id, job)) = background.live(&chat.id) {
            return if self.in_tab(id) { self.show_tab(id) } else { self.open_saved(chat, job) };
        }
        let live = self
            .snap
            .sessions
            .iter()
            .any(|s| text(s, "id") == chat.id && (text(s, "state") != "closed" || s["presumed"].as_bool() == Some(true)));
        if live {
            return self.ask(
                "This chat may still be open",
                "Having one chat open in two windows can mix up its history. Close the other window first, or continue if you already have.".into(),
                "Continue",
                Action::Continue(chat.clone()),
            );
        }
        self.open_saved(chat, "");
    }

    fn reopen(&mut self, chat: &Chat) {
        let background = background_chats(&self.config.accounts);
        self.open_saved(chat, background.live(&chat.id).map_or("", |(_, job)| job));
    }

    /// `job` is what Claude Code's background service calls the chat, if it's running there.
    fn open_saved(&mut self, chat: &Chat, job: &str) {
        let Some(account) = self.config.accounts.iter().find(|a| a.id == chat.account).cloned() else { return };
        let session = chat.session();
        let result = continue_args(&account, chat, job)
            .and_then(|args| self.launch(&args, text(&session, "project"), &account.id, Some(&account), None));
        match result {
            Ok(window) => {
                if let Some(tab) = self.windows.get_mut(&window) {
                    tab.job = job.to_owned();
                }
            }
            Err(error) => self.fail(error),
        }
    }

    /// Moves a saved chat after naming it, because it's not always the one on screen.
    fn move_chat(&mut self, chat: &Chat) {
        let target = {
            let (used, ready) = (|id: &str| self.used(id), |id: &str| self.signed_in(id));
            handover_target(&self.config, &chat.account, &used, &ready).cloned()
        };
        let Some(target) = target else { return self.fail("No signed-in account has room left. Add or open one first.") };
        let body = format!(
            "\"{}\"\n\n{} writes a short handover sheet, then a new chat starts on {}. Close the old chat first if it's still open.",
            chat.title,
            self.name(&chat.account),
            target.name
        );
        self.ask("Start a new chat from this one?", body, "Start", Action::Handover(self.session_of(chat), target));
    }

    fn move_latest(&mut self, account: &Account) {
        let chat = self.open_chats().find(|c| c.account == account.id && same_folder(&c.project, &self.config.project));
        if let Some(chat) = chat.cloned() {
            return self.move_chat(&chat);
        }
        let latest = latest_session(&account.id, &self.snap.sessions).filter(|s| num(s, "handed_over") == 0.0);
        match latest.cloned() {
            Some(session) => self.request_handover(Some(session), None),
            None => {
                self.view = View::Projects;
                self.fail(format!(
                    "{} has no saved chats in this project yet. Pick a chat from your projects instead.",
                    account.name
                ));
            }
        }
    }

    fn run(&mut self, action: Action) {
        match action {
            Action::CloseTerminal(id) => {
                self.close_window(&id);
            }
            Action::Quit => {
                self.quitting = true;
                self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Action::CloseWindows(chosen) => {
                // Checked again, because a chat may have started working while the question was open.
                let unused = self.unused();
                let closed = chosen.iter().filter(|w| unused.contains(w) && self.close_window(w)).count();
                self.note = format!("Closed {closed} unused {}.", if closed == 1 { "window" } else { "windows" });
            }
            Action::CloseChat(chat) => self.close_chat(&chat),
            Action::Ultracode(account) => {
                let style = Style { ultracode: true, ..self.style(account.as_deref()) };
                self.config.set_style(account.as_deref(), style);
                self.save();
            }
            Action::Continue(chat) => self.reopen(&chat),
            Action::ForgetProject(folder) => {
                self.config.projects.retain(|p| !same_folder(p, &folder));
                if same_folder(&self.config.project, &folder) {
                    self.config.project = self.config.projects.first().cloned().unwrap_or_default();
                }
                self.view = View::Projects;
                self.save();
            }
            Action::Handover(session, target) => self.start_handover(session, target),
            Action::RemoveAccount(id) => {
                if self.windows.values().any(|t| !t.helper && t.owner == id) {
                    return self.fail("Close this account’s terminal tabs first.");
                }
                self.config.accounts.retain(|a| a.id != id);
                self.config.styles.remove(&id);
                self.save();
            }
            Action::RemoveHelper(id) => {
                if self.windows.values().any(|t| t.helper && t.owner == id) {
                    return self.fail("Close this helper’s terminal tabs first.");
                }
                self.config.helpers.retain(|h| h.id != id);
                self.view = View::Overview;
                self.save();
            }
            Action::AddHelper(name, command) => {
                self.config.add_helper(&name, "custom").command = command;
                self.new_helper = Default::default();
                self.save();
            }
        }
    }

    fn update(&mut self, ctx: &egui::Context) {
        if let Some(fresh) = self.shared.lock().ok().and_then(|mut shared| shared.take()) {
            self.snap = fresh;
            let open = self.windows.iter().filter(|(_, t)| !t.helper && t.exited.is_none());
            let tabs: Vec<_> = open
                .map(|(id, t)| Tab {
                    window: id.clone(),
                    account: t.owner.clone(),
                    project: t.project.clone(),
                    job: t.job.clone(),
                })
                .collect();
            place_background_chats(&mut self.snap.sessions, &self.snap.background, &tabs, &mut self.showing);
        }
        self.gallery.update(ctx);
        self.notice_closed_windows();
        presume_closed(&mut self.snap.sessions, &|window| self.windows.get(window).is_some_and(|t| t.exited.is_none()), now());
        let settled = self.snap.sessions.iter().filter(|s| s["settled"].as_bool() == Some(true));
        self.handled.extend(settled.map(|s| text(s, "id").to_owned()));
        while let Ok(event) = self.receive.try_recv() {
            match event {
                Event::Plan(id, plan) => {
                    self.plans.insert(id, plan);
                }
                Event::Folder(folder) => self.choose(&folder),
                Event::OpenIn(helper, id, folder) => self.open_in(helper, &id, &folder),
                Event::Chats(chats) => self.chats = Some(chats),
                Event::Models(id, found) => {
                    self.models.insert(id, found);
                }
                Event::Usage(id, result) => {
                    self.asking.remove(&id);
                    if let Err(error) = result {
                        log_error(&format!("usage: {error}"));
                    }
                }
                Event::Update(found) => {
                    self.looking_for_update = false;
                    match found {
                        Ok(Some(release)) => {
                            self.update_note.clear();
                            // The check may have started before an update that's in place by now.
                            let known = matches!(&self.step, Step::Ready(version) if *version == release.version);
                            let news = Step::Found(release);
                            if self.step != news && !known && !matches!(self.step, Step::Installing) {
                                self.step = news;
                                self.update_shown = true;
                            }
                        }
                        Ok(None) => self.update_note = "You have the newest version.".into(),
                        Err(error) => {
                            log_error(&format!("update check: {error}"));
                            self.update_note = "Couldn't check just now.".into();
                        }
                    }
                }
                Event::Updated(Ok(()), release) => {
                    self.step = Step::Ready(release.version);
                    self.update_shown = true;
                }
                Event::Updated(Err(error), release) => {
                    self.step = Step::Found(release);
                    self.fail(format!("Shiftover wasn't changed. {error}\n\nYou can also get it from:\n{}", update::PAGE));
                }
                Event::Servers(Err(error)) => {
                    self.looking = false;
                    self.fail(error);
                }
                Event::Servers(Ok(servers)) => {
                    self.looking = false;
                    let mut lines = vec![];
                    for server in servers {
                        lines.push(format!("{} on {}, {} models", server.name, server.url, server.models.len()));
                        if self.config.helpers.iter().any(|h| h.url == server.url) {
                            continue;
                        }
                        let helper = self.config.add_helper(&server.name, "local");
                        (helper.url, helper.api) = (server.url, server.api);
                        let id = helper.id.clone();
                        self.models.insert(id, Ok(server.models));
                    }
                    self.address.clear();
                    self.save();
                    self.dialog = Some(Dialog {
                        title: "Connected".into(),
                        confirm: None,
                        body: format!(
                            "{}\n\nNew models show up by themselves. Chats you open from now on can use them.",
                            lines.join("\n")
                        ),
                    });
                }
                Event::Handover(Err(error), ..) => {
                    self.busy = false;
                    self.fail(error);
                }
                Event::Handover(Ok((sheet, asked)), session, target) => {
                    self.busy = false;
                    if let Some(new_window) = self.open_account(&target, Some(sheet), text(&session, "project")) {
                        let how = if asked { "a sheet the old chat wrote" } else { "a sheet built from tracked activity" };
                        if let Err(error) = settle(&session, Some(now())) {
                            log_error(&format!("settle: {error}"));
                        }
                        let ours = self.windows.contains_key(text(&session, "window"));
                        let old = if self.config.close_old && ours {
                            self.closing.push(Closing { chat: session, new_window });
                            "The old tab closes once nothing is running in it."
                        } else {
                            "You can close the old tab."
                        };
                        self.note = format!("New chat started on {} from {how}. {old}", target.name);
                    }
                }
            }
        }
        self.close_old_windows();
        self.close_idle_tabs();
        if self.note != self.note_shown.0 {
            self.note_shown = (self.note.clone(), now());
        } else if now() - self.note_shown.1 > 15.0 {
            self.note.clear();
        }
        // This starts a program for each account, so it's only frequent while someone may be signing in.
        let signing_in = self.config.accounts.iter().any(|a| !self.signed_in(&a.id));
        if now() - self.plans_at > if signing_in { 60.0 } else { 900.0 } {
            self.plans_at = now();
            let (accounts, send) = (self.config.accounts.clone(), self.send.clone());
            std::thread::spawn(move || {
                for a in accounts {
                    let _ = send.send(Event::Plan(a.id.clone(), account_status(&a)));
                }
            });
        }
        if ctx.input(|i| !i.events.is_empty()) {
            self.stirred = now();
        }
        if self.config.updates
            && now() - self.updates_at > 6.0 * 3600.0
            && !matches!(self.step, Step::Installing | Step::Ready(_))
        {
            self.look_for_update(ctx);
        }
        let usage = &self.snap.usage;
        let before = self.told.clone();
        let alerts = alerts_due(&self.config, &|id| usage.get(id).copied().unwrap_or_default(), &mut self.told, now());
        for (title, body) in alerts {
            notify::show(&title, &body, ctx);
        }
        if self.told != before
            && let Err(error) = save_told(&self.told, now())
        {
            log_error(&format!("alerts: {error}"));
        }
        // The service that answers this is rate limited, so it's only asked now and then.
        for account in self.config.accounts.clone() {
            let last = self.asked.get(&account.id).copied().unwrap_or(0.0).max(self.usage(&account.id).at);
            if now() - last > 240.0 {
                self.refresh_usage(&account, ctx);
            }
        }
        if now() - self.models_at > 30.0 {
            self.models_at = now();
            for h in self.config.helpers.iter().filter(|h| h.kind == "local").cloned() {
                let (send, ctx) = (self.send.clone(), ctx.clone());
                std::thread::spawn(move || {
                    let _ = send.send(Event::Models(h.id, local::models(&h.url, &h.api)));
                    ctx.request_repaint();
                });
            }
        }
        if !self.busy && self.dialog.is_none() && self.offer().is_none() {
            let due = fresh_due(
                &self.config,
                &self.snap.sessions,
                &|id| self.used(id),
                &|id| self.handled.contains(id) || !self.in_tab(id),
                now(),
            );
            if let Some(session) = due {
                let same = self.config.accounts.iter().find(|a| a.id == text(&session, "account")).cloned();
                self.request_handover(Some(session), same);
            }
        }
        ctx.request_repaint_after(Duration::from_millis(1000));
    }

    fn look_for_update(&mut self, ctx: &egui::Context) {
        if std::mem::replace(&mut self.looking_for_update, true) {
            return;
        }
        self.updates_at = now();
        let (send, ctx) = (self.send.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = send.send(Event::Update(update::check()));
            ctx.request_repaint();
        });
    }

    fn start_update(&mut self, release: update::Release) {
        self.step = Step::Installing;
        let (send, ctx) = (self.send.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let done = my_exe().and_then(|exe| update::install(&release, &exe));
            let _ = send.send(Event::Updated(done, release));
            ctx.request_repaint();
        });
    }

    fn open_tabs(&self) -> usize {
        self.windows.values().filter(|t| t.exited.is_none()).count()
    }

    /// The message about a newer version. It waits for a pause, so it never catches someone's typing.
    fn update_message(&mut self, ctx: &egui::Context) {
        self.update_open |= self.update_shown && now() - self.stirred > 3.0;
        if !self.update_open {
            return;
        }
        let (title, body, yes) = match &self.step {
            Step::Found(r) => (
                "A new version is out".to_owned(),
                format!(
                    "Shiftover {} can replace the one you have, {}. Your chats keep running while it downloads.",
                    r.version,
                    update::VERSION
                ),
                "Update now",
            ),
            Step::Ready(version) => {
                let stops = match self.open_tabs() {
                    0 => String::new(),
                    1 => " Restarting now stops anything running in the open terminal, then opens it again with its chat.".into(),
                    n => {
                        format!(
                            " Restarting now stops anything running in the {n} open terminals, then opens them again with their chats."
                        )
                    }
                };
                (
                    format!("Shiftover {version} is ready"),
                    format!("It starts the next time you open Shiftover.{stops}"),
                    "Restart now",
                )
            }
            _ => return,
        };
        let (mut later, mut go) = (false, false);
        let modal = egui::Modal::new(egui::Id::unique("update")).show(ctx, |ui| {
            let look = look(ui);
            ui.set_width(380.0);
            ui.add_space(4.0);
            ui.label(bold(title, 18.0, look.ink));
            ui.label(plain(body, 14.0, look.soft));
            ui.add_space(8.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                go = button(ui, yes, Some(accent()));
                later = button(ui, "Later", None);
            });
        });
        if later || go || modal.should_close() {
            (self.update_shown, self.update_open) = (false, false);
        }
        if go {
            self.update_or_restart();
        }
    }

    fn update_or_restart(&mut self) {
        match self.step.clone() {
            Step::Found(release) => self.start_update(release),
            Step::Ready(_) => {
                self.restart = true;
                self.run(Action::Quit);
            }
            _ => {}
        }
    }

    fn offer(&self) -> Option<(Value, Account)> {
        if self.busy {
            return None;
        }
        limit_offer(&self.config, &self.snap.sessions, &|id| self.used(id), &|id| self.signed_in(id), &|id| {
            self.handled.contains(id)
        })
    }

    // ---------- sidebar ----------

    fn nav(&mut self, ui: &mut Ui, view: View, name: &str, detail: &str, dot: Option<Color32>, active: bool) {
        let look = look(ui);
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), if detail.is_empty() { 38.0 } else { 50.0 }), Sense::click());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
        let chosen = self.view == view;
        if chosen || response.hovered() || response.has_focus() {
            ui.painter().rect_filled(rect, 12.0, if chosen { look.raised } else { look.raised.gamma_multiply(0.5) });
        }
        let mut x = rect.left() + 14.0;
        if let Some(dot) = dot {
            let at = egui::pos2(x + 5.0, rect.center().y);
            if active {
                ui.painter().circle_filled(at, 8.0, dot.gamma_multiply(0.3));
            }
            ui.painter().circle_filled(at, 5.0, dot);
            x += 22.0;
        }
        let strong = FontId::new(14.0, egui::FontFamily::Name("bold".into()));
        let space = rect.right() - x - 10.0;
        let fit = |words: &str, font: FontId, colour| {
            let mut job = egui::text::LayoutJob::simple_singleline(words.to_owned(), font, colour);
            job.wrap = egui::text::TextWrapping::truncate_at_width(space);
            ui.painter().layout_job(job)
        };
        let title = fit(name, strong, look.ink);
        if detail.is_empty() {
            ui.painter().galley(
                Align2::LEFT_CENTER.align_size_within_rect(title.size(), rect.with_min_x(x)).min,
                title,
                look.ink,
            );
        } else {
            let below = fit(detail, FontId::proportional(12.0), look.soft);
            ui.painter().galley(egui::pos2(x, rect.top() + 7.0), title, look.ink);
            ui.painter().galley(egui::pos2(x, rect.top() + 27.0), below, look.soft);
        }
        if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            self.details = false;
            self.view = view;
        }
    }

    fn state_of(&self, account: &str) -> &'static str {
        match self
            .snap
            .sessions
            .iter()
            .find(|s| text(s, "account") == account && text(s, "state") != "closed")
            .map(|s| text(s, "state"))
        {
            Some("working") => "Working",
            Some("waiting") => "Needs you",
            Some(_) => "Idle",
            None if self.windows.values().any(|t| !t.helper && t.owner == account && t.exited.is_none()) => "Terminal open",
            None => "Not open",
        }
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        let look = look(ui);
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            ui.label(bold("Shiftover", 19.0, look.ink));
        });
        ui.add_space(12.0);
        self.nav(ui, View::Overview, "Overview", "", None, false);
        self.nav(ui, View::Dash, "Dash", "", None, false);
        self.nav(ui, View::Projects, "Projects", "", None, false);
        let heading = |ui: &mut Ui, words: &str| {
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                ui.label(plain(words, 12.0, look.soft));
            });
        };
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            self.nav(ui, View::Settings, "Settings", "", None, false);
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                ScrollArea::vertical().id_salt("people").auto_shrink([false, false]).show(ui, |ui| {
                    heading(ui, "Accounts");
                    for account in self.config.accounts.clone() {
                        let state = self.state_of(&account.id);
                        let detail = self
                            .snap
                            .usage
                            .get(&account.id)
                            .and_then(|u| u.week)
                            .map_or(state.to_owned(), |w| format!("{state}, week {:.0}%", w.used));
                        self.nav(
                            ui,
                            View::Account(account.id.clone()),
                            &account.name,
                            &detail,
                            Some(self.colour(&account.id)),
                            state == "Working",
                        );
                    }
                    heading(ui, "Helpers");
                    for helper in self.config.helpers.clone() {
                        let running =
                            self.snap.jobs.iter().any(|j| text(j, "helper") == helper.id && text(j, "status") == "running");
                        let attached = self.windows.values().any(|t| t.helper && t.owner == helper.id && t.exited.is_none());
                        let detail = if running {
                            "Working".into()
                        } else if attached {
                            "Terminal open".into()
                        } else {
                            match self.models.get(&helper.id).filter(|_| helper.kind == "local") {
                                Some(Ok(models)) => format!("{} models", models.len()),
                                Some(Err(_)) => "Offline".into(),
                                None => "Idle".to_owned(),
                            }
                        };
                        self.nav(
                            ui,
                            View::Helper(helper.id.clone()),
                            &helper.name,
                            &detail,
                            Some(if attached { GOOD } else { look.soft }),
                            running,
                        );
                    }
                });
            });
        });
    }

    // ---------- pages ----------

    fn banner(&mut self, ui: &mut Ui) {
        let look = look(ui);
        let Some((session, target)) = self.offer() else {
            self.offered = None;
            return;
        };
        let (id, source) = (text(&session, "id").to_owned(), text(&session, "account").to_owned());
        if self.offered.as_ref() != Some(&id) {
            self.offered = Some(id.clone());
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
        }
        let limit = session["limit_hit"].as_bool() == Some(true);
        let why = if limit { "has hit its limit".to_owned() } else { format!("is at {:.0}% of a limit", self.used(&source)) };
        Frame::new().fill(look.card.lerp_to_gamma(WARN, 0.18)).corner_radius(16).inner_margin(Margin::symmetric(18, 14)).show(
            ui,
            |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 3.0;
                        ui.label(bold(format!("{} {why}", self.name(&source)), 15.0, look.ink));
                        ui.label(plain(
                            format!("Start a new chat on {} from a short handover sheet.", target.name),
                            13.0,
                            look.soft,
                        ));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if button(ui, "Not now", None) {
                            self.handled.insert(id);
                            if let Err(error) = settle(&session, None) {
                                log_error(&format!("settle: {error}"));
                            }
                        }
                        if button(ui, "Hand over", Some(WARN)) {
                            self.request_handover(Some(session), Some(target));
                        }
                    });
                });
            },
        );
        ui.add_space(6.0);
    }

    fn title(&mut self, ui: &mut Ui, words: &str, badge: &str) {
        let look = look(ui);
        ui.horizontal(|ui| {
            ui.label(bold(words, 26.0, look.ink));
            if !badge.is_empty() {
                pill(ui, badge, look.soft, look.raised);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                self.project_button(ui);
            });
        });
        ui.add_space(8.0);
    }

    fn project_button(&mut self, ui: &mut Ui) {
        let folder = PathBuf::from(&self.config.project).file_name().map(|f| f.to_string_lossy().into_owned());
        let label = folder.map_or("Choose project".into(), |f| format!("Default: {}", clip(&f, 17)));
        if button(ui, &label, None) {
            self.pick_folder(ui.ctx(), Event::Folder);
        }
    }

    fn pick_folder(&self, ctx: &egui::Context, event: impl FnOnce(String) -> Event + Send + 'static) {
        let (send, start, ctx) = (self.send.clone(), self.config.project.clone(), ctx.clone());
        std::thread::spawn(move || {
            let mut picker = rfd::FileDialog::new();
            if !start.is_empty() {
                picker = picker.set_directory(start);
            }
            if let Some(folder) = picker.pick_folder() {
                let _ = send.send(event(folder.to_string_lossy().into_owned()));
                ctx.request_repaint();
            }
        });
    }

    /// The projects one new terminal can open in, for a menu.
    fn places(&self, ui: &mut Ui, helper: bool, id: &str) {
        ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
            for (name, folder) in self.config.places() {
                if ui.button(clip(&name, 44)).on_hover_text(&folder).clicked() {
                    let _ = self.send.send(Event::OpenIn(helper, id.to_owned(), folder));
                    ui.ctx().request_repaint();
                    ui.close();
                }
            }
        });
        ui.separator();
        if ui.button("Another folder").clicked() {
            let id = id.to_owned();
            self.pick_folder(ui.ctx(), move |folder| Event::OpenIn(helper, id, folder));
            ui.close();
        }
    }

    fn account_buttons(&mut self, ui: &mut Ui, account: &Account) {
        ui.horizontal(|ui| {
            let room = ui.available_width();
            ui.spacing_mut().item_spacing.x = if room < 285.0 { 4.0 } else { 6.0 };
            if room < 285.0 {
                ui.spacing_mut().button_padding.x = if room < 230.0 { 4.0 } else { 6.0 };
            }
            if button(ui, "Fresh chat", Some(self.colour(&account.id))) {
                let project = self.config.project.clone();
                self.open_account(account, None, &project);
            }
            self.new_in(ui, "Open in", false, &account.id);
            if button(ui, "Hand over", None) {
                self.move_latest(account);
            }
        });
    }

    fn overview(&mut self, ui: &mut Ui) {
        self.title(ui, "Overview", "");
        self.banner(ui);
        let (look, at) = (look(ui), now());
        let accounts = self.config.accounts.clone();
        let across = if ui.available_width() > 770.0 && matches!(accounts.len(), 3 | 5 | 6) { 3 } else { 2 };
        for row in accounts.chunks(across) {
            ui.columns(across, |columns| {
                for (ui, account) in columns.iter_mut().zip(row) {
                    card(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (dot, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                            ui.painter().circle_filled(dot.center(), 5.0, self.colour(&account.id));
                            if ui
                                .add(egui::Label::new(bold(clip(&account.name, 14), 16.0, look.ink)).sense(Sense::click()))
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                self.view = View::Account(account.id.clone());
                                self.details = false;
                            }
                            if let Some((plan, _)) = self.plans.get(&account.id).filter(|p| !p.0.is_empty()) {
                                pill(ui, plan, look.soft, look.raised);
                            }
                        });
                        let state = self.state_of(&account.id);
                        ui.label(plain(state, 13.0, if state == "Needs you" { WARN } else { look.soft }));
                        ui.add_space(4.0);
                        let usage = self.snap.usage.get(&account.id).copied().unwrap_or_default();
                        for (label, window) in [("Week", usage.week), ("5 hours", usage.five)] {
                            usage_line(ui, label, window, self.colour(&account.id), self.config.limit_at, false, at);
                        }
                        self.reading_age(ui, account);
                        self.account_buttons(ui, account);
                    });
                }
            });
        }
        let shown = self.style_of.clone().filter(|id| self.config.accounts.iter().any(|a| a.id == *id));
        self.thinking_card(ui, shown.as_deref(), true);
        let recent: Vec<Chat> = self.open_chats().take(3).cloned().collect();
        if !recent.is_empty() {
            ui.add_space(12.0);
            ui.label(bold("Pick up where you left off", 17.0, look.ink));
            self.chat_list(ui, &recent, true);
        }
        self.activity(ui, None);
    }

    fn style(&self, account: Option<&str>) -> Style {
        self.config.style_for(account.unwrap_or_default())
    }

    /// Effort, model, compaction and Ultracode, shared or for one account.
    fn thinking_card(&mut self, ui: &mut Ui, account: Option<&str>, choose: bool) {
        let look = look(ui);
        card(ui, |ui| {
            if choose {
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if button(ui, if self.choosing { "Done" } else { "Change" }, None) {
                            self.choosing = !self.choosing;
                        }
                        ui.with_layout(Layout::top_down(Align::Min), |ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.label(bold("New chats", 16.0, look.ink));
                            let own = self.config.accounts.iter().filter(|a| self.config.styles.contains_key(&a.id)).count();
                            let but = if own > 0 { format!(". {own} with their own settings") } else { String::new() };
                            let mut words = format!("{}{but}", style_words(&self.style(None)));
                            if let Some(first) = words.get_mut(0..1) {
                                first.make_ascii_uppercase();
                            }
                            ui.add(egui::Label::new(plain(words, 13.0, look.soft)).truncate());
                        });
                    });
                });
                if !self.choosing {
                    return;
                }
                ui.horizontal_wrapped(|ui| {
                    ui.add_sized(vec2(88.0, 32.0), egui::Label::new(bold("For", 14.0, look.ink)));
                    if button(ui, "All accounts", account.is_none().then_some(accent())) {
                        self.style_of = None;
                    }
                    for a in &self.config.accounts {
                        if button(ui, &a.name, (account == Some(a.id.as_str())).then_some(accent())) {
                            self.style_of = Some(a.id.clone());
                        }
                    }
                });
            }
            if let Some(id) = account {
                let mut own = self.config.styles.contains_key(id);
                ui.horizontal(|ui| {
                    if toggle(ui, &mut own, "Own settings for this account") {
                        if own {
                            let copy = self.style(None);
                            self.config.set_style(account, copy);
                        } else {
                            self.config.styles.remove(id);
                        }
                        self.save();
                    }
                    ui.label(bold("Own settings for this account", 14.0, look.ink));
                });
                if !own {
                    let words = format!("Uses the settings for all accounts: {}.", style_words(&self.style(None)));
                    ui.label(plain(words, 12.5, look.soft));
                    return;
                }
            }
            let mut style = self.style(account);
            let mut changed = false;
            for (title, choices, current) in [
                ("Effort", &EFFORTS[..], &mut style.effort),
                ("Model", &MODELS[..], &mut style.model),
                ("Compact at", &COMPACT_WINDOWS[..], &mut style.compact_at),
            ] {
                ui.horizontal_wrapped(|ui| {
                    ui.add_sized(vec2(88.0, 32.0), egui::Label::new(bold(title, 14.0, look.ink)));
                    for (id, name) in choices {
                        let chosen = current == id;
                        if !button(ui, name, chosen.then_some(accent())) || chosen {
                            continue;
                        }
                        *current = (*id).to_owned();
                        changed = true;
                    }
                });
            }
            ui.label(plain("Claude summarizes the chat near this token count. Default uses Claude’s settings.", 12.5, look.soft));
            ui.horizontal(|ui| {
                let mut on = style.ultracode;
                if toggle(ui, &mut on, "Ultracode") {
                    if on {
                        self.ask(
                            "Turn on Ultracode?",
                            "Claude can start many agents at once for each task. It's thorough, but it can use up your limits much faster.".into(),
                            "Turn on",
                            Action::Ultracode(account.map(str::to_owned)),
                        );
                    } else {
                        style.ultracode = false;
                        changed = true;
                    }
                }
                ui.label(bold("Ultracode", 14.0, look.ink));
                ui.label(plain("Many agents at once, at the effort you picked", 12.5, look.soft));
            });
            ui.label(plain(
                "Used by chats you open or continue from here. For one that's already open, close it and press Continue.",
                12.5,
                look.soft,
            ));
            if account.is_none() {
                for a in self.config.accounts.iter().filter(|a| self.config.styles.contains_key(&a.id)) {
                    let words = format!("{} has its own: {}.", a.name, style_words(&self.config.style_for(&a.id)));
                    ui.label(plain(words, 12.5, look.soft));
                }
            }
            if changed {
                self.config.set_style(account, style);
                self.save();
            }
        });
    }

    fn chat_list(&mut self, ui: &mut Ui, chats: &[Chat], show_project: bool) {
        let (look, at) = (look(ui), now());
        card(ui, |ui| {
            for chat in chats {
                ui.horizontal(|ui| {
                    let (dot, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                    ui.painter().circle_filled(dot.center(), 5.0, self.colour(&chat.account));
                    // The buttons go in first, so a long name can't push them off the card.
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if button(ui, "Hand over", None) {
                            self.move_chat(chat);
                        }
                        if button(ui, "Fresh chat", None) {
                            self.open_in(false, &chat.account, &chat.project);
                        }
                        if button(ui, "Continue", Some(accent())) {
                            self.continue_chat(chat);
                        }
                        ui.with_layout(Layout::top_down(Align::Min), |ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.add(egui::Label::new(bold(&chat.title, 14.0, look.ink)).truncate());
                            let place = if show_project { format!(" in {}", folder_name(&chat.project)) } else { String::new() };
                            let moved = if self.snap.moved.contains(&chat.id) { ", handed over" } else { "" };
                            let detail = format!("{}{place}, {}{moved}", self.name(&chat.account), ago(at - chat.at));
                            ui.add(egui::Label::new(plain(detail, 12.5, look.soft)).truncate());
                        });
                    });
                });
            }
        });
    }

    fn projects_page(&mut self, ui: &mut Ui) {
        self.title(ui, "Projects", "");
        let (look, at) = (look(ui), now());
        let saved = self.config.projects.clone();
        let mut others: Vec<String> = vec![];
        for chat in self.chats.iter().flatten() {
            if !saved.iter().chain(&others).any(|p| same_folder(p, &chat.project)) {
                others.push(chat.project.clone());
            }
        }
        if saved.is_empty() {
            card(ui, |ui| {
                ui.label(plain("Press Choose project to save a folder here. Its chats show up by themselves.", 14.0, look.soft))
            });
        }
        for folder in saved {
            let chats = self.chats_in(&folder);
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if button(ui, "See chats", None) {
                            self.view = View::Project(folder.clone());
                        }
                        if let Some(last) = chats.first().filter(|c| !self.snap.moved.contains(&c.id))
                            && button(ui, "Continue last", Some(accent()))
                        {
                            self.continue_chat(last);
                        }
                        ui.with_layout(Layout::top_down(Align::Min), |ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.add(egui::Label::new(bold(folder_name(&folder), 16.0, look.ink)).truncate());
                            let detail = match chats.first() {
                                Some(last) => format!("{}, {}", ago(at - last.at), last.title),
                                None if self.chats.is_none() => "Looking for chats".into(),
                                None => "No saved chats yet".into(),
                            };
                            ui.add(egui::Label::new(plain(detail, 12.5, look.soft)).truncate());
                        });
                    });
                });
            });
        }
        if !others.is_empty() {
            ui.add_space(12.0);
            ui.label(bold(format!("Also found on this {PC}"), 17.0, look.ink));
            card(ui, |ui| {
                for folder in others.iter().take(20) {
                    ui.horizontal(|ui| {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if button(ui, "Save", None) {
                                self.config.save_project(folder);
                                self.save();
                            }
                            if button(ui, "See chats", None) {
                                self.view = View::Project(folder.clone());
                            }
                            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.add(egui::Label::new(bold(folder_name(folder), 14.0, look.ink)).truncate());
                                ui.add(egui::Label::new(plain(folder, 12.5, look.soft)).truncate());
                            });
                        });
                    });
                }
            });
        }
    }

    fn project_page(&mut self, ui: &mut Ui, folder: &str) {
        self.title(ui, folder_name(folder), "Project");
        let look = look(ui);
        let saved = self.config.projects.iter().any(|p| same_folder(p, folder));
        card(ui, |ui| {
            ui.label(plain(folder, 13.0, look.soft));
            ui.horizontal_wrapped(|ui| {
                for account in self.config.accounts.clone() {
                    if button(ui, &format!("New chat on {}", account.name), Some(self.colour(&account.id))) {
                        self.open_in(false, &account.id, folder);
                    }
                }
                if !saved && button(ui, "Save project", None) {
                    self.config.save_project(folder);
                    self.save();
                }
                if saved && button(ui, "Remove from list", None) {
                    self.ask(
                        "Remove this project?",
                        "It only leaves this list. The folder and its chats aren't touched.".into(),
                        "Remove",
                        Action::ForgetProject(folder.to_owned()),
                    );
                }
            });
        });
        ui.add_space(12.0);
        ui.label(bold("Chats", 17.0, look.ink));
        let chats = self.chats_in(folder);
        if chats.is_empty() {
            let words = if self.chats.is_none() { "Looking for chats" } else { "No saved chats in this folder yet." };
            card(ui, |ui| ui.label(plain(words, 14.0, look.soft)));
        } else {
            self.chat_list(ui, &chats[..chats.len().min(50)], false);
        }
    }

    fn account_page(&mut self, ui: &mut Ui, id: &str) {
        let Some(account) = self.config.accounts.iter().find(|a| a.id == id).cloned() else {
            self.view = View::Overview;
            return;
        };
        let plan = self.plans.get(id).map_or(String::new(), |p| p.0.clone());
        if !plan.is_empty() {
            ui.label(plain(plan, 14., look(ui).soft));
        }
        self.banner(ui);
        let (usage, at) = (self.snap.usage.get(id).copied().unwrap_or_default(), now());
        ui.columns(2, |columns| {
            for (ui, (label, window)) in columns.iter_mut().zip([("Week", usage.week), ("5 hours", usage.five)]) {
                card(ui, |ui| usage_line(ui, label, window, self.colour(id), self.config.limit_at, true, at));
            }
        });
        self.reading_age(ui, &account);
        self.account_buttons(ui, &account);
        ui.add_space(6.0);
        self.thinking_card(ui, Some(id), false);
        self.activity(ui, Some(id));
    }

    fn local_card(&mut self, ui: &mut Ui) {
        let look = look(ui);
        card(ui, |ui| {
            ui.label(bold("Connect local models", 16.0, look.ink));
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.address)
                        .hint_text("AI PC address, such as 192.168.1.50")
                        .desired_width(300.0)
                        .margin(Margin::symmetric(10, 7))
                        .font(FontId::proportional(14.0)),
                );
                if button(ui, if self.looking { "Looking" } else { "Connect" }, Some(accent())) && !self.looking {
                    self.looking = true;
                    let (send, ctx, address) = (self.send.clone(), ui.ctx().clone(), self.address.clone());
                    std::thread::spawn(move || {
                        let _ = send.send(Event::Servers(local::find_servers(&address)));
                        ctx.request_repaint();
                    });
                }
            });
            ui.label(plain(
                format!("Finds Ollama, llama.cpp and LM Studio on their usual ports. Add :port for any other. Use localhost for this {PC}."),
                12.5,
                look.soft,
            ));
        });
    }

    /// How to install a helper's tool if it's missing, and who its work is sent to.
    fn tool_card(&mut self, ui: &mut Ui, helper: &Helper) {
        let Some(tool) = helpers::tool(&helper.kind) else { return };
        let (look, here) = (look(ui), self.is_installed(tool.program));
        card(ui, |ui| {
            if !here {
                ui.label(bold(format!("{} isn't installed", tool.name), 16.0, WARN));
                ui.label(plain(
                    format!(
                        "Run this in {}, then restart Shiftover and open it once to sign in.",
                        if cfg!(windows) { "PowerShell" } else { "a terminal" }
                    ),
                    13.0,
                    look.soft,
                ));
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(tool.install).monospace().size(13.0).color(look.ink));
                    if button(ui, "Copy", None) {
                        ui.ctx().copy_text(tool.install.to_owned());
                    }
                });
            }
            ui.label(plain(format!("What it works on is sent to {}.", tool.maker), 13.0, look.soft));
        });
    }

    fn helper_page(&mut self, ui: &mut Ui, id: &str) {
        let Some(mut helper) = self.config.helpers.iter().find(|h| h.id == id).cloned() else {
            self.view = View::Overview;
            return;
        };

        let (look, at) = (look(ui), now());
        if helper.kind == "codex" {
            ui.columns(2, |columns| {
                for (ui, (label, window)) in
                    columns.iter_mut().zip([("Week", self.snap.codex.week), ("5 hours", self.snap.codex.five)])
                {
                    card(ui, |ui| usage_line(ui, label, window, accent(), self.config.limit_at, true, at));
                }
            });
        }
        if helper.kind == "local" {
            let tokens: f64 = self.snap.jobs.iter().filter(|j| text(j, "helper") == id).map(|j| num(j, "tokens")).sum();
            card(ui, |ui| {
                ui.label(plain(format!("Tokens in the last 24 hours, free on your own {PC}"), 13.0, look.soft));
                ui.label(bold(
                    if tokens >= 10_000.0 { format!("{:.0}k", tokens / 1000.0) } else { format!("{tokens:.0}") },
                    34.0,
                    look.ink,
                ));
                ui.label(plain(format!("Connected to {}", helper.url), 13.0, look.soft));
            });
            let models = self.models.get(id).cloned();
            card(ui, |ui| match models {
                None => {
                    ui.label(plain("Checking which models are there", 14.0, look.soft));
                }
                Some(Err(_)) => {
                    ui.label(bold("Offline", 16.0, WARN));
                    ui.label(plain("It reconnects by itself once the AI PC and its AI server are running.", 13.0, look.soft));
                }
                Some(Ok(models)) => {
                    ui.label(bold(format!("{} models", models.len()), 16.0, look.ink));
                    ui.label(plain(
                        "Pick the default. You can also ask Claude for another by name. New models appear here by themselves.",
                        13.0,
                        look.soft,
                    ));
                    let current =
                        if helper.model.is_empty() { models.first().cloned().unwrap_or_default() } else { helper.model.clone() };
                    ui.horizontal_wrapped(|ui| {
                        for model in &models {
                            if button(ui, &clip(model, 60), (*model == current).then_some(accent())) {
                                if let Some(saved) = self.config.helpers.iter_mut().find(|h| h.id == id) {
                                    saved.model = model.clone();
                                }
                                self.save();
                            }
                        }
                    });
                }
            });
        }
        card(ui, |ui| {
            ui.horizontal(|ui| {
                if helper.kind == "custom" {
                    ui.label(plain(format!("Runs: {}", helper.command.join(" ")), 13.0, look.soft));
                } else {
                    if helper.kind == "local" {
                        if button(ui, "Refresh", Some(accent())) {
                            self.models_at = 0.0;
                        }
                    } else if button(ui, "Open", Some(accent())) {
                        let project = self.config.project.clone();
                        self.open_helper(&helper, &project);
                    }
                    ui.add_space(8.0);
                    if toggle(ui, &mut helper.edit, "Can edit files") {
                        if let Some(saved) = self.config.helpers.iter_mut().find(|h| h.id == id) {
                            saved.edit = helper.edit;
                        }
                        self.save();
                    }
                    ui.label(plain("Can edit files", 13.0, look.ink));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if button(ui, "Remove", None) {
                        self.ask(
                            "Remove this helper?",
                            format!("{} won't be uninstalled, only removed from this app.", helper.name),
                            "Remove",
                            Action::RemoveHelper(helper.id.clone()),
                        );
                    }
                });
            })
        });
        self.tool_card(ui, &helper);
        self.activity(ui, Some(id));
    }

    fn activity(&mut self, ui: &mut Ui, only: Option<&str>) {
        let (look, at) = (look(ui), now());
        ui.add_space(12.0);
        let unused = if only.is_none() { self.unused() } else { vec![] };
        ui.horizontal(|ui| {
            ui.label(bold("What's happening", 17.0, look.ink));
            if !unused.is_empty() {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if button(ui, &format!("Close unused ({})", unused.len()), None) {
                        self.ask(
                            "Close unused windows?",
                            "Closes windows whose chats have ended or are idle with nothing running. The chat you used last stays open, and every chat stays saved under Projects.".into(),
                            "Close",
                            Action::CloseWindows(unused),
                        );
                    }
                });
            }
        });
        if !self.note.is_empty() || self.busy {
            ui.horizontal(|ui| {
                if self.busy {
                    ui.add(egui::Spinner::new().size(16.0).color(accent()));
                }
                ui.label(plain(if self.busy { "Writing the handover sheet" } else { &self.note }, 13.0, look.soft));
            });
        }
        for closing in &self.closing {
            let jobs = waiting_for(closing, &self.snap.sessions);
            if !jobs.is_empty() {
                let words = format!(
                    "Old {} window is still open because this is running: {}. If it's stuck, close that window yourself.",
                    self.name(text(&closing.chat, "account")),
                    clip(&jobs.join(", "), 120)
                );
                ui.label(plain(words, 13.0, WARN));
            }
        }
        let jobs: Vec<Value> = self
            .snap
            .jobs
            .iter()
            .filter(|j| only.is_none_or(|o| text(j, "helper") == o || text(j, "account") == o))
            .filter(|j| text(j, "status") == "running" || at - num(j, "beat").max(num(j, "ended")) < 3600.0)
            .take(20)
            .cloned()
            .collect();
        let sessions: Vec<Value> = self
            .snap
            .sessions
            .iter()
            .filter(|s| only.is_none_or(|o| text(s, "account") == o) && worth_showing(s, at))
            .take(12)
            .cloned()
            .collect();
        if jobs.is_empty() && sessions.is_empty() {
            card(ui, |ui| {
                ui.label(plain(
                    "Nothing yet. Chats you open from this app show up here with their live task list.",
                    14.0,
                    look.soft,
                ))
            });
        }
        for session in sessions {
            let colour = self.colour(text(&session, "account"));
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    let (dot, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                    ui.painter().circle_filled(dot.center(), 5.0, colour);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        let doing = if text(&session, "doing").is_empty() { "Ready" } else { text(&session, "doing") };
                        ui.label(bold(clip(doing, 70), 15.0, look.ink));
                        let folder = text(&session, "project").rsplit(['/', '\\']).next().unwrap_or("");
                        let mut detail =
                            format!("{} in {folder}, {}", self.name(text(&session, "account")), ago(at - num(&session, "seen")));
                        if num(&session, "context") > 0.0 {
                            detail += &format!(", chat {:.0}% full", num(&session, "context"));
                        }
                        ui.label(plain(detail, 12.5, look.soft));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (words, ink) = match text(&session, "state") {
                            "working" => ("Working", colour),
                            "waiting" => ("Needs you", WARN),
                            "closed" => ("Closed", look.soft),
                            _ => ("Idle", look.soft),
                        };
                        if words == "Idle" && button(ui, "Close", None) {
                            let jobs: Vec<_> = list(&session, "background").iter().filter_map(Value::as_str).collect();
                            if jobs.is_empty() {
                                self.close_chat(&session);
                            } else {
                                let body =
                                    format!("This is still running in its window and will stop: {}", clip(&jobs.join(", "), 200));
                                self.ask("Close this chat?", body, "Close", Action::CloseChat(session.clone()));
                            }
                        }
                        pill(ui, words, ink, look.card.lerp_to_gamma(ink, 0.16));
                    });
                });
                let tasks = tasks_of(&session);
                if !tasks.is_empty() {
                    ui.add_space(4.0);
                    let rank = |s: &str| match s {
                        "in_progress" => 0,
                        "pending" => 1,
                        _ => 2,
                    };
                    let mut ordered = tasks;
                    ordered.sort_by_key(|(_, status)| rank(status));
                    for (name, status) in ordered.iter().take(15) {
                        ui.horizontal(|ui| {
                            ui.add_space(18.0);
                            task_mark(ui, status, colour);
                            let done = status == "completed";
                            ui.label(plain(clip(name, 90), 14.0, if done { look.soft } else { look.ink }));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(plain(
                                    match rank(status) {
                                        0 => "Doing",
                                        1 => "Up next",
                                        _ => "Done",
                                    },
                                    12.5,
                                    look.soft,
                                ));
                            });
                        });
                    }
                }
            });
        }
        if !jobs.is_empty() {
            card(ui, |ui| {
                for job in &jobs {
                    ui.horizontal(|ui| {
                        task_mark(ui, text(job, "status"), accent());
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.label(plain(clip(text(job, "title"), 80), 14.0, look.ink));
                            let end = job["ended"].as_f64().unwrap_or(at);
                            let took = if end - num(job, "started") < 60.0 {
                                format!("{:.0}s", end - num(job, "started"))
                            } else {
                                span(end - num(job, "started"))
                            };
                            let model =
                                if text(job, "model").is_empty() { String::new() } else { format!(" ({})", text(job, "model")) };
                            let step = if text(job, "status") == "running" && !text(job, "doing").is_empty() {
                                format!(", {}", text(job, "doing"))
                            } else {
                                String::new()
                            };
                            ui.label(plain(
                                format!(
                                    "{}{model}, asked by {}, {took}{step}",
                                    self.name(text(job, "helper")),
                                    self.name(text(job, "account"))
                                ),
                                12.5,
                                look.soft,
                            ));
                        });
                    });
                }
            });
        }
    }

    fn settings(&mut self, ui: &mut Ui) {
        self.title(ui, "Settings", "");
        let look = look(ui);
        card(ui, |ui| {
            ui.label(bold("Claude accounts", 16.0, look.ink));
            let (mut changed, mut remove) = (false, None);
            for i in 0..self.config.accounts.len() {
                ui.horizontal(|ui| {
                    let colour = PEOPLE[i % PEOPLE.len()];
                    let (dot, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                    ui.painter().circle_filled(dot.center(), 5.0, colour);
                    let account = &mut self.config.accounts[i];
                    changed |= ui
                        .add(
                            egui::TextEdit::singleline(&mut account.name)
                                .char_limit(30)
                                .desired_width(190.0)
                                .margin(Margin::symmetric(10, 7))
                                .font(FontId::proportional(14.0)),
                        )
                        .changed();
                    let (plan, email) = self.plans.get(&account.id).cloned().unwrap_or(("Checking".into(), String::new()));
                    pill(ui, if plan.is_empty() { "Unknown plan" } else { &plan }, look.soft, look.raised);
                    ui.label(plain(email, 12.5, look.soft));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if button(ui, "Remove", None) {
                            remove = Some(account.clone());
                        }
                    });
                });
            }
            if changed {
                self.save();
            }
            if let Some(account) = remove {
                if self.config.accounts.len() == 1 {
                    self.fail("Keep at least one account.");
                } else {
                    self.ask(
                        "Remove this account?",
                        format!("{} is only removed from this app. Its login and saved chats stay on this {PC}.", account.name),
                        "Remove",
                        Action::RemoveAccount(account.id),
                    );
                }
            }
            ui.horizontal(|ui| {
                ui.add_space(18.0);
                ui.add(
                    egui::TextEdit::singleline(&mut self.new_account)
                        .hint_text("Name a new account")
                        .char_limit(30)
                        .desired_width(190.0)
                        .margin(Margin::symmetric(10, 7))
                        .font(FontId::proportional(14.0)),
                );
                if button(ui, "Add account", Some(accent())) {
                    if self.config.accounts.len() >= MAX_ACCOUNTS {
                        self.fail("There's room for six accounts.");
                    } else if self.new_account.trim().is_empty() {
                        self.fail("Type a name for the account first.");
                    } else {
                        self.config.add_account(&std::mem::take(&mut self.new_account));
                        self.plans_at = 0.0;
                        self.save();
                    }
                }
            });
        });
        card(ui, |ui| {
            ui.label(bold("Handover", 16.0, look.ink));
            ui.label(bold("Session instructions", 14.0, look.ink));
            ui.label(plain("Included in new chats, resumed chats and every handover. Saved automatically.", 12.5, look.soft));
            if ui
                .add(
                    egui::TextEdit::multiline(&mut self.session_instructions)
                        .desired_width(f32::INFINITY)
                        .desired_rows(3)
                        .font(FontId::proportional(14.0))
                        .hint_text("Add instructions for Claude…"),
                )
                .changed()
                && let Err(error) = save_instructions(&self.session_instructions)
            {
                self.fail(error);
            }
            ui.add_space(6.0);
            let mut changed = false;
            ui.horizontal(|ui| {
                ui.label(plain("Offer to switch account at", 14.0, look.ink));
                changed |= ui
                    .add(egui::DragValue::new(&mut self.config.limit_at).range(10.0..=100.0).suffix("%").max_decimals(0))
                    .changed();
            });
            ui.horizontal(|ui| {
                changed |= toggle(ui, &mut self.config.auto_fresh, "Automatic handover on the same account");
                ui.label(plain("Automatic handover on the same account, once a chat is", 14.0, look.ink));
                changed |= ui
                    .add(egui::DragValue::new(&mut self.config.context_at).range(10.0..=100.0).suffix("%").max_decimals(0))
                    .changed();
                ui.label(plain("full", 14.0, look.ink));
            });
            ui.label(plain(
                "It waits until the chat finishes its turn, then starts a new one from a handover sheet.",
                12.5,
                look.soft,
            ));
            ui.horizontal(|ui| {
                changed |= toggle(ui, &mut self.config.close_old, "Close the old window after a handover");
                ui.label(plain("Close the old window after a handover", 14.0, look.ink));
            });
            ui.label(plain(
                "Waits for the new chat to start and for background jobs to finish. The old chat stays under Projects.",
                12.5,
                look.soft,
            ));
            if self.config.close_old {
                ui.horizontal(|ui| {
                    ui.add_space(24.0);
                    changed |= toggle(ui, &mut self.config.close_busy, "Even if background jobs are still running");
                    ui.label(plain("Even if background jobs are still running. This stops them.", 14.0, look.ink));
                });
            }
            ui.horizontal(|ui| {
                changed |= toggle(ui, &mut self.config.close_idle, "Close Claude tabs not used for a while");
                ui.label(plain("Close Claude tabs not used for", 14.0, look.ink));
                let hours = egui::DragValue::new(&mut self.config.idle_hours).range(0.5..=48.0).speed(0.1);
                changed |= ui.add(hours.suffix(" hours").max_decimals(1)).changed();
            });
            ui.label(plain(
                "Only idle chats with nothing running, and never the tab on screen. The chats stay under Projects.",
                12.5,
                look.soft,
            ));
            if changed {
                self.save();
            }
        });
        card(ui, |ui| {
            ui.label(bold("Alerts", 16.0, look.ink));
            let mut changed = false;
            ui.horizontal(|ui| {
                changed |= toggle(ui, &mut self.config.alerts, "Alert me when an account is nearly full");
                ui.label(plain(
                    if cfg!(windows) {
                        "Windows notification and sound when an account reaches"
                    } else if cfg!(target_os = "macos") {
                        "Mac notification and sound when an account reaches"
                    } else {
                        "Notification and sound when an account reaches"
                    },
                    14.0,
                    look.ink,
                ));
                changed |= ui
                    .add(egui::DragValue::new(&mut self.config.alert_at).range(10.0..=99.0).suffix("%").max_decimals(0))
                    .changed();
                if button(ui, "Test", None) {
                    notify::show(
                        "Shiftover alerts are working",
                        "You'll see one like this when an account is nearly full.",
                        ui.ctx(),
                    );
                }
            });
            ui.label(plain("Shiftover needs to be running. You get one more when the limit is used up.", 12.5, look.soft));
            if changed {
                self.save();
            }
        });
        self.local_card(ui);
        card(ui, |ui| {
            ui.label(bold("Add another helper AI", 16.0, look.ink));
            let missing = |t: &&helpers::Tool| !self.config.helpers.iter().any(|h| h.kind == t.kind);
            let missing: Vec<_> = helpers::TOOLS.iter().filter(missing).collect();
            if !missing.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    for tool in missing {
                        if button(ui, tool.name, None) {
                            let id = self.config.add_helper(tool.name, tool.kind).id.clone();
                            self.save();
                            self.view = View::Helper(id);
                            self.details = true;
                        }
                    }
                });
                ui.add_space(4.0);
                ui.label(plain("Or any other command-line program:", 13.0, look.soft));
            }
            ui.horizontal(|ui| {
                let edit = |value, hint: &str, width| egui::TextEdit::singleline(value).hint_text(hint.to_owned()).desired_width(width).margin(Margin::symmetric(10, 7)).font(FontId::proportional(14.0));
                ui.add(edit(&mut self.new_helper.0, "Name", 130.0));
                ui.add(edit(&mut self.new_helper.1, "Command, such as: ollama run llama3", 290.0));
                if button(ui, "Add", None) {
                    let command = split_command(&self.new_helper.1);
                    if self.new_helper.0.trim().is_empty() || command.is_empty() { self.fail("Type a name and a command first."); }
                    else {
                        let body = format!("Claude will be able to run this program with your permissions:\n\n{}\n\nIts file access is up to that program.", self.new_helper.1);
                        self.ask("Add this helper?", body, "Add", Action::AddHelper(self.new_helper.0.clone(), command));
                    }
                }
            });
            ui.label(plain("The command gets the task as typed input and should print its answer.", 12.5, look.soft));
        });
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(bold("Appearance", 16.0, look.ink));
                let mut theme = ui.ctx().options(|o| o.theme_preference);
                let before = theme;
                for (value, name) in [
                    (
                        egui::ThemePreference::System,
                        if cfg!(windows) {
                            "Match Windows"
                        } else if cfg!(target_os = "macos") {
                            "Match macOS"
                        } else {
                            "Match system"
                        },
                    ),
                    (egui::ThemePreference::Light, "Light"),
                    (egui::ThemePreference::Dark, "Dark"),
                ] {
                    if button(ui, name, (theme == value).then_some(accent())) {
                        theme = value;
                    }
                }
                if theme != before {
                    ui.ctx().set_theme(theme);
                }
            });
            ui.horizontal_wrapped(|ui| {
                for t in &themes::THEMES {
                    let chosen = t.id == theme().id;
                    let l = if ui.visuals().dark_mode { t.dark } else { t.light };
                    let words = bold(t.name, 13.0, l.ink);
                    let line = if chosen { Stroke::new(2.0, t.accent) } else { Stroke::new(1.0, look.line) };
                    let swatch = egui::Button::new((RichText::new("●").size(15.0).color(t.accent), words));
                    let swatch = swatch.fill(l.card).stroke(line).corner_radius(10).min_size(vec2(0.0, 34.0));
                    if ui.add(swatch).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() && !chosen {
                        self.config.theme = t.id.to_owned();
                        use_theme(ui.ctx(), t.id);
                        self.save();
                    }
                }
            });
        });
        self.updates_card(ui);
    }

    fn updates_card(&mut self, ui: &mut Ui) {
        let look = look(ui);
        card(ui, |ui| {
            ui.label(bold("Updates", 16.0, look.ink));
            ui.horizontal(|ui| {
                if toggle(ui, &mut self.config.updates, "Look for new versions") {
                    self.save();
                }
                ui.label(plain("Look for new versions", 14.0, look.ink));
            });
            ui.label(plain(
                "Asks GitHub every 6 hours while the app is open. Nothing about you or your chats is sent.",
                12.5,
                look.soft,
            ));
            ui.horizontal(|ui| {
                let yes = match &self.step {
                    Step::None => "Check now",
                    Step::Found(_) => "Update now",
                    Step::Installing => "",
                    Step::Ready(_) => "Restart now",
                };
                if !yes.is_empty() && !self.looking_for_update && button(ui, yes, None) {
                    match self.step {
                        Step::None => self.look_for_update(&ui.ctx().clone()),
                        Step::Ready(_) if self.open_tabs() > 0 => (self.update_shown, self.update_open) = (true, true),
                        _ => self.update_or_restart(),
                    }
                }
                let words = match &self.step {
                    _ if self.looking_for_update => "Checking".into(),
                    Step::None => format!("You have {}. {}", update::VERSION, self.update_note),
                    Step::Found(r) => format!("You have {}. {} is out.", update::VERSION, r.version),
                    Step::Installing => "Updating. You can keep working.".into(),
                    Step::Ready(version) => format!("{version} is ready. It starts the next time you open Shiftover."),
                };
                ui.label(plain(words, 12.5, look.soft));
            });
        });
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &self.dialog else {
            self.update_message(ctx);
            return self.gallery.large_view(ctx);
        };
        let (mut close, mut chosen) = (false, None);
        let modal = egui::Modal::new(egui::Id::unique("dialog")).show(ctx, |ui| {
            let look = look(ui);
            ui.set_width(380.0);
            ui.add_space(4.0);
            ui.label(bold(&dialog.title, 18.0, look.ink));
            ui.label(plain(&dialog.body, 14.0, look.soft));
            ui.add_space(8.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some((yes, action)) = &dialog.confirm {
                    if button(ui, yes, Some(accent())) {
                        chosen = Some(action.clone());
                    }
                    close |= button(ui, "Cancel", None);
                } else {
                    close |= button(ui, "OK", Some(accent()));
                }
            });
        });
        if close || chosen.is_some() || modal.should_close() {
            self.dialog = None;
        }
        if let Some(action) = chosen {
            self.run(action);
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting && self.windows.values().any(|t| t.exited.is_none()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.ask(
                "Quit Shiftover?",
                "Closing the app stops all open in-app terminals and their running tasks. The terminals and their chats open again next time.".into(),
                "Quit",
                Action::Quit,
            );
        }
        #[cfg(target_os = "linux")]
        if ctx.input(|i| i.events.contains(&egui::Event::WindowFocused(true))) {
            match_desktop(ctx);
        }
        self.update(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let look = look(ui);
        egui::Panel::left("sidebar")
            .exact_size(232.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::new().fill(look.side).inner_margin(Margin::same(12)))
            .show(ui, |ui| self.sidebar(ui));
        egui::CentralPanel::default()
            .frame(Frame::new().fill(look.page).inner_margin(Margin { left: 24, right: 12, top: 20, bottom: 0 }))
            .show(ui, |ui| {
                match self.view.clone() {
                    View::Account(id) => {
                        self.workspace(ui, &id, false);
                        return;
                    }
                    View::Helper(id) => {
                        self.workspace(ui, &id, true);
                        return;
                    }
                    View::Dash => {
                        self.dash(ui);
                        return;
                    }
                    _ => {}
                }
                ScrollArea::vertical().id_salt(("page", &self.view)).auto_shrink([false, false]).show(ui, |ui| {
                    Frame::new().inner_margin(Margin { left: 0, right: 12, top: 0, bottom: 20 }).show(ui, |ui| {
                        match self.view.clone() {
                            View::Overview => self.overview(ui),
                            View::Projects => self.projects_page(ui),
                            View::Project(folder) => self.project_page(ui, &folder),
                            View::Account(_) | View::Helper(_) | View::Dash => unreachable!(),
                            View::Settings => self.settings(ui),
                        }
                    });
                });
            });
        let ctx = ui.ctx().clone();
        self.dialogs(&ctx);
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        if let Err(error) = self.remember_tabs() {
            log_error(&format!("remember tabs: {error}"));
        }
        self.windows.clear();
        terminal::finish();
        if self.restart
            && let Err(error) = my_exe().and_then(|exe| quiet(exe).spawn().map_err(|e| e.to_string()))
        {
            log_error(&format!("restart: {error}"));
        }
    }
}

/// Linux doesn't tell the window whether the desktop is light or dark, so ask when it opens and when it's used again.
#[cfg(target_os = "linux")]
fn match_desktop(ctx: &egui::Context) {
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        if let Some(light) = linux::light_desktop() {
            let theme = if light { egui::Theme::Light } else { egui::Theme::Dark };
            if ctx.options_mut(|o| std::mem::replace(&mut o.fallback_theme, theme)) != theme {
                ctx.request_repaint();
            }
        }
    });
}

fn main() -> eframe::Result {
    let _ = my_exe(); // remember it before an update can change it
    if std::env::args_os().nth(1).is_some() {
        tool::run();
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    mac::use_shell_path();
    #[cfg(target_os = "linux")]
    linux::find_programs_like_a_terminal();
    start_clean();
    if let Ok(exe) = my_exe() {
        update::clean(&exe);
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Shiftover")
            .with_icon(eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).unwrap_or_default())
            .with_inner_size([1060.0, 820.0])
            .with_min_inner_size([860.0, 560.0]),
        ..Default::default()
    };
    let result = eframe::run_native(
        "Shiftover",
        options,
        Box::new(|cc| {
            #[cfg(target_os = "macos")]
            {
                mac::quit_asks_first();
                mac::stay_awake_in_background();
            }
            let mut app = App::new(&cc.egui_ctx);
            app.bring_back_tabs();
            #[cfg(target_os = "linux")]
            match_desktop(&cc.egui_ctx);

            // Used by the screenshot test only.
            match std::env::var("SHIFTOVER_VIEW").as_deref() {
                Ok("dash") => app.view = View::Dash,
                Ok("projects") => app.view = View::Projects,
                Ok("project") => app.view = View::Project(app.config.project.clone()),
                Ok("settings") => app.view = View::Settings,
                Ok(id) if app.config.helpers.iter().any(|h| h.id == id) => app.view = View::Helper(id.into()),
                Ok(id) => app.view = View::Account(id.into()),
                Err(_) => {}
            }
            if let Ok(theme) = std::env::var("SHIFTOVER_THEME") {
                cc.egui_ctx.set_theme(if theme == "light" { egui::Theme::Light } else { egui::Theme::Dark });
            }
            Ok(Box::new(app))
        }),
    );
    if let Err(error) = &result {
        log_error(&format!("window: {error}"));
    }
    result
}
