use serde_json::{Value, json};
use shiftover::{Account, Window, tokens::*, unique};
use std::fs;
use std::io::Write;

const STAMP: &str = "2024-01-01T12:00:00.270Z";
fn today() -> Day {
    local_day(1704110400)
}

fn reply(id: &str, tool: &str, output: u64) -> Value {
    json!({"type":"assistant","timestamp":STAMP,"isSidechain":true,"message":{
        "id":id,"model":"claude-opus-5-6","content":[{"type":"tool_use","id":tool,"name":"Bash"}],
        "usage":{"input_tokens":2,"output_tokens":output,"cache_creation_input_tokens":16,"cache_read_input_tokens":25,
        "iterations":[{"output_tokens":999}]}}})
}

fn logs() -> (Account, std::path::PathBuf) {
    let temp = std::env::temp_dir();
    #[cfg(unix)]
    let temp = temp.canonicalize().unwrap();
    let dir = temp.join(format!("tokens-{}", unique()));
    let root = dir.join("projects/test");
    fs::create_dir_all(&root).unwrap();
    (Account { id: "one".into(), name: "Test".into(), dir: dir.to_string_lossy().into_owned() }, root)
}

#[test]
fn repeated_blocks_forks_and_agents() {
    let (a, root) = logs();
    let mut first = reply("a", "x", 1);
    first["message"]["usage"]["input_tokens"] = json!(7);
    let prompt = json!({"type":"user","uuid":"p","timestamp":STAMP,"message":{"content":"example"}});
    let mut other = prompt.clone();
    other["uuid"] = json!("q");
    other["message"]["content"] = json!([{"type":"tool_result"}]);
    let mut side = prompt.clone();
    side["uuid"] = json!("s");
    side["isSidechain"] = json!(true);
    let mut meta = prompt.clone();
    meta["uuid"] = json!("m");
    meta["isMeta"] = json!(true);
    let mut synthetic = reply("bad", "bad", 99);
    synthetic["message"]["model"] = json!("<synthetic>");
    let mut missing = reply("empty", "none", 99);
    missing["message"]["usage"] = Value::Null;
    let lines = [first, reply("a", "y", 4), prompt.clone(), other, side, meta, synthetic, missing];
    fs::write(root.join("chat.jsonl"), lines.iter().map(|v| format!("{v}\n")).collect::<String>()).unwrap();
    fs::write(root.join("fork.jsonl"), format!("{prompt}\n{}\n", reply("a", "y", 8))).unwrap();
    let sub = root.join("chat/subagents/deep");
    fs::create_dir_all(&sub).unwrap();
    fs::write(sub.join("agent-sub.jsonl"), format!("{}\n", reply("b", "z", 3))).unwrap();
    fs::write(root.join("agent-old.jsonl"), format!("{}\n", reply("c", "w", 3))).unwrap();
    let data = Scanner::default().scan(std::slice::from_ref(&a), today());
    let s = data.summary("", Period::Seven, today());
    assert_eq!(s.total, Counts { input: 11, output: 14, write: 48, read: 75, requests: 3, prompts: 1 });
    assert_eq!(s.tools, [("Bash".into(), 4)]);
    assert_eq!(s.models, [("Opus 5.6".into(), 148)]);
    assert_eq!(s.tiles[0], s.total);
    assert_eq!(s.tiles[2], s.total);
    fs::remove_dir_all(a.dir).unwrap();
}

#[test]
fn incremental_and_broken_lines() {
    let (a, root) = logs();
    let path = root.join("one.jsonl");
    let mut scanner = Scanner::default();
    let mut count = || scanner.scan(std::slice::from_ref(&a), today()).summary("", Period::Seven, today()).total;
    let line = reply("b", "y", 10).to_string();
    let mut bytes = b"{bad \"usage\"}\n\xff\"user\"\n".to_vec();
    bytes.extend(format!("{}\n{}", reply("a", "x", 1), &line[..40]).as_bytes());
    fs::write(&path, bytes).unwrap();
    assert_eq!(count().requests, 1);
    let mut f = fs::OpenOptions::new().append(true).open(&path).unwrap();
    write!(f, "{}", &line[40..]).unwrap();
    assert_eq!(count().requests, 1);
    writeln!(f).unwrap();
    drop(f);
    assert_eq!(count().output, 11);
    assert_eq!(count().requests, 2);
    fs::write(&path, format!("{}\n", reply("c", "z", 17))).unwrap();
    assert_eq!(count().output, 17);
    fs::remove_file(path).unwrap();
    assert_eq!(count(), Counts::default());
    fs::remove_dir_all(a.dir).unwrap();
}

#[test]
fn filtered_csv() {
    let (mut a, root) = logs();
    let (mut b, second) = logs();
    b.id = "two".into();
    b.name = "hidden@example.invalid".into();
    for dir in [root, second] {
        fs::write(dir.join("one.jsonl"), format!("{}\n", reply("a", "x", 5))).unwrap();
    }
    a.name = "=a,\"b\"".into();
    let accounts = [a, b];
    let data = Scanner::default().scan(&accounts, today());
    assert_eq!(data.summary("", Period::Thirty, today()).total.requests, 2);
    let csv = data.csv(&accounts, "one", Period::Seven, today());
    assert_eq!(csv.lines().count(), 2);
    assert!(csv.ends_with(",\"'=a,\"\"b\"\"\",\"Opus 5.6\",2,5,16,25,48,1\r\n"));
    assert!(!data.csv(&accounts, "", Period::Seven, today()).contains('@'));
    assert_eq!(data.csv(&accounts, "", Period::Seven, today() + 7).lines().count(), 1);
    for a in accounts {
        fs::remove_dir_all(a.dir).unwrap();
    }
}

#[test]
fn model_labels() {
    assert_eq!(model_name("claude-opus-5-6[1m]"), "Opus 5.6");
    assert_eq!(model_name("claude-haiku-4-5-20251001"), "Haiku 4.5");
    assert_eq!(model_name("claude-3-5-sonnet-20241022"), "Sonnet 3.5");
    assert_eq!(model_name("custom-v1"), "custom-v1");
}

#[test]
fn calendar_edges() {
    let mon = 19723;
    assert_eq!(iso(mon), "2024-01-01");
    assert_eq!(weekday(mon), "Mon");
    assert_eq!(iso(mon - 1), "2023-12-31");
    assert_eq!(short(mon + 59), "29 Feb");
    assert_eq!(monday(mon - 1), mon - 7);
    assert_eq!(Period::Weeks.first(mon + 6), mon - 21);
    assert_eq!(Period::Seven.first(mon), mon - 6);
    assert_eq!(Period::Thirty.first(mon), mon - 29);
}

#[test]
fn weekly_pace() {
    let day = 86400.0;
    let pace = |used, elapsed: f64| projected_full(Window { used, resets: 7.0 * day }, elapsed * day);
    assert_eq!(pace(25.0, 0.5), Some(day * 2.0));
    assert_eq!(pace(25.0, 0.49), None);
    assert_eq!(pace(4.0, 0.5), None);
    assert_eq!(pace(100.0, 1.0), None);
    assert_eq!(pace(50.0, 3.5), None);
    assert_eq!(pace(50.0, 4.0), None);
}

#[test]
fn pauses_and_resumes() {
    let (a, root) = logs();
    let path = root.join("partial.jsonl");
    fs::write(&path, (0..20).map(|i| format!("{}\n", reply(&i.to_string(), "x", 1))).collect::<String>()).unwrap();
    let mut scanner = Scanner::default();
    let remaining = std::cell::Cell::new(8i32);
    let accounts = std::slice::from_ref(&a);
    assert!(
        scanner
            .scan_while(accounts, today(), || {
                remaining.set(remaining.get() - 1);
                remaining.get() > 0
            })
            .is_none()
    );
    assert_eq!(scanner.scan(accounts, today()).summary("", Period::Seven, today()).total.requests, 20);
    fs::remove_dir_all(a.dir).unwrap();
}
