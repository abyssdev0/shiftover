//! The Settings page: one short section at a time.
use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Section {
    #[default]
    General,
    Accounts,
    Handover,
    Helpers,
}

const SECTIONS: [(Section, &str); 4] = [
    (Section::General, "General"),
    (Section::Accounts, "Accounts"),
    (Section::Handover, "Handover"),
    (Section::Helpers, "Helpers"),
];

const MATCH: &str = if cfg!(windows) {
    "Match Windows"
} else if cfg!(target_os = "macos") {
    "Match macOS"
} else {
    "Match system"
};

/// A heading with its settings in one card below it.
pub(super) fn group(ui: &mut Ui, name: &str, contents: impl FnOnce(&mut Ui)) {
    ui.add_space(6.0);
    ui.label(bold(name, 15.0, look(ui).ink));
    card(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 10.0;
        contents(ui);
    });
    ui.add_space(6.0);
}

fn rule(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.center().y, Stroke::new(1.0, look(ui).line));
}

/// What a setting does on the left, and its control on the right.
fn row(ui: &mut Ui, name: &str, note: &str, side: f32, control: impl FnOnce(&mut Ui)) {
    let look = look(ui);
    ui.horizontal_top(|ui| {
        let room = (ui.available_width() - side).max(160.0);
        let (least, layout) =
            if note.is_empty() { (32.0, Layout::left_to_right(Align::Center)) } else { (0.0, Layout::top_down(Align::Min)) };
        let words = ui.allocate_ui_with_layout(vec2(room, least), layout, |ui| {
            ui.set_width(room);
            ui.spacing_mut().item_spacing.y = 3.0;
            ui.label(plain(name, 14.0, look.ink));
            if !note.is_empty() {
                ui.label(plain(note, 12.5, look.soft));
            }
        });
        let height = words.response.rect.height().max(32.0);
        ui.allocate_ui_with_layout(vec2(ui.available_width(), height), Layout::right_to_left(Align::Center), control);
    });
}

fn field<'a>(value: &'a mut String, hint: &str, width: f32) -> egui::TextEdit<'a> {
    egui::TextEdit::singleline(value)
        .hint_text(hint.to_owned())
        .desired_width(width)
        .margin(Margin::symmetric(10, 7))
        .font(FontId::proportional(14.0))
}

fn percent(value: &mut f64, most: f64) -> egui::DragValue<'_> {
    egui::DragValue::new(value).range(10.0..=most).suffix("%").max_decimals(0)
}

impl App {
    pub(super) fn settings(&mut self, ui: &mut Ui) {
        self.title(ui, "Settings", "");
        let look = look(ui);
        Frame::new().fill(look.card).stroke(Stroke::new(1.0, look.line)).corner_radius(12).inner_margin(4).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (section, name) in SECTIONS {
                    let chosen = self.section == section;
                    let words = bold(name, 13.0, if chosen { look.ink } else { look.soft });
                    let fill = if chosen { look.raised } else { Color32::TRANSPARENT };
                    let tab = egui::Button::new(words).fill(fill).corner_radius(9).min_size(vec2(96.0, 32.0));
                    let tab = ui.add(tab).on_hover_cursor(egui::CursorIcon::PointingHand);
                    tab.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, chosen, name));
                    if tab.has_focus() {
                        ui.painter().rect_stroke(tab.rect, 9.0, Stroke::new(1.5, accent()), egui::StrokeKind::Inside);
                    }
                    if tab.clicked() {
                        self.section = section;
                    }
                }
            });
        });
        match self.section {
            Section::General => self.general_settings(ui),
            Section::Accounts => self.account_settings(ui),
            Section::Handover => self.handover_settings(ui),
            Section::Helpers => self.helper_settings(ui),
        }
    }

    fn general_settings(&mut self, ui: &mut Ui) {
        let look = look(ui);
        group(ui, "Appearance", |ui| {
            row(ui, "Light or dark", "", 330.0, |ui| {
                let before = ui.ctx().options(|o| o.theme_preference);
                // Laid out from the right, so the last one comes first.
                for (value, name) in [
                    (egui::ThemePreference::Dark, "Dark"),
                    (egui::ThemePreference::Light, "Light"),
                    (egui::ThemePreference::System, MATCH),
                ] {
                    if button(ui, name, (before == value).then_some(accent())) && before != value {
                        ui.ctx().set_theme(value);
                    }
                }
            });
            rule(ui);
            ui.label(plain("Colours", 14.0, look.ink));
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
        group(ui, "Alerts", |ui| {
            let mut changed = false;
            let note = "A notification and sound, and again when it runs out. Only while Shiftover is open.";
            row(ui, "Tell me when an account is nearly full", note, 200.0, |ui| {
                changed |= toggle(ui, &mut self.config.alerts, "Alert me when an account is nearly full");
                changed |= ui.add(percent(&mut self.config.alert_at, 99.0)).changed();
                if button(ui, "Test", None) {
                    let body = "You'll see one like this when an account is nearly full.";
                    notify::show("Shiftover alerts are working", body, ui.ctx());
                }
            });
            if changed {
                self.save();
            }
        });
        group(ui, "Updates", |ui| self.update_settings(ui));
    }

    fn update_settings(&mut self, ui: &mut Ui) {
        row(
            ui,
            "Look for new versions",
            "Asks GitHub every 6 hours while the app is open. Nothing about you or your chats is sent.",
            90.0,
            |ui| {
                if toggle(ui, &mut self.config.updates, "Look for new versions") {
                    self.save();
                }
            },
        );
        rule(ui);
        let (have, news) = (
            format!("You have {}", update::VERSION),
            match &self.step {
                _ if self.looking_for_update => "Checking".into(),
                Step::None => self.update_note.clone(),
                Step::Found(r) => format!("{} is out.", r.version),
                Step::Installing => "Updating. You can keep working.".into(),
                Step::Ready(version) => format!("{version} is ready. It starts the next time you open Shiftover."),
            },
        );
        row(ui, &have, &news, 160.0, |ui| {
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
        });
    }

    fn account_settings(&mut self, ui: &mut Ui) {
        let look = look(ui);
        group(ui, "Claude accounts", |ui| {
            let (mut changed, mut remove) = (false, None);
            for i in 0..self.config.accounts.len() {
                ui.horizontal(|ui| {
                    let (dot, _) = ui.allocate_exact_size(vec2(10.0, 32.0), Sense::hover());
                    ui.painter().circle_filled(dot.center(), 5.0, PEOPLE[i % PEOPLE.len()]);
                    let account = &mut self.config.accounts[i];
                    changed |= ui.add(field(&mut account.name, "Name", 190.0).char_limit(30)).changed();
                    let (plan, email) = self.plans.get(&account.id).cloned().unwrap_or(("Checking".into(), String::new()));
                    pill(ui, if plan.is_empty() { "Unknown plan" } else { &plan }, look.soft, look.raised);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if button(ui, "Remove", None) {
                            remove = Some(account.clone());
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(egui::Label::new(plain(email, 12.5, look.soft)).truncate());
                        });
                    });
                });
            }
            rule(ui);
            row(ui, "Want another account?", "Add it on the Usage page.", 140.0, |ui| {
                if button(ui, "Open Usage", None) {
                    self.view = View::Usage;
                }
            });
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
        });
    }

    fn handover_settings(&mut self, ui: &mut Ui) {
        let mut changed = false;
        group(ui, "When to hand over", |ui| {
            row(ui, "Account nearly out", "At this much of a limit, Shiftover offers another account.", 100.0, |ui| {
                changed |= ui.add(percent(&mut self.config.limit_at, 100.0)).changed();
            });
            rule(ui);
            let note = "Starts a fresh chat on the same account from a handover sheet, once Claude has finished its turn.";
            row(ui, "Hand over when a chat gets long", note, 150.0, |ui| {
                changed |= toggle(ui, &mut self.config.auto_fresh, "Automatic handover on the same account");
                changed |= ui.add(percent(&mut self.config.context_at, 100.0)).on_hover_text("How full the chat is").changed();
            });
        });
        group(ui, "Old chats", |ui| {
            let note = "Waits for the new chat to start and for background jobs to finish. The old chat stays under Projects.";
            row(ui, "Close the old window after a handover", note, 90.0, |ui| {
                changed |= toggle(ui, &mut self.config.close_old, "Close the old window after a handover");
            });
            if self.config.close_old {
                rule(ui);
                row(ui, "Even if background jobs are still running", "This stops them.", 90.0, |ui| {
                    changed |= toggle(ui, &mut self.config.close_busy, "Even if background jobs are still running");
                });
            }
            rule(ui);
            let note = "Only idle chats with nothing running, and never the tab on screen. The chats stay under Projects.";
            row(ui, "Close Claude tabs you haven't used for a while", note, 190.0, |ui| {
                changed |= toggle(ui, &mut self.config.close_idle, "Close Claude tabs not used for a while");
                let hours = egui::DragValue::new(&mut self.config.idle_hours).range(0.5..=48.0).speed(0.1);
                changed |= ui.add(hours.suffix(" hours").max_decimals(1)).changed();
            });
        });
        if changed {
            self.save();
        }
        group(ui, "What chats are told", |ui| {
            let look = look(ui);
            ui.label(plain("Session instructions", 14.0, look.ink));
            ui.label(plain("Included in new chats, resumed chats and every handover. Saved automatically.", 12.5, look.soft));
            let words = egui::TextEdit::multiline(&mut self.session_instructions)
                .desired_width(f32::INFINITY)
                .desired_rows(3)
                .margin(Margin::symmetric(10, 8))
                .font(FontId::proportional(14.0))
                .hint_text("Add instructions for Claude…");
            if ui.add(words).changed()
                && let Err(error) = save_instructions(&self.session_instructions)
            {
                self.fail(error);
            }
        });
    }

    fn helper_settings(&mut self, ui: &mut Ui) {
        let look = look(ui);
        self.local_card(ui);
        group(ui, "Add another helper AI", |ui| {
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
                rule(ui);
            }
            ui.label(plain("Any other command-line program", 14.0, look.ink));
            ui.horizontal(|ui| {
                ui.add(field(&mut self.new_helper.0, "Name", 130.0));
                ui.add(field(&mut self.new_helper.1, "Command, such as: ollama run llama3", 290.0));
                if button(ui, "Add", None) {
                    let command = split_command(&self.new_helper.1);
                    if self.new_helper.0.trim().is_empty() || command.is_empty() {
                        self.fail("Type a name and a command first.");
                    } else {
                        let body = format!(
                            "Claude will be able to run this program with your permissions:\n\n{}\n\nIts file access is up to that program.",
                            self.new_helper.1
                        );
                        self.ask("Add this helper?", body, "Add", Action::AddHelper(self.new_helper.0.clone(), command));
                    }
                }
            });
            ui.label(plain("The command gets the task as typed input and should print its answer.", 12.5, look.soft));
        });
    }
}
