//! Desktop notifications.
use eframe::egui;

#[cfg(windows)]
pub fn show(title: &str, body: &str, ctx: &egui::Context) {
    use tauri_winrt_notification::{Sound, Toast};
    const ID: &str = "Shiftover";
    let (title, body, ctx) = (title.to_owned(), body.to_owned(), ctx.clone());
    std::thread::spawn(move || {
        // Windows shows this name on the notification. It's only written for the current user.
        let named = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
            .create_subkey(format!("Software\\Classes\\AppUserModelId\\{ID}"))
            .and_then(|(key, _)| key.set_value("DisplayName", &ID));
        let opener = ctx.clone();
        let shown = Toast::new(if named.is_ok() { ID } else { Toast::POWERSHELL_APP_ID })
            .title(&title)
            .text1(&body)
            .sound(Some(Sound::Reminder))
            .on_activated(move |_| {
                opener.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                opener.send_viewport_cmd(egui::ViewportCommand::Focus);
                opener.request_repaint();
                Ok(())
            })
            .show();
        if let Err(error) = shown {
            shiftover::log_error(&format!("notification: {error}"));
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Critical));
        }
    });
}

/// Through macOS's own script tool, because an app needs a paid Apple signature to be sure of showing its own.
#[cfg(target_os = "macos")]
pub fn show(title: &str, body: &str, ctx: &egui::Context) {
    const SCRIPT: &str = "on run argv
display notification (item 2 of argv) with title (item 1 of argv) sound name \"Glass\"
end run";
    let (title, body) = (title.to_owned(), body.to_owned());
    ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
    std::thread::spawn(move || {
        // The words are passed as data, never as part of the script.
        let shown = shiftover::quiet("/usr/bin/osascript").args(["-e", SCRIPT, "--", &title, &body]).output();
        let problem = match shown {
            Ok(out) if out.status.success() => return,
            Ok(out) => String::from_utf8_lossy(&out.stderr).trim().to_owned(),
            Err(error) => error.to_string(),
        };
        shiftover::log_error(&format!("notification: {problem}"));
    });
}

/// Uses the desktop's own `notify-send`. Older ones can't say when they're clicked, so those are asked again without that.
#[cfg(target_os = "linux")]
pub fn show(title: &str, body: &str, ctx: &egui::Context) {
    let plain = |words: &str| words.replace('&', "&amp;").replace('<', "&lt;");
    let (title, body, ctx) = (title.to_owned(), plain(body), ctx.clone());
    std::thread::spawn(move || {
        let send = |more: &[&str]| {
            let mut command = std::process::Command::new("notify-send");
            command.args(["--app-name=Shiftover", "--icon=shiftover", "--hint=string:desktop-entry:shiftover"]);
            command.args(["--hint=string:sound-name:message-new-instant"]).args(more).args(["--", &title, &body]);
            command.stdin(std::process::Stdio::null()).output().map_err(|e| e.to_string()).and_then(|done| {
                let words = |out: &[u8]| String::from_utf8_lossy(out).trim().to_owned();
                if done.status.success() { Ok(words(&done.stdout)) } else { Err(words(&done.stderr)) }
            })
        };
        match send(&["--action=default=Open"]).or_else(|_| send(&[])) {
            Ok(pressed) if pressed == "default" => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                ctx.request_repaint();
            }
            Ok(_) => {}
            Err(error) => {
                shiftover::log_error(&format!("notification: {error}"));
                ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Critical));
                ctx.request_repaint();
            }
        }
    });
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub fn show(title: &str, _body: &str, ctx: &egui::Context) {
    shiftover::log_error(&format!("notification: {title}"));
    ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Critical));
}
