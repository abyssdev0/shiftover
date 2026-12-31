//! Windows notifications.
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

#[cfg(not(windows))]
pub fn show(title: &str, _body: &str, ctx: &egui::Context) {
    shiftover::log_error(&format!("notification: {title}"));
    ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Critical));
}
