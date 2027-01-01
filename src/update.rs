//! Looks for a newer Shiftover and puts it in place of this one.
use crate::*;

/// This copy's version, which matches its release's tag without the "v".
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const PAGE: &str = "https://github.com/abyssdev0/shiftover/releases";
const FEED: &str = "https://api.github.com/repos/abyssdev0/shiftover/releases?per_page=20";

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    /// Where its program is.
    pub from: String,
    pub sha256: String,
}

/// Puts versions in order. A finished version comes after its betas.
fn order(version: &str) -> Option<([u64; 3], bool, String, u64)> {
    let (numbers, stage) = version.split_once('-').map_or((version, None), |(n, s)| (n, Some(s)));
    let parts: Vec<u64> = numbers.split('.').map(|n| n.parse().ok()).collect::<Option<_>>()?;
    let numbers = parts.try_into().ok()?;
    let Some(stage) = stage else { return Some((numbers, true, String::new(), 0)) };
    let (name, count) = stage.split_once('.').unwrap_or((stage, "0"));
    let known = !name.is_empty() && name.chars().all(|c| c.is_ascii_lowercase());
    known.then_some((numbers, false, name.to_owned(), count.parse().ok()?))
}

/// The newest release that's newer than `current`. Betas are only offered to someone already using one.
pub fn pick(releases: &Value, current: &str) -> Option<Release> {
    let mine = order(current)?;
    let found = releases.as_array()?.iter().filter_map(|release| {
        let version = text(release, "tag_name").trim_start_matches('v');
        let place = order(version)?;
        let wanted = release["draft"].as_bool() == Some(false) && place > mine && (place.1 || !mine.1);
        let file = list(release, "assets").iter().find(|a| text(a, "name") == "Shiftover.exe").filter(|_| wanted)?;
        let (from, sha256) = (text(file, "browser_download_url"), text(file, "digest").strip_prefix("sha256:")?);
        let safe = from.starts_with(&format!("{PAGE}/download/")) && is_sha256(sha256);
        safe.then(|| (place, Release { version: version.into(), from: from.into(), sha256: sha256.to_lowercase() }))
    });
    found.max_by(|a, b| a.0.cmp(&b.0)).map(|(_, release)| release)
}

fn is_sha256(hash: &str) -> bool {
    hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit())
}

/// A program that comes with Windows, so nothing else on the PC can take its place.
fn system(name: &str) -> Command {
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    quiet(PathBuf::from(windows).join("System32").join(name))
}

fn output(mut command: Command) -> Res<String> {
    let out = command.stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(clip(String::from_utf8_lossy(&out.stderr).trim(), 300));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Windows' own downloader, so the app needs no security library of its own. It refuses anything but HTTPS.
fn curl(address: &str, seconds: u32) -> Command {
    let mut command = system("curl.exe");
    command.args(["-q", "--fail", "--silent", "--show-error", "--location", "--proto", "=https", "--tlsv1.2"]);
    command.args(["--user-agent", "Shiftover", "--max-filesize", "200000000", "--max-time", &seconds.to_string(), address]);
    command
}

/// Asks GitHub for a newer version. Nothing about the user is sent.
pub fn check() -> Res<Option<Release>> {
    if !cfg!(windows) {
        return Ok(None);
    }
    let releases = output(curl(FEED, 30))?;
    Ok(pick(&serde_json::from_str(&releases).map_err(|e| e.to_string())?, VERSION))
}

fn fetch(release: &Release, to: &Path) -> Res<()> {
    let mut command = curl(&release.from, 900);
    command.arg("--output").arg(to);
    output(command).map(|_| ())
}

fn hash_of(file: &Path) -> Res<String> {
    let mut command = system("certutil.exe");
    command.arg("-hashfile").arg(file).arg("SHA256");
    let report = output(command)?;
    report.lines().map(|l| l.replace(' ', "").trim().to_lowercase()).find(|l| is_sha256(l)).ok_or("no checksum".into())
}

fn beside(exe: &Path, what: &str) -> PathBuf {
    let name = exe.file_stem().unwrap_or_default().to_string_lossy();
    exe.with_file_name(format!("{name}.{what}-{}.exe", unique()))
}

/// Downloads a release, checks it and swaps it with `exe`. This copy keeps running until it's closed.
pub fn install(release: &Release, exe: &Path) -> Res<()> {
    let new = beside(exe, "new");
    let done = fetch(release, &new).and_then(|()| {
        if hash_of(&new)? != release.sha256 {
            return Err("The download doesn't match its checksum.".into());
        }
        let mut command = quiet(&new);
        command.arg("--version");
        let start = Instant::now();
        let tried = run_with_input(command, "", || start.elapsed().as_secs() < 60).map_err(|e| e.to_string())?;
        if tried.out.trim() != release.version {
            return Err("The new version didn't start properly.".into());
        }
        swap(&new, exe)
    });
    if done.is_err() {
        let _ = fs::remove_file(&new);
    }
    done
}

/// Windows lets a running program be renamed but not replaced. If the second step fails, the first is undone.
pub fn swap(new: &Path, exe: &Path) -> Res<()> {
    let old = beside(exe, "old");
    fs::rename(exe, &old).map_err(|e| e.to_string())?;
    fs::rename(new, exe).map_err(|e| {
        let _ = fs::rename(&old, exe);
        e.to_string()
    })
}

/// Removes copies left by earlier updates. One that's still running stays until next time.
pub fn clean(exe: &Path) {
    let name = exe.file_stem().unwrap_or_default().to_string_lossy();
    let left = [format!("{name}.old-"), format!("{name}.new-")];
    for entry in exe.parent().and_then(|f| fs::read_dir(f).ok()).into_iter().flatten().flatten() {
        let file = entry.file_name().to_string_lossy().into_owned();
        if file.ends_with(".exe") && left.iter().any(|start| file.starts_with(start)) {
            let _ = fs::remove_file(entry.path());
        }
    }
}
