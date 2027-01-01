//! A separate pseudoconsole and bounded screen history per tab.
use super::*;
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use std::io::{Read, Write};
use std::sync::atomic::AtomicBool;
use std::thread::JoinHandle;
use std::time::Instant;

/// Tabs being closed. The app waits for these when it quits, so nothing is left running.
static CLOSING: Mutex<Vec<JoinHandle<()>>> = Mutex::new(vec![]);
type Spot = (u16, u16);
/// Ctrl+X Ctrl+S, Claude Code's own shortcut for sending waiting messages and the draft right away.
const SEND_NOW: &[u8] = b"\x18\x13";
const MAC: bool = cfg!(target_os = "macos");

pub struct Terminal {
    pub number: usize,
    pub owner: String,
    pub project: String,
    pub helper: bool,
    pub child: Box<dyn portable_pty::Child + Send + Sync>,
    /// None once it has ended, which also ends the hidden console behind it.
    master: Option<Box<dyn MasterPty + Send>>,
    screen: Arc<Mutex<vt100::Parser>>,
    input: Sender<Vec<u8>>,
    /// Where a drag started and where it is now, as row and column.
    selected: Option<(Spot, Spot)>,
    focus: bool,
    dropped: Option<(Instant, String)>,
    /// Set when something was printed since the last look for pictures.
    printed: Arc<AtomicBool>,
    looked: Instant,
    found: Arc<Mutex<Vec<PathBuf>>>,
    size: (u16, u16),
    scroll: f32,
    pub exited: Option<String>,
    /// When it was last typed into, or opened.
    pub used: std::cell::Cell<Instant>,
    /// The background chat it was opened to show, if any.
    pub job: String,
}

fn size(rows: u16, cols: u16) -> PtySize {
    PtySize { rows, cols, pixel_width: 0, pixel_height: 0 }
}

fn command(args: &[String], project: &str, account: Option<&Account>, window: &str) -> CommandBuilder {
    let mut cmd = match args {
        [exe, mode, helper] if mode == "interactive" && my_exe().is_ok_and(|p| p == std::path::Path::new(exe)) => {
            interactive_command(exe, helper)
        }
        _ => {
            let mut cmd = CommandBuilder::new(&args[0]);
            cmd.args(&args[1..]);
            cmd
        }
    };
    cmd.cwd(project);
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    cmd.env("SHIFTOVER_WINDOW", window);
    cmd.env_remove("CLAUDE_PROJECT_DIR");
    if let Some(a) = account {
        for name in LOGIN_OVERRIDES {
            cmd.env_remove(name);
        }
        if a.dir.is_empty() {
            cmd.env_remove("CLAUDE_CONFIG_DIR");
        } else {
            cmd.env("CLAUDE_CONFIG_DIR", expand(&a.dir));
        }
    }
    cmd
}

impl Terminal {
    pub fn spawn(
        ctx: egui::Context,
        owner: &str,
        args: &[String],
        project: &str,
        account: Option<&Account>,
        env: Option<(&str, &str)>,
    ) -> Res<(String, Self)> {
        if !std::path::Path::new(project).is_dir() {
            return Err(match project {
                "" => "Choose a project folder first.".into(),
                gone => format!("This folder can't be found: {gone}"),
            });
        }
        let id = unique();
        let pair = native_pty_system().openpty(size(32, 100)).map_err(|e| e.to_string())?;
        let mut reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
        let mut writer = pair.master.take_writer().map_err(|e| e.to_string())?;
        let mut cmd = command(args, project, account, &id);
        if let Some((key, value)) = env {
            cmd.env(key, value);
        }
        let child = pair.slave.spawn_command(cmd).map_err(|e| format!("Could not open the terminal: {e}"))?;
        drop(pair.slave);
        let screen = Arc::new(Mutex::new(vt100::Parser::new(32, 100, 2500)));
        let parser = screen.clone();
        let printed = Arc::new(AtomicBool::new(false));
        let news = printed.clone();
        let (input, rx) = channel::<Vec<u8>>();
        let reply = input.clone();
        std::thread::spawn(move || {
            for bytes in rx {
                if writer.write_all(&bytes).and_then(|_| writer.flush()).is_err() {
                    break;
                }
            }
        });
        std::thread::spawn(move || {
            let mut buf = [0; 16384];
            let mut cursor_request = 0;
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                let Ok(mut p) = parser.lock() else { break };
                // ConPTY asks for the inherited cursor before the child can print.
                // A request may span pipe reads, including the very first one.
                for byte in &buf[..n] {
                    const DSR: &[u8] = b"\x1b[6n";
                    cursor_request = if *byte == DSR[cursor_request] { cursor_request + 1 } else { usize::from(*byte == 27) };
                    if cursor_request == DSR.len() {
                        let (row, col) = p.screen().cursor_position();
                        let _ = reply.send(format!("\x1b[{};{}R", row + 1, col + 1).into_bytes());
                        cursor_request = 0;
                    }
                }
                p.process(&buf[..n]);
                drop(p);
                news.store(true, Ordering::Relaxed);
                ctx.request_repaint();
            }
        });
        Ok((
            id,
            Self {
                number: 0,
                owner: owner.into(),
                helper: account.is_none(),
                project: project.into(),
                child,
                master: Some(pair.master),
                screen,
                input,
                selected: None,
                focus: true,
                dropped: None,
                printed,
                looked: Instant::now(),
                found: Default::default(),
                size: (32, 100),
                scroll: 0.,
                exited: None,
                used: Instant::now().into(),
                job: String::new(),
            },
        ))
    }

    /// Ends the program and everything it started. That takes a moment, so it's done on another thread.
    pub fn stop(&mut self) {
        if self.exited.is_some() {
            return;
        }
        self.exited = Some("Closed".into());
        let (master, process, mut killer) = (self.master.take(), self.child.process_id(), self.child.clone_killer());
        let work = std::thread::spawn(move || {
            if let Some(process) = process {
                stop_all_of(process);
            }
            let _ = killer.kill();
            #[cfg(all(unix, not(target_os = "linux")))]
            if let Some(process) = process {
                // SAFETY: nothing else waits for it once its tab is closed. Until someone does, it stays in the process list.
                unsafe { libc::waitpid(process as libc::pid_t, std::ptr::null_mut(), 0) };
            }
            drop(master);
            #[cfg(target_os = "linux")]
            if let Some(process) = process {
                linux::reap(process);
            }
        });
        if let Ok(mut closing) = CLOSING.lock() {
            closing.retain(|c| !c.is_finished());
            closing.push(work);
        }
    }

    /// Notes that the program ended by itself. What it printed stays readable, but its console is let go.
    pub fn ended(&mut self) -> bool {
        if self.exited.is_some() {
            return false;
        }
        let Ok(Some(status)) = self.child.try_wait() else { return false };
        self.exited = Some(format!("Session ended · exit {}", status.exit_code()));
        let master = self.master.take();
        std::thread::spawn(move || drop(master));
        true
    }

    /// Pictures named on screen, newest last. The disk is checked on another thread.
    pub fn pictures(&mut self, ctx: &egui::Context) -> Vec<PathBuf> {
        if self.looked.elapsed() > Duration::from_secs(2) && self.printed.swap(false, Ordering::Relaxed) {
            self.looked = Instant::now();
            let words = self.screen.lock().map(|p| p.screen().contents()).unwrap_or_default();
            let (found, folder, ctx) = (self.found.clone(), PathBuf::from(&self.project), ctx.clone());
            std::thread::spawn(move || {
                let new = pictures::find(&words, &folder);
                if let Ok(mut found) = found.lock() {
                    found.retain(|p| !new.contains(p));
                    found.extend(new);
                    let extra = found.len().saturating_sub(12);
                    found.drain(..extra);
                }
                ctx.request_repaint();
            });
        }
        self.found.lock().map(|f| f.clone()).unwrap_or_default()
    }

    fn send(&self, bytes: Vec<u8>) {
        if let Ok(mut p) = self.screen.lock() {
            p.screen_mut().set_scrollback(0);
        }
        self.used.set(Instant::now());
        let _ = self.input.send(bytes);
    }
    fn paste(&self, s: &str) {
        let bracket = self.screen.lock().is_ok_and(|p| p.screen().bracketed_paste());
        let clean = s.replace("\r\n", "\n").replace(['\r', '\x1b', '\0'], "");
        let bytes = if bracket { format!("\x1b[200~{clean}\x1b[201~") } else { clean.replace('\n', "\r") };
        self.send(bytes.into_bytes());
    }

    /// The selected words, or everything on screen.
    fn words(&self, all: bool) -> String {
        let Ok(p) = self.screen.lock() else { return String::new() };
        match self.selected {
            _ if all => p.screen().contents(),
            Some(selected) => {
                let (from, to) = in_order(selected);
                let words = p.screen().contents_between(from.0, from.1, to.0, to.1 + 1);
                words.lines().map(str::trim_end).collect::<Vec<_>>().join("\n")
            }
            None => String::new(),
        }
    }

    /// Files dropped on the window go to the terminal under the mouse. Windows only says where that is just after the drop.
    fn take_dropped(&mut self, ui: &Ui, rect: egui::Rect, focused: bool) {
        ui.input(|i| {
            if !i.raw.dropped_files.is_empty() {
                let paths: Vec<_> = i.raw.dropped_files.iter().map(|f| format!("\"{}\"", f.path().display())).collect();
                self.dropped = Some((Instant::now(), paths.join(" ") + " "));
            }
        });
        let Some((at, paths)) = self.dropped.take() else { return };
        if at.elapsed() > Duration::from_secs(2) {
            return;
        }
        // Decide once, so moving over another tile later can't paste there.
        match ui.input(|i| i.pointer.hover_pos()) {
            Some(p) if !rect.contains(p) => return,
            None if at.elapsed() < Duration::from_millis(400) => {
                self.dropped = Some((at, paths));
                ui.ctx().request_repaint_after(Duration::from_millis(100));
                return;
            }
            None if !focused => return,
            _ => {}
        }
        self.paste(&paths);
        self.focus = true;
    }

    pub fn show(&mut self, ui: &mut Ui, accent: Color32, interactive: bool) {
        let l = look(ui);
        let (w, h) = (ui.available_width(), (ui.available_height() - 12.).max(130.));
        let (rect, response) = ui.allocate_exact_size(vec2(w, h), Sense::click_and_drag());
        let id = response.id;
        if interactive && (self.focus || response.clicked() || response.drag_started()) {
            response.request_focus();
            self.focus = false;
        }
        let focused = interactive && response.has_focus();
        if interactive && self.exited.is_none() && !self.helper && response.double_clicked() {
            self.send(SEND_NOW.to_vec());
        }
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 12., l.card);
        painter.rect_stroke(rect, 12., Stroke::new(1., if focused { accent } else { l.line }), egui::StrokeKind::Inside);
        let area = rect.shrink(12.);
        let font = FontId::monospace(if w < 420. {
            10.5
        } else if w < 630. {
            12.
        } else {
            14.
        });
        let cell = ui.ctx().fonts_mut(|f| vec2(f.glyph_width(&font, 'M'), f.row_height(&font).ceil() + 1.));
        let (rows, cols) =
            ((area.height() / cell.y).floor().clamp(4., 200.) as u16, (area.width() / cell.x).floor().clamp(10., 400.) as u16);
        if self.size != (rows, cols) && self.master.as_ref().is_some_and(|m| m.resize(size(rows, cols)).is_ok()) {
            self.size = (rows, cols);
            self.selected = None;
            if let Ok(mut p) = self.screen.lock() {
                p.screen_mut().set_size(rows, cols);
            }
        }
        let spot = |at: egui::Pos2| {
            let (x, y) = ((at.x - area.left()) / cell.x, (at.y - area.top()) / cell.y);
            (y.clamp(0., f32::from(self.size.0 - 1)) as u16, x.clamp(0., f32::from(self.size.1 - 1)) as u16)
        };
        if response.clicked() {
            self.selected = None;
        }
        if response.dragged_by(egui::PointerButton::Primary)
            && let (Some(from), Some(to)) = ui.input(|i| (i.pointer.press_origin(), i.pointer.latest_pos()))
        {
            self.selected = Some((spot(from), spot(to)));
        }
        let mut application = false;
        if let Ok(mut p) = self.screen.lock() {
            let screen = p.screen_mut();
            if response.hovered() {
                self.scroll += ui.input_mut(|i| std::mem::take(&mut i.smooth_scroll_delta.y)) / cell.y;
                let lines = self.scroll.trunc() as i32;
                self.scroll -= lines as f32;
                if lines != 0 {
                    self.selected = None;
                    screen.set_scrollback((screen.scrollback() as i32 + lines).max(0) as usize);
                }
            }
            application = screen.application_cursor();
            paint(&painter, area, screen, cell, &font, l, focused, self.selected.map(in_order));
        }
        response.context_menu(|ui| {
            for (name, usable) in
                [("Copy", self.selected.is_some()), ("Copy all on screen", true), ("Paste", self.exited.is_none())]
            {
                if ui.add_enabled(usable, egui::Button::new(name)).clicked() {
                    if name == "Paste" {
                        self.focus = true;
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                    } else {
                        ui.ctx().copy_text(self.words(name != "Copy"));
                    }
                    ui.close();
                }
            }
        });
        let mut copied = focused && self.selected.is_some() && ui.input(|i| i.events.contains(&egui::Event::Copy));
        if copied {
            ui.ctx().copy_text(self.words(false));
            self.selected = None;
        }
        if let Some(exit) = &self.exited {
            let words = painter.layout_no_wrap(exit.clone(), FontId::proportional(13.), l.soft);
            let at = Align2::RIGHT_BOTTOM.align_size_within_rect(words.size(), area);
            painter.rect_filled(at.expand2(vec2(10., 5.)), 9., l.raised);
            painter.galley(at.min, words, l.soft);
        }
        if interactive && self.exited.is_none() {
            self.take_dropped(ui, rect, focused);
        }
        if focused && self.exited.is_none() {
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    id,
                    egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true },
                )
            });
            let (events, held) = ui.input(|i| (i.events.clone(), i.modifiers));
            for event in events {
                let bytes = match event {
                    // That Ctrl+C copied the selection, so it doesn't also interrupt the program.
                    egui::Event::Copy if std::mem::take(&mut copied) => continue,
                    // On a Mac, Option types symbols such as # and €.
                    egui::Event::Text(s) if held.alt && !MAC => format!("\x1b{s}").into_bytes(),
                    egui::Event::Text(s) => s.into_bytes(),
                    egui::Event::Paste(s) => {
                        self.paste(&s);
                        continue;
                    }
                    // The program reads the picture itself. Claude Code listens for Alt+V on Windows, the others for Ctrl+V.
                    egui::Event::PasteImage(_) if !self.helper && cfg!(windows) => b"\x1bv".to_vec(),
                    egui::Event::PasteImage(_) => vec![22],
                    // Cmd+C and Cmd+X. On a Mac, Ctrl+C and Ctrl+X arrive as keys.
                    egui::Event::Copy | egui::Event::Cut if MAC => continue,
                    egui::Event::Copy => vec![3],
                    egui::Event::Cut => vec![24],
                    egui::Event::Key { key: egui::Key::V, pressed: true, modifiers: m, .. } if m.ctrl && m.shift && !m.alt => {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                        continue;
                    }
                    egui::Event::Key { key, pressed: true, modifiers, .. } => match key_bytes(key, modifiers, application) {
                        Some(bytes) => bytes,
                        None => continue,
                    },
                    _ => continue,
                };
                self.selected = None;
                self.send(bytes);
            }
        }
    }
}

/// Waits for closed tabs to finish closing.
pub fn finish() {
    let closing = CLOSING.lock().map(|mut c| std::mem::take(&mut *c)).unwrap_or_default();
    for work in closing {
        let _ = work.join();
    }
}

fn in_order((a, b): (Spot, Spot)) -> (Spot, Spot) {
    if a <= b { (a, b) } else { (b, a) }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.stop();
    }
}

fn key_bytes(key: egui::Key, m: egui::Modifiers, application: bool) -> Option<Vec<u8>> {
    use egui::Key::*;
    if m.mac_cmd {
        // What Mac terminals send for the start and end of the line, and for deleting back to its start.
        return match key {
            ArrowLeft => Some(vec![1]),
            ArrowRight => Some(vec![5]),
            Backspace => Some(vec![21]),
            _ => None,
        };
    }
    if m.ctrl && (A..=Z).contains(&key) {
        // Elsewhere these two arrive as copy and paste instead.
        if matches!(key, C | V) && !m.alt && !MAC {
            return None;
        }
        let code = key as u8 - A as u8 + 1;
        return Some(if m.alt { vec![27, code] } else { vec![code] });
    }
    // Ctrl, Alt or Shift with these keys is sent as a number after the key's own code.
    let held = 1 + u8::from(m.shift) + 2 * u8::from(m.alt) + 4 * u8::from(m.ctrl);
    let (code, end) = match key {
        ArrowUp => ("1", 'A'),
        ArrowDown => ("1", 'B'),
        ArrowRight => ("1", 'C'),
        ArrowLeft => ("1", 'D'),
        Home => ("1", 'H'),
        End => ("1", 'F'),
        Delete => ("3", '~'),
        PageUp => ("5", '~'),
        PageDown => ("6", '~'),
        _ => {
            let seq = match key {
                Enter if m.shift || m.alt => "\x1b\r",
                Enter => "\r",
                Escape => "\x1b",
                Backspace if m.ctrl => "\x17",
                Backspace if m.alt => "\x1b\x7f",
                Backspace => "\x7f",
                Tab if m.shift => "\x1b[Z",
                Tab => "\t",
                _ => return None,
            };
            return Some(seq.into());
        }
    };
    let seq = if held > 1 {
        format!("\x1b[{code};{held}{end}")
    } else if end == '~' {
        format!("\x1b[{code}~")
    } else if application && matches!(key, ArrowUp | ArrowDown | ArrowLeft | ArrowRight) {
        format!("\x1bO{end}")
    } else {
        format!("\x1b[{end}")
    };
    Some(seq.into_bytes())
}

fn colour(c: vt100::Color, default: Color32) -> Color32 {
    match c {
        vt100::Color::Default => default,
        vt100::Color::Rgb(r, g, b) => Color32::from_rgb(r, g, b),
        vt100::Color::Idx(i) if i < 16 => rgb([
            0x20232a, 0xf47778, 0x64ce9d, 0xe4b869, 0x729ef8, 0xbe94ec, 0x55c8da, 0xc7cbd2, 0x838b99, 0xff908c, 0x8ee8b2,
            0xffd385, 0x98baff, 0xd3a7ff, 0x84e2eb, 0xf6f7fb,
        ][i as usize]),
        vt100::Color::Idx(i) if i >= 232 => Color32::from_gray(8 + (i - 232) * 10),
        vt100::Color::Idx(i) => {
            let n = i - 16;
            let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            Color32::from_rgb(level(n / 36), level(n / 6 % 6), level(n % 6))
        }
    }
}
fn brightness(c: Color32) -> f32 {
    0.3 * f32::from(c.r()) + 0.59 * f32::from(c.g()) + 0.11 * f32::from(c.b())
}

/// Programs pick colours for a dark screen. On a light one, pale words are darkened but keep their colour.
fn readable(c: Color32) -> Color32 {
    let by = (105. / brightness(c).max(1.)).min(1.);
    let [r, g, b] = [c.r(), c.g(), c.b()].map(|v| (f32::from(v) * by) as u8);
    Color32::from_rgb(r, g, b)
}

#[allow(clippy::too_many_arguments)]
fn paint(
    painter: &egui::Painter,
    area: egui::Rect,
    s: &vt100::Screen,
    cell: egui::Vec2,
    font: &FontId,
    l: Look,
    focused: bool,
    selected: Option<(Spot, Spot)>,
) {
    let (rows, cols) = s.size();
    let on_light = brightness(l.card) > 128.;
    let pos = |y: u16, x: u16| area.min + vec2(x as f32 * cell.x, y as f32 * cell.y);
    for y in 0..rows {
        let mut run = String::new();
        let mut start = 0;
        let mut ink = l.ink;
        for x in 0..cols {
            let Some(c) = s.cell(y, x) else { continue };
            let (mut fg, mut bg) = (colour(c.fgcolor(), l.ink), colour(c.bgcolor(), l.card));
            if c.inverse() {
                std::mem::swap(&mut fg, &mut bg);
            }
            if c.dim() {
                fg = fg.lerp_to_gamma(bg, 0.35);
            }
            if selected.is_some_and(|(from, to)| (from..=to).contains(&(y, x))) {
                bg = bg.lerp_to_gamma(accent(), 0.45);
            }
            if on_light && bg == l.card {
                fg = readable(fg);
            }
            let at = pos(y, x);
            if bg != l.card {
                painter.rect_filled(egui::Rect::from_min_size(at, cell), 0., bg);
            }
            if c.underline() {
                painter.hline(at.x..=at.x + cell.x, at.y + cell.y - 1., Stroke::new(1., fg));
            }
            if fg != ink || c.is_wide_continuation() {
                if !run.trim().is_empty() {
                    painter.text(pos(y, start), Align2::LEFT_TOP, &run, font.clone(), ink);
                }
                run.clear();
                ink = fg;
                start = x;
            }
            if c.is_wide_continuation() {
                start = x + 1;
                continue;
            }
            if c.has_contents() {
                run.push_str(c.contents());
            } else {
                run.push(' ');
            }
        }
        if !run.trim().is_empty() {
            painter.text(pos(y, start), Align2::LEFT_TOP, run.trim_end(), font.clone(), ink);
        }
    }
    if focused && !s.hide_cursor() && s.scrollback() == 0 {
        let (y, x) = s.cursor_position();
        painter.rect_filled(egui::Rect::from_min_size(pos(y, x), vec2(2., cell.y)), 0., l.ink);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keys_and_terminal_screen() {
        let m = egui::Modifiers::default();
        assert_eq!(key_bytes(egui::Key::ArrowUp, m, true).unwrap(), b"\x1bOA");
        assert_eq!(key_bytes(egui::Key::ArrowDown, m, false).unwrap(), b"\x1b[B");
        assert_eq!(key_bytes(egui::Key::D, egui::Modifiers::CTRL, false).unwrap(), [4]);
        let with = |m: egui::Modifiers, key| String::from_utf8(key_bytes(key, m, true).unwrap()).unwrap();
        assert_eq!(with(egui::Modifiers::CTRL, egui::Key::ArrowLeft), "\x1b[1;5D");
        assert_eq!(with(egui::Modifiers::SHIFT, egui::Key::Delete), "\x1b[3;2~");
        assert_eq!(with(egui::Modifiers::CTRL | egui::Modifiers::ALT, egui::Key::D), "\x1b\x04");
        assert_eq!(with(m, egui::Key::Home), "\x1b[H");
        assert!(key_bytes(egui::Key::V, egui::Modifiers::ALT, false).is_none()); // sent as text instead
        assert_eq!(key_bytes(egui::Key::C, egui::Modifiers::CTRL, false), MAC.then(|| vec![3]));
        assert_eq!(key_bytes(egui::Key::V, egui::Modifiers::CTRL, false), MAC.then(|| vec![22]));
        assert_eq!(key_bytes(egui::Key::ArrowLeft, egui::Modifiers::MAC_CMD, false).unwrap(), [1]);
        assert!(key_bytes(egui::Key::Q, egui::Modifiers::MAC_CMD, false).is_none());
        assert_eq!(readable(Color32::BLACK), Color32::BLACK);
        assert!((100. ..106.).contains(&brightness(readable(rgb(0xF6F7FB)))));
        assert_eq!(in_order(((2, 1), (1, 9))), ((1, 9), (2, 1)));
        let mut p = vt100::Parser::new(5, 20, 32);
        p.process(b"old\r\x1b[2K\x1b[32mnew\x1b[0m");
        assert_eq!(p.screen().contents(), "new");
        assert_eq!(p.screen().cell(0, 0).unwrap().fgcolor(), vt100::Color::Idx(2));
    }

    #[test]
    fn console_fixture() {
        // Only when the test below starts it. The variable alone is also set when tests run inside a Shiftover tab.
        if std::env::var("SHIFTOVER_WINDOW").is_err() || !std::env::args().any(|a| a == "--exact") {
            return;
        }
        println!("fixture-ready");
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).unwrap();
        println!("answer={}", line.trim().to_uppercase());
    }

    fn wait(term: &Terminal, words: &str) {
        for _ in 0..400 {
            if term.words(true).contains(words) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("missing {words}: {}", term.words(true));
    }

    #[test]
    fn a_terminal_reads_and_writes() {
        let exe = std::env::current_exe().unwrap();
        let args = [exe.display().to_string(), "--exact".into(), "terminal::tests::console_fixture".into(), "--nocapture".into()];
        let (_, mut term) =
            Terminal::spawn(egui::Context::default(), "test", &args, exe.parent().unwrap().to_str().unwrap(), None, None)
                .unwrap();
        wait(&term, "fixture-ready");
        term.master.as_ref().unwrap().resize(size(28, 88)).unwrap();
        term.paste("hello");
        term.send(vec![13]);
        wait(&term, "answer=HELLO");
        for _ in 0..100 {
            if term.ended() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(term.exited.is_some() && term.master.is_none());
        assert!(term.words(true).contains("answer=HELLO"));
    }

    /// Closing a tab has to end what its program started too, and let go of the thread and memory behind it.
    #[test]
    fn closing_ends_everything_and_lets_go() {
        let folder = std::env::temp_dir().display().to_string();
        let args = if cfg!(windows) {
            ["cmd.exe", "/c", "ping -n 60 127.0.0.1"]
        } else {
            ["sh", "-c", "sleep 60 & echo 127.0.0.1; sleep 60; true"]
        };
        let args = args.map(str::to_owned);
        let (mut screens, mut programs) = (vec![], vec![]);
        for _ in 0..5 {
            let (_, term) = Terminal::spawn(egui::Context::default(), "test", &args, &folder, None, None).unwrap();
            wait(&term, "127.0.0.1");
            screens.push(Arc::downgrade(&term.screen));
            programs.extend(term.child.process_id());
        }
        finish();
        std::thread::sleep(Duration::from_millis(500));
        assert!(screens.iter().all(|s| s.upgrade().is_none()), "a closed tab is still in memory");
        assert_eq!(programs.len(), 5);
        #[cfg(target_os = "linux")]
        for process in programs {
            assert!(!std::path::Path::new(&format!("/proc/{process}")).exists(), "a closed tab is still in the process list");
        }
    }
}
