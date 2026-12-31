use serde_json::{Value, json};
use shiftover::{local, unique};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// A stand-in AI server that gives these answers in order and remembers what it was sent.
fn server(models: &'static str, answers: Vec<(u16, Value)>) -> (String, Arc<Mutex<Vec<Value>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let seen = Arc::new(Mutex::new(vec![]));
    let log = seen.clone();
    std::thread::spawn(move || {
        let mut answers = answers.into_iter();
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let (mut first, mut size) = (String::new(), 0);
            reader.read_line(&mut first).unwrap();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                    size = n.trim().parse().unwrap();
                }
                if line.trim().is_empty() {
                    break;
                }
            }
            let mut body = vec![0; size];
            reader.read_exact(&mut body).unwrap();
            let (status, reply) = if first.starts_with("GET") {
                if first.contains("/api/version") && models == "/api/tags" {
                    (200, json!({"version": "1"}))
                } else if first.contains(models) || first.contains("/api/tags") {
                    (
                        200,
                        json!({"models": [{"name": "qwen"}, {"name": "nomic-embed"}], "data": [{"id": "qwen", "owned_by": "llamacpp"}]}),
                    )
                } else {
                    (404, json!({}))
                }
            } else {
                log.lock().unwrap().push(serde_json::from_slice(&body).unwrap());
                answers.next().unwrap()
            };
            let reply = reply.to_string();
            write!(stream, "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len()).unwrap();
        }
    });
    (address, seen)
}

fn project() -> PathBuf {
    let base = std::env::temp_dir().join(format!("local-{}", unique()));
    std::fs::create_dir_all(base.join("app/.git")).unwrap();
    std::fs::write(base.join("secret.txt"), "TOPSECRET").unwrap();
    std::fs::write(base.join("app/login.js"), "let user = nul\n").unwrap();
    base.join("app")
}

fn call(name: &str, args: Value) -> (u16, Value) {
    (
        200,
        json!({"message": {"role": "assistant", "content": "", "tool_calls": [{"function": {"name": name, "arguments": args}}]}, "prompt_eval_count": 10, "eval_count": 5}),
    )
}

fn say(words: &str) -> (u16, Value) {
    (200, json!({"message": {"role": "assistant", "content": words}, "prompt_eval_count": 10, "eval_count": 5}))
}

#[test]
fn finds_ollama_and_llama_cpp_servers() {
    // The second server also answers Ollama's /api/tags, as llama.cpp does.
    for (path, api, name) in [("/api/tags", "ollama", "Ollama"), ("/v1/models", "openai", "llama.cpp")] {
        let (address, _) = server(path, vec![]);
        let found = local::find_servers(&format!(" http://{address}/v1/ ")).unwrap().remove(0);
        assert_eq!((found.api.as_str(), found.name.as_str(), found.models), (api, name, vec!["qwen".to_owned()]));
    }
    assert!(local::find_servers("127.0.0.1:1").is_err());
}

#[test]
fn edits_the_project_but_nothing_outside_or_protected() {
    let app = project();
    let (address, seen) = server(
        "/api/tags",
        vec![
            call("read_file", json!({"path": "login.js"})),
            call("read_file", json!({"path": "../secret.txt"})),
            call("replace_in_file", json!({"path": "login.js", "old": "nul\n", "new": "null\n"})),
            call("create_file", json!({"path": ".git/hooks/pre-commit", "content": "bad"})),
            call("create_file", json!({"path": "new/../../escape.txt", "content": "bad"})),
            call("create_file", json!({"path": "docs/a.md", "content": "hi"})),
            say("<think>hmm</think>Fixed login.js"),
        ],
    );
    let steps = Mutex::new(vec![]);
    let answer = local::run(&format!("http://{address}"), "ollama", "qwen", true, &app, "Fix it", &|s, _| {
        steps.lock().unwrap().push(s.to_owned());
        true
    })
    .unwrap();
    assert_eq!((answer.text.as_str(), answer.tokens), ("Fixed login.js", 105));
    assert_eq!(std::fs::read_to_string(app.join("login.js")).unwrap(), "let user = null\n");
    assert_eq!(std::fs::read_to_string(app.join("docs/a.md")).unwrap(), "hi");
    assert!(!app.join(".git/hooks").exists() && !app.join("../escape.txt").exists());
    let last = seen.lock().unwrap().last().unwrap().clone();
    assert_eq!(last["options"]["num_ctx"], 16384);
    assert!(last.to_string().contains("let user = nul") && !last.to_string().contains("TOPSECRET"));
    assert!(steps.lock().unwrap().contains(&"Editing login.js".to_owned()));
}

#[test]
fn read_only_means_read_only() {
    let app = project();
    let (address, seen) =
        server("/api/tags", vec![call("replace_in_file", json!({"path": "login.js", "old": "nul", "new": "x"})), say("ok")]);
    local::run(&format!("http://{address}"), "ollama", "qwen", false, &app, "t", &|_, _| true).unwrap();
    assert_eq!(std::fs::read_to_string(app.join("login.js")).unwrap(), "let user = nul\n");
    assert!(!seen.lock().unwrap()[0]["tools"].to_string().contains("replace_in_file"));
}

#[test]
fn openai_style_servers_and_models_without_tools_work() {
    let app = project();
    let openai = |message: Value| (200, json!({"choices": [{"message": message}], "usage": {"total_tokens": 7}}));
    let (address, seen) = server(
        "/v1/models",
        vec![
            openai(
                json!({"role": "assistant", "tool_calls": [{"id": "c1", "type": "function", "function": {"name": "search", "arguments": "{\"text\":\"USER\"}"}}]}),
            ),
            openai(json!({"role": "assistant", "content": "found"})),
        ],
    );
    let answer = local::run(&format!("http://{address}"), "openai", "qwen", false, &app, "t", &|_, _| true).unwrap();
    assert_eq!((answer.text.as_str(), answer.tokens), ("found", 14));
    let sent = seen.lock().unwrap()[1]["messages"][3].clone();
    assert_eq!(sent["tool_call_id"], "c1");
    assert!(sent["content"].as_str().unwrap().contains("login.js:1"));
    let (address, _) = server("/api/tags", vec![(400, json!({"error": "qwen does not support tools"})), say("plain")]);
    assert!(
        local::run(&format!("http://{address}"), "ollama", "qwen", false, &app, "t", &|_, _| true)
            .unwrap()
            .text
            .contains("without seeing any files")
    );
}

#[test]
fn windows_line_endings_are_kept_and_network_paths_refused() {
    let app = project();
    std::fs::write(app.join("win.txt"), "one\r\ntwo\r\nthree").unwrap();
    let (address, seen) = server(
        "/api/tags",
        vec![
            call("replace_in_file", json!({"path": "win.txt", "old": "one\ntwo", "new": "1\n2"})),
            call("read_file", json!({"path": "/\\localhost\\nowhere\\a.txt"})),
            say("ok"),
        ],
    );
    local::run(&format!("http://{address}"), "ollama", "qwen", true, &app, "t", &|_, _| true).unwrap();
    assert_eq!(std::fs::read_to_string(app.join("win.txt")).unwrap(), "1\r\n2\r\nthree");
    assert!(seen.lock().unwrap().last().unwrap().to_string().contains("That path isn't allowed."));
}

#[test]
fn a_model_that_keeps_failing_is_stopped() {
    let app = project();
    let bad = || call("read_file", json!({"path": "missing.txt"}));
    let run = |answers: Vec<(u16, Value)>| {
        let (address, _) = server("/api/tags", answers);
        local::run(&format!("http://{address}"), "ollama", "qwen", false, &app, "t", &|_, _| true)
    };
    let error = run((0..8).map(|_| bad()).collect()).err().unwrap();
    assert!(error.contains("stopped after 8 failed steps in a row"), "{error}");
    // One that works in between starts the count again.
    let mut answers: Vec<_> = (0..7).map(|_| bad()).collect();
    answers.push(call("read_file", json!({"path": "login.js"})));
    answers.extend((0..7).map(|_| bad()));
    answers.push(say("ok"));
    assert_eq!(run(answers).unwrap().text, "ok");
}
