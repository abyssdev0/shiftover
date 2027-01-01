//! What a Mac needs that Windows doesn't.
use crate::*;
use objc2::{MainThreadMarker, rc::Retained, sel};
use objc2_app_kit::NSApplication;
use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};

const MARK: &str = "shiftover-path:";

/// Apps opened from Finder or the Dock don't get the PATH set up in the user's shell, so `claude` and `node` can't be found.
/// This asks the shell for it. Call it before anything else has started.
pub fn use_shell_path() {
    let inherited = std::env::var("PATH").unwrap_or_default();
    // A terminal sets TERM, and has already given us the right PATH.
    let asked = if std::env::var_os("TERM").is_none() { ask_shell() } else { None };
    let path = join_paths(&[asked.as_deref().unwrap_or(""), &inherited], &home());
    // SAFETY: called first thing in main. Only threads that copy the shell's output may still be around, and they don't
    // read the environment.
    unsafe {
        std::env::set_var("PATH", path);
        if ["LC_ALL", "LC_CTYPE", "LANG"].iter().all(|name| std::env::var_os(name).is_none()) {
            std::env::set_var("LANG", "en_US.UTF-8"); // or accents and symbols turn into question marks
        }
    }
}

fn ask_shell() -> Option<String> {
    let shell = std::env::var_os("SHELL").unwrap_or_else(|| "/bin/zsh".into());
    let mut command = quiet(shell);
    command.args(["-l", "-i", "-c", &format!("echo; echo {MARK}; /usr/bin/printenv PATH")]).current_dir(home());
    let start = Instant::now();
    let done = run_with_input(command, "", || start.elapsed().as_secs() < 8).ok()?;
    path_in(&done.out)
}

/// Shells can print greetings of their own, so the PATH is the line after the mark.
fn path_in(out: &str) -> Option<String> {
    let mut lines = out.lines().skip_while(|l| l.trim() != MARK);
    lines.next()?;
    lines.next().map(str::trim).filter(|l| l.starts_with('/')).map(str::to_owned)
}

/// Each folder once, in order, followed by the usual places for command-line tools.
fn join_paths(paths: &[&str], home: &Path) -> String {
    let usual = [".local/bin", ".bun/bin", ".npm-global/bin"].map(|p| home.join(p).to_string_lossy().into_owned());
    let system = ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin", "/usr/sbin", "/sbin"].map(str::to_owned);
    let given = paths.iter().flat_map(|p| p.split(':')).map(str::to_owned);
    let mut all: Vec<String> = vec![];
    for folder in given.chain(usual).chain(system) {
        if folder.starts_with('/') && !all.contains(&folder) {
            all.push(folder);
        }
    }
    all.join(":")
}

/// Makes Cmd+Q ask first when terminals are open, like the window's close button. macOS would end the app at once.
pub fn quit_asks_first() {
    let Some(main) = MainThreadMarker::new() else { return };
    let Some(menu) = NSApplication::sharedApplication(main).mainMenu() else { return };
    let Some(menu) = menu.itemAtIndex(0).and_then(|item| item.submenu()) else { return };
    for place in 0..menu.numberOfItems() {
        if let Some(item) = menu.itemAtIndex(place)
            && item.action() == Some(sel!(terminate:))
        {
            // SAFETY: every window has performClose:, which takes the sender like any menu action.
            unsafe { item.setAction(Some(sel!(performClose:))) };
        }
    }
}

/// macOS slows down apps nobody is looking at. That would hold up usage checks, alerts and handovers. The Mac can still sleep.
pub fn stay_awake_in_background() {
    let why = NSString::from_str("Tracking open chats");
    let activity: Retained<_> = NSProcessInfo::processInfo()
        .beginActivityWithOptions_reason(NSActivityOptions::UserInitiatedAllowingIdleSystemSleep, &why);
    std::mem::forget(activity); // it lasts as long as the app does
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shells_path_is_found_among_greetings() {
        let out = format!("Welcome /back\n\n{MARK}\n/opt/homebrew/bin:/usr/bin\nbye\n");
        assert_eq!(path_in(&out).as_deref(), Some("/opt/homebrew/bin:/usr/bin"));
        assert_eq!(path_in("zsh: no such thing"), None);
        assert_eq!(path_in(&format!("{MARK}\n")), None);
        let path = join_paths(&["/a:/usr/bin", "/usr/bin:relative:/b"], Path::new("/Users/me"));
        assert!(path.starts_with("/a:/usr/bin:/b:/Users/me/.local/bin:"), "{path}");
        assert_eq!(path.matches("/usr/bin").count(), 1);
    }

    #[test]
    fn a_real_shell_answers() {
        assert!(ask_shell().is_some_and(|p| p.contains("/usr/bin")));
    }
}
