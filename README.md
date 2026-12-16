# shiyi（拾遗）

Centralize the AI chats scattered across every tool you use: local Claude Code / Codex / Gemini CLI / Antigravity / ZCode
sessions sync automatically, ChatGPT / Gemini Web / Kimi / Grok exports import in one command,
everything is full-text searchable, exportable as Markdown — a personal knowledge base built over time.

Imported sessions are stored on your machine (`~/.shiyi/shiyi.db`, SQLite + FTS5). Local sync reads local files; importing a share URL fetches the public page you provide.

![shiyi session browser preview (conversation content redacted)](./docs/images/preview.png)

The screenshot uses synthetic sessions and Privacy Preview. Toggle **隐私预览** in the web UI, or open `http://127.0.0.1:7420/?privacy=1`, to replace session text, dates and counts with placeholders before taking a screenshot. Preview links open the redacted view. The selected session stays in the current tab’s memory. Local API access is unaffected.

## Quick start

Use mise to select Node.js 24 from `.node-version`, and Corepack to select
`pnpm@12.21.0` from `package.json`. With mise activated in your shell and Node
idiomatic version files enabled, entering this directory selects Node.js 24.

Prepare the tools once from the project directory:

```bash
mise install node@24
mise exec -- corepack install       # cache the version declared in package.json
mise exec -- corepack pnpm --version # initialize the pnpm binary on first use
```

If this is a new machine without a `pnpm` command, enable the shim for the
selected Node installation with
`corepack enable --install-directory "$(dirname "$(mise which node)")" pnpm`.
An existing shared Corepack entry point needs no changes. Then run:

```bash
pnpm install          # install dependencies; first run compiles better-sqlite3
pnpm sync             # scan local session sources into the DB (incremental; first run takes ~1-2 min)
pnpm build            # build the web frontend (one-time)
pnpm serve            # start http://127.0.0.1:7420 (with file-watching auto-sync)
```

Corepack stores pnpm in a shared user cache. For a consistent cache location and
non-interactive downloads, add these settings to `~/.zshrc`:

```bash
export COREPACK_HOME="$HOME/.cache/node/corepack"
export COREPACK_ENABLE_DOWNLOAD_PROMPT=0
export COREPACK_DEFAULT_TO_LATEST=0
```

Keep pnpm version selection in `package.json`; mise only needs to select Node for
this project. Open a new terminal after changing your shell configuration.

Verify the setup with `node --version`, `command -v pnpm`, and
`COREPACK_ENABLE_NETWORK=0 pnpm --version`. After the first run, the last command should print `12.21.0`
using Corepack's cache without a download.

On startup, `pnpm serve` scans for sessions created while it was offline. While it runs, new sessions are picked up automatically
(changes under `~/.claude/projects`, `~/.codex/sessions`, `~/.gemini/tmp`, and the Antigravity transcript directories below are imported after a 2s
debounce; ZCode's `~/.zcode/cli/db/db.sqlite` is polled every second). Drop a complete `*.shiyi.json`
session into the inbox for automatic import. See the [external session file format](./docs/inbox-session-format.md)
for required fields, updates and archive behavior. Run `shiyi sync` to process other cloud export packages.

Imported conversations stay searchable after the desktop app archives or deletes its source file, including after `sync --full`. Before deleting a conversation, click **同步** and confirm its latest reply is visible in ShiYi. If the source disappears before the first successful sync, ShiYi can only use an existing backup.

## Native background sync on macOS

Build the native collector with Rust 1.91 or later. Enable the user LaunchAgent once to sync local sessions while the Web server is closed.

```bash
cargo build --release --locked
pnpm exec tsx src/cli/index.ts service enable
pnpm exec tsx src/cli/index.ts service status
pnpm exec tsx src/cli/index.ts service disable
```

The native service also checks session file metadata every two seconds for all five enabled local sources. This catches missed notifications, including commits to ZCode’s SQLite WAL and changes to legacy Antigravity archives.

Run `shiyi monitor` in another terminal to see the active agent, native session ID, title and processing stage. The view refreshes every second and keeps the last 20 completed writes, backups or failures from the current daemon process. Press `q` or Ctrl-C to exit. Use `shiyi monitor --once` for a plain snapshot.

The service installs the executable under `SHIYI_HOME/bin` (default `~/.shiyi/bin`). Manual sync and the Web server use the installed collector or the local release build. For isolated testing, run `target/release/shiyid sync --source-home <fixture-home> --db <test-db>` with `SHIYI_HOME` set to a temporary directory. The same binary supports foreground `watch` and `status`. Each database has one collector lock and a private Unix socket.

Codex, Claude Code, Gemini CLI, Antigravity and ZCode are discovered automatically. To pause individual sources, create `~/.shiyi/sync.json` with e.g. `{"disabled_sources":["gemini-cli"]}` and run sync. The list and detail views show confirmed archived or removed sources. Earlier message bodies replaced by an edit are available from the version selector in the session detail.

Run `cargo test --locked` and `cargo clippy --locked --all-targets -- -D warnings`. To compare all five Rust parsers with the TypeScript adapters, run `cargo build --locked` followed by `SHIYID_TEST_BIN="$PWD/target/debug/shiyid" pnpm test`.

## Data sources

| Source | Ingestion | Notes |
|---|---|---|
| Claude Code | automatic (`~/.claude/projects/`) | uses AI-generated titles; filters tool-result/sidechain noise |
| Codex | automatic (`~/.codex/sessions/` + `archived_sessions/`) | streaming parse, skips base64 images; filters AGENTS.md/IDE injections |
| Gemini CLI | automatic (`~/.gemini/tmp/*/chats/`) | |
| Antigravity | automatic (`~/.gemini/{antigravity,antigravity-ide,antigravity-cli}/brain/*/.system_generated/logs/`) | imports JSONL transcripts, reasoning, and tool-call summaries. Legacy `conversations/*.pb` files are preserved as versioned snapshots under `~/.shiyi/backups/antigravity/` (or `SHIYI_HOME/backups/antigravity/`). Binary-only snapshots require a compatible reader. |
| ZCode | automatic (`~/.zcode/cli/db/db.sqlite`) | imports top-level visible sessions, text, reasoning and tool-call summaries; source filter shows activity and project analysis |
| ChatGPT | import the export zip or the extracted conversations.json | Settings → Data Controls → Export data; `shiyi import xxx.zip` (zip or extracted conversations.json both work); `codex.json` inside the export (cloud Codex tasks) is recognized too |
| Gemini Web | import the Takeout zip | takeout.google.com → select only My Activity → Gemini Apps; `shiyi import takeout.zip` |
| Kimi | import Markdown/JSON | **No official export exists in the web/app** (verified 2026-09: no data-export entry in settings). Practical paths: ① a browser extension that exports MD; ② manually copy the conversation into a Markdown file. Import with `shiyi import kimi.md -s kimi` (`## 用户`/`## Kimi` sections are auto-detected); role-structured JSON is auto-detected too |
| Grok (X) | import zip/JSON/Markdown | ① grok.com → Settings → Data Controls → Download Your Data; ② in-X Grok via the [Enhanced Grok Export](https://github.com/iikoshteruu/enhanced-grok-export) userscript (MD/JSON); ③ pasted conversation Markdown also works (`## User`/`## Grok` sections, or the whole file as a single note) |

Note: in-X Grok and grok.com histories do not fully sync; the userscript path is the most reliable for x.com/i/grok.

## Commands

```bash
shiyi sync [--full]        # incremental sync of local sources + process inbox/; --full reparses available files and keeps previously imported sessions
shiyi import <file|url...> [-s kimi|grok]   # import cloud export files (zip/md/json/jsonl, auto-detected) or share links
shiyi serve [-p 7420] [--no-watch]      # web UI + file watching
shiyi export -o <dir> [-s <source>]     # export Markdown (Obsidian-compatible, metadata in frontmatter)
shiyi status               # session counts per source
```

### Share-link import (fully automatic)

Public share links created via the in-app "Share" button import directly, no login required:

```bash
shiyi import https://www.kimi.com/share/xxx      # renders headlessly, then structured extraction
shiyi import https://chatgpt.com/share/xxx       # same
shiyi import https://share.gemini.google/xxx     # same
shiyi import https://x.com/i/grok/share/xxx      # in-X Grok: intercepts the page's GraphQL API for structured data
shiyi import https://grok.com/share/xxx          # grok.com shares (DOM extraction, pending real-sample tuning)
```

How it works: an HTTP fast path first (older SSR-rendered pages parse directly); when a
client-rendered shell is detected, headless Chromium launches and extracts per provider — Kimi
intercepts the `GetChatShare` XHR (markdown source + separated thinking + tool calls), ChatGPT uses
`data-message-author-role`, Gemini `.user-query-container`/`.response-container`, and in-X Grok
intercepts the `GrokShare` GraphQL response (`sender: User/Agent` + markdown body — more stable than
DOM). Each link takes ~5-15 seconds.

Dependency: `pnpm add playwright && pnpm exec playwright install chromium` (~120MB, one-time).
The CLI prints a clear hint if it is missing. Re-importing the same link deduplicates automatically;
note that if the same conversation was already imported from an official export, the share version
creates a duplicate (different nativeId) — delete as needed.

(During development, invoke via `pnpm exec tsx src/cli/index.ts <command>`.)

Environment variables: `SHIYI_HOME` (default `~/.shiyi`), `SHIYI_DB`, `SHIYI_INBOX`.

## Search

- SQLite FTS5 + **trigram tokenizer** — friendly to CJK substring queries; queries shorter than 3
  characters automatically fall back to LIKE.
- Scope: session titles + all user/assistant message text; results include a context snippet.

## Architecture

```
src/
├── core/
│   ├── db.ts          # SQLite schema (sessions/messages/sessions_fts) + queries
│   ├── sync.ts        # incremental sync (raw_size/mtime fingerprints skip unchanged files)
│   ├── watcher.ts     # chokidar watches session files; database changes are polled
│   ├── import.ts      # cloud export import orchestration + inbox auto-processing
│   ├── export.ts      # Markdown export
│   └── sources/       # one adapter per source (4 local + 4 cloud)
├── api/server.ts      # Fastify (JSON API + static frontend)
├── cli/index.ts       # commander CLI
└── web/               # Vite + React frontend (two-pane: list + detail; tool calls & thinking collapsed)
tests/                 # vitest: adapter parsing / sync engine / importers / watcher integration / API
```

## Tests

```bash
pnpm test              # 47 cases
pnpm test:coverage     # coverage (core logic ~80%; the web frontend is verified manually in a browser, not unit-tested)
```

Coverage: message extraction and noise filtering for the five local adapters (synthetic JSONL/SQLite
fixtures), incremental-sync fingerprint skipping and retention after full sync, all cloud import formats
(including ChatGPT edited branches and Grok multi-format), inbox auto-processing and file moving,
watcher real-filesystem integration, all Fastify routes (including trigram search and the short-query
LIKE fallback), Markdown export format.

## Phase 2 (not implemented)

- `shiyi enrich`: LLM-generated session summaries/tags (`sessions.summary` / `sessions.tags` columns reserved)
- More local sources: OpenCode (sqlite), Cursor (sqlite)
- X bookmarks; automated cloud-session scraping

## Known limits

- Very large ChatGPT conversations.json (>1GB) needs memory; set `NODE_OPTIONS=--max-old-space-size=8192` if needed
- Images inside Codex sessions are kept as placeholder text (base64 never enters message bodies)
