//! The AI command-line tools Shiftover knows how to run, and how each one takes a task.

/// How a tool is given its task. It's never put on the command line, so nothing in it can run as a command.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Task {
    Stdin,
    /// The path of a file holding the task goes at the end.
    File,
}

#[derive(Debug)]
pub struct Tool {
    pub kind: &'static str,
    pub name: &'static str,
    /// Who the work is sent to.
    pub maker: &'static str,
    pub program: &'static str,
    pub install: &'static str,
    pub task: Task,
    /// Arguments for one task: read-only, then with file editing on.
    pub run: [&'static [&'static str]; 2],
    /// Arguments for an interactive terminal: read-only, then with file editing on.
    pub open: [&'static [&'static str]; 2],
}

const ON_STDIN: &str = "Do the task given on stdin.";

pub const TOOLS: [Tool; 7] = [
    Tool {
        kind: "codex",
        name: "ChatGPT",
        maker: "OpenAI",
        program: "codex",
        install: "npm install -g @openai/codex",
        task: Task::Stdin,
        run: [
            &["exec", "--sandbox", "read-only", "--skip-git-repo-check", "--color", "never", "-"],
            &["exec", "--sandbox", "workspace-write", "--skip-git-repo-check", "--color", "never", "-"],
        ],
        open: [&["--sandbox", "read-only"], &["--sandbox", "workspace-write"]],
    },
    Tool {
        kind: "gemini",
        name: "Gemini",
        maker: "Google",
        program: "gemini",
        install: "npm install -g @google/gemini-cli",
        task: Task::Stdin,
        run: [&["--approval-mode", "plan", "-p", ON_STDIN], &["--approval-mode", "auto_edit", "-p", ON_STDIN]],
        open: [&["--approval-mode", "plan"], &["--approval-mode", "auto_edit"]],
    },
    Tool {
        kind: "grok",
        name: "Grok",
        maker: "xAI",
        program: "grok",
        install: "irm https://x.ai/cli/install.ps1 | iex",
        task: Task::File,
        run: [
            &["--no-auto-update", "--tools", "read_file,grep,list_dir", "--prompt-file"],
            &[
                "--no-auto-update",
                "--tools",
                "read_file,grep,list_dir,search_replace",
                "--permission-mode",
                "acceptEdits",
                "--prompt-file",
            ],
        ],
        open: [&["--deny", "Edit", "--deny", "Write"], &["--permission-mode", "acceptEdits"]],
    },
    Tool {
        kind: "copilot",
        name: "Copilot",
        maker: "GitHub",
        program: "copilot",
        install: "npm install -g @github/copilot",
        task: Task::Stdin,
        run: [
            &["-s", "--no-ask-user", "--deny-tool=write", "--deny-tool=shell"],
            &["-s", "--no-ask-user", "--allow-tool=write", "--deny-tool=shell"],
        ],
        open: [&["--deny-tool=write"], &["--allow-tool=write"]],
    },
    Tool {
        kind: "qwen",
        name: "Qwen",
        maker: "the provider you sign in to",
        program: "qwen",
        install: "npm install -g @qwen-code/qwen-code",
        task: Task::Stdin,
        run: [&["--approval-mode", "plan", "-p", ON_STDIN], &["--approval-mode", "auto-edit", "-p", ON_STDIN]],
        open: [&["--approval-mode", "plan"], &["--approval-mode", "auto-edit"]],
    },
    Tool {
        kind: "vibe",
        name: "Mistral",
        maker: "Mistral",
        program: "vibe",
        install: "uv tool install --python 3.14 mistral-vibe",
        task: Task::Stdin,
        run: [&["--approval-policy", "ask", "-p"], &["--approval-policy", "accept-edits", "-p"]],
        open: [&["--approval-policy", "ask"], &["--approval-policy", "accept-edits"]],
    },
    Tool {
        kind: "opencode",
        name: "OpenCode",
        maker: "the provider you picked in it",
        program: "opencode",
        install: "npm install -g opencode-ai",
        task: Task::Stdin,
        // Without --standalone it leaves a background service running after the task.
        run: [&["run", "--standalone", "--agent", "plan"], &["run", "--standalone", "--agent", "build"]],
        open: [&["--standalone"], &["--standalone"]],
    },
];

pub fn tool(kind: &str) -> Option<&'static Tool> {
    TOOLS.iter().find(|t| t.kind == kind)
}

#[test]
fn every_tool_is_read_only_until_editing_is_allowed() {
    for t in &TOOLS {
        assert!(tool(t.kind).is_some_and(|found| found.program == t.program));
        assert_ne!(t.run[0], t.run[1], "{} ignores the setting", t.name);
        let words = t.run[0].join(" ");
        for risky in ["workspace-write", "auto_edit", "auto-edit", "accept", "allow-tool", "search_replace", "yolo", "build"] {
            assert!(!words.contains(risky), "{} could edit files: {words}", t.name);
        }
        assert!(!t.run[1].join(" ").contains("yolo"));
    }
}
