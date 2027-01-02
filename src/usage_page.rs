//! Account limits and local token reports.
use super::*;
use egui::{CursorIcon, Rect, Shape, pos2};
use tokens::{Counts, Data, Day, Period, Scanner, Summary, iso, local_day, moment, projected_full, short, weekday};

#[derive(Default)]
pub(super) struct Page {
    selected: String,
    /// Whether a new account is being named.
    adding: bool,
    filter: String,
    period: Period,
    scanner: Scanner,
    reading: Option<Receiver<(Scanner, Option<Data>)>>,
    active: Arc<std::sync::atomic::AtomicBool>,
    accounts: Vec<Account>,
    next: f64,
    data: Option<Arc<Data>>,
    summary: Summary,
    today: Day,
    saving: Option<Receiver<Result<bool, String>>>,
    saved: bool,
}

impl Page {
    pub(super) fn pause(&mut self) {
        if self.reading.is_some() {
            self.active.store(false, Ordering::Relaxed);
        }
    }

    fn update(&mut self, ctx: &egui::Context, accounts: &[Account]) {
        let at = now();
        let day = local_day(at as i64);
        let mut changed = day != self.today;
        self.today = day;
        if let Some(rx) = &self.reading {
            match rx.try_recv() {
                Ok((scanner, data)) => {
                    self.scanner = scanner;
                    if let Some(data) = data {
                        self.data = Some(Arc::new(data));
                    } else {
                        self.next = 0.0;
                    }
                    self.reading = None;
                    changed = true;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.reading = None,
                Err(_) => return,
            }
        }
        if accounts != self.accounts {
            self.accounts = accounts.to_vec();
            self.data = None;
            self.next = 0.0;
            if !accounts.iter().any(|a| a.id == self.filter) {
                self.filter.clear();
            }
        }
        if changed {
            self.recount();
        }
        if at >= self.next {
            let (tx, rx) = channel();
            self.reading = Some(rx);
            self.next = at + 15.0;
            let (mut scanner, accounts, ctx) = (std::mem::take(&mut self.scanner), accounts.to_vec(), ctx.clone());
            let active = self.active.clone();
            active.store(true, Ordering::Relaxed);
            std::thread::spawn(move || {
                let data = scanner.scan_while(&accounts, day, || active.load(Ordering::Relaxed));
                let _ = tx.send((scanner, data));
                ctx.request_repaint();
            });
        }
    }

    fn recount(&mut self) {
        if let Some(data) = &self.data {
            self.summary = data.summary(&self.filter, self.period, self.today);
        }
    }

    fn export(&mut self, ctx: &egui::Context) {
        let Some(data) = self.data.clone() else { return };
        let (tx, rx) = channel();
        self.saving = Some(rx);
        self.saved = false;
        let (accounts, filter, period, today, ctx) =
            (self.accounts.clone(), self.filter.clone(), self.period, self.today, ctx.clone());
        std::thread::spawn(move || {
            let file = rfd::FileDialog::new()
                .add_filter("CSV", &["csv"])
                .set_file_name(format!("shiftover-usage-{}.csv", iso(today)))
                .save_file();
            let result = if let Some(path) = file {
                std::fs::write(path, data.csv(&accounts, &filter, period, today)).map(|_| true).map_err(|e| e.to_string())
            } else {
                Ok(false)
            };
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }
}

fn compact(n: u64) -> String {
    for (unit, suffix) in [(1_000_000_000, "B"), (1_000_000, "M"), (1000, "K")] {
        if n >= unit {
            let value = n as f64 / unit as f64;
            let digits = if value < 10.0 {
                2
            } else if value < 100.0 {
                1
            } else {
                0
            };
            let s = format!("{value:.digits$}");
            let number = if digits > 0 { s.trim_end_matches('0').trim_end_matches('.') } else { &s };
            return format!("{number}{suffix}");
        }
    }
    n.to_string()
}

fn commas(n: u64) -> String {
    if n < 1000 { n.to_string() } else { format!("{},{:03}", commas(n / 1000), n % 1000) }
}

fn family(name: &str) -> Color32 {
    let (kind, version) = name.split_once(' ').unwrap_or((name, ""));
    let base = match kind {
        "Opus" => PEOPLE[0],
        "Fable" => rgb(0xEF9146),
        "Haiku" => PEOPLE[3],
        "Sonnet" => GOOD,
        _ => rgb(0x9098A7),
    };
    // Versions of one family stay apart: 5.6 is a little lighter than 5, and 4.8 lighter still.
    let (major, minor) = version.split_once('.').unwrap_or((version, "0"));
    let number = major.parse::<usize>().unwrap_or(0) * 10 + minor.parse::<usize>().unwrap_or(0);
    let (towards, much) =
        [(Color32::WHITE, 0.0), (Color32::WHITE, 0.1), (Color32::BLACK, 0.1), (Color32::WHITE, 0.35), (Color32::BLACK, 0.3)]
            [number % 5];
    base.lerp_to_gamma(towards, much)
}

fn font(size: f32) -> FontId {
    FontId::new(size, egui::FontFamily::Name("bold".into()))
}

fn focus(ui: &Ui, r: egui::Response, label: &str) -> bool {
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    if r.has_focus() || r.hovered() {
        ui.painter().rect_stroke(
            r.rect.expand(1.0),
            9.0,
            Stroke::new(1.5, if r.has_focus() { look(ui).ink } else { accent() }),
            egui::StrokeKind::Outside,
        );
    }
    r.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

fn header(ui: &mut Ui, title: &str) {
    ui.label(bold(title, 12.0, look(ui).soft));
}

impl App {
    pub(super) fn usage_page(&mut self, ui: &mut Ui) {
        self.stats.update(ui.ctx(), &self.config.accounts);
        if let Some(Ok(done)) = self.stats.saving.as_ref().map(|rx| rx.try_recv()) {
            self.stats.saving = None;
            match done {
                Ok(saved) => self.stats.saved = saved,
                Err(error) => self.fail(error),
            }
        }
        let width = ui.available_width().min(560.0);
        ui.vertical_centered(|ui| {
            ui.set_max_width(width);
            ui.vertical(|ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.y = 8.0;
                self.account_limits(ui);
                ui.add_space(10.0);
                self.stats.report(ui);
            });
        });
    }

    fn account_limits(&mut self, ui: &mut Ui) {
        let l = look(ui);
        let accounts = &self.config.accounts.clone();
        if !accounts.iter().any(|a| a.id == self.stats.selected) {
            let recent = self.snap.sessions.iter().find_map(|s| accounts.iter().find(|a| a.id == text(s, "account")));
            if let Some(a) = recent.or(accounts.first()) {
                self.stats.selected = a.id.clone();
            }
        }
        header(ui, "ACCOUNTS");
        for a in accounts {
            let selected = self.stats.selected == a.id;
            let colour = self.colour(&a.id);
            let plan = self.plans.get(&a.id).map(|p| p.0.as_str()).filter(|s| !s.is_empty()).unwrap_or("Plan unknown");
            let week = self.usage(&a.id).week.map_or("—".into(), |w| format!("{:.0}%", w.used));
            let detail = format!("{plan} · week {week}");
            let frame = Frame::new().fill(l.card).inner_margin(Margin::symmetric(14, 10)).corner_radius(12).stroke(if selected {
                Stroke::new(1.5, accent())
            } else {
                Stroke::new(1.0, l.line)
            });
            let row = frame
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let (rect, _) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::hover());
                        ui.painter().circle_filled(rect.center(), 18.0, colour);
                        ui.painter().text(
                            rect.center(),
                            Align2::CENTER_CENTER,
                            clip(&a.name, 1).to_uppercase(),
                            font(16.0),
                            rgb(0x111721),
                        );
                        ui.vertical(|ui| {
                            ui.set_width(ui.available_width() - 86.0);
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.add(egui::Label::new(bold(&a.name, 15.0, l.ink)).truncate());
                            ui.add(egui::Label::new(plain(&detail, 12.0, l.soft)).truncate());
                        });
                        if matches!(self.state_of(&a.id), "Working" | "Needs you" | "Idle") {
                            let room = vec2(ui.available_width(), 22.0);
                            ui.allocate_ui_with_layout(room, Layout::right_to_left(Align::Center), |ui| {
                                pill(ui, "In use", l.ink, GOOD.gamma_multiply(0.22))
                            });
                        }
                    });
                })
                .response
                .interact(Sense::click());
            if focus(ui, row, &format!("{} · {detail}", a.name)) {
                self.stats.selected = a.id.clone();
            }
        }
        if accounts.len() < MAX_ACCOUNTS {
            self.add_account(ui);
        }
        let Some(a) = accounts.iter().find(|a| a.id == self.stats.selected).cloned() else { return };
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            header(ui, "LIMITS");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| self.reading_age(ui, &a));
        });
        if !self.signed_in(&a.id) {
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(plain("Not signed in yet. Its limits show up here after that.", 13.0, l.soft));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if button(ui, "Sign in", Some(accent())) {
                            let project = self.config.project.clone();
                            self.open_account(&a, None, &project);
                        }
                    });
                });
            });
            return;
        }
        let usage = self.usage(&a.id);
        let mut rings = vec![("5-hour session".to_owned(), usage.five), ("Week".into(), usage.week)];
        rings.extend(usage.models.into_iter().map(|(name, w)| (format!("Week · {name}"), Some(w))));
        card(ui, |ui| {
            for row in rings.chunks(3) {
                ui.columns(row.len(), |columns| {
                    for (column, (label, w)) in columns.iter_mut().zip(row) {
                        column.vertical_centered(|ui| gauge(ui, label, *w, self.config.limit_at));
                    }
                });
            }
        });
    }

    /// A button that turns into a place to type the new account's name.
    fn add_account(&mut self, ui: &mut Ui) {
        let l = look(ui);
        if !self.stats.adding {
            let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
            let corners = [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom(), rect.left_top()];
            ui.painter().extend(Shape::dashed_line(&corners, Stroke::new(1.0, l.soft.gamma_multiply(0.65)), 5.0, 4.0));
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, "+ Add account", font(13.0), l.ink);
            self.stats.adding = focus(ui, r, "Add account");
            return;
        }
        card(ui, |ui| {
            ui.horizontal(|ui| {
                let name = ui.add(
                    egui::TextEdit::singleline(&mut self.new_account)
                        .hint_text("Name, such as Work")
                        .char_limit(30)
                        .desired_width((ui.available_width() - 190.0).max(140.0))
                        .margin(Margin::symmetric(10, 7))
                        .font(FontId::proportional(14.0)),
                );
                let entered = name.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let left = ui.input(|i| i.key_pressed(egui::Key::Escape));
                if (button(ui, "Add", Some(accent())) || entered) && !self.new_account.trim().is_empty() {
                    self.config.add_account(&std::mem::take(&mut self.new_account));
                    self.stats.selected = self.config.accounts.last().map(|a| a.id.clone()).unwrap_or_default();
                    self.stats.adding = false;
                    self.plans_at = 0.0;
                    self.save();
                } else if button(ui, "Cancel", None) || left {
                    self.new_account.clear();
                    self.stats.adding = false;
                } else if self.new_account.is_empty() && ui.memory(|m| m.focused().is_none()) {
                    name.request_focus();
                }
            });
        });
    }
}

fn gauge(ui: &mut Ui, label: &str, window: Option<Window>, limit: f64) {
    let l = look(ui);
    let used = window.map_or(0.0, |w| w.used);
    let mut colour = if used >= limit {
        DANGER
    } else if used >= limit * 0.8 || (label != "5-hour session" && window.is_some_and(|w| projected_full(w, now()).is_some())) {
        WARN
    } else {
        GOOD
    };
    if !ui.visuals().dark_mode {
        colour = colour.lerp_to_gamma(Color32::BLACK, 0.3);
    }
    let (rect, _) = ui.allocate_exact_size(vec2(100.0, 100.0), Sense::hover());
    let center = rect.center();
    ui.painter().circle_stroke(center, 42.0, Stroke::new(10.0, l.line));
    if used > 0.0 {
        let points = (0..=100)
            .map(|i| {
                let angle = std::f32::consts::TAU * (i as f32 * used.min(100.0) as f32 / 10000.0 - 0.25);
                center + vec2(angle.cos(), angle.sin()) * 42.0
            })
            .collect();
        ui.painter().add(Shape::line(points, Stroke::new(10.0, colour)));
    }
    let percent = window.map_or("—".into(), |_| format!("{used:.0}%"));
    ui.painter().text(center, Align2::CENTER_CENTER, percent, font(22.0), if window.is_some() { colour } else { l.soft });
    ui.spacing_mut().item_spacing.y = 3.0;
    ui.label(bold(label, 14.0, l.ink));
    let at = now();
    if let Some(w) = window.filter(|w| w.resets > at) {
        let session = label == "5-hour session";
        let reset = if session { format!("in {}", span(w.resets - at)) } else { moment(w.resets) };
        ui.label(plain(format!("resets {reset}"), 12.0, l.soft));
        if !session && let Some(full) = projected_full(w, at) {
            let warning = if ui.visuals().dark_mode { WARN } else { rgb(0x965700) };
            ui.label(plain(format!("at this pace: full {}", moment(full)), 11.0, warning));
        }
    } else if label == "5-hour session" && window.is_some_and(|w| w.used == 0.0) {
        ui.label(plain("starts with your next message", 12.0, l.soft));
    }
}

impl Page {
    fn report(&mut self, ui: &mut Ui) {
        let l = look(ui);
        let before = (self.period, self.filter.clone());
        ui.horizontal(|ui| {
            header(ui, "TOKENS USED");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                Frame::new().fill(l.raised).corner_radius(9).inner_margin(3).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.x = 1.0;
                    for p in [Period::Thirty, Period::Weeks, Period::Seven] {
                        let chosen = self.period == p;
                        let r = ui.add(
                            egui::Button::new(bold(p.label(), 12.0, if chosen { l.ink } else { l.soft }))
                                .min_size(vec2(71.0, 26.0))
                                .fill(if chosen { l.card } else { Color32::TRANSPARENT })
                                .corner_radius(7),
                        );
                        if focus(ui, r, p.label()) {
                            self.period = p;
                        }
                    }
                });
            });
        });
        let selected = self.accounts.iter().find(|a| a.id == self.filter).map_or("All accounts", |a| a.name.as_str());
        let combo = egui::ComboBox::from_id_salt("usage accounts")
            .width(ui.available_width())
            .truncate()
            .selected_text(plain(selected, 14.0, l.ink))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.filter, String::new(), "All accounts").on_hover_cursor(CursorIcon::PointingHand);
                for a in &self.accounts {
                    ui.selectable_value(&mut self.filter, a.id.clone(), &a.name).on_hover_cursor(CursorIcon::PointingHand);
                }
            });
        focus(ui, combo.response, &format!("Filter accounts: {selected}"));
        if self.data.is_none() {
            ui.label(plain("Reading your chats…", 14.0, l.soft));
            return;
        }
        if before.0 != self.period || before.1 != self.filter {
            self.recount();
        }
        let s = &self.summary;
        for (i, labels) in [["Today", "Yesterday"], ["This week", "Last week"]].iter().enumerate() {
            ui.columns(2, |cols| {
                for (j, col) in cols.iter_mut().enumerate() {
                    card(col, |ui| {
                        ui.spacing_mut().item_spacing.y = 3.0;
                        ui.label(plain(labels[j], 13.0, l.soft));
                        let c = s.tiles[i * 2 + j];
                        ui.label(bold(compact(c.total()), 25.0, l.ink));
                        activity(ui, c);
                    });
                }
            });
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                ui.label(bold(format!("{} tokens", compact(s.total.total())), 26.0, l.ink));
                let dates = format!("{} · {} – {}", self.period.label(), short(self.period.first(self.today)), short(self.today));
                ui.label(plain(dates, 13.0, l.soft));
            });
            ui.with_layout(Layout::top_down(Align::Max), |ui| activity(ui, s.total));
        });
        self.chart(ui);
        ui.add_space(10.0);
        header(ui, "TOOLS");
        if s.tools.is_empty() {
            ui.label(plain("No tool calls in this period", 13.0, l.soft));
        }
        for (name, n) in &s.tools {
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
            let left = r.left() + r.width() * 0.34;
            let right = r.right() - 82.0;
            // A connected tool is called mcp__server__tool. The last part says enough.
            let name = if name.starts_with("mcp__") { name.rsplit("__").next().unwrap_or(name) } else { name };
            let mut job = egui::text::LayoutJob::simple_singleline(name.to_owned(), FontId::proportional(13.0), l.ink);
            job.wrap = egui::text::TextWrapping::truncate_at_width(left - r.left() - 10.0);
            ui.painter().galley(r.left_top(), ui.painter().layout_job(job), l.ink);
            let track = Rect::from_min_max(pos2(left, r.center().y - 3.0), pos2(right, r.center().y + 3.0));
            ui.painter().rect_filled(track, 3.0, l.line);
            ui.painter().rect_filled(track.with_max_x(left + (right - left) * (*n as f32 / s.tools[0].1 as f32)), 3.0, accent());
            ui.painter().text(r.right_center(), Align2::RIGHT_CENTER, commas(*n), font(13.0), l.ink);
        }
        ui.add_space(10.0);
        ui.label(plain(
            format!("Includes cache. Input + output only: {}.", compact(s.total.input + s.total.output)),
            13.0,
            l.soft,
        ));
        let label = if self.saving.is_some() { "Saving…" } else { "Export report…" };
        let clicked = ui.vertical_centered_justified(|ui| button(ui, label, Some(accent()))).inner;
        if clicked && self.saving.is_none() {
            self.export(ui.ctx());
        }
        ui.vertical_centered(|ui| {
            if self.saved {
                ui.label(bold("Report saved", 13.0, l.ink));
            }
            ui.label(plain(format!("Reads files on this {PC}. Nothing is sent."), 12.0, l.soft));
        });
    }

    fn chart(&self, ui: &mut Ui) {
        let l = look(ui);
        let s = &self.summary;
        let peak = s.bars.iter().map(|bar| bar.values().sum::<u64>()).max().unwrap_or_default().max(1) as f32;
        let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), 164.0), Sense::hover());
        let step = area.width() / s.bars.len() as f32;
        let base = area.bottom() - 24.0;
        ui.painter().hline(area.x_range(), base, Stroke::new(1.0, l.line));
        for (i, bar) in s.bars.iter().enumerate() {
            let x = area.left() + step * (i as f32 + 0.5);
            let width = (step * 0.72).min(86.0);
            let mut y = base;
            for (name, _) in &s.models {
                if let Some(n) = bar.get(name) {
                    let top = y - 134.0 * (*n as f32 / peak);
                    ui.painter().rect_filled(
                        Rect::from_min_max(pos2(x - width / 2.0, top), pos2(x + width / 2.0, y)),
                        1.0,
                        family(name),
                    );
                    y = top;
                }
            }
            let weekly = self.period == Period::Weeks;
            let day = self.period.first(self.today) + i as i64 * if weekly { 7 } else { 1 };
            if self.period != Period::Thirty || i % 5 == 0 || i == 29 {
                let label = if self.period == Period::Seven { weekday(day).into() } else { short(day) };
                ui.painter().text(
                    pos2(x.clamp(area.left() + 16.0, area.right() - 16.0), base + 13.0),
                    Align2::CENTER_CENTER,
                    label,
                    FontId::proportional(11.0),
                    l.soft,
                );
            }
            let hit = Rect::from_center_size(pos2(x, area.center().y), vec2(step, area.height()));
            ui.interact(hit, ui.scope_id().with(("bar", i)), Sense::hover()).on_hover_ui(|ui| {
                let title = if weekly {
                    format!("{} – {}", short(day), short((day + 6).min(self.today)))
                } else {
                    format!("{} {}", weekday(day), short(day))
                };
                ui.label(bold(title, 13.0, l.ink));
                if bar.is_empty() {
                    ui.label("0 tokens");
                }
                for (name, n) in bar {
                    ui.label(format!("{name}  {}", commas(*n)));
                }
            });
        }
        let (share, _) = ui.allocate_exact_size(vec2(ui.available_width(), 9.0), Sense::hover());
        let mut x = share.left();
        for (name, n) in &s.models {
            let end = x + share.width() * (*n as f32 / s.total.total().max(1) as f32);
            if end > x {
                let segment = share.with_min_x(x).with_max_x(end);
                ui.painter().rect_filled(segment.shrink2(vec2(1.0f32.min(segment.width() / 4.0), 0.0)), 2.0, family(name));
            }
            x = end;
        }
        for (name, n) in &s.models {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(11.0, 11.0), Sense::hover());
                ui.painter().rect_filled(r, 3.0, family(name));
                ui.label(plain(name, 14.0, l.ink));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(bold(compact(*n), 14.0, l.ink)));
            });
        }
    }
}

fn activity(ui: &mut Ui, c: Counts) {
    ui.spacing_mut().item_spacing.y = 2.0;
    for (n, word) in [(c.prompts, "prompts"), (c.requests, "requests")] {
        ui.label(plain(format!("{} {word}", commas(n)), 13.0, look(ui).soft));
    }
}

#[test]
fn formats_counts() {
    assert_eq!([999, 83_600_000, 1_040_000_000, 9_970_000].map(compact), ["999", "83.6M", "1.04B", "9.97M"]);
    assert_eq!(commas(5596), "5,596");
}

#[test]
fn report_fits_narrow_column() {
    let ctx = egui::Context::default();
    setup(&ctx);
    let mut page = Page { today: 19723, data: Some(Arc::default()), ..Page::default() };
    let window = Window { used: 66.0, resets: now() + 5.0 * 86400.0 };
    for theme in themes::THEMES {
        use_theme(&ctx, theme.id);
        for mode in [egui::Theme::Light, egui::Theme::Dark] {
            ctx.set_theme(mode);
            for period in [Period::Seven, Period::Weeks, Period::Thirty] {
                page.period = period;
                page.recount();
                page.summary.models = vec![("Opus 5.6".into(), 10)];
                page.summary.total.input = 10;
                page.summary.bars[0].insert("Opus 5.6".into(), 10);
                page.summary.tools = vec![("Bash".into(), 42)];
                let mut output = ctx.run_ui(Default::default(), |ui| {
                    ui.set_width(530.0);
                    ui.columns(3, |columns| {
                        for (col, label) in columns.iter_mut().zip(["5-hour session", "Week", "Week · Fable"]) {
                            col.vertical_centered(|ui| gauge(ui, label, Some(window), 90.0));
                        }
                    });
                    page.report(ui);
                    assert!(ui.min_rect().width() <= 531.0, "{:?}", ui.min_rect());
                });
                output.textures_delta.clear();
            }
        }
    }
}
