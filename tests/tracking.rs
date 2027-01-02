use serde_json::{Value, json};
use shiftover::*;
use std::sync::Once;

const T: f64 = 1_800_000_000.0;

fn setup() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let dir = std::env::temp_dir().join(format!("shiftover-{}", unique()));
        unsafe { std::env::set_var("SHIFTOVER_HOME", dir) }; // runs once, before any test reads it
    });
}

fn status(id: &str, account: &str, week: f64, context: f64, at: f64) {
    setup();
    let limit = json!({"used_percentage": week, "resets_at": T + 9000.0});
    on_statusline(
        account,
        &json!({"session_id": id, "transcript_path": "/t.jsonl", "workspace": {"project_dir": "/p"},
        "context_window": {"used_percentage": context}, "rate_limits": {"five_hour": limit, "seven_day": limit}}),
        at,
    )
    .unwrap();
}

fn hook(id: &str, account: &str, event: &str, extra: Value, at: f64) {
    setup();
    let mut data = json!({"session_id": id, "hook_event_name": event, "cwd": "/p"});
    data.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    on_hook(account, &data, at).unwrap();
}

fn sessions(account: &str) -> Vec<Value> {
    load_sessions(1e6, T + 100.0).into_iter().filter(|s| text(s, "account") == account).collect()
}

#[test]
fn idle_chat_cannot_overwrite_newer_usage() {
    status("u1", "ua", 30.0, 1.0, T);
    status("u2", "ua", 60.0, 1.0, T + 10.0);
    status("u1", "ua", 30.0, 1.0, T + 20.0);
    assert_eq!(account_usage("ua", &sessions("ua"), T + 30.0).week.unwrap().used, 60.0);
    assert_eq!(account_usage("ua", &sessions("ua"), T + 9001.0).week.unwrap().used, 0.0);
}

#[test]
fn late_background_hook_does_not_undo_stop() {
    hook("l", "la", "Stop", json!({"last_assistant_message": "done"}), T + 5.0);
    hook("l", "la", "PreToolUse", json!({"tool_name": "Bash", "tool_input": {"command": "x"}}), T + 4.0);
    assert_eq!(text(&sessions("la")[0], "state"), "idle");
}

#[test]
fn tasks_from_both_kinds_of_tool() {
    let post = |tool: &str, input: Value, reply: Value, at| {
        hook("t", "ta", "PostToolUse", json!({"tool_name": tool, "tool_input": input, "tool_response": reply}), at)
    };
    post("TaskCreate", json!({"subject": "Fix"}), json!({"task": {"id": "1"}}), T);
    post("TaskUpdate", json!({"taskId": "1", "status": "completed"}), json!({}), T + 1.0);
    assert_eq!(tasks_of(&sessions("ta")[0]), [("Fix".into(), "completed".into())]);
    post(
        LIST_TOOL,
        json!({"tasks": [{"title": "A", "status": "in_progress"}, {"title": "B", "status": "pending"}]}),
        json!({}),
        T + 2.0,
    );
    assert_eq!(tasks_of(&sessions("ta")[0])[1], ("B".into(), "pending".into()));
}

#[test]
fn many_hooks_at_once_lose_nothing() {
    setup();
    let threads: Vec<_> = (0..20)
        .map(|i| {
            std::thread::spawn(move || {
                hook("c", "ca", "PostToolUse", json!({"tool_name": "Write", "tool_input": {"file_path": format!("f{i}")}}), T)
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    assert_eq!(list(&sessions("ca")[0], "files").len(), 20);
}

#[test]
fn unsafe_session_id_is_ignored() {
    hook("../evil", "ea", "Stop", json!({}), T);
    assert!(sessions("ea").is_empty());
}

#[test]
fn handover_waits_only_for_eligible_turns() {
    let mut config = Config { auto_fresh: true, ..Config::default() };
    let chat = json!({"id":"s", "account":"one", "state":"working", "context":config.context_at});
    let waits = |s: &Value| fresh_waiting(&config, s, &|_| 5., &|_| false);
    assert!(waits(&chat));
    for (field, value, expected) in [
        ("state", json!("waiting"), true),
        ("state", json!("idle"), false),
        ("state", json!("closed"), false),
        ("context", json!(config.context_at - 1.), false),
        ("account", json!("missing"), false),
        ("unwatched", json!(true), false),
        ("limit_hit", json!(true), false),
    ] {
        let mut changed = chat.clone();
        changed[field] = value;
        assert_eq!(waits(&changed), expected, "{field}");
    }
    assert!(!fresh_waiting(&config, &chat, &|_| config.limit_at, &|_| false));
    assert!(!fresh_waiting(&config, &chat, &|_| 5., &|id| id == "s"));
    config.auto_fresh = false;
    assert!(!fresh_waiting(&config, &chat, &|_| 5., &|_| false));
}

#[test]
fn switch_offer_and_automatic_fresh_chat() {
    hook("s", "one", "UserPromptSubmit", json!({"prompt": "go"}), T);
    status("s", "one", 5.0, 70.0, T);
    let mut config = Config { auto_fresh: true, ..Config::default() };
    let none = |_: &str| false;
    let low = |_: &str| 5.0;
    assert!(fresh_due(&config, &sessions("one"), &low, &none, T + 20.0).is_none(), "still working");
    hook("s", "one", "Stop", json!({}), T + 1.0);
    let s = sessions("one");
    assert!(fresh_due(&config, &s, &low, &none, T + 20.0).is_some());
    assert!(fresh_due(&config, &s, &low, &|_| true, T + 20.0).is_none(), "only once per chat");
    config.auto_fresh = false;
    assert!(fresh_due(&config, &s, &low, &none, T + 20.0).is_none());
    let one_full = |id: &str| if id == "one" { 92.0 } else { 5.0 };
    assert_eq!(limit_offer(&config, &s, &one_full, &|_| true, &none).unwrap().1.id, "two");
    assert!(limit_offer(&config, &s, &one_full, &none, &none).is_none(), "nobody else is signed in");
    let target = |usage: &dyn Fn(&str) -> f64, ready: &dyn Fn(&str) -> bool| {
        handover_target(&config, "one", usage, ready).map(|a| a.id.clone())
    };
    assert_eq!(target(&low, &|_| true).as_deref(), Some("two"), "another account comes first");
    assert_eq!(target(&low, &none).as_deref(), Some("one"), "the same account when no other is signed in");
    assert_eq!(target(&|_| 95.0, &|_| true), None, "nobody has room");
    assert!(limit_offer(&config, &s, &low, &|_| true, &none).is_none());
    assert!(limit_offer(&config, &s, &|_| 95.0, &|_| true, &none).is_none());
}

#[test]
fn sheet_without_claude_is_small_and_complete() {
    let mut prompts = vec![json!("Build login")];
    prompts.extend(vec![json!("é".repeat(1200)); 7]);
    let s = json!({"prompts": prompts, "last_reply": "y".repeat(3000), "transcript": "/t.jsonl", "files": ["a.py"],
        "tasks": {"1": {"title": "Tests", "status": "pending"}, "2": {"title": "Old one", "status": "completed"}}});
    let sheet = build_sheet(&s, "", "");
    for wanted in ["Build login", "Tests", "a.py", "/t.jsonl"] {
        assert!(sheet.contains(wanted), "{wanted}");
    }
    assert!(!sheet.contains("Old one") && sheet.chars().count() < 9400);
}

#[test]
fn accounts_keep_separate_logins() {
    let env = |dir: &str| {
        let mut c = std::process::Command::new("x");
        use_account(&mut c, &Account { id: "a".into(), name: "a".into(), dir: dir.into() });
        c.get_envs()
            .map(|(k, v)| (k.to_string_lossy().into_owned(), v.map(|v| v.to_string_lossy().into_owned())))
            .collect::<std::collections::HashMap<_, _>>()
    };
    assert_eq!(env("")["ANTHROPIC_API_KEY"], None);
    assert_eq!(env("")["CLAUDE_CONFIG_DIR"], None);
    assert!(env("~/.two")["CLAUDE_CONFIG_DIR"].as_ref().unwrap().ends_with(".two"));
}

#[test]
fn codex_usage_survives_a_broken_line() {
    let home = std::env::temp_dir().join(format!("codex-{}", unique()));
    let day = home.join("sessions/2026/12/30");
    std::fs::create_dir_all(&day).unwrap();
    let line = json!({"payload": {"rate_limits": {"primary": {"used_percent": 7, "window_minutes": 300, "resets_at": T + 5.0},
        "secondary": {"used_percent": 23, "window_minutes": 10080, "resets_at": T + 5.0}, "credits": null}}});
    std::fs::write(day.join("rollout-a.jsonl"), format!("{line}\n{{broken \"rate_limits\"\n")).unwrap();
    let usage = codex_usage(Some(home), T);
    assert_eq!((usage.five.unwrap().used, usage.week.unwrap().used), (7.0, 23.0));
}

#[test]
fn commands_split_and_accounts_are_distinct() {
    assert_eq!(split_command(r#"ollama run "my model" C:\x"#), ["ollama", "run", "my model", r"C:\x"]);
    let mut config = Config::default();
    config.add_account("Work");
    config.add_account("Spare");
    assert_ne!(config.accounts[2].dir, config.accounts[3].dir);
    config.add_helper("All", "custom");
    assert_eq!(config.helpers[2].id, "all2");
}

#[test]
fn unknown_effort_or_model_is_never_passed_on() {
    setup();
    let base = std::env::temp_dir().join(format!("effort-{}", unique()));
    std::fs::create_dir_all(&base).unwrap();
    for (saved, wanted) in [("high", "high"), ("high --evil", ""), ("", "")] {
        let file = base.join("config.json");
        write_json(&file, &json!({"effort": saved, "model": saved})).unwrap();
        let config = Config::from_saved(&read_json(&file).unwrap());
        assert_eq!((config.effort.as_str(), config.model.as_str()), (wanted, ""));
    }
}

#[test]
fn ultracode_goes_with_any_effort() {
    let read = |saved: Value| {
        let config = Config::from_saved(&saved);
        (config.effort, config.ultracode)
    };
    assert_eq!(read(json!({"effort": "low", "ultracode": true})), ("low".into(), true));
    assert_eq!(read(json!({"effort": "max"})), ("max".into(), false));
    assert_eq!(read(json!({"effort": "ultracode"})), ("xhigh".into(), true), "settings from the first version");
}

#[test]
fn alerts_once_per_limit_until_it_resets() {
    let mut told = Default::default();
    let mut config = Config::default();
    let mut alert = |config: &Config, used: f64| {
        let week = Some(Window { used, resets: T + 7200.0 });
        alerts_due(
            config,
            &|id| if id == "one" { Usage { week, at: T, ..Usage::default() } } else { Usage::default() },
            &mut told,
            T,
        )
    };
    assert!(alert(&config, 84.0).is_empty());
    let first = alert(&config, 86.0);
    assert_eq!(first[0].0, "Account 1 is at 86% of its weekly limit");
    assert!(first[0].1.starts_with("Resets in 2h 0m."));
    assert!(alert(&config, 92.0).is_empty(), "no repeats");
    assert!(alert(&config, 100.0)[0].0.contains("has used"));
    assert!(alert(&config, 0.0).is_empty());
    assert_eq!(alert(&config, 90.0).len(), 1, "a new week can alert again");
    config.alerts = false;
    alert(&config, 0.0);
    assert!(alert(&config, 99.0).is_empty());
}

#[test]
fn reads_claude_codes_usage_report() {
    let report = "You are using your subscription\n\nCurrent session: 55% used · resets 12:30am (Europe/London)\n\
        Current week (Opus only): 12% used\nCurrent week (all models): 96% used · resets Jan 4, 1pm\n\n\
        What's contributing to your limits usage?\n 80% of your usage came from long chats";
    assert_eq!(parse_usage(report, T, None), Some((Some((55.0, 0.0)), (96.0, 0.0))));
    assert_eq!(parse_usage("Current week: 7.5% used", T, None), Some((None, (7.5, 0.0))));
    assert_eq!(parse_usage("Current week (all models): 4% left", T, None), Some((None, (96.0, 0.0))));
    assert_eq!(parse_usage("Estimated cost: $0.00\n80% of your usage", T, None), None);
}

#[test]
fn the_newest_reading_wins_wherever_it_came_from() {
    status("r1", "ra", 94.0, 1.0, T);
    let asked = |used: f64, at: f64| {
        let limits =
            json!({"seven_day": {"used_percentage": used, "resets_at": T + 9000.0}, "models":{"Fable":{"used_percentage":99.0}}});
        write_json(&data_dir().join("reading-ra.json"), &json!({"limits": limits, "limits_at": at})).unwrap();
        account_usage("ra", &sessions("ra"), T + 100.0)
    };
    let newer = asked(96.0, T + 60.0);
    assert_eq!((newer.week.unwrap().used, newer.at), (96.0, T + 60.0));
    let latest = asked(90.0, T - 60.0);
    assert_eq!(latest.week.unwrap().used, 94.0);
    assert_eq!(latest.models[0].1.used, 99.0);
    assert_eq!(latest.highest(), 94.0);
}

#[test]
fn old_window_closes_only_when_nothing_is_lost() {
    let chat = json!({"id":"a","account":"one","window":"w1","state":"idle","background":[],"prompts":["go"]});
    let new = json!({"id":"b","account":"two","window":"w2","state":"working","prompts":["Continue"]});
    let closing = Closing { chat: chat.clone(), new_window: "w2".into() };
    let step = |key: &str, value: Value| {
        let mut old = chat.clone();
        old[key] = value;
        close_step(&closing, &[old, new.clone()], false)
    };
    assert_eq!(step("state", json!("idle")), Close::Now);
    assert_eq!(close_step(&closing, std::slice::from_ref(&new), false), Close::Wait); // old chat missing
    assert_eq!(step("asked", json!(0)), Close::Now);
    assert_eq!(step("asked", json!(1)), Close::Keep);
    assert_eq!(close_step(&closing, std::slice::from_ref(&chat), false), Close::Wait); // new chat hasn't started
    assert_eq!(step("state", json!("working")), Close::Wait);
    assert_eq!(step("background", json!(["npm test"])), Close::Wait);
    assert_eq!(step("background", Value::Null), Close::Wait);
    assert_eq!(step("prompts", json!(["go", "<task-notification>done"])), Close::Now);
    assert_eq!(step("prompts", json!(["go", "one more thing"])), Close::Keep);
    assert_eq!(step("prompts", json!(["go", "one more thing", "<task-notification>done"])), Close::Keep);
    assert_eq!(step("state", json!("closed")), Close::Keep);
    assert_eq!(step("window", json!("w9")), Close::Keep); // reopened somewhere else
    let other = json!({"id":"c","window":"w1","state":"idle","prompts":["x"]});
    assert_eq!(close_step(&closing, &[chat.clone(), new.clone(), other], false), Close::Keep);
}

#[test]
fn the_new_window_needs_a_live_chat_with_a_prompt() {
    let old = json!({"id":"a","window":"w1","state":"idle","background":[],"prompts":["go"]});
    let closing = Closing { chat: old.clone(), new_window: "w2".into() };
    let ended = json!({"id":"b","window":"w2","state":"closed","prompts":["Continue"]});
    let live = json!({"id":"c","window":"w2","state":"working","prompts":[]});
    for busy in [false, true] {
        let mut all = [old.clone(), ended.clone(), live.clone()];
        assert_eq!(close_step(&closing, &all[..2], busy), Close::Wait);
        assert_eq!(close_step(&closing, &all, busy), Close::Wait);
        all[2]["prompts"] = json!(["Continue"]);
        assert_eq!(close_step(&closing, &all, busy), Close::Now);
    }
}

#[test]
fn asking_the_same_thing_twice_keeps_the_old_chat() {
    let say = |prompt: &str, at: f64| {
        hook("repeat", "ra2", "UserPromptSubmit", json!({"prompt": prompt}), at);
        num(&sessions("ra2")[0], "asked")
    };
    assert_eq!(say("go", T), 1.0);
    assert_eq!(say("go", T + 1.0), 2.0);
    assert_eq!(say("<task-notification id='1'>done", T + 2.0), 2.0);

    let mut old = json!({"id":"a","window":"w1","state":"idle","background":[],"prompts":["go"],"asked":1});
    let closing = Closing { chat: old.clone(), new_window: "w2".into() };
    let new = json!({"id":"b","window":"w2","state":"working","prompts":["Continue"]});
    assert_eq!(close_step(&closing, &[old.clone(), new.clone()], false), Close::Now);
    old["asked"] = json!(2);
    assert_eq!(close_step(&closing, &[old, new], false), Close::Keep);
}

#[test]
fn old_window_can_close_with_jobs_running() {
    let chat = json!({"id":"a","account":"one","window":"w1","state":"idle","background":["npm test"],"prompts":["go"]});
    let new = json!({"id":"b","account":"two","window":"w2","state":"working","prompts":["Continue"]});
    let closing = Closing { chat: chat.clone(), new_window: "w2".into() };
    let step = |key: &str, value: Value| {
        let mut old = chat.clone();
        old[key] = value;
        close_step(&closing, &[old, new.clone()], true)
    };
    assert_eq!(step("background", json!(["npm test"])), Close::Now);
    assert_eq!(step("background", Value::Null), Close::Now); // Claude Code didn't say
    assert_eq!(step("state", json!("working")), Close::Wait);
    assert_eq!(close_step(&closing, std::slice::from_ref(&chat), true), Close::Wait); // new chat hasn't started
    assert_eq!(step("prompts", json!(["go", "one more thing"])), Close::Keep);
}

#[test]
fn stop_reports_background_jobs() {
    hook("bg", "bga", "Stop", json!({"background_tasks": [{"id": "1", "type": "shell", "command": "npm test"}]}), T);
    let chat = sessions("bga")[0].clone();
    assert_eq!(chat["background"], json!(["npm test"]));
    assert!(build_sheet(&chat, "Goal", "").contains("window**\n- npm test\n"));
    let closing = Closing { chat: chat.clone(), new_window: "w".into() };
    assert_eq!(waiting_for(&closing, &sessions("bga")), ["npm test"]);
    hook("bg", "bga", "Stop", json!({"background_tasks": []}), T + 1.0);
    assert!(waiting_for(&closing, &sessions("bga")).is_empty());
    assert_eq!(sessions("bga")[0]["background"], json!([]));
    assert!(!build_sheet(&sessions("bga")[0], "Goal", "").contains("Background jobs"));
}

#[test]
fn unused_windows_leave_working_and_current_chats() {
    let chat = |window: &str, state: &str, background: usize, at: f64| json!({"id": format!("{window}{at}"), "window": window, "state": state, "background": vec!["job"; background], "state_at": at});
    let all = [
        chat("idle", "idle", 0, 1.0),
        chat("ended", "closed", 0, 2.0),
        chat("job", "idle", 1, 3.0),
        chat("busy", "working", 0, 4.0),
        chat("mixed", "closed", 0, 5.0),
        chat("mixed", "working", 0, 6.0),
        chat("current", "idle", 0, 7.0),
    ];
    let windows = ["idle", "ended", "job", "busy", "mixed", "current", "unknown"].map(String::from);
    assert_eq!(unused_windows(&windows, &all), ["idle", "ended"]);
}

#[test]
fn ended_and_never_used_chats_are_hidden() {
    let chat = |state: &str, prompts: Value, seen: f64| json!({"state": state, "prompts": prompts, "seen": seen});
    assert!(worth_showing(&chat("idle", json!(["go"]), T - 9000.0), T));
    assert!(worth_showing(&chat("idle", json!([]), T - 60.0), T));
    assert!(!worth_showing(&chat("idle", json!([]), T - 2520.0), T));
    assert!(!worth_showing(&chat("closed", json!(["go"]), T), T));
}

#[test]
fn settled_chats_are_remembered() {
    hook("st", "settle", "UserPromptSubmit", json!({"prompt": "go"}), T);
    hook("st", "settle", "Stop", json!({}), T + 1.0);
    settle(&sessions("settle")[0], None).unwrap();
    let chat = sessions("settle")[0].clone();
    assert_eq!((chat["settled"].as_bool(), text(&chat, "state"), num(&chat, "handed_over")), (Some(true), "idle", 0.0));
    settle(&chat, Some(T + 2.0)).unwrap();
    assert_eq!(num(&sessions("settle")[0], "handed_over"), T + 2.0);
}

#[test]
fn handed_over_chats_come_back_when_used_again() {
    let moved = || handed_over(&sessions("moved")).contains("ho");
    let say = |prompt: &str, at: f64| hook("ho", "moved", "UserPromptSubmit", json!({"prompt": prompt}), at);
    say("go", T);
    settle(&sessions("moved")[0], None).unwrap();
    assert!(!moved(), "declined, not handed over");
    settle(&sessions("moved")[0], Some(T + 1.0)).unwrap();
    assert!(moved());
    say("<task-notification>done", T + 2.0);
    assert!(moved(), "a finished job isn't a new message");
    say("one more thing", T + 3.0);
    assert!(!moved());
}

#[test]
fn pictures_are_saved_newest_last() {
    let folder = std::env::temp_dir().join(format!("shiftover-pictures-{}", unique()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = |i: usize| folder.join(format!("p{i}.png")).to_string_lossy().into_owned();
    (0..15).for_each(|i| std::fs::write(path(i), "x").unwrap());
    let send = |event: &str, mut extra: Value| {
        extra["cwd"] = json!(folder);
        hook("pic", "pica", event, extra, T);
        sessions("pica")[0]["pictures"].clone()
    };
    let used = |tool: &str, i: usize| {
        send("PostToolUse", json!({"tool_name": tool, "tool_input": {"file_path": path(i)}, "tool_response": {}}))
    };
    let paths = |all: &[usize]| json!(all.iter().map(|&i| path(i)).collect::<Vec<_>>());
    used("Write", 0);
    assert_eq!(used("Read", 1), paths(&[0, 1]));
    assert_eq!(send("Stop", json!({"last_assistant_message": "Saved as `p2.png`."})), paths(&[0, 1, 2]));
    assert_eq!(used("Read", 0), paths(&[1, 2, 0]), "seen again, so it moves to the end");
    for tool in ["Grep", "Glob"] {
        assert_eq!(used(tool, 3), paths(&[1, 2, 0]), "{tool} only searches");
    }
    (3..14).for_each(|i| drop(used("Write", i)));
    assert_eq!(used("Write", 14), paths(&[3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14]));
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn idle_chats_with_no_window_count_as_closed() {
    let after = |state: &str, seen: f64, handed_over: f64, open: bool| {
        let mut all = [json!({"state": state, "state_at": seen, "seen": seen, "handed_over": handed_over, "window": "w"})];
        presume_closed(&mut all, &|_| open, T);
        text(&all[0], "state").to_owned()
    };
    assert_eq!(after("idle", T - 1200.0, T - 1100.0, false), "closed");
    assert_eq!(after("idle", T - 1200.0, T - 1100.0, true), "idle"); // its window is still open
    assert_eq!(after("idle", T - 60.0, T - 1100.0, false), "idle"); // used again since the handover
    assert_eq!(after("idle", T - 1200.0, 0.0, false), "idle");
    assert_eq!(after("idle", T - 4000.0, 0.0, false), "closed");
}

#[test]
fn chats_cut_off_while_working_count_as_closed() {
    let after = |state: &str, window: &str, quiet_for: f64, open: bool| {
        let mut all = [json!({"state": state, "state_at": T - quiet_for, "seen": T - quiet_for, "window": window})];
        presume_closed(&mut all, &|_| open, T);
        text(&all[0], "state").to_owned()
    };
    for state in ["working", "waiting"] {
        assert_eq!(after(state, "w", 660.0, false), "closed");
        assert_eq!(after(state, "w", 660.0, true), state); // its window is still open
        assert_eq!(after(state, "", 4000.0, false), state); // not opened by Shiftover, so there's no way to tell
        assert_eq!(after(state, "w", 540.0, false), state);
    }
}

#[test]
fn accounts_can_have_their_own_style() {
    let read = |two: Value| {
        let mut second = json!({"id":"two","name":"B","dir":"~/b"});
        if !two.is_null() {
            second["style"] = two;
        }
        Config::from_saved(&json!({"effort":"high","ultracode":true,
            "accounts":[{"id":"one","name":"A","dir":""}, second]}))
    };
    let shared = Style { effort: "high".into(), model: String::new(), compact_at: String::new(), ultracode: true };
    assert_eq!(read(Value::Null).style_for("two"), shared);
    let mut config = read(json!({"effort":"low","model":"sonnet","ultracode":false}));
    let own = Style { effort: "low".into(), model: "sonnet".into(), compact_at: String::new(), ultracode: false };
    assert_eq!((config.style_for("one"), config.style_for("two")), (shared, own.clone()));
    config.set_style(None, Style::default());
    assert_eq!((config.style_for("one"), config.style_for("two")), (Style::default(), own));
}

#[test]
fn alerts_are_remembered_until_the_limit_resets() {
    setup();
    let told = Told::from([(("one".into(), true), 1), (("one".into(), false), 1)]);
    save_told(&told, T).unwrap();
    assert_eq!(load_told(T + 60.0), told);
    assert_eq!(load_told(T + 6.0 * 3600.0), Told::from([(("one".into(), true), 1)]));
    assert!(load_told(T + 8.0 * 86_400.0).is_empty());
}

#[test]
fn reads_when_limits_reset() {
    const NOW: f64 = 1_798_678_470.0; // 31 Dec 2026, 00:54:30 UTC
    let read = |session: &str, week: &str, behind: Option<f64>| {
        let report =
            format!("Current session\n\u{2588}\u{2588} 3% used\n{session}\n\nCurrent week (all models)\n97% used\n{week}");
        let (five, week) = parse_usage(&report, NOW, behind).unwrap();
        (five.unwrap().1, week.1)
    };
    let right = (1_798_693_200.0, 1_799_067_600.0); // 05:00 the same day, and 4 Jan 13:00, in UTC
    assert_eq!(read("Resets 5am (UTC)", "Resets Jan 4 at 1pm (UTC)", None), right);
    assert_eq!(read("Resets 5:00am (UTC)", "Resets Jan 4, 2027, 1:00 PM (UTC)", None), right);
    assert_eq!(read("Resets 05:00 (UTC)", "Resets in 4d 12h", None), (right.0, NOW + 4.5 * 86_400.0));
    // Another time zone uses this PC's own offset, here one hour ahead of UTC.
    assert_eq!(read("Resets 6am (Europe/Paris)", "Resets Jan 4 at 2pm (Europe/Paris)", Some(-3600.0)), right);
    // Nothing is shown rather than a time that can't be right.
    assert_eq!(read("Resets 6am (Europe/Paris)", "Resets Jan 4 at 2pm (Europe/Paris)", None), (0.0, 0.0));
    assert_eq!(read("Resets 9pm (UTC)", "Resets Mar 4 at 1pm (UTC)", None), (0.0, 0.0));
    let late =
        parse_usage("Current session: 3% used \u{b7} resets 1:10am (UTC)\nCurrent week: 1% used", NOW - 3600.0 * 2.0, None);
    assert_eq!(late.unwrap().0, Some((3.0, 1_798_679_400.0)), "past midnight");
}

#[test]
fn compact_window_follows_account_style() {
    let mut config = Config::from_saved(
        &json!({"compact_at":"400000","accounts":[{"id":"one","style":{"compact_at":"1000000"}},{"id":"two"}]}),
    );
    assert_eq!(config.style_for("one").compact_at, "1000000");
    assert_eq!(config.style_for("two").compact_at, "400000");
    config.set_style(None, Style { compact_at: "200000".into(), ..Style::default() });
    assert_eq!(config.style_for("two").compact_at, "200000");
    assert_eq!(config.style_for("one").compact_at, "1000000");
    config.set_style(Some("one"), Style::default());
    assert!(config.style_for("one").compact_at.is_empty());
}

#[test]
fn dated_reset_keeps_the_day_separate_from_the_clock() {
    let report =
        "Current session\n11% used\nResets Dec 31, 5:30am (UTC)\nCurrent week (all models)\n99% used\nResets Jan 4, 11pm (UTC)";
    let (five, week) = parse_usage(report, 1_798_679_321.0, None).unwrap();
    assert_eq!(five, Some((11.0, 1_798_695_000.0)));
    assert_eq!(week, (99.0, 1_799_103_600.0));
}

#[test]
fn a_chat_from_outside_the_app_stays_handed_over() {
    setup();
    settle(&json!({"id": "never-tracked", "account": "nt"}), Some(T)).unwrap();
    assert!(handed_over(&load_sessions(1e6, T + 100.0)).contains("never-tracked"));
}

#[test]
fn an_answer_survives_a_program_left_running() {
    let mut command = quiet(if cfg!(windows) { "cmd" } else { "sh" });
    command.args(if cfg!(windows) {
        ["/c", "echo answer& start /b ping -n 12 127.0.0.1"]
    } else {
        ["-c", "echo answer; sleep 12 &"]
    });
    let done = run_with_input(command, "", || true).unwrap();
    assert!(done.ok && done.out.contains("answer"));
}

#[test]
fn a_tab_shows_its_newest_open_chat() {
    let chat = |id: &str, state: &str, seen: f64| json!({"id": id, "window": "w", "state": state, "seen": seen});
    let id = |all: &[Value]| chat_in_window(all, "w").map(|s| text(s, "id").to_owned());
    assert_eq!(id(&[chat("ended", "closed", 9.0), chat("old", "idle", 2.0), chat("new", "idle", 5.0)]).unwrap(), "new");
    assert_eq!(id(&[chat("a", "closed", 1.0), chat("b", "closed", 2.0)]).unwrap(), "b");
    assert!(chat_in_window(&[chat("a", "idle", 1.0)], "other").is_none());
}

#[test]
fn a_background_chat_closes_the_tab_showing_it() {
    let tab = |window: &str, project: &str| Tab {
        window: window.into(),
        account: "one".into(),
        project: project.into(),
        job: String::new(),
    };
    // The tab's own chat is blank, and the one on screen names a tab from before a restart.
    let blank = json!({"id": "blank", "account": "one", "window": "w1", "state": "idle", "prompts": [], "seen": 9.0});
    let old = json!({"id": "old", "account": "one", "project": "/p", "window": "gone", "state": "idle", "prompts": ["go"],
                     "background": ["npm test"], "seen": 5.0});
    let new = json!({"id": "new", "account": "one", "window": "w2", "state": "working", "prompts": ["Continue"]});
    let running = |watched: bool| Background { watched: [("old".to_owned(), watched)].into(), ..Background::default() };
    let place = |watched: bool, tabs: &[Tab], extra: Option<Value>| {
        let mut all = vec![blank.clone(), old.clone(), new.clone()];
        all.extend(extra);
        place_background_chats(&mut all, &running(watched), tabs, &mut Default::default());
        all
    };
    let tabs = [tab("w1", "/p"), tab("w2", "/p")];
    let all = place(true, &tabs, None);
    assert_eq!(text(&all[1], "window"), "w1");
    assert_eq!(text(chat_in_window(&all, "w1").unwrap(), "id"), "old");
    let closing = Closing { chat: all[1].clone(), new_window: "w2".into() };
    assert_eq!(close_step(&closing, &all, false), Close::Now, "its job runs on without the tab");
    assert_eq!(close_step(&closing, &all[..2], false), Close::Wait, "the new chat hasn't started");
    // Nothing is guessed when it isn't clear.
    assert_eq!(text(&place(false, &tabs, None)[1], "window"), "", "nobody is looking at it");
    assert_eq!(text(&place(true, &[tab("w1", "/other")], None)[1], "window"), "");
    let second = json!({"id": "blank2", "account": "one", "window": "w3", "state": "idle", "prompts": []});
    assert_eq!(text(&place(true, &[tab("w1", "/p"), tab("w3", "/p")], Some(second))[1], "window"), "");
    let in_use = json!({"id": "mine", "account": "one", "window": "w1", "state": "idle", "prompts": ["hi"]});
    assert_eq!(text(&place(true, &tabs, Some(in_use))[1], "window"), "", "that tab has its own chat");
}

#[test]
fn a_chat_moved_to_the_background_is_handed_over_once_and_its_tab_closes() {
    let tab = |window: &str, project: &str| Tab {
        window: window.into(),
        account: "one".into(),
        project: project.into(),
        job: String::new(),
    };
    let chat = |id: &str, window: &str, project: &str| {
        json!({"id": id, "account": "one", "project": project, "window": window, "state": "idle", "prompts": ["go"],
               "context": 70.0, "state_at": T, "seen": T})
    };
    let background = |watched: bool| Background {
        watched: [("copy-1".to_owned(), watched)].into(),
        parked: [("original".to_owned(), "copy".to_owned())].into(),
        ..Background::default()
    };
    let config = Config { auto_fresh: true, ..Config::default() };
    let due = |all: &[Value]| {
        let found = fresh_due(&config, all, &|_| 5.0, &|_| false, T + 20.0);
        found.map(|s| text(&s, "id").to_owned())
    };
    let mut showing = Default::default();
    // The copy is on screen in the tab, so the original doesn't count, even with a blank tab beside it.
    let blank = json!({"id": "blank", "account": "one", "project": "/p", "window": "w2", "state": "idle", "prompts": []});
    let mut all = vec![chat("original", "w1", "/p"), chat("copy-1", "gone", "/p"), blank.clone()];
    place_background_chats(&mut all, &background(true), &[tab("w1", "/p"), tab("w2", "/p")], &mut showing);
    assert_eq!((text(&all[0], "state"), text(&all[1], "window")), ("closed", "w1"));
    assert_eq!(due(&all).as_deref(), Some("copy-1"));
    let closing = Closing { chat: all[1].clone(), new_window: "w2".into() };
    // The match is remembered, and a message from another chat doesn't count as using the old one again.
    let mut all = vec![chat("ended", "w1", "/p"), chat("copy-1", "gone", "/p"), chat("new", "w2", "/p")];
    all[0]["state"] = json!("closed");
    all[1]["prompts"] = json!(["go", "<cross-session-message from=\"x\">hi"]);
    place_background_chats(&mut all, &background(true), &[tab("w1", "/other"), tab("w2", "/p")], &mut showing);
    assert_eq!(close_step(&closing, &all, false), Close::Now);
    // While it isn't clear which tab shows it, closing waits instead of giving up.
    all[1]["window"] = Value::Null;
    assert_eq!(close_step(&closing, &all, false), Close::Wait);
    // The original was opened again and nobody is looking at the copy, so only the original is handed over.
    let mut all = vec![chat("copy-1", "gone", "/p"), chat("original", "w3", "/p")];
    let alone = Background { parked: Default::default(), ..background(false) };
    place_background_chats(&mut all, &alone, &[tab("w3", "/p")], &mut showing);
    assert_eq!(due(&all).as_deref(), Some("original"));
    all[1]["state"] = json!("closed");
    assert_eq!(due(&all), None);
    // A tab can show a chat from another project.
    let mut all = vec![chat("ended", "w4", "/q"), chat("copy-1", "gone", "/p")];
    all[0]["state"] = json!("closed");
    place_background_chats(&mut all, &background(true), &[tab("w4", "/q")], &mut Default::default());
    assert_eq!(text(&all[1], "window"), "w4");
    // A tab opened to show a background chat has no chat of its own. A tab beside it is still in use.
    let mut all = vec![chat("mine", "w6", "/p"), chat("copy-1", "gone", "/p")];
    let opened = Tab { job: "job-9".into(), ..tab("w5", "/p") };
    let named = Background { jobs: [("copy-1".to_owned(), "job-9".to_owned())].into(), ..background(true) };
    place_background_chats(&mut all, &named, &[tab("w6", "/p"), opened], &mut Default::default());
    assert_eq!(text(&all[1], "window"), "w5");
}

#[test]
fn a_message_from_another_chat_does_not_undo_a_handover() {
    hook("cross", "crossa", "UserPromptSubmit", json!({"prompt": "go"}), T);
    settle(&sessions("crossa")[0], Some(T + 1.0)).unwrap();
    hook("cross", "crossa", "UserPromptSubmit", json!({"prompt": "<cross-session-message from=\"x\">hi"}), T + 2.0);
    let chat = &sessions("crossa")[0];
    assert_eq!((num(chat, "handed_over"), num(chat, "asked")), (T + 1.0, 1.0));
}

#[test]
fn only_tabs_left_alone_for_long_enough_close() {
    let chat = |id: &str, extra: Value| {
        let mut chat = json!({"id": id, "window": id, "state": "idle", "prompts": ["go"], "background": [], "state_at": T});
        chat.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        chat
    };
    let all = [
        chat("idle", json!({})),
        chat("blank", json!({"prompts": [], "background": null})),
        chat("ended", json!({"state": "closed"})),
        chat("typed", json!({})),
        chat("recent", json!({"state_at": T + 7000.0})),
        chat("working", json!({"state": "working"})),
        chat("asking", json!({"state": "waiting"})),
        chat("job", json!({"background": ["npm test"]})),
        chat("reminder", json!({"crons": 1})),
        chat("watcher", json!({"watchers": 1})),
        chat("limit", json!({"limit_hit": true})),
    ];
    let mut tabs: Vec<_> = all.iter().map(|s| (text(s, "id").to_owned(), T)).collect();
    tabs[3].1 = T + 7000.0;
    tabs.push(("unknown".into(), T));
    assert_eq!(idle_tabs(&tabs, &all, 2.0, T + 7200.0), ["idle", "blank", "ended"]);
    assert!(idle_tabs(&tabs, &all, 2.0, T + 7100.0).is_empty());
}

#[test]
fn watchers_and_finished_jobs_do_not_keep_a_tab_open() {
    let jobs = json!([{"id": "1", "type": "monitor", "description": "live updates"},
                      {"id": "2", "type": "shell", "command": "done", "status": "completed"}]);
    hook("watch", "watcha", "Stop", json!({"background_tasks": jobs}), T);
    let chat = &sessions("watcha")[0];
    assert_eq!((&chat["background"], &chat["watchers"]), (&json!([]), &json!(1)));
    let jobs = json!([{"id": "1", "type": "monitor", "status": "completed"}]);
    hook("watch", "watcha", "Stop", json!({"background_tasks": jobs}), T + 1.0);
    assert_eq!(sessions("watcha")[0]["watchers"], 0);
}

#[test]
fn closing_a_tab_leaves_its_background_chat_running() {
    let chat = |more: Value| {
        let mut chat = json!({"id": "a", "window": "w", "state": "idle"});
        chat.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        ends_with_tab(&chat, "w")
    };
    assert!(chat(json!({})) && chat(json!({"state": "closed", "parked": true})));
    assert!(!chat(json!({"in_background": true})) && !chat(json!({"state": "closed"})) && !chat(json!({"window": "x"})));
}

#[test]
fn a_chat_moved_to_the_background_is_continued_there() {
    let pairs = |all: &[(&str, &str)]| all.iter().map(|(a, b)| ((*a).to_owned(), (*b).to_owned())).collect();
    let running = Background {
        jobs: pairs(&[("copy-1", "job1"), ("22aa-long", "job2")]),
        parked: pairs(&[("old", "job1"), ("older", "22aa"), ("finished", "job9")]),
        ..Background::default()
    };
    assert_eq!(running.live("copy-1"), Some(("copy-1", "job1")));
    assert_eq!(running.live("old"), Some(("copy-1", "job1")));
    assert_eq!(running.live("older"), Some(("22aa-long", "job2")));
    assert_eq!((running.live("finished"), running.live("never")), (None, None));
}

#[test]
fn chats_without_saved_pictures_use_their_log() {
    let folder = std::env::temp_dir().join(format!("shiftover-log-{}", unique()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = |name: &str| folder.join(name).to_string_lossy().into_owned();
    for name in ["read", "searched", "failed", "said", "later", "listed"] {
        std::fs::write(path(&format!("{name}.png")), "x").unwrap();
    }
    let step = |id: &str, tool: &str, input: Value, answer: Value, failed: bool, at: &str| {
        let ask = json!({"type": "assistant", "cwd": folder, "message": {"content": [
            {"type": "tool_use", "id": id, "name": tool, "input": input}]}});
        let reply = json!({"type": "user", "cwd": folder, "timestamp": at, "toolUseResult": answer, "message": {"content": [
            {"type": "tool_result", "tool_use_id": id, "is_error": failed, "content": ""}]}});
        format!("{ask}\n{reply}\n")
    };
    let long_after = "2099-01-01T00:00:00.000Z";
    let mut log = [
        step("1", "Read", json!({"file_path": path("read.png")}), json!({}), false, long_after),
        step("2", "Glob", json!({"pattern": path("searched.png")}), json!({}), false, long_after),
        step("3", "Read", json!({"file_path": path("failed.png")}), json!("Error"), true, long_after),
        step("4", "Bash", json!({"command": "ls"}), json!({"stdout": "listed.png"}), false, long_after),
        "not json\n".to_owned(),
        format!(
            "{}\n",
            json!({"type": "assistant", "cwd": folder, "message": {"stop_reason": "end_turn",
            "content": [{"type": "text", "text": "Saved `said.png`."}]}})
        ),
    ]
    .concat();
    let file = path("chat.jsonl");
    std::fs::write(&file, &log).unwrap();
    let chat = json!({"id": "log", "window": "w", "state": "idle", "seen": 1.0, "transcript": file});
    let mut logs = pictures::Logs::default();
    let mut look = |chat: &Value| {
        let mut all = [chat.clone()];
        logs.fill(&mut all);
        all[0]["pictures"].clone()
    };
    assert_eq!(look(&chat), json!([path("read.png"), path("said.png")]));
    // Only finished lines count, and new ones are added.
    let more = step("5", "Write", json!({"file_path": path("later.png")}), json!({}), false, long_after);
    log.push_str(&more[..more.len() - 5]);
    std::fs::write(&file, &log).unwrap();
    assert_eq!(look(&chat), json!([path("read.png"), path("said.png")]));
    log.push_str(&more[more.len() - 5..]);
    std::fs::write(&file, &log).unwrap();
    let all = json!([path("read.png"), path("said.png"), path("later.png")]);
    assert_eq!(look(&chat), all);
    let mut saved = chat.clone();
    saved["pictures"] = json!(["own.png"]);
    assert_eq!(look(&saved), json!(["own.png"]), "what the hooks saved wins");
    let mut closed = chat.clone();
    closed["state"] = json!("closed");
    assert_eq!(look(&closed), all);
    closed["id"] = json!("never-open");
    assert_eq!(look(&closed), Value::Null);
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_program_reports_how_much_it_printed() {
    let mut command = quiet(if cfg!(windows) { "cmd" } else { "sh" });
    command.args(if cfg!(windows) { ["/c", "echo hello& ping -n 3 127.0.0.1 >nul"] } else { ["-c", "echo hello; sleep 2"] });
    let mut most = 0;
    let done = run_watched(command, "", |printed| {
        most = most.max(printed);
        true
    });
    assert!(done.unwrap().ok && most >= 5);
}

#[test]
fn a_terminal_can_open_in_any_saved_project() {
    setup();
    let mut config = Config::load();
    // Capitals don't matter in Windows and Mac folder names.
    let [main, site, again, old] = if cfg!(windows) {
        [r"C:\work\app", r"C:\work\site\", r"c:\work\APP", r"D:\old\app"]
    } else {
        ["/work/app", "/work/site/", if cfg!(target_os = "macos") { "/Work/APP" } else { "/work/app/" }, "/old/app"]
    };
    config.project = main.into();
    config.projects = [site, again, old].map(String::from).to_vec();
    let places = config.places();
    let names: Vec<_> = places.iter().map(|p| p.0.as_str()).collect();
    assert_eq!(names, ["app in work (default)", "site", "app in old"]);
    assert_eq!(places[2].1, old);
    config.project.clear();
    config.projects.clear();
    assert!(config.places().is_empty());
}

#[test]
fn background_chats_are_read_from_claude_codes_files() {
    let dir = std::env::temp_dir().join(format!("shiftover-bg-{}", unique()));
    std::fs::create_dir_all(dir.join("sessions")).unwrap();
    let save = |name: &str, chat: Value| write_json(&dir.join("sessions").join(name), &chat).unwrap();
    save("1.json", json!({"sessionId": "seen", "kind": "bg", "jobId": "ab12"}));
    save("2.json", json!({"sessionId": "alone", "kind": "bg", "jobId": "--settings", "unwatched": true}));
    save("3.json", json!({"sessionId": "moved", "kind": "interactive", "startedAt": 1, "parkedJobId": "ab12"}));
    save("4.json", json!({"sessionId": "back", "kind": "interactive", "startedAt": 1, "parkedJobId": "cd34"}));
    save("5.json", json!({"sessionId": "back", "kind": "interactive", "startedAt": 2}));
    save("6.json", json!(["not a chat"]));
    std::fs::write(dir.join("sessions").join("7.json"), "{").unwrap();
    let found = background_chats(&[Account { id: "a".into(), name: "a".into(), dir: dir.to_string_lossy().into() }]);
    assert_eq!((found.watched.get("seen"), found.watched.get("alone")), (Some(&true), Some(&false)));
    assert_eq!(found.jobs, [("seen".to_owned(), "ab12".to_owned())].into());
    assert_eq!(found.parked, [("moved".to_owned(), "ab12".to_owned())].into(), "one opened again since is in use");
}

#[test]
fn garbled_bytes_do_not_end_a_log_or_the_helper_server() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let log = std::env::temp_dir().join(format!("shiftover-garbled-{}.jsonl", unique()));
    let said = |words: &str| format!("{}\n", json!({"type": "user", "message": {"role": "user", "content": words}}));
    std::fs::write(&log, [said("first").as_bytes(), b"\xff\xfe\n", said("last").as_bytes()].concat()).unwrap();
    let mut chat = json!({"transcript": log});
    history::add_words(&mut chat);
    assert_eq!(chat["prompts"], json!(["first", "last"]));
    let mut server = Command::new(env!("CARGO_BIN_EXE_shiftover"))
        .args(["helpers", "one"])
        .env("SHIFTOVER_HOME", std::env::temp_dir().join(format!("shiftover-{}", unique())))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let ping = json!({"jsonrpc": "2.0", "id": 7, "method": "ping"});
    server.stdin.take().unwrap().write_all(&[b"\xff\xfe\n", format!("{ping}\n").as_bytes()].concat()).unwrap();
    let answer = server.wait_with_output().unwrap().stdout;
    assert_eq!(serde_json::from_slice::<Value>(&answer).unwrap()["id"], 7);
}

#[test]
fn only_a_newer_release_with_a_checksum_is_offered() {
    let release = |tag: &str, edit: &dyn Fn(&mut Value)| {
        let from = format!("{}/download/{tag}/{}", update::PAGE, update::file_name());
        let mut one = json!({"tag_name": tag, "draft": false, "assets": [
            {"name": "SHA256SUMS.txt"},
            {"name": update::file_name(), "browser_download_url": from, "digest": format!("sha256:{}", "aB".repeat(32))}]});
        edit(&mut one);
        one
    };
    let pick = |tags: &[&str], current: &str| {
        let all: Vec<_> = tags.iter().map(|t| release(t, &|_| ())).collect();
        update::pick(&json!(all), current).map(|r| r.version)
    };
    let (beta, last) = ("1.0.0-beta.3", Some("1.0.0-beta.10".to_owned()));
    assert_eq!(pick(&["v1.0.0-beta.9", "v1.0.0-beta.10", "v1.0.0-beta.2"], beta), last);
    assert_eq!(pick(&["v1.0.0-beta.10", "v1.0.0", "v0.9.9"], beta).as_deref(), Some("1.0.0"));
    assert_eq!(pick(&["v1.0.0-beta.3", "v1.0.0-beta.2", "nightly", "v1.0", "v1.0.0-beta.x", "v1.0.0-../../x"], beta), None);
    assert_eq!(pick(&["v1.1.0-beta.1"], "1.0.0"), None, "a finished version is never swapped for a beta");

    let odd: [&dyn Fn(&mut Value); 6] = [
        &|r| r["draft"] = json!(true),
        &|r| r["assets"] = json!(null),
        &|r| r["assets"][1]["digest"] = json!(null),
        &|r| r["assets"][1]["digest"] = json!("sha256:12"),
        &|r| r["assets"][1]["browser_download_url"] = json!("http://github.com/abyssdev0/shiftover/releases/download/v2/x"),
        &|r| r["assets"][1]["browser_download_url"] = json!("https://example.com/Shiftover.exe"),
    ];
    for edit in odd {
        assert_eq!(update::pick(&json!([release("v2.0.0", edit)]), beta), None);
    }
    assert_eq!(update::pick(&json!({"message": "rate limit"}), beta), None);
}

#[test]
fn an_update_swaps_the_program_or_changes_nothing() {
    let folder = std::env::temp_dir().join(unique());
    std::fs::create_dir_all(&folder).unwrap();
    let named = |name: &str| format!("{name}{}", update::ENDING);
    let (exe, new) = (folder.join(named("My app")), folder.join(named("My app.new-1")));
    let read = || std::fs::read_to_string(&exe).unwrap();
    std::fs::write(&exe, "old").unwrap();

    assert!(update::swap(&new, &exe).is_err(), "there's nothing to put in its place");
    assert_eq!(read(), "old");
    std::fs::write(&new, "new").unwrap();
    update::swap(&new, &exe).unwrap();
    assert_eq!(read(), "new");

    std::fs::write(folder.join("My app.old-notes.txt"), "").unwrap();
    std::fs::write(folder.join(named("Other")), "").unwrap();
    update::clean(&exe);
    let mut left: Vec<_> = std::fs::read_dir(&folder).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect();
    left.sort();
    assert_eq!(left, [named("My app"), "My app.old-notes.txt".into(), named("Other")]);
    std::fs::remove_dir_all(folder).unwrap();
}
