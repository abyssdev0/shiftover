//! Local calendar days and incremental counts from Claude Code logs.
use crate::{Account, DAY, Window, expand, history, home, list, month_and_day, text};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// Local date in days since 1970.
pub type Day = i64;

fn january(year: i64) -> Day {
    let y = year - 1;
    365 * y + y / 4 - y / 100 + y / 400 - 719162
}

fn year(day: Day) -> i64 {
    let y = 1970 + (day as f64 / 365.2425).floor() as i64;
    y + i64::from(day >= january(y + 1)) - i64::from(day < january(y))
}

pub fn iso(day: Day) -> String {
    let (m, d) = month_and_day(day);
    format!("{}-{m:02}-{d:02}", year(day))
}
pub fn short(day: Day) -> String {
    let (m, d) = month_and_day(day);
    let month = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][m as usize - 1];
    format!("{d} {month}")
}
pub fn monday(day: Day) -> Day {
    day - (day + 3).rem_euclid(7)
}
pub fn weekday(day: Day) -> &'static str {
    ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"][(day - monday(day)) as usize]
}

fn timestamp(s: &str) -> Option<i64> {
    let y = s.get(..4)?.parse::<i64>().ok()?;
    let part = |i| s.get(i..i + 2)?.parse::<i64>().ok();
    let (m, d, h, min, sec) = (part(5)?, part(8)?, part(11)?, part(14)?, part(17)?);
    if !(1970..=9999).contains(&y)
        || !(1..=12).contains(&m)
        || !(1..=31).contains(&d)
        || !(0..24).contains(&h)
        || !(0..60).contains(&min)
        || !(0..60).contains(&sec)
    {
        return None;
    }
    let leap = m > 2 && january(y + 1) - january(y) == 366;
    let day = january(y) + [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334][m as usize - 1] + i64::from(leap) + d - 1;
    (month_and_day(day) == (m, d)).then_some(day * 86400 + h * 3600 + min * 60 + sec)
}

pub fn local_day(seconds: i64) -> Day {
    local(seconds).0
}

/// "Mon 4 Jan, 1pm", to the nearest minute.
pub fn moment(seconds: f64) -> String {
    let (day, minutes) = local((seconds / 60.0).round() as i64 * 60);
    let (hour, minute) = (minutes / 60, minutes % 60);
    let clock = if minute == 0 { String::new() } else { format!(":{minute:02}") };
    format!("{} {}, {}{clock}{}", weekday(day), short(day), (hour + 11) % 12 + 1, if hour < 12 { "am" } else { "pm" })
}

/// The local day, and the minutes since its midnight.
#[cfg(windows)]
fn local(seconds: i64) -> (Day, i64) {
    type SystemTime = [u16; 8];
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SystemTimeToTzSpecificLocalTime(zone: *const std::ffi::c_void, utc: *const SystemTime, local: *mut SystemTime) -> i32;
    }
    let day = seconds.div_euclid(86400);
    let (m, d) = month_and_day(day);
    let t = seconds.rem_euclid(86400);
    let utc = [year(day) as u16, m as u16, 0, d as u16, (t / 3600) as u16, (t / 60 % 60) as u16, (t % 60) as u16, 0];
    let mut local = [0; 8];
    // SYSTEMTIME is eight WORDs. Null selects this PC's time zone.
    if unsafe { SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) } == 0 {
        return (day, t / 60);
    }
    let change = match i64::from(local[3]) - d {
        ..=-2 => 1,
        2.. => -1,
        delta => delta,
    };
    (day + change, i64::from(local[4]) * 60 + i64::from(local[5]))
}

#[cfg(unix)]
fn local(seconds: i64) -> (Day, i64) {
    let at = seconds as _;
    // SAFETY: both pointers live through the call and all zeros is a valid tm.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&at, &mut tm).is_null() {
            return (seconds.div_euclid(86400), seconds.rem_euclid(86400) / 60);
        }
        (january(1900 + i64::from(tm.tm_year)) + i64::from(tm.tm_yday), i64::from(tm.tm_hour * 60 + tm.tm_min))
    }
}

pub fn projected_full(w: Window, at: f64) -> Option<f64> {
    let start = w.resets - 7.0 * DAY;
    let elapsed = at - start;
    if elapsed < DAY / 2.0 || !(5.0..100.0).contains(&w.used) {
        return None;
    }
    let full = start + elapsed * 100.0 / w.used;
    (full < w.resets).then_some(full)
}

pub fn model_name(raw: &str) -> String {
    let Some(id) = raw.strip_prefix("claude-") else { return raw.into() };
    let mut words = id.split('[').next().unwrap_or(id).split('-').collect::<Vec<_>>();
    if words.last().is_some_and(|s| s.len() == 8 && s.parse::<u32>().is_ok()) {
        words.pop();
    }
    for family in ["Opus", "Fable", "Haiku", "Sonnet"] {
        if let Some(i) = words.iter().position(|s| s.eq_ignore_ascii_case(family)) {
            words.remove(i);
            if words.is_empty() {
                return family.into();
            }
            if words.iter().all(|w| w.parse::<u32>().is_ok()) {
                return format!("{family} {}", words.join("."));
            }
        }
    }
    raw.into()
}

#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub struct Counts {
    pub input: u64,
    pub output: u64,
    pub write: u64,
    pub read: u64,
    pub requests: u64,
    pub prompts: u64,
}
impl Counts {
    pub fn total(self) -> u64 {
        self.input + self.output + self.write + self.read
    }
    fn merge(&mut self, other: Self) {
        self.input = self.input.max(other.input);
        self.output = self.output.max(other.output);
        self.write = self.write.max(other.write);
        self.read = self.read.max(other.read);
    }
}
impl std::ops::AddAssign for Counts {
    fn add_assign(&mut self, other: Self) {
        self.input += other.input;
        self.output += other.output;
        self.write += other.write;
        self.read += other.read;
        self.requests += other.requests;
        self.prompts += other.prompts;
    }
}

#[derive(Default)]
struct Log {
    size: u64,
    offset: u64,
    replies: HashMap<String, (Day, String, Counts)>,
    prompts: HashMap<String, Day>,
    tools: HashMap<String, (Day, String)>,
}

impl Log {
    fn record(&mut self, line: &Value, first: Day) {
        let Some(at) = timestamp(text(line, "timestamp")) else { return };
        let day = local_day(at);
        if day < first {
            return;
        }
        if text(line, "type") == "user" {
            let id = text(line, "uuid");
            if !id.is_empty() && history::typed(line).is_some() {
                self.prompts.insert(id.into(), day);
            }
            return;
        }
        let msg = &line["message"];
        let (id, model, u) = (text(msg, "id"), text(msg, "model"), &msg["usage"]);
        if text(line, "type") != "assistant" || id.is_empty() || model == "<synthetic>" || !u.is_object() {
            return;
        }
        let count = |k: &str| u[k].as_u64().filter(|n| u32::try_from(*n).is_ok()).unwrap_or_default();
        let counts = Counts {
            input: count("input_tokens"),
            output: count("output_tokens"),
            write: count("cache_creation_input_tokens"),
            read: count("cache_read_input_tokens"),
            requests: 1,
            prompts: 0,
        };
        let entry = self.replies.entry(id.into()).or_insert_with(|| (day, model_name(model), counts));
        entry.0 = entry.0.min(day);
        entry.2.merge(counts);
        for part in list(msg, "content") {
            let (id, name) = (text(part, "id"), text(part, "name"));
            if text(part, "type") == "tool_use" && !id.is_empty() && !name.is_empty() {
                self.tools.insert(id.into(), (day, name.into()));
            }
        }
    }

    fn read(&mut self, path: &Path, size: u64, first: Day, active: &dyn Fn() -> bool) -> std::io::Result<()> {
        if size < self.size {
            *self = Self::default();
        }
        self.size = size;
        if size == self.offset {
            return Ok(());
        }
        let mut reader = BufReader::new(File::open(path)?);
        reader.seek(SeekFrom::Start(self.offset))?;
        let mut bytes = Vec::new();
        while active() {
            bytes.clear();
            let n = reader.read_until(b'\n', &mut bytes)?;
            if bytes.last() != Some(&b'\n') {
                break;
            }
            self.offset += n as u64;
            if let Ok(raw) = std::str::from_utf8(&bytes)
                && (raw.contains("\"usage\"") || raw.contains("\"user\""))
                && let Ok(line) = serde_json::from_str(raw)
            {
                self.record(&line, first);
            }
        }
        Ok(())
    }
}

fn linked(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.is_symlink()
    }
}

#[derive(Default)]
pub struct Scanner {
    logs: HashMap<PathBuf, Log>,
}

#[derive(Default)]
struct Daily {
    prompts: u64,
    models: BTreeMap<String, Counts>,
    tools: HashMap<String, u64>,
}

#[derive(Default)]
pub struct Data {
    days: BTreeMap<(Day, String), Daily>,
}

impl Scanner {
    pub fn scan(&mut self, accounts: &[Account], today: Day) -> Data {
        self.scan_while(accounts, today, || true).unwrap()
    }

    /// Preserve offsets even when the user leaves the page mid-scan.
    pub fn scan_while(&mut self, accounts: &[Account], today: Day, active: impl Fn() -> bool) -> Option<Data> {
        let first = today - 31;
        // Allow a day for local midnight on either side of UTC.
        let cutoff = std::time::UNIX_EPOCH + std::time::Duration::from_secs((first - 1).max(0) as u64 * 86400);
        let mut data = Data::default();
        let mut keep = HashMap::new();
        for account in accounts {
            let base = if account.dir.is_empty() { home().join(".claude") } else { expand(&account.dir) };
            if crate::on_network(&base.to_string_lossy()) {
                continue;
            }
            // The account's own folder may be a link, but nothing inside it is followed out.
            let Ok(root) = fs::canonicalize(base.join("projects")) else { continue };
            let mut pending = vec![root];
            let mut paths = Vec::new();
            while let Some(path) = pending.pop() {
                if !active() {
                    self.logs.extend(keep);
                    return None;
                }
                let Ok(meta) = fs::symlink_metadata(&path) else { continue };
                if linked(&meta) {
                    continue;
                }
                if meta.is_dir() {
                    pending.extend(fs::read_dir(path).into_iter().flatten().flatten().map(|e| e.path()));
                } else if meta.is_file()
                    && path.extension().is_some_and(|ext| ext == "jsonl")
                    && meta.modified().is_ok_and(|t| t >= cutoff)
                {
                    let mut log = self.logs.remove(&path).unwrap_or_default();
                    let _ = log.read(&path, meta.len(), first, &active);
                    log.replies.retain(|_, (d, _, _)| *d >= first);
                    log.tools.retain(|_, (d, _)| *d >= first);
                    log.prompts.retain(|_, d| *d >= first);
                    keep.insert(path.clone(), log);
                    paths.push(path);
                }
            }
            // Merge borrowed ids across forks without retaining a second copy.
            let mut replies = HashMap::new();
            let mut prompts = HashMap::new();
            let mut tools = HashMap::new();
            for path in paths {
                let log = &keep[&path];
                for (id, (day, model, counts)) in &log.replies {
                    let row = replies.entry(id).or_insert((*day, model, *counts));
                    row.0 = row.0.min(*day);
                    row.2.merge(*counts);
                }
                prompts.extend(log.prompts.iter());
                tools.extend(log.tools.iter());
            }
            for (day, model, counts) in replies.into_values() {
                if day >= first {
                    *data.days.entry((day, account.id.clone())).or_default().models.entry(model.clone()).or_default() += counts;
                }
            }
            for &day in prompts.into_values() {
                if day >= first {
                    data.days.entry((day, account.id.clone())).or_default().prompts += 1;
                }
            }
            for (day, name) in tools.into_values() {
                if *day >= first {
                    *data.days.entry((*day, account.id.clone())).or_default().tools.entry(name.clone()).or_default() += 1;
                }
            }
        }
        self.logs = keep;
        active().then_some(data)
    }
}

#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub enum Period {
    #[default]
    Seven,
    Weeks,
    Thirty,
}
impl Period {
    pub fn label(self) -> &'static str {
        match self {
            Self::Seven => "7 days",
            Self::Weeks => "4 weeks",
            Self::Thirty => "30 days",
        }
    }
    pub fn first(self, today: Day) -> Day {
        match self {
            Self::Seven => today - 6,
            Self::Weeks => monday(today) - 21,
            Self::Thirty => today - 29,
        }
    }
}

#[derive(Default)]
pub struct Summary {
    pub tiles: [Counts; 4],
    pub total: Counts,
    pub bars: Vec<BTreeMap<String, u64>>,
    pub models: Vec<(String, u64)>,
    pub tools: Vec<(String, u64)>,
}

impl Data {
    fn selected<'a>(&'a self, filter: &'a str) -> impl Iterator<Item = (Day, &'a str, &'a Daily)> {
        self.days
            .iter()
            .filter(move |((_, id), _)| filter.is_empty() || id == filter)
            .map(|((day, id), v)| (*day, id.as_str(), v))
    }

    pub fn summary(&self, filter: &str, period: Period, today: Day) -> Summary {
        let first = period.first(today);
        let week = monday(today);
        let step = if period == Period::Weeks { 7 } else { 1 };
        let mut result = Summary::default();
        result.bars.resize_with(((today - first) / step + 1) as usize, BTreeMap::new);
        let mut models = BTreeMap::<String, u64>::new();
        let mut tools = BTreeMap::<String, u64>::new();
        for (day, _, daily) in self.selected(filter) {
            if day > today {
                continue;
            }
            let mut counts = Counts { prompts: daily.prompts, ..Counts::default() };
            for (name, &c) in &daily.models {
                counts += c;
                if day >= first {
                    *models.entry(name.clone()).or_default() += c.total();
                    *result.bars[((day - first) / step) as usize].entry(name.clone()).or_default() += c.total();
                }
            }
            let matches = [day == today, day == today - 1, day >= week, (week - 7..week).contains(&day)];
            for (tile, yes) in result.tiles.iter_mut().zip(matches) {
                if yes {
                    *tile += counts;
                }
            }
            if day >= first {
                result.total += counts;
                for (name, n) in &daily.tools {
                    *tools.entry(name.clone()).or_default() += n;
                }
            }
        }
        result.models = models.into_iter().collect();
        result.tools = tools.into_iter().collect();
        for list in [&mut result.models, &mut result.tools] {
            list.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        }
        result.tools.truncate(6);
        result
    }

    pub fn csv(&self, accounts: &[Account], filter: &str, period: Period, today: Day) -> String {
        use std::fmt::Write;
        let mut out = String::from("date,account,model,input,output,cache write,cache read,total,requests\r\n");
        for (day, id, daily) in self.selected(filter) {
            if !(period.first(today)..=today).contains(&day) {
                continue;
            }
            let Some(i) = accounts.iter().position(|a| a.id == id) else { continue };
            let account = field(&accounts[i].name, &format!("Account {}", i + 1));
            for (model, c) in &daily.models {
                let _ = write!(
                    out,
                    "{},{account},{},{},{},{},{},{},{}\r\n",
                    iso(day),
                    field(model, "Unknown"),
                    c.input,
                    c.output,
                    c.write,
                    c.read,
                    c.total(),
                    c.requests
                );
            }
        }
        out
    }
}

fn field(name: &str, fallback: &str) -> String {
    let name = if name.trim_start_matches('@').contains(['@', '/', '\\']) { fallback } else { name };
    let guard =
        if name.trim_start().starts_with(['=', '+', '-', '@']) || name.starts_with(['\t', '\r', '\n']) { "'" } else { "" };
    format!("\"{guard}{}\"", name.replace('"', "\"\""))
}

#[test]
fn monday_rolls_the_tiles_and_bars() {
    let mut data = Data::default();
    let today = 19723;
    for age in [0, 1, 7, 8, 21, 22, 29, 30] {
        let day = data.days.entry((today - age, "one".into())).or_default();
        day.models.insert("Fable".into(), Counts { input: 1, ..Counts::default() });
    }
    let weeks = data.summary("", Period::Weeks, today);
    assert_eq!(weeks.tiles.map(Counts::total), [1, 1, 1, 2]);
    assert_eq!(weeks.bars.iter().map(|b| b["Fable"]).collect::<Vec<_>>(), [1, 1, 2, 1]);
    assert_eq!(data.summary("", Period::Seven, today).total.total(), 2);
    assert_eq!(data.summary("", Period::Thirty, today).total.total(), 7);
    assert_eq!(timestamp("2024-01-01T00:00:00.000Z"), Some(today * 86400));
    assert_eq!(timestamp("2023-12-31T23:59:59Z"), Some(today * 86400 - 1));
}

#[test]
fn safe_spreadsheet_cells() {
    for name in ["=1", "+1", "-1", "@name", "  =1"] {
        assert!(field(name, "Account").starts_with("\"'"));
    }
    for name in ["name@example.invalid", "/folder/file", "folder\\file"] {
        assert_eq!(field(name, "Account"), "\"Account\"");
    }
}

#[test]
fn says_when_in_words() {
    let midnight = (19723 * 86400) as f64;
    let at_noon = (0..1440).map(|m| midnight + f64::from(m) * 60.0).find(|t| local(*t as i64).1 == 720).unwrap();
    let day = short(local_day(at_noon as i64));
    assert!(moment(at_noon).ends_with(&format!("{day}, 12pm")), "{}", moment(at_noon));
    assert!(moment(at_noon + 65.0 * 60.0).ends_with("1:05pm"));
    assert_eq!(short(19723), "1 Jan");
}
