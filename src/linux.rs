//! What Linux needs and Windows does by itself: ending whole process trees, finding programs, and the app menu entry.
use crate::*;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;

const ICON: &[u8] = include_bytes!("../assets/icon.png");
/// Set on everything a helper server starts, so its guard can find them even after they lose their parent.
const MARK: &str = "SHIFTOVER_GUARD";

/// Every process as (its number, its parent, its session).
fn processes() -> Vec<(i32, i32, i32)> {
    let read = |entry: fs::DirEntry| {
        let process = entry.file_name().to_str()?.parse().ok()?;
        let stat = fs::read_to_string(entry.path().join("stat")).ok()?;
        // The name comes first and can contain anything, so start after its closing bracket.
        let mut rest = stat.rsplit_once(')')?.1.split_whitespace();
        if matches!(rest.next()?, "Z" | "X") {
            return None;
        }
        let (parent, _, session) = (rest.next()?.parse().ok()?, rest.next()?, rest.next()?.parse().ok()?);
        Some((process, parent, session))
    };
    fs::read_dir("/proc").into_iter().flatten().flatten().filter_map(read).collect()
}

/// A program, everything below it, and everything else in its session. Each tab has a session of its own.
fn family(top: i32, all: &[(i32, i32, i32)]) -> Vec<i32> {
    let mut found: Vec<i32> = all.iter().filter(|p| p.0 == top || p.2 == top).map(|p| p.0).collect();
    let mut next = 0;
    while let Some(&parent) = found.get(next) {
        next += 1;
        let more: Vec<i32> = all.iter().filter(|p| p.1 == parent && !found.contains(&p.0)).map(|p| p.0).collect();
        found.extend(more);
    }
    found
}

fn signal(process: i32, signal: i32) {
    // Safety: this only sends a signal. 1 and below would reach far more than one program.
    if process > 1 {
        unsafe { libc::kill(process, signal) };
    }
}

/// Pauses them all first, so none can start another while the rest are being ended.
fn end_all(members: impl Fn() -> Vec<i32>) {
    let me = std::process::id() as i32;
    let mut paused: Vec<i32> = vec![];
    for _ in 0..20 {
        let new: Vec<i32> = members().into_iter().filter(|p| *p != me && !paused.contains(p)).collect();
        if new.is_empty() {
            break;
        }
        new.iter().for_each(|p| signal(*p, libc::SIGSTOP));
        paused.extend(new);
    }
    paused.iter().for_each(|p| signal(*p, libc::SIGKILL));
}

pub fn stop_all_of(process: u32) {
    let Ok(top) = i32::try_from(process) else { return };
    if top > 1 {
        end_all(|| family(top, &processes()));
    }
}

/// Clears away a stopped program, which otherwise stays in the process list until the app closes.
pub fn reap(process: u32) {
    let Ok(process) = i32::try_from(process) else { return };
    for _ in 0..100 {
        // Safety: a null status is allowed, and this never waits for any other program.
        if process <= 1 || unsafe { libc::waitpid(process, std::ptr::null_mut(), libc::WNOHANG) } != 0 {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Starts a program without waiting for it, and clears it away when it ends.
pub fn start(mut command: Command) -> io::Result<()> {
    let mut child = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Ends every helper this starts when this ends, even if this is ended by force. Call it before starting any thread.
pub fn end_helpers_with_me() {
    let mark = format!("{MARK}={}", unique());
    let mut pipe = [0; 2];
    // Safety: nothing else is running yet, so changing the environment and forking are both fine. The copy made by the fork
    // only waits for this program's end of the pipe to close, which the system does however this program ends.
    unsafe {
        if libc::pipe2(pipe.as_mut_ptr(), libc::O_CLOEXEC) != 0 {
            return log_error("helpers: couldn't set them to end with the chat");
        }
        std::env::set_var(MARK, &mark[MARK.len() + 1..]);
        match libc::fork() {
            0 => {}
            -1 => return log_error("helpers: couldn't set them to end with the chat"),
            _ => {
                libc::close(pipe[0]); // the other end stays open on purpose
                return;
            }
        }
        for stop in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP, libc::SIGQUIT, libc::SIGTSTP] {
            libc::signal(stop, libc::SIG_IGN);
        }
        for shared in [0, 1, 2, pipe[1]] {
            libc::close(shared);
        }
        let mut byte = 0u8;
        while libc::read(pipe[0], (&raw mut byte).cast(), 1) < 0
            && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted
        {}
    }
    let marked = |process: &i32| {
        fs::read(format!("/proc/{process}/environ")).is_ok_and(|all| all.split(|b| *b == 0).any(|one| one == mark.as_bytes()))
    };
    end_all(|| processes().into_iter().map(|p| p.0).filter(marked).collect());
    std::process::exit(0);
}

/// How far this PC's clock is behind UTC now, in seconds.
pub fn behind_utc() -> Option<f64> {
    let at = now() as libc::time_t;
    // Safety: zeroes are a valid `tm`, and both pointers last for the whole call.
    let mut local: libc::tm = unsafe { std::mem::zeroed() };
    (!unsafe { libc::localtime_r(&at, &mut local) }.is_null()).then_some(-(local.tm_gmtoff as f64))
}

pub fn can_run(file: &Path) -> bool {
    fs::metadata(file).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// Apps opened from the menu don't get the folders a terminal adds to PATH, where `claude`, `node` and others often are.
/// Asks the user's own shell for them. Call it before starting any thread.
pub fn find_programs_like_a_terminal() {
    use std::io::IsTerminal;
    let mut folders = if io::stdin().is_terminal() { vec![] } else { shell_folders() };
    folders.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()));
    folders.extend([".local/bin", ".npm-global/bin", ".bun/bin", ".cargo/bin"].map(|f| home().join(f)));
    let mut seen = HashSet::new();
    folders.retain(|f| f.is_absolute() && seen.insert(f.clone()));
    if let Ok(path) = std::env::join_paths(folders) {
        // Safety: no other thread has started yet.
        unsafe { std::env::set_var("PATH", path) };
    }
}

fn shell_folders() -> Vec<PathBuf> {
    const AROUND: &str = "__shiftover_path__";
    let shell = std::env::var_os("SHELL").unwrap_or_else(|| "/bin/sh".into());
    let mut command = Command::new(shell);
    // `env` prints PATH the same way whichever shell this is.
    command.args(["-i", "-l", "-c", &format!("echo {AROUND}; env; echo {AROUND}")]).current_dir(home());
    // Safety: setsid is allowed here. It keeps an interactive shell away from any terminal this was started in.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        })
    };
    let begun = Instant::now();
    let Ok(done) = run_with_input(command, "", || begun.elapsed().as_secs() < 5) else { return vec![] };
    let found = done.out.split(AROUND).nth(1).and_then(|all| all.lines().find_map(|l| l.strip_prefix("PATH=")));
    found.map(|path| std::env::split_paths(path).collect()).unwrap_or_default()
}

/// Asks the desktop over D-Bus with the `gdbus` tool, which most desktops have. None if it can't answer.
fn ask_desktop(to: &str, at: &str, method: &str, with: &[&str]) -> Option<String> {
    let mut command = Command::new("gdbus");
    command.args(["call", "--session", "--timeout", "3", "--dest", to, "--object-path", at, "--method", method]).args(with);
    let out = command.stdin(Stdio::null()).stderr(Stdio::null()).output().ok().filter(|o| o.status.success())?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Whether the desktop is set to light. None if it has no preference.
pub fn light_desktop() -> Option<bool> {
    let answer = ask_desktop(
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Settings.Read",
        &["org.freedesktop.appearance", "color-scheme"],
    )?;
    light(&answer)
}

/// 1 is dark and 2 is light. GNOME answers 0 for its usual light look.
fn light(answer: &str) -> Option<bool> {
    let number = answer.split("uint32 ").nth(1)?.chars().next()?;
    matches!(number, '0'..='2').then_some(number != '1')
}

/// Opens a file's folder with the file picked out, or just the folder if the file manager can't do that.
pub fn show_in_folder(file: &Path) {
    let file = file.to_owned();
    std::thread::spawn(move || {
        let place = format!("['{}']", file_address(&file));
        let (to, at) = ("org.freedesktop.FileManager1", "/org/freedesktop/FileManager1");
        if ask_desktop(to, at, "org.freedesktop.FileManager1.ShowItems", &[&place, ""]).is_none() {
            let mut command = Command::new("xdg-open");
            command.arg(file.parent().unwrap_or(&file));
            let _ = start(command);
        }
    });
}

/// A file:// address, with everything but plain characters written as %XX.
fn file_address(file: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let plain = |b: &u8| b.is_ascii_alphanumeric() || b"/-_.~".contains(b);
    let path = file.as_os_str().as_bytes().iter();
    path.fold("file://".to_owned(), |all, b| if plain(b) { all + &char::from(*b).to_string() } else { format!("{all}%{b:02X}") })
}

/// Where `--install` puts things: the program, its menu entry and its icon.
fn places(home: &Path, data: &Path) -> [PathBuf; 3] {
    [
        home.join(".local/bin/Shiftover"),
        data.join("applications/shiftover.desktop"),
        data.join("icons/hicolor/256x256/apps/shiftover.png"),
    ]
}

/// The folder for this user's app data, as the desktop sees it.
pub fn user_data() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home().join(".local/share"))
}

/// Adds Shiftover to this user's app menu. Nothing needs an administrator.
pub fn install() -> Res<String> {
    install_in(&home(), &user_data(), &my_exe()?)
}

fn install_in(home: &Path, data: &Path, from: &Path) -> Res<String> {
    let [program, menu, icon] = places(home, data);
    if program.to_string_lossy().contains([' ', '"', '\\', '$', '`', '%']) {
        return Err(format!("Shiftover can't run from {}, because of a space or symbol in the path.", program.display()));
    }
    let error = |e: io::Error| format!("Couldn't install Shiftover: {e}");
    for file in [&program, &menu, &icon] {
        fs::create_dir_all(file.parent().unwrap_or(home)).map_err(error)?;
    }
    if fs::canonicalize(from).ok() != fs::canonicalize(&program).ok() {
        // A running program can't be written over, but its name can be given to a new file.
        let new = program.with_file_name(format!("Shiftover.new-{}", unique()));
        let done = fs::copy(from, &new)
            .and_then(|_| fs::set_permissions(&new, fs::Permissions::from_mode(0o755)))
            .and_then(|()| fs::rename(&new, &program));
        if done.is_err() {
            let _ = fs::remove_file(&new);
        }
        done.map_err(error)?;
    }
    fs::write(&icon, ICON).map_err(error)?;
    fs::write(&menu, menu_entry(&program)).map_err(error)?;
    Ok(format!("Shiftover is in your app menu. The program is {}.", program.display()))
}

/// The window's class is the program's file name. Naming it here gives the window this entry's icon in the dock.
fn menu_entry(program: &Path) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=Shiftover\nComment=Hand over your Claude Code work without starting again\n\
         Exec={}\nIcon=shiftover\nTerminal=false\nCategories=Development;\nStartupWMClass=Shiftover\n",
        program.display()
    )
}

/// Takes away what `install` added. Settings and handover sheets stay.
pub fn uninstall() -> Res<String> {
    uninstall_in(&home(), &user_data())
}

fn uninstall_in(home: &Path, data: &Path) -> Res<String> {
    for file in places(home, data) {
        if let Err(e) = fs::remove_file(&file)
            && e.kind() != io::ErrorKind::NotFound
        {
            return Err(format!("Couldn't remove {}: {e}", file.display()));
        }
    }
    Ok(format!("Shiftover is removed. Your settings are still in {}.", data.join("Shiftover").display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_family_is_everything_below_and_in_the_session() {
        let all = [(10, 1, 10), (11, 10, 10), (12, 11, 12), (13, 1, 10), (14, 13, 14), (20, 1, 20), (21, 20, 20)];
        let mut found = family(10, &all);
        found.sort_unstable();
        assert_eq!(found, [10, 11, 12, 13, 14]);
        assert!(family(99, &all).is_empty());
        let me = std::process::id() as i32;
        assert!(processes().iter().any(|p| p.0 == me && p.1 > 0));
    }

    #[test]
    fn stopping_ends_children_too() {
        let mut child = Command::new("sh").args(["-c", "sleep 61 & sleep 62; true"]).spawn().unwrap();
        let top = child.id() as i32;
        let below = || family(top, &processes());
        for _ in 0..100 {
            if below().len() == 3 {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let members = below();
        assert_eq!(members.len(), 3);
        stop_all_of(child.id());
        child.wait().unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert!(processes().iter().all(|p| !members.contains(&p.0)));
    }

    #[test]
    fn reads_the_desktops_answer() {
        assert_eq!(light("(<<uint32 1>>,)"), Some(false));
        assert_eq!(light("(<<uint32 2>>,)"), Some(true));
        assert_eq!(light("(<<uint32 0>>,)"), Some(true));
        assert_eq!(light("()"), None);
        assert_eq!(file_address(Path::new("/a b/it's.png")), "file:///a%20b/it%27s.png");
    }

    #[test]
    fn installs_and_removes_cleanly() {
        let home = std::env::temp_dir().join(unique());
        let data = home.join("data");
        fs::create_dir_all(&home).unwrap();
        let from = home.join("downloaded");
        fs::write(&from, "program").unwrap();
        install_in(&home, &data, &from).unwrap();
        let [program, menu, icon] = places(&home, &data);
        assert!(can_run(&program) && icon.is_file());
        install_in(&home, &data, &program).unwrap(); // again, from the installed copy
        assert_eq!(fs::read_to_string(&program).unwrap(), "program");
        assert!(fs::read_to_string(&menu).unwrap().contains(&format!("Exec={}\n", program.display())));
        uninstall_in(&home, &data).unwrap();
        uninstall_in(&home, &data).unwrap();
        assert!(!program.exists() && !menu.exists() && !icon.exists() && from.exists());
        fs::remove_dir_all(home).unwrap();
    }
}
