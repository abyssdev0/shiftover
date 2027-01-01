use portable_pty::{PtySize, native_pty_system};
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::Duration;

const APP: &str = env!("CARGO_BIN_EXE_shiftover");

#[test]
fn standalone_status_and_hook() {
    let home = std::env::temp_dir().join(shiftover::unique());
    let run = |mode: &str, data: &[u8]| {
        let mut child = Command::new(APP)
            .args([mode, "one"])
            .env("SHIFTOVER_HOME", &home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(data).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap()
    };
    let line = run("statusline", br#"{"session_id":"demo","context_window":{"used_percentage":32}}"#);
    assert!(line.contains("Account 1 | chat length 32%"));
    run("hook", br#"{"session_id":"demo","hook_event_name":"Stop","last_assistant_message":"done"}"#);
    let state = shiftover::read_json(&home.join("sessions/demo.json")).unwrap();
    assert_eq!(state["state"], "idle");
    assert_eq!(state["context"], 32.0);
    std::fs::remove_dir_all(home).unwrap();
}

#[test]
fn standalone_helper_in_terminal() {
    let pair = native_pty_system().openpty(PtySize::default()).unwrap();
    let mut reader = pair.master.try_clone_reader().unwrap();
    let writer = pair.master.take_writer().unwrap();
    let mut cmd = shiftover::interactive_command(APP, "demo");
    cmd.env("SHIFTOVER_HOME", std::env::temp_dir().join(shiftover::unique()));
    let mut child = pair.slave.spawn_command(cmd).unwrap();
    drop(pair.slave);

    let (tx, rx) = std::sync::mpsc::channel();
    let shown = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let screen = shown.clone();
    std::thread::spawn(move || {
        let mut writer = Some(writer);
        let mut data = [0; 1024];
        let mut out = Vec::new();
        while let Ok(n) = reader.read(&mut data) {
            if n == 0 {
                break;
            }
            out.extend_from_slice(&data[..n]);
            // Answer the ConPTY cursor query just like the tab does.
            if out.ends_with(b"\x1b[6n")
                && let Some(writer) = &mut writer
            {
                writer.write_all(b"\x1b[1;1R").unwrap();
            }
            // Keep reading afterwards, like a tab does. On a Mac a program can't end until its last output has been read.
            *screen.lock().unwrap() = String::from_utf8_lossy(&out).into_owned();
            if String::from_utf8_lossy(&out).contains("Send one task")
                && let Some(writer) = writer.take()
            {
                let _ = tx.send(writer);
            }
        }
    });
    let mut input = rx.recv_timeout(Duration::from_secs(12)).unwrap_or_else(|_| {
        let _ = child.kill();
        panic!("No interactive prompt from the packaged GUI binary");
    });
    std::thread::sleep(Duration::from_secs(2));
    assert!(child.try_wait().unwrap().is_none(), "The tab ended while its helper was waiting for a task");
    input.write_all(b"/exit\r").unwrap();

    for _ in 0..100 {
        if let Some(exit) = child.try_wait().unwrap() {
            assert!(exit.success());
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    panic!("Helper did not close: {:?}", shown.lock().unwrap());
}

/// Claude Code may end the helper server by force. Its helpers can't be left running with nobody waiting for them.
#[cfg(unix)]
#[test]
fn helpers_end_when_their_server_is_killed() {
    let home = std::env::temp_dir().join(shiftover::unique());
    std::fs::create_dir_all(&home).unwrap();
    let note = home.join("pid");
    let nap = format!("echo $$ > '{}'; sleep 60; :", note.display());
    let helper = serde_json::json!({"id": "nap", "name": "nap", "kind": "custom", "command": ["sh", "-c", nap]});
    shiftover::write_json(&home.join("config.json"), &serde_json::json!({"project": home, "helpers": [helper]})).unwrap();
    let mut server = Command::new(APP)
        .args(["helpers", "one"])
        .env("SHIFTOVER_HOME", &home)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let ask = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "ask_helper", "arguments": {"helper": "nap", "title": "nap", "task": "nap"}}});
    writeln!(server.stdin.as_mut().unwrap(), "{ask}").unwrap();
    let wait = |done: &dyn Fn() -> bool| {
        (0..100).any(|_| {
            done() || {
                std::thread::sleep(Duration::from_millis(50));
                false
            }
        })
    };
    let pid = || std::fs::read_to_string(&note).unwrap_or_default().trim().to_owned();
    let alive = || Command::new("/bin/ps").args(["-p", &pid()]).stdout(Stdio::null()).status().unwrap().success();
    assert!(wait(&|| !pid().is_empty()), "the helper never started");
    assert!(alive());
    server.kill().unwrap();
    server.wait().unwrap();
    assert!(wait(&|| !alive()), "the helper is still running");
    std::fs::remove_dir_all(home).unwrap();
}
