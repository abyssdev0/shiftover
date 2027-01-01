//! Previews of pictures a chat made. They're read and shrunk on another thread, and only a few are kept.
use super::*;
use std::path::Path;
use std::time::{Instant, SystemTime};

const SMALL: u32 = 380;
const LARGE: u32 = 2000;
const KEPT: usize = 16;
const BIGGEST_FILE: u64 = 80_000_000;

type Key = (PathBuf, u32);

struct Entry {
    texture: Option<egui::TextureHandle>,
    changed: Option<SystemTime>,
    waiting: bool,
    asked: Instant,
    used: Instant,
}

enum Answer {
    Same,
    Unreadable,
    Picture(SystemTime, egui::ColorImage),
}

pub struct Gallery {
    entries: HashMap<Key, Entry>,
    ask: Sender<(Key, Option<SystemTime>)>,
    answers: Receiver<(Key, Answer)>,
    /// The pictures in the large view and which one is showing.
    pub open: Option<(Vec<PathBuf>, usize)>,
}

fn read(path: &Path, side: u32, known: Option<SystemTime>) -> Answer {
    let Some(changed) = pictures::changed(path) else { return Answer::Unreadable };
    if known == Some(changed) {
        return Answer::Same;
    }
    let small_enough = std::fs::metadata(path).is_ok_and(|m| m.len() <= BIGGEST_FILE);
    let picture = || {
        let mut reader = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?;
        let mut limits = image::Limits::default();
        limits.max_alloc = Some(256_000_000);
        reader.limits(limits);
        reader.decode().ok()
    };
    let Some(picture) = small_enough.then(picture).flatten() else { return Answer::Unreadable };
    let picture = if picture.width().max(picture.height()) > side { picture.thumbnail(side, side) } else { picture };
    let picture = picture.into_rgba8();
    let size = [picture.width() as usize, picture.height() as usize];
    Answer::Picture(changed, egui::ColorImage::from_rgba_unmultiplied(size, &picture))
}

impl Gallery {
    pub fn new(ctx: &egui::Context) -> Self {
        let (ask, asked) = channel::<(Key, Option<SystemTime>)>();
        let (answer, answers) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            for (key, known) in asked {
                let found = read(&key.0, key.1, known);
                if answer.send((key, found)).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
        Self { entries: HashMap::new(), ask, answers, open: None }
    }

    /// Takes in finished pictures and lets go of ones that haven't been on screen for the longest.
    pub fn update(&mut self, ctx: &egui::Context) {
        while let Ok((key, answer)) = self.answers.try_recv() {
            let Some(entry) = self.entries.get_mut(&key) else { continue };
            entry.waiting = false;
            match answer {
                Answer::Same => {}
                Answer::Unreadable => (entry.texture, entry.changed) = (None, None),
                Answer::Picture(changed, picture) => {
                    let name = key.0.to_string_lossy();
                    entry.texture = Some(ctx.load_texture(name, picture, egui::TextureOptions::LINEAR));
                    entry.changed = Some(changed);
                }
            }
        }
        // The large view is big, so it goes as soon as it's closed.
        self.entries.retain(|key, e| key.1 == SMALL || e.used.elapsed() < Duration::from_secs(3));
        while self.entries.len() > KEPT {
            let Some(oldest) = self.entries.iter().min_by_key(|(_, e)| e.used).map(|(k, _)| k.clone()) else { break };
            self.entries.remove(&oldest);
        }
    }

    /// The picture if it's ready, or whether it's still being read. A picture that changes on disk is read again.
    fn get(&mut self, path: &Path, side: u32) -> (Option<egui::TextureHandle>, bool) {
        let now = Instant::now();
        let key = (path.to_owned(), side);
        let fresh = !self.entries.contains_key(&key);
        let entry = self.entries.entry(key.clone()).or_insert(Entry {
            texture: None,
            changed: None,
            waiting: false,
            asked: now,
            used: now,
        });
        entry.used = now;
        if fresh || (!entry.waiting && entry.asked.elapsed() > Duration::from_secs(3)) {
            (entry.waiting, entry.asked) = (true, now);
            let _ = self.ask.send((key, entry.changed));
        }
        (entry.texture.clone(), entry.waiting)
    }

    /// Small previews in a column. Pressing one opens the large view.
    pub fn previews(&mut self, ui: &mut Ui, paths: &[PathBuf]) {
        let look = look(ui);
        for (i, path) in paths.iter().enumerate() {
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let (texture, waiting) = self.get(path, SMALL);
            let width = ui.available_width();
            let picture = texture.as_ref().map(|t| fit(t, vec2(width, 130.)));
            let height = picture.map_or(34., |p| p.y.max(24.));
            let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Picture {name}")));
            ui.painter().rect_filled(rect, 8., look.raised);
            if let (Some(texture), Some(size)) = (texture, picture) {
                egui::Image::new(&texture).corner_radius(8).paint_at(ui, egui::Rect::from_center_size(rect.center(), size));
            } else {
                let words = if waiting { "Loading" } else { "Can't show this one" };
                ui.painter().text(rect.center(), Align2::CENTER_CENTER, words, FontId::proportional(12.), look.soft);
            }
            if response.has_focus() || response.hovered() {
                ui.painter().rect_stroke(rect, 8., Stroke::new(1.5, accent()), egui::StrokeKind::Inside);
            }
            if response.on_hover_text(path.display().to_string()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                self.open = Some((paths.to_vec(), i));
            }
            ui.add(egui::Label::new(plain(name, 12., look.soft)).truncate());
        }
    }

    pub fn large_view(&mut self, ctx: &egui::Context) {
        let Some((paths, mut at)) = self.open.take() else { return };
        let Some(path) = paths.get(at).cloned() else { return };
        let (texture, waiting) = self.get(&path, LARGE);
        let screen = ctx.content_rect().size();
        let room = vec2((screen.x - 110.).max(300.), (screen.y - 190.).max(160.));
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("picture")).show(ctx, |ui| {
            let look = look(ui);
            let size = texture.as_ref().map(|t| fit(t, room));
            ui.set_width(size.map_or(420., |s| s.x).max(420.));
            ui.add(egui::Label::new(bold(path.file_name().unwrap_or_default().to_string_lossy(), 15., look.ink)).truncate());
            if let (Some(texture), Some(size)) = (&texture, size) {
                ui.vertical_centered(|ui| ui.add(egui::Image::new(texture).fit_to_exact_size(size)));
            } else {
                let words = if waiting { "Loading" } else { "This picture can't be shown. It may have been moved or deleted." };
                ui.label(plain(words, 14., look.soft));
            }
            ui.horizontal(|ui| {
                if paths.len() > 1 {
                    let (left, right) = ui.input(|i| (i.key_pressed(egui::Key::ArrowLeft), i.key_pressed(egui::Key::ArrowRight)));
                    if button(ui, "Previous", None) || left {
                        at = (at + paths.len() - 1) % paths.len();
                    }
                    if button(ui, "Next", None) || right {
                        at = (at + 1) % paths.len();
                    }
                    ui.label(plain(format!("{} of {}", at + 1, paths.len()), 13., look.soft));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    close = button(ui, "Close", Some(accent()));
                    if button(ui, "Show in folder", None) {
                        explorer("/select,", &path);
                    }
                    if button(ui, "Open", None) {
                        explorer("", &path);
                    }
                });
            });
        });
        if !close && !modal.should_close() {
            self.open = Some((paths, at));
        }
    }
}

/// The largest size that fits, without stretching or enlarging it.
fn fit(texture: &egui::TextureHandle, room: egui::Vec2) -> egui::Vec2 {
    let size = texture.resolution_vec2();
    size * (room.x / size.x).min(room.y / size.y).min(1.)
}

/// Only ever given files with a picture's ending, so this can't start a program.
fn explorer(how: &str, path: &Path) {
    if !pictures::is_picture(path) || pictures::changed(path).is_none() {
        return;
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("explorer").raw_arg(format!("{how}\"{}\"", path.display())).spawn();
    }
    #[cfg(target_os = "linux")]
    if how.is_empty() {
        let mut command = std::process::Command::new("xdg-open");
        command.arg(path);
        let _ = linux::start(command);
    } else {
        linux::show_in_folder(path);
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let mut command;
        if cfg!(target_os = "macos") {
            command = std::process::Command::new("/usr/bin/open");
            command.args((!how.is_empty()).then_some("-R")).arg(path);
        } else {
            command = std::process::Command::new("xdg-open");
            command.arg(if how.is_empty() { path } else { path.parent().unwrap_or(path) });
        }
        std::thread::spawn(move || command.status());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shrinks_pictures_and_survives_broken_ones() {
        let folder = std::env::temp_dir().join(format!("shiftover-gallery-{}", unique()));
        std::fs::create_dir_all(&folder).unwrap();
        let (good, bad) = (folder.join("good.png"), folder.join("bad.png"));
        image::RgbaImage::from_pixel(900, 300, image::Rgba([1, 2, 3, 255])).save(&good).unwrap();
        std::fs::write(&bad, "not a picture").unwrap();
        let Answer::Picture(changed, picture) = read(&good, 90, None) else { panic!("not read") };
        assert_eq!(picture.resolution(), [90, 30]);
        assert!(matches!(read(&good, 90, Some(changed)), Answer::Same));
        assert!(matches!(read(&bad, 90, None), Answer::Unreadable));
        assert!(matches!(read(&folder.join("gone.png"), 90, None), Answer::Unreadable));

        let ctx = egui::Context::default();
        let mut gallery = Gallery::new(&ctx);
        for i in 0..60 {
            gallery.get(&folder.join(format!("{i}.png")), SMALL);
        }
        gallery.update(&ctx);
        assert_eq!(gallery.entries.len(), KEPT);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
