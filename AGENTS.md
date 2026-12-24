# AGENTS.md

Parla is a Windows tray dictation app: Tauri v2, Rust backend in `src-tauri/src`,
vanilla TypeScript + Vite frontend in `src/`, npm. `docs/guide.md` covers behaviour
and data paths, `docs/development.md` builds, live tests and releasing.

## Product rules (only Mattia changes these)

- Lean, fast Rust. Latency comes first: weigh every change by its cost on the
  hotkey-to-paste path.
- Dictation pastes the raw transcript. Never add an LLM rewrite or cleanup
  pass to dictation.
- Command mode (its own hotkey, off by default) is the only place Parla calls
  an LLM. It must add nothing to the dictation hotkey-to-paste path. See
  `docs/adr/0001-command-mode-is-the-only-llm-path.md`.
- Keep the engine (`transcribe-rs` on ONNX Runtime via `ort`) and the native
  dependencies. A new model goes in as a drop-in on that engine; any engine or
  native-dependency swap waits for Mattia's decision.

## Checks (CI runs them on Windows)

From `src-tauri/`: `cargo fmt --check`,
`cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`.
From the root: `npm ci && npm run build` (UI type-check and bundle).
CI builds no exe: `npx tauri build --no-bundle` builds
`src-tauri/target/release/parla.exe` locally, and the release workflow builds
the installer.

## Builds

- `rust-lld` is pinned in `src-tauri/.cargo/config.toml`. Keep it: overriding
  the linker per command (`-C linker=`) forces a near-clean rebuild.
- Run builds at normal priority with full jobs. The below-normal tip in `docs/development.md`
  is for a human dictating, not for agents.
- sccache caches dependencies machine-wide (user `~/.cargo/config.toml`). Never
  set `CARGO_TARGET_DIR` as an env var (0 % hits); use `--target-dir` if you must.
- Live checks of the running app use a debug build. A release build takes about
  10 minutes; build one only for timed measurements.

## Shared machine

- Take timed measurements only in the turn the orchestrator assigns you on
  `%LOCALAPPDATA%\parla-machine.lock`.
- Never commit Mattia's audio (`%APPDATA%\com.matdac6.parla\clips\` or any of
  his recordings). Tests use `src-tauri/tests/fixtures/hello.wav`.
- After touching the hotkey hook or the recorder, ask Mattia to check by hand:
  the first syllable is captured, AltGr typing works, Esc passes through when idle.
- The keyboard and mouse hooks ignore injected input (SendInput) on purpose; the
  one exception is the dictation shortcut, tapped or held (macro keypads, PARLA-130). To
  drive a live check with synthetic input, use a local test-only switch and
  never commit it. Send synthetic clicks only to windows you opened.

## Workflow

- Issues live in Traccia, project PARLA. Before proposing a perf change, read
  the PARLA memory "Perf investigation round 3": it lists ruled-out ideas.
- Work in a git worktree, not the main checkout.
- Branch `parla-NN-slug`; every commit message names the issue (`PARLA-NN: ...`).
