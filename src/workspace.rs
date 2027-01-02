//! Account and helper workspaces. The terminal stays alive when another page is selected.
use super::*;

fn folder(path: &str) -> &str {
    path.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or(path)
}

impl App {
    pub(super) fn launch(
        &mut self,
        args: &[String],
        project: &str,
        owner: &str,
        account: Option<&Account>,
        env: Option<(&str, &str)>,
    ) -> Res<String> {
        let (id, mut term) = terminal::Terminal::spawn(self.ctx.clone(), owner, args, project, account, env)?;
        self.view = if account.is_some() { View::Account(owner.into()) } else { View::Helper(owner.into()) };
        self.details = false;
        self.selected.insert((account.is_none(), owner.into()), id.clone());
        term.number = self
            .windows
            .values()
            .filter(|t| t.owner == owner && t.helper == account.is_none())
            .map(|t| t.number)
            .max()
            .unwrap_or(0)
            + 1;
        self.reveal_tab = Some(id.clone());
        self.windows.insert(id.clone(), term);
        Ok(id)
    }

    pub(super) fn workspace(&mut self, ui: &mut Ui, id: &str, helper: bool) {
        let l = look(ui);
        let account = self.config.accounts.iter().find(|a| !helper && a.id == id).cloned();
        let bot = self.config.helpers.iter().find(|h| helper && h.id == id).cloned();
        let Some(name) = account.as_ref().map(|a| &a.name).or_else(|| bot.as_ref().map(|h| &h.name)) else {
            self.view = View::Overview;
            return;
        };
        let accent = if helper { super::accent() } else { self.colour(id) };
        let key = (helper, id.to_owned());
        let mut tabs: Vec<_> = self
            .windows
            .iter()
            .filter(|(_, t)| t.owner == id && t.helper == helper)
            .map(|(k, t)| (k.clone(), clip(folder(&t.project), 21), t.exited.is_none()))
            .collect();
        tabs.sort_by_key(|t| self.windows[&t.0].number);
        if !tabs.iter().any(|t| self.selected.get(&key) == Some(&t.0)) {
            if let Some(last) = tabs.last() {
                self.selected.insert(key.clone(), last.0.clone());
            } else {
                self.selected.remove(&key);
            }
        }
        let mut active = self.selected.get(&key).cloned();
        let chat_in = |sessions: &[Value], window: Option<&String>| {
            let here = |s: &&Value| !helper && text(s, "account") == id && text(s, "state") != "closed";
            match window {
                Some(window) => chat_in_window(sessions, window).filter(here).cloned(),
                None => sessions.iter().find(here).cloned(),
            }
        };
        // Newest first, and without the ones in tabs that aren't showing.
        let pictures: Vec<PathBuf> = match active.as_ref().and_then(|k| self.windows.get_mut(k)) {
            Some(term) if helper => term.pictures(ui.ctx()),
            Some(_) => chat_in_window(&self.snap.sessions, active.as_deref().unwrap_or_default())
                .map(|s| list(s, "pictures").iter().filter_map(Value::as_str).map(PathBuf::from).collect())
                .unwrap_or_default(),
            None => vec![],
        };
        let pictures: Vec<_> = pictures.into_iter().rev().collect();
        let wide = ui.available_width() > 748.;
        ui.horizontal(|ui| {
            ui.label(bold(clip(name, 22), 22., l.ink));
            if !tabs.is_empty() {
                pill(ui, &format!("{} live", tabs.iter().filter(|t| t.2).count()), accent, l.raised);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, if self.details { "Terminal" } else { "Details" }, None) {
                    self.details = !self.details;
                }
                self.new_in(ui, "+ New in", helper, id);
                if button(ui, "+ New", Some(accent)) {
                    self.open_here(account.as_ref(), bot.as_ref());
                }
                if self.config.project.is_empty() {
                    self.project_button(ui);
                }
                if !wide && !self.details && !pictures.is_empty() && button(ui, &format!("Pictures ({})", pictures.len()), None) {
                    self.gallery.open = Some((pictures.clone(), 0));
                }
            });
        });
        if let Some(bot) = &bot {
            let current = active.as_ref().and_then(|tab| self.resumed.iter().find(|(_, t)| *t == tab).map(|(s, _)| s));
            let label = self
                .snap
                .jobs
                .iter()
                .find(|j| text(j, "helper") == id && current.is_none_or(|s| text(j, "session") == s))
                .map(|job| format!("{}: {}", if current.is_some() { "Chat" } else { "Latest job" }, watch::model(job)))
                .unwrap_or_else(|| {
                    if bot.kind == "codex" && current.is_none() {
                        format!("Default: {}", watch::model(&self.snap.defaults))
                    } else {
                        bot.model.clone()
                    }
                });
            if !label.is_empty() {
                ui.label(plain(label, 13., l.soft));
            }
        }
        ui.add_space(5.);
        if self.details {
            ScrollArea::vertical()
                .id_salt(("details", id))
                .show(ui, |ui| if helper { self.helper_page(ui, id) } else { self.account_page(ui, id) });
            return;
        }
        if !helper {
            self.banner(ui);
        }
        if !tabs.is_empty() {
            ScrollArea::horizontal().id_salt(("tabs", helper, id)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (window, label, running) in &tabs {
                        let chosen = active.as_ref() == Some(window);
                        let ink = if chosen { rgb(0x0E1116) } else { l.ink };
                        let caption =
                            format!("{}  {}{}", self.windows[window].number, label, if *running { "" } else { " · Ended" });
                        let tab = Frame::new()
                            .fill(if chosen { accent } else { l.raised })
                            .corner_radius(10)
                            .inner_margin(Margin::symmetric(5, 1))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 2.;
                                    let select = ui
                                        .add(egui::Button::new(bold(&caption, 13., ink)).frame(false).min_size(vec2(0., 30.)))
                                        .on_hover_text(&self.windows[window].project)
                                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                                    if select.clicked() {
                                        self.selected.insert(key.clone(), window.clone());
                                        active = Some(window.clone());
                                    }
                                    if ui
                                        .add(egui::Button::new(bold("×", 17., ink)).frame(false).min_size(vec2(23., 28.)))
                                        .on_hover_text(format!("Close {caption}"))
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .clicked()
                                    {
                                        if *running {
                                            self.ask(
                                                "Close this terminal?",
                                                format!("This will stop {caption} and any work running in that tab."),
                                                "Close",
                                                Action::CloseTerminal(window.clone()),
                                            );
                                        } else {
                                            self.close_window(window);
                                        }
                                    }
                                });
                            });
                        if chosen && self.reveal_tab.as_ref() == Some(window) {
                            tab.response.scroll_to_me(Some(Align::Center));
                            self.reveal_tab = None;
                        }
                    }
                });
            });
            ui.add_space(3.);
        }
        let session = chat_in(&self.snap.sessions, active.as_ref());
        if let (Some(window), Some(chat)) = (&active, session.as_ref().filter(|s| num(s, "handed_over") > 0.)) {
            self.moved_line(ui, window, chat);
        }
        let jobs: Vec<_> = self.snap.jobs.iter().filter(|j| helper && text(j, "helper") == id).take(8).cloned().collect();
        let height = ui.available_height().max(210.);
        let width = ui.available_width() - if wide { 220. } else { 0. };
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(vec2(width, height), Layout::top_down(Align::Min), |ui| {
                ui.set_width(width);
                if let Some(ref window) = active
                    && let Some(term) = self.windows.get_mut(window)
                {
                    ui.push_id(window, |ui| {
                        ui.set_height(height);
                        term.show(ui, accent, self.dialog.is_none() && self.gallery.open.is_none());
                    });
                } else {
                    ScrollArea::vertical().id_salt(("start", id)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        if let Some(s) = &session {
                            card(ui, |ui| {
                                ui.label(bold("External session", 16., l.ink));
                                ui.label(plain(text(s, "doing"), 14., accent));
                                if let Some(prompt) = list(s, "prompts").last().and_then(Value::as_str) {
                                    ui.label(plain(prompt, 14., l.soft));
                                }
                                ui.label(plain(text(s, "last_reply"), 14., l.ink));
                                ui.label(plain("Reply in the original window, or close it before continuing here.", 13., l.soft));
                            });
                        }
                        ui.add_space(14.);
                        card(ui, |ui| {
                            ui.add_space(8.);
                            ui.label(bold(format!("Open a terminal with {}", name), 20., l.ink));
                            ui.label(plain(
                                if bot.as_ref().is_some_and(|h| matches!(h.kind.as_str(), "local" | "custom")) {
                                    "Send one task at a time. Each task runs independently in the chosen project."
                                } else {
                                    "Work here without opening another window. Switch tabs to follow several sessions."
                                },
                                14.,
                                l.soft,
                            ));
                            ui.add_space(8.);
                            ui.horizontal_wrapped(|ui| {
                                if button(ui, "Open terminal", Some(accent)) {
                                    self.open_here(account.as_ref(), bot.as_ref());
                                }
                                self.new_in(ui, "Open in", helper, id);
                                ui.label(plain(clip(&self.config.project, 64), 13., l.soft));
                            });
                            ui.add_space(8.);
                        });
                        let recent: Vec<_> = self.open_chats().filter(|c| !helper && c.account == id).take(6).cloned().collect();
                        if !recent.is_empty() {
                            ui.add_space(10.);
                            ui.label(bold("Recent chats", 16., l.ink));
                            for c in recent {
                                ui.horizontal(|ui| {
                                    if button(ui, "Continue", None) {
                                        self.continue_chat(&c);
                                    }
                                    ui.vertical(|ui| {
                                        ui.label(bold(clip(&c.title, 62), 14., l.ink));
                                        ui.label(plain(clip(folder(&c.project), 48), 12., l.soft));
                                    });
                                });
                            }
                        }
                        if let Some(h) = &bot {
                            ui.add_space(6.);
                            self.tool_card(ui, h);
                            self.activity(ui, Some(id));
                        }
                    });
                }
            });
            if wide {
                ui.separator();
                ui.vertical(|ui| {
                    ui.set_width(190.);
                    ScrollArea::vertical().id_salt(("status", id)).show(ui, |ui| {
                        let project = active
                            .as_ref()
                            .and_then(|k| self.windows.get(k))
                            .map_or(self.config.project.as_str(), |t| t.project.as_str());
                        ui.label(bold("Environment", 14., l.ink));
                        ui.label(plain(clip(folder(project), 25), 13., l.soft)).on_hover_text(project);
                        ui.add_space(10.);
                        let usage = if !helper {
                            self.snap.usage.get(id).cloned()
                        } else if bot.as_ref().is_some_and(|h| h.kind == "codex") {
                            Some(self.snap.codex.clone())
                        } else {
                            None
                        };
                        if let Some(u) = usage {
                            for (title, reading) in [("Week", u.week), ("5 hours", u.five)] {
                                usage_line(ui, title, reading, accent, self.config.limit_at, false, now());
                            }
                        }
                        if let Some(a) = &account {
                            ui.horizontal_wrapped(|ui| {
                                if button(ui, "Hand over", None) {
                                    self.move_selected(session.as_ref());
                                }
                                if button(ui, "Fresh chat", None) {
                                    let tab = active.as_ref().and_then(|k| self.windows.get(k));
                                    let project = tab.map_or(&self.config.project, |t| &t.project).clone();
                                    self.open_account(a, None, &project);
                                }
                            });
                        }
                        ui.add_space(12.);
                        ui.label(bold("Activity", 14., l.ink));
                        if let Some(s) = &session {
                            ui.label(plain(text(s, "doing"), 13., l.soft));
                            if self.handover_waiting(s) {
                                ui.label(plain(HANDOVER_WAIT, 13., l.soft));
                            }
                            for (name, status) in tasks_of(s) {
                                ui.horizontal_top(|ui| {
                                    task_mark(ui, &status, accent);
                                    ui.label(plain(name, 13., l.ink));
                                });
                            }
                        } else if jobs.is_empty() {
                            ui.label(plain(
                                if active.as_ref().and_then(|id| self.windows.get(id)).is_some_and(|t| t.exited.is_none()) {
                                    "Terminal connected"
                                } else {
                                    "No active tasks"
                                },
                                13.,
                                l.soft,
                            ));
                        }
                        for j in &jobs {
                            ui.add(egui::Label::new(plain(text(j, "title"), 13., l.ink)).truncate())
                                .on_hover_text(text(j, "title"));
                            ui.label(plain(format!("{} - {}", text(j, "status"), watch::model(j)), 12., l.soft));
                            ui.horizontal_wrapped(|ui| self.job_buttons(ui, j));
                        }
                        if !pictures.is_empty() {
                            ui.add_space(12.);
                            ui.label(bold("Pictures", 14., l.ink));
                            self.gallery.previews(ui, &pictures);
                        }
                    });
                });
            }
        });
    }

    /// Opens a terminal in the default project.
    fn open_here(&mut self, account: Option<&Account>, bot: Option<&Helper>) {
        let project = self.config.project.clone();
        if let Some(a) = account {
            self.open_account(a, None, &project);
        }
        if let Some(h) = bot {
            self.open_helper(h, &project);
        }
    }

    /// A button that asks which project just this terminal should open in.
    pub(super) fn new_in(&self, ui: &mut Ui, words: &str, helper: bool, id: &str) {
        let l = look(ui);
        let shape = egui::Button::new(bold(words, 13., l.ink)).fill(l.raised).corner_radius(10).min_size(vec2(0., 32.));
        let (shown, _) = egui::containers::menu::MenuButton::from_button(shape).ui(ui, |ui| self.places(ui, helper, id));
        shown.on_hover_text("Pick a project for this terminal only").on_hover_cursor(egui::CursorIcon::PointingHand);
    }

    /// Says why a handed-over tab is still here, with a way to close it now.
    fn moved_line(&mut self, ui: &mut Ui, window: &str, chat: &Value) {
        let waiting = self.closing.iter().find(|c| text(&c.chat, "window") == window);
        let jobs = list(chat, "background").iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ");
        let words = match (waiting, jobs.is_empty()) {
            (_, false) => format!("Handed over. Still running here: {}", clip(&jobs, 110)),
            (Some(_), true) => "Handed over. This tab closes once the new chat is working and nothing runs here.".into(),
            (None, true) => "Handed over. The work carries on in a new chat.".into(),
        };
        let l = look(ui);
        Frame::new().fill(l.card.lerp_to_gamma(WARN, 0.18)).corner_radius(12).inner_margin(Margin::symmetric(14, 6)).show(
            ui,
            |ui| {
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if button(ui, "Close old tab", Some(WARN)) {
                            if jobs.is_empty() {
                                self.close_window(window);
                            } else {
                                let body = format!("This is still running in it and will stop: {}", clip(&jobs, 200));
                                self.ask("Close the old tab?", body, "Close", Action::CloseTerminal(window.to_owned()));
                            }
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(egui::Label::new(plain(words, 13., l.ink)).truncate()).on_hover_text(jobs);
                        });
                    });
                });
            },
        );
        ui.add_space(3.);
    }

    fn move_selected(&mut self, session: Option<&Value>) {
        if let Some(s) = session {
            self.request_handover(Some(s.clone()), None);
        } else {
            self.fail("Wait for this session to report its first message, or choose a saved chat under Projects.");
        }
    }
}
