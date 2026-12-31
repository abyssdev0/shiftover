//! A separate pseudoconsole and bounded screen history per tab.
use super::*;
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use std::io::{Read, Write};

pub struct Terminal {
    pub number: usize,
    pub owner: String,
    pub project: String,
    pub helper: bool,
    pub child: Box<dyn portable_pty::Child + Send + Sync>,
    master: Box<dyn MasterPty + Send>,
    screen: Arc<Mutex<vt100::Parser>>,
    input: Sender<Vec<u8>>,
    draft: String,
    focus: bool,
    size: (u16, u16),
    scroll: f32,
    pub exited: Option<String>,
}

fn size(rows: u16, cols: u16) -> PtySize {
    PtySize { rows, cols, pixel_width: 0, pixel_height: 0 }
}

fn command(args: &[String], project: &str, account: Option<&Account>, window: &str) -> CommandBuilder {
    let mut cmd = CommandBuilder::new(&args[0]);
    cmd.args(&args[1..]);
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
    ) -> Res<(String, Self)> {
        if !std::path::Path::new(project).is_dir() {
            return Err("Choose a project folder first.".into());
        }
        let id = unique();
        let pair = native_pty_system().openpty(size(32, 100)).map_err(|e| e.to_string())?;
        let mut reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
        let mut writer = pair.master.take_writer().map_err(|e| e.to_string())?;
        let child = pair
            .slave
            .spawn_command(command(args, project, account, &id))
            .map_err(|e| format!("Could not open the terminal: {e}"))?;
        drop(pair.slave);
        let screen = Arc::new(Mutex::new(vt100::Parser::new(32, 100, 2500)));
        let parser = screen.clone();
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
                master: pair.master,
                screen,
                input,
                draft: String::new(),
                focus: true,
                size: (32, 100),
                scroll: 0.,
                exited: None,
            },
        ))
    }

    pub fn stop(&mut self) {
        if self.exited.is_none() {
            let _ = self.child.kill();
            self.exited = Some("Closed".into());
        }
    }
    fn send(&self, bytes: Vec<u8>) {
        if let Ok(mut p) = self.screen.lock() {
            p.screen_mut().set_scrollback(0);
        }
        let _ = self.input.send(bytes);
    }
    fn paste(&self, s: &str, submit: bool) {
        let bracket = self.screen.lock().is_ok_and(|p| p.screen().bracketed_paste());
        let clean = s.replace("\r\n", "\n").replace(['\r', '\x1b', '\0'], "");
        let mut bytes = if bracket { format!("\x1b[200~{clean}\x1b[201~") } else { clean.replace('\n', "\r") };
        if submit {
            bytes.push('\r');
        }
        self.send(bytes.into_bytes());
    }
    pub fn show(&mut self, ui: &mut Ui, accent: Color32, interactive: bool) {
        let l = look(ui);
        let (w, h) = (ui.available_width(), (ui.available_height() - 65.).max(130.));
        let (rect, response) = ui.allocate_exact_size(vec2(w, h), Sense::click());
        let id = response.id;
        if interactive && (self.focus || response.clicked()) {
            response.request_focus();
            self.focus = false;
        }
        let focused = interactive && response.has_focus();
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 12., l.card);
        painter.rect_stroke(rect, 12., Stroke::new(1., if focused { accent } else { l.line }), egui::StrokeKind::Inside);
        let area = rect.shrink(12.);
        let font = FontId::monospace(if w < 630. { 12. } else { 14. });
        let cell = ui.ctx().fonts_mut(|f| vec2(f.glyph_width(&font, 'M'), f.row_height(&font).ceil() + 1.));
        let (rows, cols) =
            ((area.height() / cell.y).floor().clamp(4., 200.) as u16, (area.width() / cell.x).floor().clamp(10., 400.) as u16);
        if self.size != (rows, cols) && self.master.resize(size(rows, cols)).is_ok() {
            self.size = (rows, cols);
            if let Ok(mut p) = self.screen.lock() {
                p.screen_mut().set_size(rows, cols);
            }
        }
        let mut application = false;
        if let Ok(mut p) = self.screen.lock() {
            let screen = p.screen_mut();
            if response.hovered() {
                self.scroll += ui.input_mut(|i| std::mem::take(&mut i.smooth_scroll_delta.y)) / cell.y;
                let lines = self.scroll.trunc() as i32;
                self.scroll -= lines as f32;
                if lines != 0 {
                    screen.set_scrollback((screen.scrollback() as i32 + lines).max(0) as usize);
                }
            }
            application = screen.application_cursor();
            paint(&painter, area, screen, cell, &font, l, focused);
        }
        if focused && self.exited.is_none() {
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    id,
                    egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true },
                )
            });
            for event in ui.input(|i| i.events.clone()) {
                match event {
                    egui::Event::Text(s) => self.send(s.into_bytes()),
                    egui::Event::Paste(s) => self.paste(&s, false),
                    egui::Event::Copy => self.send(vec![3]),
                    egui::Event::Key { key, pressed: true, modifiers, .. } => {
                        if let Some(bytes) = key_bytes(key, modifiers, application) {
                            self.send(bytes);
                        }
                    }
                    _ => (),
                }
            }
        }
        ui.add_space(3.);
        ui.horizontal(|ui| {
            if let Some(exit) = &self.exited {
                ui.label(plain(exit, 13., l.soft));
            } else {
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut self.draft)
                        .id_salt("reply")
                        .hint_text("Reply in this session…")
                        .font(FontId::proportional(14.))
                        .margin(Margin::symmetric(12, 9))
                        .desired_width((ui.available_width() - 195.).max(60.)),
                );
                let submit = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (button(ui, "Send", Some(accent)) || submit) && !self.draft.trim().is_empty() {
                    let draft = std::mem::take(&mut self.draft);
                    self.paste(&draft, true);
                    edit.request_focus();
                }
                if button(ui, "Esc", None) {
                    self.send(vec![27]);
                    response.request_focus();
                }
            }
            if button(ui, "Copy", None)
                && let Ok(p) = self.screen.lock()
            {
                ui.ctx().copy_text(p.screen().contents());
            }
        });
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.stop();
    }
}

fn key_bytes(key: egui::Key, m: egui::Modifiers, application: bool) -> Option<Vec<u8>> {
    use egui::Key::*;
    if m.ctrl && (A..=Z).contains(&key) {
        if matches!(key, C | V) {
            return None;
        }
        return Some(vec![key as u8 - A as u8 + 1]);
    }
    let seq = match key {
        Enter if m.shift => "\x1b\r",
        Enter => "\r",
        Escape => "\x1b",
        Backspace => "\x7f",
        Tab if m.shift => "\x1b[Z",
        Tab => "\t",
        ArrowUp => "\x1b[A",
        ArrowDown => "\x1b[B",
        ArrowRight => "\x1b[C",
        ArrowLeft => "\x1b[D",
        Delete => "\x1b[3~",
        Home => "\x1b[H",
        End => "\x1b[F",
        PageUp => "\x1b[5~",
        PageDown => "\x1b[6~",
        _ => return None,
    };
    if application && matches!(key, ArrowUp | ArrowDown | ArrowRight | ArrowLeft) {
        return Some(seq.replace('[', "O").into_bytes());
    }
    Some(seq.as_bytes().to_vec())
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
fn paint(painter: &egui::Painter, area: egui::Rect, s: &vt100::Screen, cell: egui::Vec2, font: &FontId, l: Look, focused: bool) {
    let (rows, cols) = s.size();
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
        let mut p = vt100::Parser::new(5, 20, 32);
        p.process(b"old\r\x1b[2K\x1b[32mnew\x1b[0m");
        assert_eq!(p.screen().contents(), "new");
        assert_eq!(p.screen().cell(0, 0).unwrap().fgcolor(), vt100::Color::Idx(2));
    }

    #[cfg(windows)]
    #[test]
    fn console_fixture() {
        if std::env::var("SHIFTOVER_WINDOW").is_err() {
            return;
        }
        println!("fixture-ready");
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).unwrap();
        println!("answer={}", line.trim().to_uppercase());
    }

    #[cfg(windows)]
    #[test]
    fn windows_terminal_reads_and_writes() {
        let exe = std::env::current_exe().unwrap();
        let args = [exe.display().to_string(), "--exact".into(), "terminal::tests::console_fixture".into(), "--nocapture".into()];
        let (_, term) =
            Terminal::spawn(egui::Context::default(), "test", &args, exe.parent().unwrap().to_str().unwrap(), None).unwrap();
        let wait = |words: &str| {
            for _ in 0..200 {
                if term.screen.lock().unwrap().screen().contents().contains(words) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            panic!("missing {words}: {}", term.screen.lock().unwrap().screen().contents());
        };
        wait("fixture-ready");
        term.master.resize(size(28, 88)).unwrap();
        term.paste("hello", true);
        wait("answer=HELLO");
    }
}
