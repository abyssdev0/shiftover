//! Runs a model from Ollama, LM Studio or another OpenAI-style server as a small agent inside one project folder.
use crate::{Res, clip, list, text};
use serde_json::{Value, json};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

const MAX_STEPS: usize = 30;
/// A model whose tool calls fail this many times in a row is stopped.
const MOST_FAILURES: usize = 8;
const CONTEXT: u64 = 16_384;
/// Rough character budget that keeps the conversation inside CONTEXT tokens, with room for the answer.
const KEEP_CHARS: usize = 36_000;
const SKIP: [&str; 9] = [".git", "node_modules", "target", "build", "dist", ".gradle", ".venv", "__pycache__", ".next"];
/// Files here can make other programs run commands, so a local model never writes to them.
const NO_WRITE: [&str; 5] = [".git", ".claude", ".vscode", ".husky", ".mcp.json"];

#[derive(Clone, Debug)]
pub struct Server {
    pub name: String,
    pub url: String,
    pub api: String,
    pub models: Vec<String>,
}

fn request(url: &str, body: Option<&Value>, seconds: u64) -> Res<Value> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .proxy(None)
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(4)))
        .timeout_global(Some(Duration::from_secs(seconds)))
        .build()
        .into();
    let reply = match body {
        Some(body) => agent.post(url).header("content-type", "application/json").send(body.to_string()),
        None => agent.get(url).call(),
    };
    let mut reply = reply.map_err(|e| format!("Couldn't reach {url}: {e}"))?;
    let status = reply.status();
    let raw = reply.body_mut().read_to_string().map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(format!("{url} answered {status}: {}", clip(&raw, 300)));
    }
    serde_json::from_str(&raw).map_err(|_| format!("{url} didn't answer like an AI server."))
}

/// Asks a server which models it has right now.
pub fn models(url: &str, api: &str) -> Res<Vec<String>> {
    let (path, items, key) = if api == "ollama" { ("/api/tags", "models", "name") } else { ("/v1/models", "data", "id") };
    let found = request(&format!("{url}{path}"), None, 8)?;
    let mut names: Vec<_> = list(&found, items)
        .iter()
        .map(|m| text(m, key).to_owned())
        .filter(|m| !m.is_empty() && !m.to_lowercase().contains("embed"))
        .collect(); // embedding models can't chat
    names.sort_by_key(|n| n.to_lowercase());
    Ok(names)
}

fn probe(url: &str) -> Res<Server> {
    // llama.cpp also answers some of Ollama's addresses, but only Ollama reports a version here.
    let ollama = request(&format!("{url}/api/version"), None, 8).is_ok_and(|v| v["version"].is_string());
    let api = if ollama { "ollama" } else { "openai" };
    let name = if ollama {
        "Ollama"
    } else {
        let info = request(&format!("{url}/v1/models"), None, 8)?;
        if !info["data"].is_array() {
            return Err(format!("{url} didn't answer like an AI server."));
        }
        if info.to_string().contains("llamacpp") || url.ends_with(":8080") {
            "llama.cpp"
        } else if url.ends_with(":1234") {
            "LM Studio"
        } else {
            "Local AI"
        }
    };
    Ok(Server { name: name.into(), url: url.into(), api: api.into(), models: models(url, api)? })
}

/// Finds AI servers from whatever was typed: "192.168.1.50", "ai-pc:8080" or a full address.
/// Without a port it checks the usual ones for Ollama, llama.cpp and LM Studio, and returns every server it finds.
pub fn find_servers(typed: &str) -> Res<Vec<Server>> {
    let typed = typed.trim().trim_end_matches('/').trim_end_matches("/v1");
    if typed.is_empty() {
        return Err("Type your AI PC's address first.".into());
    }
    if typed.starts_with("https://") {
        return Err("Only http:// addresses on your own network work for now.".into());
    }
    let host = typed.trim_start_matches("http://");
    let urls = if host.contains(':') {
        vec![format!("http://{host}")]
    } else {
        [11434, 8080, 1234].iter().map(|p| format!("http://{host}:{p}")).collect()
    };
    let checks: Vec<_> = urls.into_iter().map(|url| std::thread::spawn(move || probe(&url))).collect();
    let (mut found, mut problem) = (vec![], String::new());
    for check in checks {
        match check.join() {
            Ok(Ok(server)) => found.push(server),
            Ok(Err(error)) if problem.is_empty() => problem = error,
            _ => {}
        }
    }
    if !found.is_empty() {
        return Ok(found);
    }
    Err(format!(
        "{problem}\n\nCheck that the AI PC is on, its AI server allows connections from your network, and its firewall lets this PC in."
    ))
}

/// The real path of something in the project. Links and ".." that lead outside are refused.
fn inside(root: &Path, asked: &str) -> Res<PathBuf> {
    if crate::on_network(asked) || asked.contains('?') {
        return Err("That path isn't allowed.".into());
    }
    let mut near = root.join(asked);
    let mut rest = vec![];
    // Unlike exists(), this also sees a link whose target is missing, so nothing can be created through one.
    while near.symlink_metadata().is_err() {
        match near.components().next_back() {
            Some(Component::Normal(name)) => {
                let shown = name.to_string_lossy();
                if shown.contains(':') || shown.ends_with(['.', ' ']) {
                    return Err("That file name isn't allowed.".into());
                }
                rest.push(name.to_owned());
            }
            _ => return Err("That path isn't allowed.".into()),
        }
        if !near.pop() {
            return Err("That path isn't allowed.".into());
        }
    }
    let mut full = near.canonicalize().map_err(|e| e.to_string())?;
    if !full.starts_with(root) {
        return Err("That path is outside the project.".into());
    }
    full.extend(rest.iter().rev());
    Ok(full)
}

fn writable(root: &Path, asked: &str) -> Res<PathBuf> {
    let path = inside(root, asked)?;
    let blocked = path
        .strip_prefix(root)
        .is_ok_and(|p| p.components().any(|c| NO_WRITE.iter().any(|n| c.as_os_str().eq_ignore_ascii_case(n))));
    if blocked { Err("That location is protected.".into()) } else { Ok(path) }
}

fn walk(folder: &Path, each: &mut dyn FnMut(&Path) -> bool) -> bool {
    let mut entries: Vec<_> = fs::read_dir(folder).into_iter().flatten().flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    entries.iter().all(|entry| match entry.file_type() {
        Ok(kind) if kind.is_dir() => SKIP.contains(&&*entry.file_name().to_string_lossy()) || walk(&entry.path(), each),
        Ok(kind) if kind.is_file() => each(&entry.path()),
        _ => true, // links are skipped
    })
}

fn use_tool(root: &Path, edit: bool, name: &str, args: &Value) -> Res<String> {
    let shown = |p: &Path| p.strip_prefix(root).unwrap_or(p).to_string_lossy().replace('\\', "/");
    let path = text(args, "path");
    match name {
        "list_files" => {
            let mut found = vec![];
            let complete = walk(&inside(root, path)?, &mut |p| {
                found.push(shown(p));
                found.len() < 300
            });
            if !complete {
                found.push("(more files not shown)".into());
            }
            Ok(found.join("\n"))
        }
        "read_file" => {
            let file = inside(root, path)?;
            if fs::metadata(&file).is_ok_and(|m| m.len() > 20_000_000) {
                return Err("That file is too big to read. Use search instead.".into());
            }
            let content = String::from_utf8_lossy(&fs::read(file).map_err(|e| e.to_string())?).into_owned();
            let from = args["from_line"].as_u64().unwrap_or(1).max(1) as usize;
            let part = content.lines().skip(from - 1).take(400).collect::<Vec<_>>().join("\n");
            let total = content.lines().count();
            Ok(format!("{}\n(from line {from}; the file has {total} lines)", clip(&part, 12_000)))
        }
        "search" => {
            let wanted = text(args, "text").to_lowercase();
            if wanted.is_empty() {
                return Err("Give some text to search for.".into());
            }
            let mut hits = vec![];
            walk(root, &mut |p| {
                if fs::metadata(p).is_ok_and(|m| m.len() < 1_000_000)
                    && let Ok(content) = fs::read_to_string(p)
                {
                    hits.extend(
                        content
                            .lines()
                            .enumerate()
                            .filter(|(_, l)| l.to_lowercase().contains(&wanted))
                            .take(60 - hits.len())
                            .map(|(n, l)| format!("{}:{}: {}", shown(p), n + 1, clip(l.trim(), 200))),
                    );
                }
                hits.len() < 60
            });
            Ok(if hits.is_empty() { "Nothing found.".into() } else { hits.join("\n") })
        }
        "replace_in_file" if edit => {
            let file = writable(root, path)?;
            let content = fs::read_to_string(&file).map_err(|e| e.to_string())?;
            // read_file shows plain line endings, so they're put back to what the file uses.
            let ending = if content.contains("\r\n") { "\r\n" } else { "\n" };
            let [old, new] = ["old", "new"].map(|key| text(args, key).replace("\r\n", "\n").replace('\n', ending));
            match if old.is_empty() { 0 } else { content.matches(&old).count() } {
                1 => fs::write(&file, content.replacen(&old, &new, 1)).map(|()| "Changed.".into()).map_err(|e| e.to_string()),
                0 => Err("The old text isn't in the file. Read it again and copy the text exactly.".into()),
                _ => Err("The old text appears more than once. Include more lines around it.".into()),
            }
        }
        "create_file" if edit => {
            let file = writable(root, path)?;
            if file.exists() {
                return Err("That file already exists. Use replace_in_file.".into());
            }
            if let Some(folder) = file.parent() {
                fs::create_dir_all(folder).map_err(|e| e.to_string())?;
            }
            fs::write(&file, text(args, "content")).map(|()| "Created.".into()).map_err(|e| e.to_string())
        }
        _ => Err("There is no such tool.".into()),
    }
}

fn tools(edit: bool) -> Value {
    let tool = |name: &str, about: &str, fields: &[(&str, &str)], needed: &[&str]| {
        let properties: serde_json::Map<_, _> = fields.iter().map(|(n, kind)| ((*n).to_owned(), json!({"type": kind}))).collect();
        json!({"type": "function", "function": {"name": name, "description": about,
            "parameters": {"type": "object", "properties": properties, "required": needed}}})
    };
    let mut all = vec![
        tool(
            "list_files",
            "List files under a project folder. Use \".\" for the whole project.",
            &[("path", "string")],
            &["path"],
        ),
        tool("read_file", "Read up to 400 lines of a file.", &[("path", "string"), ("from_line", "integer")], &["path"]),
        tool("search", "Find text in the project's files.", &[("text", "string")], &["text"]),
    ];
    if edit {
        all.push(tool(
            "replace_in_file",
            "Replace one exact piece of text in a file.",
            &[("path", "string"), ("old", "string"), ("new", "string")],
            &["path", "old", "new"],
        ));
        all.push(tool("create_file", "Create a new file.", &[("path", "string"), ("content", "string")], &["path", "content"]));
    }
    Value::Array(all)
}

fn doing(name: &str, args: &Value) -> String {
    let path = clip(text(args, "path"), 60);
    match name {
        "read_file" => format!("Reading {path}"),
        "search" => format!("Searching for {}", clip(text(args, "text"), 40)),
        "replace_in_file" => format!("Editing {path}"),
        "create_file" => format!("Creating {path}"),
        _ => "Looking through the files".into(),
    }
}

/// Drops the oldest tool results first, so the task itself never falls out of the model's memory.
fn trim(messages: &mut [Value]) {
    let mut size: usize = messages.iter().map(|m| m.to_string().len()).sum();
    let last = messages.len().saturating_sub(2);
    for message in messages.iter_mut().take(last).filter(|m| text(m, "role") == "tool") {
        if size <= KEEP_CHARS {
            break;
        }
        size -= text(message, "content").len();
        message["content"] = json!("(old result removed to save space; ask again if needed)");
    }
}

pub struct Answer {
    pub text: String,
    pub tokens: u64,
}

/// Works on one task until the model answers. `step` hears what it's doing and returns false to stop.
pub fn run(
    url: &str,
    api: &str,
    model: &str,
    edit: bool,
    project: &Path,
    task: &str,
    step: &dyn Fn(&str, u64) -> bool,
) -> Res<Answer> {
    let root = project.canonicalize().map_err(|e| format!("Couldn't open the project folder: {e}"))?;
    let rules = format!(
        "You are a careful coding helper working in one project folder. Use the tools to look at the real files before \
        answering, and never guess what they contain. {} When you're finished, reply with a short, complete answer: what you found or \
        changed, naming the files. If you couldn't do something, say so.",
        if edit { "You may edit files, but only what the task needs." } else { "You can only read files, not change them." }
    );
    let mut messages = vec![json!({"role": "system", "content": rules}), json!({"role": "user", "content": task})];
    let (mut tokens, mut with_tools, mut failures) = (0, true, 0);
    let ollama = api == "ollama";
    let address = format!("{url}{}", if ollama { "/api/chat" } else { "/v1/chat/completions" });
    for _ in 0..MAX_STEPS {
        if !step("Thinking", tokens) {
            return Err("Stopped.".into());
        }
        trim(&mut messages);
        let mut body = json!({"model": model, "messages": messages, "stream": false});
        if with_tools {
            body["tools"] = tools(edit);
        }
        if ollama {
            body["options"] = json!({"num_ctx": CONTEXT});
        } // Ollama's own default is small and cuts tasks off silently
        let reply = match request(&address, Some(&body), 600) {
            Err(error) if with_tools && (error.contains("does not support tools") || error.contains("--jinja")) => {
                with_tools = false;
                continue;
            }
            other => other?,
        };
        let count = |v: &Value| v.as_u64().unwrap_or(0);
        tokens += if ollama {
            count(&reply["prompt_eval_count"]) + count(&reply["eval_count"])
        } else {
            count(&reply["usage"]["total_tokens"])
        };
        let message = if ollama { reply["message"].clone() } else { reply["choices"][0]["message"].clone() };
        if !message.is_object() {
            return Err("The AI server sent an empty answer.".into());
        }
        let calls = list(&message, "tool_calls").to_vec();
        if calls.is_empty() {
            let said = text(&message, "content");
            let said = said.rsplit_once("</think>").map_or(said, |(_, after)| after).trim();
            if said.is_empty() {
                return Err("The model finished without an answer.".into());
            }
            let note = if with_tools { "" } else { "(This model can't use tools, so it answered without seeing any files.)\n\n" };
            return Ok(Answer { text: format!("{note}{said}"), tokens });
        }
        messages.push(message);
        for call in calls {
            let (name, raw) = (text(&call["function"], "name"), &call["function"]["arguments"]);
            let args = raw.as_str().map_or_else(|| raw.clone(), |s| serde_json::from_str(s).unwrap_or_default());
            if !step(&doing(name, &args), tokens) {
                return Err("Stopped.".into());
            }
            let result = use_tool(&root, edit, name, &args);
            failures = if result.is_ok() { 0 } else { failures + 1 };
            if let Err(error) = &result
                && failures >= MOST_FAILURES
            {
                return Err(format!("it was stopped after {failures} failed steps in a row. The last one: {error}"));
            }
            let result = result.unwrap_or_else(|e| format!("Error: {e}"));
            messages.push(json!({"role": "tool", "content": result, "tool_name": name, "tool_call_id": call["id"]}));
        }
    }
    Err(format!("The model didn't finish within {MAX_STEPS} steps. Give it a smaller task."))
}
