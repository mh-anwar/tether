# Knowledge base

Everything a new session needs that the code doesn't say. Read the page for the area you touch; add to it
when you learn something (one line on why is enough). The task list is `../QUEUE.md`.

| Page | What's in it |
| --- | --- |
| [architecture.md](architecture.md) | How the pieces fit: core, daemon, API, window, data flow |
| [protocol.md](protocol.md) | KDE Connect wire protocol, checked against upstream source, with citations |
| [decisions.md](decisions.md) | Choices made and why, so they aren't re-argued |
| [performance.md](performance.md) | What Tether costs at rest (memory, wakeups, timers), how to measure it, and options for a lighter background |
| [gpui-spike.md](gpui-spike.md) | The Messages screen drawn with GPUI against today's WebKit window: numbers, costs, verdict |
| [testing.md](testing.md) | How to test each layer here on a headless box, with the exact commands |
| [positioning.md](positioning.md) | What other Linux phone apps do, and what only Tether does |
| [real-phone-checklist.md](real-phone-checklist.md) | The owner's test script for what needs a real phone and laptop, with what to capture when a step fails |
| [companion-app.md](companion-app.md) | Tether Screen, the optional phone app for phone apps without wireless debugging: protocol, pairing, video, input, what Android forces |
| [authenticator.md](authenticator.md) | Two-factor codes from the phone: design, threat model, import formats, what the user does |
| [flathub.md](flathub.md) | Getting onto Flathub: blockers and remaining work |
| [flathub-submission.md](flathub-submission.md) | The owner's checklist for the Flathub submission: steps, manifest facts, permissions and why, AI disclosure |
| [flatpak-repo.md](flatpak-repo.md) | Our own signed Flatpak repository on GitHub Pages: how CI builds it, the signing key |
| [logo/](logo/README.md) | The app icon, tray and panel icons: the three concepts, where each file lives, how to regenerate |
| [agents.md](agents.md) | AI agents (Claude Code, Codex, other MCP apps) using the phone through `tether mcp`: tools, permissions, setup |
| [../INSTALL.md](../INSTALL.md) | Installing Tether for a user, written for the agent doing it: checks after each step, what to hand the user |
| [gotchas.md](gotchas.md) | Traps that cost time once; check before debugging something odd |

What still needs a real phone: `../QUEUE.md` and [real-phone-checklist.md](real-phone-checklist.md). History of what was done and why: the merged pull requests
(each follows `../.github/pull_request_template.md`; `gh pr list --state merged`, or `git log main`, where
each squash commit carries the full description). House rules: `../AGENTS.md`.
