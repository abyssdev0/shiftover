<div align="center">

<img src="assets/icon.svg" width="96" alt="">

# Shiftover

**Hand over your Claude Code work without starting again.**

A small app for Windows, Mac and Linux that shows how much of each limit you've used, moves work into a fresh chat with a short handover
sheet, and lets Claude pass jobs to ChatGPT, Gemini, other AI tools or models running on your own PC.

[Download](../../releases) · [Get started](#get-started) · [Local models](#local-models) · [Other AI helpers](#other-ai-helpers) · [Report a problem](../../issues)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/overview-dark.png">
  <img src="docs/images/overview-light.png" width="850" alt="The Shiftover overview: three Claude accounts with weekly and 5-hour usage bars, an offer to hand over, and a live task list">
</picture>

<sub>All screenshots use sample data.</sub>

</div>

> [!NOTE]
> Shiftover is in beta and unofficial. It isn't made or endorsed by Anthropic, OpenAI, Google or any other company named here.

## What it does

- **Usage page.** Compare limits, tokens by model and tool calls across accounts, and export a local CSV report.
- **Live usage.** 5-hour and weekly limits with reset times, using the numbers Claude Code itself reports.
- **Short handovers.** The old chat writes a short sheet and a new chat starts from it, so the new one doesn't have to
  re-read the whole conversation. If the old chat has hit its limit, Shiftover builds a simpler sheet from what it tracked.
- **Fresh chats.** Open a clean terminal in one click, in any project, with nothing carried over.
- **Saved projects.** Keep your folders in one place and continue any earlier Claude Code chat in one click.
- **Several accounts.** Keep work and personal accounts signed in side by side, each with its own name, colour and plan.
- **Effort and model.** Pick them with buttons instead of typing commands, and turn on Ultracode with any effort level. Each
  account can have its own settings, picked on its own page or on the Overview, where **Change** shows the buttons.
- **Compact at.** Choose Default, 200k, 400k, 600k or 1M tokens under Model. Default keeps Claude Code’s settings.
  The selection applies when you open or continue a chat. Claude may summarize it before an automatic handover triggers.
- **Alerts.** A notification and sound when an account is nearly full, and again when it runs out.
- **Dash.** Watch several Claude, ChatGPT and other terminals on one screen, and type into any of them.
- **Themes.** Nine colour themes, each with a light and a dark version.
- **Live activity.** See which tasks are done, in progress and up next, and which chat needs you.
- **Pictures.** See the pictures a chat made or looked at beside its terminal.
- **Helpers.** Claude can give jobs to ChatGPT (through Codex), Gemini, [other AI tools](#other-ai-helpers), local models or any
  command-line program you add.
- **Watch** helper jobs and reopen finished Codex chats. If a job failed, it says why. Job output is kept on this PC for up to 30 days.

<img src="docs/images/account.png" width="700" alt="One account's page: its terminal, usage, live task list and the pictures the chat made">

<img src="docs/images/usage.png" width="700" alt="The Usage page: three accounts, rings for the 5-hour and weekly limits, and the tokens used">

## Get started

You need Windows, macOS 11 or newer, or Linux, and [Claude Code](https://code.claude.com/docs) already installed.

### On Windows

1. Download `Shiftover.exe` from [Releases](../../releases) and put it in a folder with no spaces in its path, such
   as `C:\Shiftover`. Keep it there while chats are open. The app runs its hooks and helpers from that same file.
2. Open `Shiftover.exe`. The app isn't signed, so Windows may show "unknown publisher". You can check the download against
   `SHA256SUMS.txt` with `Get-FileHash Shiftover.exe`, or [build it yourself](#build-it-yourself).

### On a Mac

> **The Mac version is new and hasn't been fully tested.** It passes its automatic tests and opens on a Mac, but nobody has used it
> with real Claude Code chats yet, and it hasn't run on an Intel Mac. Expect rough edges, and please
> [report problems](../../issues).

1. Download `Shiftover-mac.zip` from [Releases](../../releases), open it, and move **Shiftover** to your Applications folder. It
   runs on Apple silicon and Intel Macs.
2. Open it. The app isn't signed with Apple, so macOS blocks it the first time. Go to **System Settings > Privacy & Security**
   and press **Open Anyway**. You only do this once.

Some things differ on a Mac:

- Copy and paste with Cmd+C and Cmd+V. Ctrl+C always interrupts.
- Cmd+Left and Cmd+Right go to the start and end of the line, and Cmd+Backspace deletes back to the start.
- Settings and logs are in `~/Library/Application Support/Shiftover`.
- Clicking a notification doesn't bring Shiftover to the front.
- macOS asks before Shiftover reaches AI models on your network, or folders such as Documents. Press **Allow** if you want that.

### On Linux

> **The Linux version is new and hasn't been fully tested.** It passes its automatic tests, but it hasn't been tried with real
> Claude Code chats or on a normal desktop yet. Expect rough edges, and please [report problems](../../issues).

1. Download `Shiftover-linux-x86_64` from [Releases](../../releases). It needs a 64-bit PC with glibc 2.35 or newer, such as
   Ubuntu 22.04, Debian 12 or Fedora 36.
2. In the download folder, run the lines below. They add Shiftover to your app menu and put the program in `~/.local/bin`, so you
   can delete the download afterwards. To check it first, compare it with `SHA256SUMS-linux.txt` using `sha256sum`.

   ```
   chmod +x Shiftover-linux-x86_64
   ./Shiftover-linux-x86_64 --install
   ```

Shiftover uses a few tools most desktops already have: `curl` for updates, `notify-send` for alerts, and `zenity` or a desktop
portal to pick folders. On Wayland it runs through XWayland.

### First chat

1. Choose a project, then press **Fresh chat** on an account. The first one uses your existing Claude Code login.
2. Work as normal. Usage appears within a minute or so of signing in.

Usage refreshes after each reply in a chat opened from Shiftover, every few minutes while the app is open, and when you press
**Refresh**. Checking it doesn't use any of your limit. Live tasks come only from chats opened in Shiftover. Those chats use its status line in place of your own, and your Claude settings
files aren't changed.

### Projects and earlier chats

<img src="docs/images/projects.png" width="700" alt="A project's page with its saved chats, each with Continue, Fresh chat and Hand over buttons">

Every folder you choose is saved under **Projects**, along with the chats Claude Code has stored for it on this PC, including
ones started outside Shiftover. **Continue** reopens a chat with its full history, or shows its tab if it's already open. For a long chat, **Hand over** uses less of
your limit. **Fresh chat** opens a clean terminal in that chat's project. Chats that only exist in the cloud don't appear.

### In-app terminals

Select an account or helper and press **Open terminal**. Use **+ New** for another tab in your default project, or **+ New in**
to pick a project for that tab only. The other tabs and the default stay as they are. The **Default** button on the Overview
changes where new tabs open.
Click the terminal and type straight into it. Use the wheel to scroll. **Details** opens the existing usage and configuration
page.

- **Send now:** in a Claude tab, double-click the terminal. It sends what you typed and any waiting messages right away, even
  while Claude is working. It needs Claude Code 2.1.275 or newer. Enter still works as usual.
- **Copy:** drag to select, then press Ctrl+C. With nothing selected, Ctrl+C interrupts as usual.
- **Paste:** press Ctrl+V, or right-click and choose **Paste**. This works with text copied from any other window. It works with a
  copied picture too, if the tool in the tab can read one.
- **Files:** drop them onto the terminal.

Pictures a chat made or looked at show beside the terminal, newest first. Press one for a large view with **Previous**,
**Next**, **Open** and **Show in folder**. In a narrow window, press **Pictures** to see them. Shiftover never opens pictures on
network paths.

New chats, continued chats and handovers open inside Shiftover. External sessions stay in their original windows.
Each session has its own ×. Closing a live tab asks first, and also ends what the tab
started, except a program that detached itself, such as a web browser. Finished tabs keep their output until dismissed. Quitting Shiftover stops its live terminals. They open again next time, each with its own chat, and also after a crash or a forced shutdown. Helpers start a new chat.
[Other AI helpers](#other-ai-helpers) need their own command-line tools. Local and custom helpers accept independent tasks, one per line.

### Dash

<img src="docs/images/dash.png" width="700" alt="The Dash with three terminals on one screen, each with its account's name and state">

**Dash** shows your open terminals side by side. Press **+ Open** and pick an AI and a project to start it there, use the buttons next to **Show** to
pick which ones you see, and click a terminal to type into it. Jobs Claude gives to a helper by itself have no terminal, so the
Dash only names those while they run.

### Themes

Pick light, dark or **Match Windows** (**Match macOS** on a Mac, **Match system** on Linux), and a colour theme, under **Settings > General**.

### Handing over

Under **Settings → Handover**, edit **Session instructions** to include your own text in new and resumed Claude chats
and at the top of every handover sheet. Clear the field to send no extra instructions. Changes apply on the next launch.

Press **Hand over** to continue in a new chat on the account with the most room. If no other account has room, it uses the same
one. **Fresh chat** doesn't hand anything over. To move long chats to a new one on the same account, turn on **Hand over when a
chat gets long** in Settings. If the chat is still working by then, it says that the handover is waiting for the turn to end. Shiftover also offers a
handover when an account reaches 90% of a limit, which you can change in Settings. It never switches accounts without your
click.

To end the old chat as well, turn on **Close the old window after a handover** in Settings. It waits until the new chat has
started and nothing is running in the old one, and it only closes windows opened since Shiftover started. The old tab is then
removed. While it waits, the old tab's page names the jobs it's waiting for and has a **Close old tab** button.

To close it without waiting for those jobs, also turn on **Even if background jobs are still running**. It's off by default
because it stops them.

A chat you've handed over no longer appears in the Continue lists. It stays saved on its project's page, labelled and last in
the list.

Claude tabs you haven't used for 2 hours close by themselves, unless something is running in them or the tab is on screen. The chat
stays saved, but anything you typed and didn't send is lost. Change the time or turn it off under **Settings > Handover**.

**Close unused** on the Overview closes every window whose chat has ended or is idle with no background jobs,
except the chat you used last.

Background jobs, such as a long test, stay with the old window. A new chat can't take them over, so the sheet lists them and
tells the new chat to check that each one is alive and making progress before waiting for it.

A short sheet can miss things. It tells the new chat where the old one is saved so it can look up a detail, but read the sheet
yourself before anything important.

You're responsible for following the terms of each service you use, including any rules about having more than one account.

## Local models

<img src="docs/images/local-models.png" width="700" alt="The page for an Ollama server, with its models and the jobs they have done">

Go to **Settings > Helpers > Connect local models**, type the address of the PC that runs your models, or `localhost`, and press
**Connect**. The model list refreshes every 30 seconds.

| Server | Usual port | To allow other PCs |
| --- | --- | --- |
| Ollama | 11434 | Set `OLLAMA_HOST=0.0.0.0`, then restart it |
| llama.cpp | 8080 | `llama-server --host 0.0.0.0 --jinja` |
| LM Studio | 1234 | Turn on serving to the local network |

> [!WARNING]
> These servers have no password by default. Allow the port on your private network only, and never open it to the internet.

Then ask Claude something like *"Get Ollama to summarise this project."* Local models can list, read and search the project. With
**Can edit files** on, they can also change it, but they can't run commands or leave the project folder.

## Other AI helpers

Go to **Settings > Helpers > Add another helper AI** and pick one. If its tool is missing, the helper's page shows the install command.
Run it in PowerShell, or a terminal on Mac and Linux, restart Shiftover, then open the helper's page and press **Open** to sign in.

| Helper | Work is sent to | Install command |
| --- | --- | --- |
| ChatGPT (`codex`) | OpenAI | `npm install -g @openai/codex` |
| Gemini (`gemini`) | Google | `npm install -g @google/gemini-cli` |
| Grok (`grok`) | xAI | Windows: `irm https://x.ai/cli/install.ps1 \| iex`<br>Mac and Linux: `curl -fsSL https://x.ai/cli/install.sh \| bash` |
| Copilot (`copilot`) | GitHub | `npm install -g @github/copilot` |
| Qwen (`qwen`) | The provider you sign in to | `npm install -g @qwen-code/qwen-code` |
| Mistral (`vibe`) | Mistral | `uv tool install --python 3.14 mistral-vibe` |
| OpenCode (`opencode`) | The provider you picked in it | `npm install -g opencode-ai` |

The `npm` commands need [Node.js](https://nodejs.org), and the `uv` one needs [uv](https://docs.astral.sh/uv/).

> [!NOTE]
> Apart from ChatGPT and Gemini, these are new and haven't been tested on real tasks yet. If one doesn't work,
> [report it](../../issues).

Shiftover asks each tool to stay read-only unless you turn on **Can edit files**. It relies on the tool to respect that. Whatever they work on is sent to the company in the table.

## Privacy

Shiftover has no server, no analytics and no account of its own. Looking for [updates](#updates) asks GitHub for the public list of
releases and sends nothing about you or your chats. Settings, activity and handover sheets stay in
`%LOCALAPPDATA%\Shiftover`, `~/Library/Application Support/Shiftover` on a Mac, or `~/.local/share/Shiftover` on Linux, and it never opens your login files. See [SECURITY.md](SECURITY.md) for the details.

## Updates

While it's open, Shiftover asks GitHub for a newer version when it starts and every 6 hours. If there is one, a message offers
**Update now** or **Later**. Nothing is downloaded until you press **Update now**.

An update is checked against its checksum and test-started before it replaces the app. Your open chats keep running. The new
version starts the next time you open Shiftover, or when you press **Restart now**. That stops what the
open terminals are running, then opens them again with their chats. Helpers start a new chat. Turn updates off, or check
yourself, under **Settings > General**.

## If something goes wrong

- **No usage showing:** press **Refresh** on the account, or send a message in a chat you opened from Shiftover. Limits only appear on paid Claude plans.
- **"Couldn't find claude":** check that `claude` works in a new terminal, then restart Shiftover.
- **A local server shows as offline:** open `http://ADDRESS:11434/api/version` (Ollama) or `http://ADDRESS:8080/v1/models`
  (llama.cpp) in a browser on this PC. If that fails too, it's the server's network setting or firewall.
- **Anything else:** look in `errors.log` in `%LOCALAPPDATA%\Shiftover`, or `~/.local/share/Shiftover` on Linux, then [open an issue](../../issues).

To remove Shiftover on Linux, run `~/.local/bin/Shiftover --uninstall`, then delete `~/.local/share/Shiftover`.

To remove it on Windows, delete its folder and `%LOCALAPPDATA%\Shiftover`. Its notification name is one registry key,
`HKEY_CURRENT_USER\Software\Classes\AppUserModelId\Shiftover`, which you can delete too.

On a Mac, delete the app and `~/Library/Application Support/Shiftover`.

## Build it yourself

Install [Rust](https://rustup.rs) and Microsoft's C++ Build Tools, then run `cargo build --release --locked`.
The standalone app is `target\release\shiftover.exe`.

On a Mac, install Rust and run `xcode-select --install`, then `./packaging/package-mac.sh`. It makes `dist/Shiftover.app`.

On Linux, install Rust and a C compiler (`build-essential` on Ubuntu) and run the same command as on Windows. The app is
`target/release/shiftover`. [CONTRIBUTING.md](CONTRIBUTING.md) explains how the code is laid out.

## Licence

To read the embedded licence notices, run `.\Shiftover.exe --licenses | Out-Host` in PowerShell, or `Shiftover --licenses` on Linux.

[MIT](LICENSE). The libraries and fonts it includes are listed in [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt).
