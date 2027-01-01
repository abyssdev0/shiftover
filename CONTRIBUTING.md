# Contributing

Thanks for helping. For anything bigger than a small fix, open an issue first so we can agree on the approach.

## Set up

Install [Rust](https://rustup.rs) and Microsoft's C++ Build Tools, or a C compiler on Linux, then:

```
cargo run --bin shiftover
cargo test
```

Build the standalone app with `cargo build --locked`. The same binary runs the UI, hooks and helpers.

## Where things are

| File | What it does |
| --- | --- |
| `src/main.rs` | The window and its main pages |
| `src/workspace.rs` | Account and helper pages, with their terminal tabs |
| `src/terminal.rs` | One terminal tab: its program, screen, keyboard and mouse |
| `src/dash.rs` | Several terminals on one screen |
| `src/themes.rs` | Colour themes |
| `src/gallery.rs` | Picture previews and the large view |
| `src/reopen.rs` | Brings open tabs back after **Restart now** |
| `src/notify.rs` | Notifications on each system |
| `src/mac.rs` | What only a Mac needs: PATH, Cmd+Q and running in the background |
| `src/linux.rs` | What only Linux needs: ending process trees, finding programs, the app menu entry |
| `src/update.rs` | Finds, checks and installs a newer version |
| `src/lib.rs` | Accounts, usage, tracking, launching and handover |
| `src/history.rs` | Finds the chats Claude Code has saved |
| `src/pictures.rs` | Finds the pictures a chat made or looked at |
| `src/helpers.rs` | The AI tools Shiftover knows, with their install commands and arguments |
| `src/local.rs` | The agent that runs local models, and its file safety rules |
| `src/tool.rs` | What Claude Code runs in the background: status line, hooks and the `ask_helper` tool |

## Ground rules

- Run `cargo fmt`, `cargo clippy --all-targets` and `cargo test` before opening a pull request.
- Add a test for logic changes, especially anything in `src/local.rs` that touches files.
- Never read or store login tokens. Accounts are kept apart with Claude Code's own `CLAUDE_CONFIG_DIR` setting.
- Switching to another account always needs the user's click. Automatic account rotation is out of scope.
