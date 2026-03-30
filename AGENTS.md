# AGENTS.md

## Repository Intent

This repo is a native Rust desktop app built around:

- Tokio for async/background work
- `egui` and `eframe` for the user interface
- a channel-driven bridge between the runtime and the UI

## Current Shape

- `src/main.rs` starts the native window
- `src/app.rs` contains the application shell, user-facing serial controls, and the connection diagnostics field
- `src/serial.rs` contains host-side serial discovery, transport logic, and protocol readback parsing
- The native binary target is `ocxo-setup`
- Tokio tasks should stay off the UI thread
- UI-facing state should be pushed through explicit synchronization primitives

## Working Conventions

- Preserve unrelated user changes.
- Do not revert or clean the worktree unless explicitly asked.
- Use `apply_patch` for manual edits.
- Prefer `rg` and `rg --files` for search.
- Keep source ASCII unless the file already requires Unicode.
- Add comments only when they explain non-obvious behavior.

## Architecture Guidance

- Keep `egui` rendering code separate from service/runtime logic.
- Prefer message passing and snapshot updates over shared mutable UI state.
- If async behavior grows, split runtime services into focused modules instead of expanding `app.rs` indefinitely.
- Keep the app host-friendly unless the repo intentionally expands to non-desktop targets.
- Use `/home/dn/WORK/MINIOCXO/CH552/CH552.ino` as the canonical serial-protocol reference; keep the extracted notes in `docs/serial-protocol.md` in sync with it.
- Treat the CH552 virtual USB port as the primary control transport unless a different hardware path is explicitly introduced.
- Preserve the current Windows serial behavior unless intentionally changing it: DTR is asserted on open, RTS is best-effort, and transient overlapped-read `os error 995` should not be treated as a hard disconnect.
- Windows UI/runtime behavior currently forces the `wgpu` renderer path; avoid reintroducing the failing default `glow`/WGL path unless it is tested deliberately.

## Validation

Use the smallest useful checks for the change:

```bash
cargo fmt
cargo check
cargo check --target x86_64-pc-windows-gnu
cargo test
```

If a command cannot run because of missing system libraries, dependency resolution, or sandbox limits, note that explicitly in the final handoff.

## Repo Hygiene

- `Cargo.lock` should remain tracked for this application repo.
- Update `README.md` when architecture, setup, or workflow materially changes.
