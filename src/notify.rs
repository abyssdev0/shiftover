//! Notifications from Windows or macOS.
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

#[cfg(not(any(windows, target_os = "macos")))]
pub fn show(title: &str, _body: &str, ctx: &egui::Context) {
    shiftover::log_error(&format!("notification: {title}"));
    ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Critical));
}
