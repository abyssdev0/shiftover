//! Run by Claude Code, not by you: the status line, hooks, and the helper-AI tool server.
use serde_json::{Value, json};
use shiftover::*;
use std::collections::HashSet;
use std::io::{BufRead, Read, Write};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// A helper that shows no sign of work for this long is stopped. One that keeps working has no limit.
/// Some tools print nothing until they finish, so this can't be short.
const QUIET_LIMIT: f64 = 60.0 * 60.0;

/// Notices when a helper has stopped getting anywhere.
struct Watch {
    started: f64,
    moved: f64,
    sign: String,
    /// What to tell the chat if this stopped the helper.
    why: Option<String>,
}

impl Watch {
    fn new(at: f64) -> Self {
        Self { started: at, moved: at, sign: String::new(), why: None }
    }

    /// `sign` is anything that changes while the helper works. Returns false once it should be stopped.
    fn go_on(&mut self, sign: String, cancelled: bool, at: f64) -> bool {
        if self.why.is_some() {
            return false;
        }
        if sign != self.sign {
            (self.sign, self.moved) = (sign, at);
        }
        if cancelled {
            self.why = Some("was cancelled".into());
        } else if at - self.moved >= QUIET_LIMIT {
            let minutes = |seconds: f64| (seconds / 60.0).round();
            self.why = Some(format!(
                "stopped after {} minutes, because it showed no progress for {} minutes. Any files it changed are still changed",
                minutes(at - self.started),
                minutes(QUIET_LIMIT)
            ));
        }
        self.why.is_none()
    }
}

fn read_stdin() -> Value {
    let mut bytes = vec![];
    let _ = std::io::stdin().read_to_end(&mut bytes);
    serde_json::from_slice(&bytes).unwrap_or_default()
}

fn statusline(account: &str) -> Res<()> {
    let data = read_stdin();
    let config = Config::load();
    let mut bits = vec![config.accounts.iter().find(|a| a.id == account).map_or(account, |a| &a.name).to_owned()];
    let readings = [
        (&data["rate_limits"]["five_hour"], "5h"),
        (&data["rate_limits"]["seven_day"], "week"),
        (&data["context_window"], "chat length"),
    ];
    bits.extend(readings.iter().filter_map(|(v, label)| Some(format!("{label} {:.0}%", v["used_percentage"].as_f64()?))));
    println!("{}", bits.join(" | "));
    on_statusline(account, &data, now())
}

/// The task goes in through stdin or a file, never on the command line, so nothing in it can run as a command.
/// Returns the command and what to type into it.
fn helper_command<'a>(helper: &Helper, task: &'a str, file: &std::path::Path) -> Res<(Command, &'a str)> {
    let Some(tool) = helpers::tool(&helper.kind) else {
        let program = helper.command.first().ok_or("This helper has no command.")?;
        let mut command = quiet(find_program(program)?);
        command.args(&helper.command[1..]);
        return Ok((command, task));
    };
    let mut command = quiet(find_program(tool.program)?);
    command.args(tool.run[usize::from(helper.edit)]);
    if tool.task == helpers::Task::File {
        std::fs::write(file, task).map_err(|e| e.to_string())?;
        command.arg(file);
        return Ok((command, ""));
    }
    Ok((command, task))
}

/// Runs a local model on its own thread, so the job stays live in the app and can be cancelled while the model is thinking.
fn run_local(
    helper: &Helper,
    project: &str,
    task: &str,
    log: jobs::Log,
    tick: &mut dyn FnMut(&str, u64) -> bool,
) -> Res<local::Answer> {
    let (send, receive) = std::sync::mpsc::channel();
    let (news, stop) = (Arc::new(Mutex::new((String::new(), 0))), Arc::new(AtomicBool::new(false)));
    let (helper, project, task, shared, halt) = (helper.clone(), project.to_owned(), task.to_owned(), news.clone(), stop.clone());
    std::thread::spawn(move || {
        let step = |doing: &str, tokens: u64| {
            log.append(format!("{doing}\n").as_bytes());
            if let Ok(mut news) = shared.lock() {
                *news = (doing.to_owned(), tokens);
            }
            !halt.load(Ordering::Relaxed)
        };
        let _ = send.send(local::run(&helper.url, &helper.api, &helper.model, helper.edit, project.as_ref(), &task, &step));
    });
    loop {
        match receive.recv_timeout(std::time::Duration::from_millis(500)) {
            Ok(answer) => return answer,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Err("the local agent stopped unexpectedly".into()),
            Err(_) => {}
        }
        let (doing, tokens) = news.lock().map(|n| n.clone()).unwrap_or_default();
        if !tick(&doing, tokens) {
            stop.store(true, Ordering::Relaxed);
            return Err("it was stopped".into());
        }
    }
}

fn run_helper(account: &str, args: &Value, cancelled: &dyn Fn() -> bool) -> (String, bool) {
    let config = Config::load();
    let helper = config.helpers.iter().find(|h| h.id == text(args, "helper"));
    let (Some(helper), task) = (helper, text(args, "task")) else { return ("Unknown helper.".into(), true) };
    if task.trim().is_empty() {
        return ("The task is empty.".into(), true);
    }
    if helper.kind == "local" && text(args, "model") == "list" {
        return match local::models(&helper.url, &helper.api) {
            Ok(have) => (format!("Models on {}: {}", helper.name, have.join(", ")), false),
            Err(error) => (format!("{} is offline: {error}", helper.name), true),
        };
    }
    let project = std::env::var("CLAUDE_PROJECT_DIR")
        .ok()
        .or_else(|| Some(std::env::current_dir().ok()?.to_string_lossy().into_owned()))
        .unwrap_or_default();
    let (id, started) = (unique(), now());
    let path = data_dir().join("jobs").join(format!("{id}.json"));
    let mut job = json!({"id": id, "helper": helper.id, "title": clip(text(args, "title"), 120), "account": account,
                         "project": project, "model": "", "effort": "", "status": "running", "started": started, "beat": started});
    let _ = write_json(&path, &job);
    let log = jobs::Log::start(path.with_extension("log"));
    if helper.kind == "local" {
        let have = match local::models(&helper.url, &helper.api) {
            Ok(have) => have,
            Err(error) => return finish(&path, job, &format!("{} is offline: {error}", helper.name), true),
        };
        let wanted = [text(args, "model"), &helper.model, have.first().map_or("", String::as_str)]
            .into_iter()
            .find(|m| !m.is_empty())
            .unwrap_or("");
        if !have.iter().any(|m| m == wanted) {
            return finish(
                &path,
                job,
                &format!("{} doesn't have a model called \"{wanted}\". It has: {}", helper.name, have.join(", ")),
                true,
            );
        }
        let mut helper = helper.clone();
        helper.model = wanted.to_owned();
        (job["model"], job["beat"]) = (json!(wanted), json!(now()));
        let _ = write_json(&path, &job);
        let helper = &helper;
        let mut watch = Watch::new(started);
        let result = run_local(helper, &project, task, log.clone(), &mut |doing, tokens| {
            if now() - num(&job, "beat") > 5.0 || text(&job, "doing") != doing {
                (job["beat"], job["doing"], job["tokens"]) = (json!(now()), json!(doing), json!(tokens));
                let _ = write_json(&path, &job);
            }
            watch.go_on(format!("{doing} {tokens}"), cancelled(), now())
        });
        if let Some(why) = watch.why {
            return stopped(&path, job, &format!("{} {why}.", helper.name));
        }
        let (answer, failed) = match result {
            Ok(answer) => {
                job["tokens"] = json!(answer.tokens);
                (answer.text, false)
            }
            Err(error) => (format!("{} failed: {error}", helper.name), true),
        };
        log.append(answer.as_bytes());
        return finish(&path, job, &answer, failed);
    }
    let file = path.with_extension("task.txt");
    let mut watch = Watch::new(started);
    let result = helper_command(helper, task, &file).and_then(|(mut command, input)| {
        command.current_dir(&project);
        run_logged(command, input, Some(log), |printed, header| {
            if jobs::reported(&mut job, header, helper.kind == "codex", false) || now() - num(&job, "beat") > 5.0 {
                job["beat"] = json!(now());
                let _ = write_json(&path, &job);
            }
            watch.go_on(printed.to_string(), cancelled(), now())
        })
        .map_err(|e| e.to_string())
    });
    let _ = std::fs::remove_file(&file);
    if let Ok(done) = &result {
        jobs::reported(&mut job, &done.err, helper.kind == "codex", true);
    }
    if let Some(why) = watch.why {
        let (out, err) = result.map(|done| (done.out, done.err)).unwrap_or_default();
        return stopped(&path, job, &format!("{} {why}.\n{}\n{}", helper.name, out.trim(), clip_end(&err, 2000)));
    }
    let (answer, failed) = match result {
        Ok(done) if done.ok && !done.out.trim().is_empty() => (done.out.trim().to_owned(), false),
        Ok(done) => (format!("{} failed.\n{}\n{}", helper.name, done.out.trim(), clip_end(&done.err, 2000)), true),
        Err(error) => (format!("{} couldn't start: {error}", helper.name), true),
    };
    finish(&path, job, &answer, failed)
}

fn finish(path: &std::path::Path, job: Value, answer: &str, failed: bool) -> (String, bool) {
    end(path, job, answer, if failed { "failed" } else { "done" })
}

fn stopped(path: &std::path::Path, job: Value, answer: &str) -> (String, bool) {
    end(path, job, answer, "stopped")
}

fn end(path: &std::path::Path, mut job: Value, answer: &str, status: &str) -> (String, bool) {
    job["status"] = json!(status);
    if status != "done" {
        // The rest of the reply can include the helper's output.
        let reason = answer.lines().next().unwrap_or_default();
        job["error"] = json!(clip(jobs::clean(reason).trim(), 500));
    }
    job["ended"] = json!(now());
    let _ = write_json(path, &job);
    (clip(answer, 60_000), status != "done")
}

#[test]
fn watch_keeps_only_the_reason() {
    let path = std::env::temp_dir().join(format!("job-{}.json", unique()));
    for status in ["failed", "stopped"] {
        let answer = "\x1b[31mStopped\x1b[0m.\nhelper output";
        assert_eq!(end(&path, json!({}), answer, status), (answer.into(), true));
        assert_eq!(read_json(&path).unwrap()["error"], "Stopped.");
    }
    std::fs::remove_file(path).unwrap();
}

fn tools() -> Value {
    let show = json!({"name": "show_tasks",
        "description": "Show the user your current task list. Send the whole list each time. Only use it if you have no built-in task or todo tool.",
        "inputSchema": {"type": "object", "required": ["tasks"], "properties": {"tasks": {"type": "array", "items": {
            "type": "object", "required": ["title", "status"], "properties": {"title": {"type": "string"},
            "status": {"type": "string", "enum": ["pending", "in_progress", "completed"]}}}}}}});
    let mut helpers = Config::load().helpers;
    helpers.retain(|h| helpers::tool(&h.kind).is_none_or(|t| find_program(t.program).is_ok()));
    if helpers.is_empty() {
        return json!([show]);
    }
    let about: Vec<_> = helpers
        .iter()
        .map(|h| {
            let access = if h.kind == "custom" {
                "custom program"
            } else if h.edit {
                "can edit files"
            } else {
                "read-only"
            };
            let kind = if h.kind == "local" { "free local models, best for small, clear tasks, " } else { "" };
            format!("{} = {} ({kind}{access})", h.id, h.name)
        })
        .collect();
    let ids: Vec<_> = helpers.iter().map(|h| &h.id).collect();
    json!([show, {"name": "ask_helper",
        "description": format!("Give a self-contained task to another AI working in this project folder. {}. It can't see this chat, \
                                so include everything it needs. Check its answer before using it.", about.join("; ")),
        "inputSchema": {"type": "object", "required": ["helper", "title", "task"], "properties": {
            "helper": {"type": "string", "enum": ids},
            "title": {"type": "string", "description": "A few words shown in the user's activity list"},
            "model": {"type": "string", "description": "Local helpers only. Leave out for the user's default, or send \"list\" to see the models available now."},
            "task": {"type": "string"}}}}])
}

/// A small MCP server: JSON-RPC, one message per line.
fn serve(account: &str) {
    let out = Arc::new(Mutex::new(std::io::stdout()));
    let cancelled = Arc::new(Mutex::new(HashSet::<String>::new()));
    let ended = Arc::new(AtomicBool::new(false));
    let mut working: Vec<std::thread::JoinHandle<()>> = vec![];
    let send = move |mut message: Value| {
        message["jsonrpc"] = json!("2.0");
        if let Ok(mut out) = out.lock() {
            let _ = writeln!(out, "{message}").and_then(|()| out.flush());
        }
    };
    for line in std::io::stdin().lock().split(b'\n').map_while(Result::ok) {
        let Ok(message) = serde_json::from_slice::<Value>(&line) else { continue };
        let (id, params) = (message["id"].clone(), message["params"].clone());
        let done = |answer: &str, failed: bool| json!({"content": [{"type": "text", "text": answer}], "isError": failed});
        match text(&message, "method") {
            "initialize" => send(json!({"id": id, "result": {
                "protocolVersion": params["protocolVersion"].as_str().unwrap_or("2025-06-18"), "capabilities": {"tools": {}},
                "serverInfo": {"name": "shiftover", "version": env!("CARGO_PKG_VERSION")},
                "instructions": "Use ask_helper when the user wants another AI involved, or for an independent review. The user watches \
                                 your task list live: for work with several steps, keep one, using show_tasks if you have no built-in \
                                 task tool. Update it as steps start and finish."}})),
            "ping" => send(json!({"id": id, "result": {}})),
            "tools/list" => send(json!({"id": id, "result": {"tools": tools()}})),
            "notifications/cancelled" => {
                cancelled.lock().map(|mut c| c.insert(params["requestId"].to_string())).ok();
            }
            // The hook records the list against the right chat, so there is nothing to do here.
            "tools/call" if text(&params, "name") == "show_tasks" => send(json!({"id": id, "result": done("Shown.", false)})),
            "tools/call" => {
                let (send, cancelled, ended, account) = (send.clone(), cancelled.clone(), ended.clone(), account.to_owned());
                working.retain(|w| !w.is_finished());
                working.push(std::thread::spawn(move || {
                    let key = id.to_string();
                    let stop = || ended.load(Ordering::Relaxed) || cancelled.lock().is_ok_and(|c| c.contains(&key));
                    let (answer, failed) = run_helper(&account, &params["arguments"], &stop);
                    if !stop() {
                        send(json!({"id": id, "result": done(&answer, failed)}));
                    }
                    cancelled.lock().map(|mut c| c.remove(&key)).ok();
                }));
            }
            _ if !id.is_null() => send(json!({"id": id, "error": {"code": -32601, "message": "Not supported"}})),
            _ => {}
        }
    }
    // The chat has closed. Stop its helpers too, or they'd carry on with nobody waiting for them.
    ended.store(true, Ordering::Relaxed);
    for w in working {
        let _ = w.join();
    }
}

/// Makes Windows end every helper this starts when this ends, even if this is ended by force.
#[cfg(windows)]
fn end_helpers_with_me() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateJobObjectW(security: *const u8, name: *const u16) -> isize;
        fn SetInformationJobObject(job: isize, class: i32, info: *const usize, size: u32) -> i32;
        fn AssignProcessToJobObject(job: isize, process: isize) -> i32;
        fn GetCurrentProcess() -> isize;
    }
    // JOBOBJECT_EXTENDED_LIMIT_INFORMATION is 144 bytes, with its flags 16 bytes in. The rest stays zero.
    const KILL_ON_CLOSE: usize = 0x2000;
    let mut info = [0usize; 18];
    info[2] = KILL_ON_CLOSE;
    // Safety: the sizes match, and the job is kept open on purpose until this program ends.
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job == 0
            || SetInformationJobObject(job, 9, info.as_ptr(), size_of_val(&info) as u32) == 0
            || AssignProcessToJobObject(job, GetCurrentProcess()) == 0
        {
            log_error("helpers: couldn't set them to end with the chat");
        }
    }
}

/// The same elsewhere. A small shell waits for this program to end in any way, then stops everything in its process group.
#[cfg(all(unix, not(target_os = "linux")))]
fn end_helpers_with_me() {
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;
    // SAFETY: plain system calls. In a tab this program already leads a group, and then the first one changes nothing.
    let group = unsafe {
        libc::setpgid(0, 0);
        libc::getpgrp()
    };
    let waiting = (group as u32 == std::process::id()).then(|| {
        quiet("/bin/sh")
            .args(["-c", "trap '' HUP INT TERM; read -r _; kill -s KILL -- \"-$0\"", &group.to_string()])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
    });
    match waiting {
        Some(Ok(shell)) => std::mem::forget(shell), // its input closes when this program ends
        _ => log_error("helpers: couldn't set them to end with the chat"),
    }
}

pub fn run() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() == 2 && args[1] == "--licenses" {
        println!(
            "{}\n{}\n{}",
            include_str!("../LICENSE"),
            include_str!("../assets/Inter-LICENSE.txt"),
            include_str!("../THIRD-PARTY-LICENSES.txt")
        );
        return;
    }
    if args.len() == 2 && args[1] == "--version" {
        return println!("{}", update::VERSION);
    }
    #[cfg(target_os = "linux")]
    if let [_, what] = args.as_slice()
        && let Some(done) = match what.as_str() {
            "--install" => Some(linux::install()),
            "--uninstall" => Some(linux::uninstall()),
            _ => None,
        }
    {
        match done {
            Ok(words) => return println!("{words}"),
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(1)
            }
        }
    }
    let [_, mode, account] = args.as_slice() else { return eprintln!("This is part of Shiftover. Start shiftover instead.") };
    #[cfg(target_os = "linux")]
    use linux::end_helpers_with_me;
    if matches!(mode.as_str(), "helpers" | "interactive") {
        end_helpers_with_me();
    }
    let result = match mode.as_str() {
        "helpers" => {
            serve(account);
            Ok(())
        }
        "interactive" => {
            #[cfg(windows)]
            if std::env::var_os("SHIFTOVER_APP").is_some() {
                unsafe extern "system" {
                    fn AttachConsole(pid: u32) -> i32;
                }
                // SAFETY: ATTACH_PARENT_PROCESS selects the tab's console host.
                unsafe {
                    AttachConsole(u32::MAX);
                }
            }
            println!("Send one task at a time. Type /exit to close.");
            let mut line = String::new();
            loop {
                print!("\n> ");
                let _ = std::io::stdout().flush();
                line.clear();
                if !matches!(std::io::stdin().read_line(&mut line),Ok(n) if n>0) || line.trim() == "/exit" {
                    break;
                }
                if line.trim().is_empty() {
                    continue;
                }
                let task = line.trim();
                let (answer, _) = run_helper("terminal", &json!({"helper":account,"task":task,"title":clip(task,80)}), &|| false);
                println!("{}", answer.replace('\x1b', ""));
            }
            Ok(())
        }
        "statusline" => statusline(account),
        "hook" => on_hook(account, &read_stdin(), now()),
        _ => Err(format!("unknown mode {mode}")),
    };
    if let Err(error) = result {
        log_error(&format!("{mode}: {error}"));
    } // tracking must never interrupt Claude's own work
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_helper_that_gets_nowhere_is_stopped() {
        let mut busy = Watch::new(0.0);
        for minute in 1..=600 {
            assert!(busy.go_on(minute.to_string(), false, f64::from(minute) * 60.0), "still working after {minute} minutes");
        }
        assert!(busy.go_on("600".into(), false, 659.0 * 60.0));
        assert!(!busy.go_on("600".into(), false, 660.0 * 60.0));
        assert!(busy.why.as_ref().unwrap().starts_with("stopped after 660 minutes"));
        assert!(!busy.go_on("late".into(), false, 661.0 * 60.0), "it's already being stopped");

        let mut silent = Watch::new(0.0);
        assert!(silent.go_on("0".into(), false, 1.0) && silent.go_on("0".into(), false, 16.0 * 60.0));
        let mut cancelled = Watch::new(0.0);
        assert!(!cancelled.go_on("1".into(), true, 1.0));
        assert_eq!(cancelled.why.as_deref(), Some("was cancelled"));
    }
}
