# Changelog

## 1.0.0-beta.7

- Watch now explains why a helper failed or stopped, even if it printed nothing.
- Open tabs are saved while you work so they can return after a crash or forced shutdown.
- Long chats now tell you when handover is waiting for the current turn to end.
- The weekly reset time no longer covers the percentage in narrow places.
- Watch live helper output, see the reported model and effort, and reopen finished Codex chats in a terminal tab.
- Settings are tidier, in four sections. You now add accounts on the **Usage** page
- Weekly limits show the day and time they reset, and an unused 5-hour limit says that it starts with your next message
- Added a Usage page with account limits, weekly pace warnings, token and tool charts, and CSV export.

## 1.0.0-beta.6

- Your open terminals come back when you close Shiftover and open it again, not only after **Restart now**
- Shiftover for Mac, for Apple silicon and Intel, with the same pages, terminals, helpers, handovers and updates. It's new and not
  fully tested yet
- Shiftover for Linux, with the same pages and features as on Windows. It's new and not fully tested yet

## 1.0.0-beta.5

- **Restart now** opens your terminals again after an update, each with its own chat. Helpers start a new chat. This works from
  the first update after this version
- Tabs for local models and custom programs no longer end as soon as they open

## 1.0.0-beta.4

- Terminals showing on the Dash are never closed for being unused
- **Continue** on a chat that was moved to the background opens the running one, not an old copy
- Closing a tab no longer marks a chat as ended when it carries on in the background
- A chat that's watching for something isn't closed for being unused. After a handover its old tab still closes
- An update that's ready is no longer offered again
- Less reading at start when several long chats are open

## 1.0.0-beta.3

- Shiftover tells you when a newer version is out. Press **Update now** to install it, or turn it off in Settings. Betas 1 and 2
  can't do this, so download this one yourself
- Open chats keep running during an update. The new version starts when you next open the app, or when you press **Restart now**

## 1.0.0-beta.2

- Download and run a single Windows executable. Hooks, helper chats and licence notices are built in.
- Keep the file in place while chats are running. Close them before replacing it.

## 1.0.0-beta.1

First public version.

- Track 5-hour and weekly usage for up to six Claude Code accounts
- Usage refreshes by itself and on request, and shows how old each reading is
- Hand work to a new chat through a short handover sheet, on another account or the same one
- Saved projects, with one-click continue for earlier Claude Code chats
- **Fresh chat** opens a clean terminal, and **Hand over** also works when you have one account
- Optional automatic handover on the same account when a conversation gets long
- Remembers handed-over chats, and notices when a chat's window is closed
- Optional closing of the old tab after a handover, even with background jobs running if you choose, and a button to close
  unused windows
- Terminals inside the app, with typing, selecting, copying, pasting from other windows and dropping files
- Each terminal can have its own project, without changing the default for the others
- Claude tabs you haven't used for a while close by themselves. The chats stay saved
- Double-click a Claude tab to send your message right away
- Closing a tab also ends what it started
- Previews of the pictures a chat made or looked at, with a large view, also for chats opened by an older version
- Updates also reach chats that are already open
- Buttons for effort, Ultracode and model, shared or set per account
- Windows notifications when an account is nearly full or used up
- Live task lists and activity
- A Dash that shows several terminals on one screen
- Nine colour themes, each in light and dark
- ChatGPT, Gemini, local models and custom programs as helpers. One is stopped only after 60 minutes without progress
- Grok, Copilot, Qwen, Mistral and OpenCode as helpers. These are new and not yet tested on real tasks
- Ollama, llama.cpp and LM Studio connections with live model lists
