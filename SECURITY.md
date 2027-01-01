# Security

Please report security problems privately through this repository's **Security** tab ("Report a vulnerability"), not in a
public issue. Only the latest release gets fixes.

## What Shiftover can touch

- **Logins:** it never opens Claude's login files. It asks Claude Code who is signed in, and gives each account its own folder.
- **Local data:** settings, activity and handover sheets are plain files in `%LOCALAPPDATA%\Shiftover`,
  `~/Library/Application Support/Shiftover` on a Mac, or `~/.local/share/Shiftover` on Linux. They can contain your
  prompts and file names. Activity and sheets are removed after 30 days, the next time the app starts.
- **Helpers:** ChatGPT, Gemini, Grok, Copilot, Qwen, Mistral and OpenCode jobs run through their own command-line tools, so
  project content goes to those companies, or to the provider you picked in the tool.
  A custom helper is a program you choose, and it runs with your permissions.
- **Updates:** it asks GitHub for this repository's releases over HTTPS. It only installs one after you agree, from this
  repository, and only if it matches the checksum GitHub lists. Releases aren't signed, so this relies on the GitHub account.
- **Local models:** they can only reach files inside the project and can't run commands. Editing is off by default, and
  `.git`, `.claude`, `.vscode`, `.husky` and `.mcp.json` are always protected. Traffic to them is unencrypted HTTP, so keep them
  on a network you trust.
