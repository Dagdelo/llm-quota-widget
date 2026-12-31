# LLM Quota Widget

Native Windows 11 desktop widget (Tauri v2, Rust + WebView2) that tracks usage quotas across **Claude Code**, **Codex**, and **Antigravity (`agy`)**.

## How it tracks each provider

- **Antigravity (`agy`).** Runs `agy usage --json` directly with no console window and zero token cost. Tracks both the Gemini Models group and the Claude and GPT models group across 5-hour and weekly buckets.
- **Codex (`codex`).** Calls the official `account/rateLimits/read` JSON-RPC method on `codex app-server --stdio` (zero tokens, no credential reads), plus watches local session rollout JSONL files (`~/.codex/sessions`) for instant updates during active work and offline fallback.
- **Claude Code (`claude`).** Captures live `rate_limits` emitted by Claude Code's `statusLine` hook on both Windows (`~/.claude/statusline-command.sh`) and WSL2 (`/home/henrique/.claude/statusline-command.sh`) into per-session files under `%LOCALAPPDATA%\llm-quota-widget\claude-sessions\` with zero extra API calls. Idle terminal redraws are ignored, and the widget picks the newest real API response per window (`5-hour`, `7-day`, and `Fable` independently) so concurrent sessions never clobber each other while early resets still reflect immediately. Includes automatic throttled sync (and a manual **Sync** button) using a 1-turn Haiku headless probe to read `unifiedWindows` and Fable `usageScopes` without spending Fable quota.

## Features

- Dedicated Windows 11 taskbar window with concentric double-ring compact dials (`7d` outer ring by default, inner ring showing `5h` on AGY/Codex or `Fable` on Claude, hovering the inner ring swaps both percentage and reset countdown) and an expanded detailed mode with per-window linear bars and elapsed-time pace markers.
- Automatic Windows 11 light and dark theme via `color-scheme: light dark` and `light-dark()`, with manual System / Dark / Light override in Settings.
- Optional always-on-top pin and persistent window position/size.
- Minimizes to the system tray on close so tracking stays active in the background. Use **Quit** from the tray menu, Settings popover, or `Ctrl+Q` to exit.
- `% left` vs `% used` toggle, burn-rate pacing indicator, live reset countdowns, and a 48-hour local history sparkline (`%LOCALAPPDATA%\llm-quota-widget\history.jsonl`).
- Adaptive polling (faster while visible, slower while hidden in tray) plus automatic refresh when a reset timestamp crosses.

## Shortcuts

- `M`: toggle compact and detailed modes
- `R`: refresh all providers
- `P`: toggle always on top
- `U`: toggle `% left` and `% used`
- `Ctrl+Q`: quit app

## Build and run

```powershell
npm install
npm run tauri build -- --no-bundle
```

The standalone release binary is at `src-tauri\target\release\llm-quota-widget.exe`.
