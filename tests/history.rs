use serde_json::{Value, json};
use shiftover::{Account, history, unique};
use std::path::PathBuf;

fn account(lines: &[(&str, Vec<Value>)]) -> (Account, PathBuf) {
    let base = std::env::temp_dir().join(format!("history-{}", unique()));
    let folder = base.join("projects/-p");
    std::fs::create_dir_all(&folder).unwrap();
    for (name, lines) in lines {
        let raw: String = lines.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(folder.join(name), format!("{raw}{{half a line")).unwrap();
    }
    (Account { id: "one".into(), name: "A".into(), dir: base.to_string_lossy().into_owned() }, folder)
}

fn user(words: Value) -> Value {
    json!({"type": "user", "cwd": "/work/app", "message": {"content": words}})
}

#[test]
fn lists_real_chats_with_good_names() {
    let (account, folder) = account(&[
        (
            "a.jsonl",
            vec![
                json!({"type": "user", "isMeta": true, "cwd": "/work/app", "message": {"content": "hidden"}}),
                user(json!("<command-name>x")),
                user(json!([{"type": "text", "text": "Fix  the\nlogin"}])),
            ],
        ),
        (
            "b.jsonl",
            vec![
                user(json!("hi")),
                json!({"type": "custom-title", "customTitle": "My name"}),
                json!({"type": "ai-title", "aiTitle": "Robot name"}),
            ],
        ),
        ("c.jsonl", vec![json!({"type": "user", "cwd": "/work/app/.claude/worktrees/x", "message": {"content": "tree"}})]),
        ("empty.jsonl", vec![json!({"type": "system", "cwd": "/work/app"})]),
        ("agent-z.jsonl", vec![user(json!("sub"))]),
    ]);
    let mut history = history::History::default();
    let mut chats = history.scan(std::slice::from_ref(&account));
    chats.sort_by(|a, b| a.id.cmp(&b.id));
    let titles: Vec<_> = chats.iter().map(|c| c.title.as_str()).collect();
    assert_eq!(titles, ["Fix the login", "My name", "tree"]);
    assert!(chats.iter().all(|c| c.project == "/work/app"));
    std::fs::remove_file(folder.join("a.jsonl")).unwrap();
    assert_eq!(history.scan(&[account]).len(), 2, "deleted chats disappear");
}

#[test]
fn words_come_from_the_saved_chat() {
    let mut lines: Vec<_> = (0..12).map(|n| user(json!(format!("ask {n}")))).collect();
    lines.push(json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "half done"}]}}));
    lines.push(json!({"type": "assistant", "message": {"content": [{"type": "tool_use"}]}}));
    let (account, _) = account(&[("a.jsonl", lines)]);
    let mut session = history::History::default().scan(&[account])[0].session();
    history::add_words(&mut session);
    let prompts = session["prompts"].as_array().unwrap();
    assert_eq!((prompts.len(), prompts[0].as_str(), prompts[7].as_str()), (8, Some("ask 0"), Some("ask 11")));
    assert_eq!(session["last_reply"], "half done");
}

#[test]
fn folder_spellings_match() {
    assert!(history::same_folder("/a/b/", "/a/b"));
    assert!(history::same_folder(r"C:\a\b", "C:/a/b"));
    assert!(!history::same_folder("/a/b", "/a/bc"));
}
