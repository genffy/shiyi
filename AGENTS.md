# Agent Guidelines

This repository is public. Every change, test, doc, screenshot, and commit must avoid leaking the contributor's local machine, commit identity, work context, or testing environment.

## Public Repository Privacy

- Never commit personal usernames, real names, private emails, hostnames, absolute local paths (`/Users/...`, `/home/...`), internal URLs/IPs, credentials, tokens, cookies, or real conversation data.
- Use generic synthetic placeholders in documentation, examples, and tests (e.g., `external`, `custom`, `/work/demo`, `/test`).
- Do not hardcode proprietary or environment-specific tool names, prompt templates, transcript delimiters, or domain-specific business copy in parsers, docs, or fixtures. Prefer generic structural matching when supporting external text/JSON formats.
- Capture screenshots only from synthetic data with Privacy Preview (`?privacy=1`) enabled, and ensure committed images contain no identifying metadata (`tEXt`/`iTXt`/EXIF).
- Do not paste local absolute paths or raw outputs from local review scripts into docs, commit messages, or pull requests.

## Test & Script Isolation

- Every unit test, integration test, and local verification script must be fully isolated from the host environment and must never read from or write to `~/.shiyi` or real local agent stores.
- Explicitly override `SHIYI_HOME`, `SHIYI_DB`, and `SHIYI_INBOX` to temporary directories (or `:memory:` databases where supported) in tests and scripts.
- Pass explicit temporary paths for adapter roots and backup directories (such as `AntigravityAdapter`'s `backupRoot`) instead of relying on default home-directory paths.
- Keep local verification artifacts under ignored paths (`.shiyi/` or the OS temp directory) and clean up temporary files after test runs.

## Git & Dependency Hygiene

- Commit using a privacy-safe GitHub noreply email and keep GitHub's "Keep my email addresses private" setting enabled for web merges.
- Never introduce private registry URLs, internal mirrors, or unpublished internal packages into `pnpm-lock.yaml` or `Cargo.lock`.
- Audit unmerged commits (`git log -p origin/main..HEAD`) before pushing to confirm no sensitive strings or local artifacts entered intermediate commits.

## Verification

Run the standard checks before pushing changes (using Node 24 via `mise` and Rust 1.91+):

```bash
pnpm typecheck
pnpm test
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked && SHIYID_TEST_BIN="$PWD/target/debug/shiyid" pnpm test
```
