//! The Dash: several terminals on one screen, to watch or type into.
use super::*;

const GAP: f32 = 10.;
const SHORTEST: f32 = 210.;

/// How many tiles go side by side.
fn across(tiles: usize, width: f32) -> usize {
    let wanted = match tiles {
        0 | 1 => 1,
        2..=4 => 2,
        _ => 3,
    };
    wanted.min((width / 330.) as usize).max(1)
}

impl App {
    fn dash_colour(&self, owner: &str, helper: bool) -> Color32 {
        if helper {
            PEOPLE[self.config.helpers.iter().position(|h| h.id == owner).unwrap_or(0) % PEOPLE.len()]
        } else {
            self.colour(owner)
        }
    }

    pub(super) fn dash(&mut self, ui: &mut Ui) {
        let l = look(ui);
        self.windows_off.retain(|w| self.windows.contains_key(w));
        // Accounts first, then helpers, each in the order of the sidebar.
        let place = |t: &terminal::Terminal| {
            let at = if t.helper {
                self.config.helpers.iter().position(|h| h.id == t.owner)
            } else {
                self.config.accounts.iter().position(|a| a.id == t.owner)
            };
            (t.helper, at, t.number)
        };
        let mut tabs: Vec<_> = self
            .windows
            .iter()
            .map(|(id, t)| {
                let name = format!("{} {}", clip(&self.name(&t.owner), 16), t.number);
                (place(t), id.clone(), name, self.dash_colour(&t.owner, t.helper))
            })
            .collect();
        tabs.sort_by_key(|t| t.0);
        ui.horizontal(|ui| {
            ui.label(bold("Dash", 22., l.ink));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let add = egui::Button::new(bold("+ Open", 13., rgb(0x0E1116))).fill(accent()).corner_radius(10);
                egui::containers::menu::MenuButton::from_button(add.min_size(vec2(0., 32.))).ui(ui, |ui| {
                    let accounts = self.config.accounts.iter().map(|a| (false, &a.id, &a.name));
                    for (helper, id, name) in accounts.chain(self.config.helpers.iter().map(|h| (true, &h.id, &h.name))) {
                        ui.menu_button(clip(name, 30), |ui| self.places(ui, helper, id));
                    }
                });
                self.project_button(ui);
            });
        });
        if tabs.is_empty() {
            card(ui, |ui| {
                ui.label(bold("Watch several AIs at once", 18., l.ink));
                ui.label(plain(
                    "Press + Open to start one here. Every terminal you open anywhere in Shiftover shows up too.",
                    14.,
                    l.soft,
                ));
            });
            return;
        }
        if tabs.len() > 1 || tabs.iter().any(|t| self.windows_off.contains(&t.1)) {
            ui.horizontal_wrapped(|ui| {
                ui.label(plain("Show", 13., l.soft));
                for (_, id, name, colour) in &tabs {
                    let on = !self.windows_off.contains(id);
                    if button(ui, name, on.then_some(*colour)) {
                        if on {
                            self.windows_off.insert(id.clone())
                        } else {
                            self.windows_off.remove(id)
                        };
                    }
                }
            });
        }
        // A job Claude gives to a helper has no terminal, so it's only named here.
        let running: Vec<_> = self.snap.jobs.iter().filter(|j| text(j, "status") == "running").take(4).collect();
        if !running.is_empty() {
            let words: Vec<_> =
                running.iter().map(|j| format!("{}: {}", self.name(text(j, "helper")), clip(text(j, "title"), 40))).collect();
            ui.add(egui::Label::new(plain(format!("In the background: {}", words.join("  ·  ")), 12.5, l.soft)).truncate());
        }
        ui.add_space(2.);
        tabs.retain(|t| !self.windows_off.contains(&t.1));
        if tabs.is_empty() {
            ui.label(plain("Pick a terminal above to show it.", 14., l.soft));
            return;
        }
        let room = ui.available_size() - vec2(12., 12.);
        let columns = across(tabs.len(), room.x);
        let rows = tabs.len().div_ceil(columns);
        let height = ((room.y - GAP * (rows - 1) as f32) / rows as f32).max(SHORTEST);
        let interactive = self.dialog.is_none() && self.gallery.open.is_none();
        ScrollArea::vertical().id_salt("dash").auto_shrink([false, false]).show(ui, |ui| {
            let total = vec2(room.x, height * rows as f32 + GAP * (rows - 1) as f32);
            let (all, _) = ui.allocate_exact_size(total, Sense::hover());
            for (i, (_, id, name, colour)) in tabs.iter().enumerate() {
                let (row, column) = (i / columns, i % columns);
                // The last row stretches to fill the width.
                let here = if row + 1 == rows { tabs.len() - row * columns } else { columns };
                let width = (room.x - GAP * (here - 1) as f32) / here as f32;
                let corner = all.min + vec2(column as f32 * (width + GAP), row as f32 * (height + GAP));
                let rect = egui::Rect::from_min_size(corner, vec2(width, height));
                ui.scope_builder(egui::UiBuilder::new().max_rect(rect).id_salt(id), |ui| {
                    ui.spacing_mut().item_spacing.y = 4.;
                    self.tile(ui, id, name, *colour, interactive);
                });
            }
        });
    }

    fn tile(&mut self, ui: &mut Ui, id: &str, name: &str, colour: Color32, interactive: bool) {
        let l = look(ui);
        let chat = chat_in_window(&self.snap.sessions, id).filter(|s| text(s, "state") != "closed");
        let waiting = chat.is_some_and(|s| self.handover_waiting(s));
        let (state, ink) = match chat.map(|s| text(s, "state")) {
            Some("working") => (text(chat.unwrap_or(&Value::Null), "doing").to_owned(), colour),
            Some("waiting") => ("Needs you".into(), WARN),
            Some(_) => ("Idle".into(), l.soft),
            None => (String::new(), l.soft),
        };
        ui.horizontal(|ui| {
            let (dot, _) = ui.allocate_exact_size(vec2(10., 10.), Sense::hover());
            ui.painter().circle_filled(dot.center(), 5., colour);
            ui.label(bold(name, 14., l.ink));
            if let Some(term) = self.windows.get(id) {
                ui.label(plain(clip(folder_name(&term.project), 18), 12.5, l.soft)).on_hover_text(&term.project);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let link = egui::Label::new(bold("Go to tab", 12., accent())).sense(Sense::click());
                if ui.add(link).on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
                    && let Some(term) = self.windows.get(id)
                {
                    let (helper, owner) = (term.helper, term.owner.clone());
                    self.view = if helper { View::Helper(owner.clone()) } else { View::Account(owner.clone()) };
                    self.selected.insert((helper, owner), id.to_owned());
                    self.details = false;
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    if waiting {
                        let font = egui::FontId::proportional(12.5);
                        let width = |s: &str| ui.painter().layout_no_wrap(s.into(), font.clone(), l.soft).size().x;
                        if width(HANDOVER_WAIT) + width(&state) + ui.spacing().item_spacing.x <= ui.available_width() {
                            ui.label(plain(HANDOVER_WAIT, 12.5, l.soft));
                        }
                    }
                    ui.add(egui::Label::new(plain(state, 12.5, ink)).truncate());
                });
            });
        });
        if let Some(term) = self.windows.get_mut(id) {
            term.show(ui, colour, interactive);
        }
    }
}

#[test]
fn tiles_fit_the_window() {
    let row = |tiles| across(tiles, 1100.);
    assert_eq!([row(1), row(2), row(4), row(5), row(9)], [1, 2, 2, 3, 3]);
    assert_eq!((across(6, 700.), across(3, 200.)), (2, 1));
}
