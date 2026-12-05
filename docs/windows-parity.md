# Windows parity

Agent Island on Windows reuses the Rust core unchanged in behavior and adds a native Windows shell. This page lists every macOS feature, what it depends on, and its Windows status.

Status: **done** means built and checked by Windows CI, **partial** means built with a gap named on the line, **blocked** means it can't be built yet for the reason given, and **planned** means not started. *Unverified on Windows* means no one has run it on a Windows desktop yet. CI compiles and tests it, but nobody has clicked through it. `docs/windows-testing.md` will list those items for a manual pass.

## Architecture

This is the target design; each part lands in the PR named under Order of work.

- **Shared core.** `island-core` (store, hooks protocol, chats, plans, PRs, usage, installer) is the same code on both systems. Everything that differs lives behind `island-core/src/platform/`. It has one `macos.rs` and one `windows.rs` behind a single `cfg` switch, and feature code has no scattered `#[cfg]` blocks. The one exception is `procscan.rs`, which stays macOS-only until its Windows half lands (step 3).
- **Local IPC.** `island-ipc` gives the core and the hook one stream-socket type. It wraps `std` Unix sockets on macOS and AF_UNIX sockets through Winsock on Windows (Windows 10 1803 or later). The socket sits in `%LOCALAPPDATA%\AgentIsland`, whose ACL admits only the user, SYSTEM and administrators.
- **Windows shell.** `island-windows` is a Win32 app written in Rust on `windows-sys`. It uses a tray icon, a borderless panel placed against the taskbar, owner-drawn controls, a RichEdit transcript, GDI+ for anti-aliased shapes and Mote, and native menus and dialogs. It bundles no browser runtime and no UI framework.

## Checklist

### Core and platform

- [ ] **Local socket between hook and core.** macOS uses a Unix socket with mode 0600 in Application Support. Windows uses AF_UNIX in `%LOCALAPPDATA%\AgentIsland\island.sock`. Status: partial. The socket type is done, and Windows CI round-trips a real socket. The hook connects to `%LOCALAPPDATA%\AgentIsland\island.sock` by default, and Windows CI runs the hook→socket→core end-to-end tests. The Windows app's support folder comes with the app step.
- [x] **Process exit watching.** macOS uses kqueue `EVFILT_PROC`. Windows uses `RegisterWaitForSingleObject` on a `SYNCHRONIZE` handle. Both are event-driven with no polling. Status: done; Windows CI watches a real child exit and a wake.
- [x] **Managed agent processes (start, stop, stop all).** macOS uses a process group and `SIGTERM`. Windows uses a Job Object and `TerminateJobObject`, which stops the whole tree. Windows has no graceful stop for windowless processes, so Stop is forced there. Every child process starts with `CREATE_NO_WINDOW`, so no console windows flash. A child is added to its Job right after it starts, so a grandchild it spawns in that first instant could escape a Stop. Status: done; Windows CI kills a real group.
- [x] **Finding the agents' CLIs.** macOS searches Homebrew, `~/.local/bin` and the ChatGPT or Codex app bundles. Windows searches `~/.local/bin`, `%APPDATA%\npm`, `PATH`, and the Git and GitHub CLI folders under Program Files, accepting `.exe`, `.cmd`, `.bat` and `.com` in that order. `AGENT_ISLAND_TOOLS` uses the system's path separator. Status: done; unverified on Windows with real installs.
- [x] **Hook terminal identity.** macOS reads the ancestor chain and tty through `proc_pidinfo`. Windows walks the ancestor chain through a Toolhelp snapshot; a Windows console has no tty. `WT_SESSION`, `TERM_PROGRAM` and `VSCODE_PID` come through the environment. Status: done; Windows CI runs the hook end to end. Unverified on Windows with a real terminal.
- [ ] **Codex TUI identity (procscan).** macOS reads cwd and environment through `proc_pidinfo` and `sysctl`. On Windows, finding another process's cwd requires reading its PEB. Status: planned.
- [x] **Hook install, CRLF-safe.** The core edits `~/.claude/settings.json`, `~/.codex/hooks.json` and `config.toml`, keeping CRLF in a file that uses it. On Windows the hook command is a double-quoted native path, which runs in Git Bash and cmd. There is no `|| true` fallback there, so a hook left behind after the app is deleted shows as a non-blocking hook error until you run Uninstall. A status line that can't pass through both shells unchanged (it contains `"`, `$`, `%`, `!`, a backquote, a line break, `\\` or a trailing `\`) is left unwrapped. Status: done; unit-tested on every system, and Windows CI installs and uninstalls real files. Unverified on Windows: whether Claude Code and Codex there run hooks through Git Bash, cmd or PowerShell. PowerShell would need `& "path"`.
- [x] **Claude status line (usage).** macOS wraps the user's status line with `sh -c`. Windows runs the original through `sh` when Git Bash provides it, and otherwise through `cmd /C`. A status line the installer can't wrap safely (see the line above) is left alone, and Claude usage then has no live source. Status: done; Windows CI runs the `cmd` path end to end. Unverified on Windows: the Git Bash (`sh`) path, which falls back to `cmd` when `sh` isn't on PATH.
- [x] **Claude desktop sessions folder.** macOS reads `~/Library/Application Support/Claude`. Windows reads `%APPDATA%\Claude`. Status: done; unverified on Windows with Claude Desktop installed.
- [ ] **Codex app-server attach.** The core speaks WebSocket over Codex's control socket. On Windows it connects only if Codex exposes the same AF_UNIX socket. If it doesn't, the session stays a handoff, which is the existing fallback. Status: planned.

### Island, panel and list

- [ ] **Collapsed island (notch dots, counts, amber and green).** Windows uses a tray icon drawn from the same state, with a tooltip summary ("3 agent sessions, 1 needs your input"). Status: planned.
- [ ] **Expanded panel (hover, click, pin, outside click, auto-expand on attention).** The panel opens from the tray icon and sits against the taskbar edge on the taskbar's monitor. It auto-shows without taking focus when an agent needs you. It closes on an outside click or Esc. Hover-to-open has no tray equivalent, so it is a click. Status: planned.
- [ ] **Session list (activity sections, routes, search, paging, rows, pills, elapsed time, subagents).** Status: planned.
- [ ] **Rename, archive and delete.** These are local settings stored in the registry, matching the macOS UserDefaults keys. Status: planned.
- [ ] **Finished acknowledgement (`viewed`).** Status: planned.

### Attention

- [ ] **Approval cards (Allow, Deny, Allow for session, Answer in agent, 2 s undo, receipt, diff).** Status: planned.
- [ ] **Question cards (single, multi, other text, secret, multi-question).** Status: planned.
- [ ] **Plan cards and plan reader.** Status: planned.
- [ ] **Releasing a held request when you're already looking at its terminal.** macOS checks the frontmost terminal tab. Windows checks whether the foreground window belongs to the session's terminal process. Status: planned.
- [ ] **Pause monitoring.** A tray menu item. Status: planned.

### Conversations

- [ ] **Transcript (markdown, code blocks with Copy, tool rows, shell folding, subagent cards, images, edit summary, paging).** Rendered in a read-only RichEdit as RTF. Status: planned.
- [ ] **Composer (agent, folder, mode, model and effort, fast, Ultracode, slash commands, images by paste or file, queue and steer, stop).** Status: planned.
- [ ] **Live permission and question cards in a chat, Sign in, retry and lost-connection banners.** Status: planned.
- [ ] **Plans in chat (Implement, Revise with feedback, Reject).** Status: planned.
- [ ] **Chat history for a session (`chatHistory`).** Status: planned.

### Navigation

- [ ] **Jump to terminal.** macOS has exact targets for iTerm, Terminal, Ghostty, tmux and VS Code. Windows brings the session's terminal or editor window to the front by walking the process tree. Windows Terminal has no API to select a tab from another process, so the jump raises the window and can't pick the exact tab. VS Code and Cursor use the same extension URI as on macOS. Status: planned.
- [ ] **Handoff (open a chat in a terminal or desktop app).** macOS targets Terminal, iTerm, Ghostty, Claude Desktop and Codex Desktop. Windows targets Windows Terminal (`wt.exe`), falls back to a console window, and supports Claude Desktop and Codex Desktop through their URI schemes. Status: planned.
- [ ] **Editor extension.** Installed with `code --install-extension`. Status: planned.

### Footer, PR and setup

- [ ] **Usage footer (Claude and Codex limits, credits, reset times, eye toggle, visible-only refresh).** Status: planned.
- [ ] **Open PR (ready, base menu, undo, cancel, retry, open in browser).** Status: planned.
- [ ] **Setup and uninstall with diffs and backups.** Status: planned.

### System integration

- [ ] **Launch at login.** macOS uses `SMAppService`. Windows uses the `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` value. Status: planned.
- [ ] **Global shortcut (summon).** macOS uses a Carbon hotkey. Windows uses `RegisterHotKey`, default Ctrl+Alt+I. Status: planned.
- [ ] **Sounds.** macOS uses named system sounds with a volume setting and a 10 s throttle. Windows uses the system sound aliases (`PlaySound` with `SND_ALIAS`); Windows has no per-call volume, so there is no volume slider. Status: planned.
- [ ] **Settings.** Windows uses tray menu items and a small settings view, stored in `HKCU\Software\AgentIsland`. Status: planned.
- [ ] **Mote.** The same moods, poses and blink, drawn with GDI+ in the panel header and the tray icon. Windows has no notch pocket, so Mote has no travel animation. Status: planned.
- [ ] **Reduced motion.** Honors `SPI_GETCLIENTAREAANIMATION`. Status: planned.
- [ ] **Accessibility.** Owner-drawn controls are real child windows with names, so Narrator reads them and Tab moves between them. RichEdit is natively accessible. Status: planned.
- [ ] **Single instance and quit.** Status: planned.
- [ ] **High DPI and multiple monitors.** Per-monitor DPI v2. Status: planned.
- [ ] **Full Disk Access banner and folder-permission prompt.** These are macOS TCC only and have no Windows equivalent, so they are not needed.
- [ ] **Updates.** macOS uses Sparkle with an EdDSA-signed appcast. Status: blocked. A Windows updater needs signed releases and a publishing channel, both left to the maintainer. Until then you update by downloading a new build and running `install.ps1` again.

### Shipping

- [ ] **Installer.** `scripts/install.ps1` builds or takes a built exe and installs per user into `%LOCALAPPDATA%\Programs\AgentIsland`. It adds a Start menu shortcut and an uninstall option. Status: planned.
- [ ] **CI.** Windows and macOS jobs run on pull requests only (never `main`), with a cached cargo, and upload an unsigned Windows artifact. Status: partial. The Windows job tests and lints the whole workspace, and there is no artifact yet.
- [ ] **Code signing and release publishing.** Status: blocked. These are left to the maintainer, with no secrets in the repository.

## Lightweight budgets on Windows

Windows uses no browser runtime and no UI framework. It adds one dependency, `windows-sys`, which is compile-time bindings only. Idle is meant to be event-driven: the tray icon redraws only on a snapshot change, and timers run only while the panel is open. The budgets in `PRODUCT.md` (idle CPU, memory, startup, size) are unverified on Windows until measured there.

## Order of work

Each step is one PR of about 400 changed lines or fewer:

1. Core platform boundary (macOS behavior unchanged) and Windows CI.
2. Windows IPC, processes, exit watching and tools in the core and hook.
3. Windows hook identity, installer command, procscan and paths.
4. Windows app: tray, core start, settings store, autostart.
5. The panel and session list.
6. Attention cards.
7. Conversations and composer.
8. Usage, PR, setup, jump and handoff.
9. Mote, sounds and hotkey.
10. Installer script, CI artifact and the testing guide.
