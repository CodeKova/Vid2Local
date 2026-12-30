# AGENTS.md — Vid2Local

Greenfield hybrid Android (Kotlin + Jetpack Compose) + Rust (`liblanstream.so` via direct JNI) LAN 1080p zero-transcoding streaming server targeting legacy Smart TV browsers (LG webOS/NetCast, Tizen legacy, Vewd/Opera TV).

## Language & Response Policy

- Always respond to the user in `es-AR` (`project.user_language`), including after English handoff blocks.
- Author `specs-workspace/` artifacts in `es-AR`; keep machine-contract markers, YAML keys, `roadmap.md` H2 headings, and Gherkin keywords in exact English.

## Verified Commands

Only Unchained CLI commands are verified at this greenfield stage. Build/test commands for Rust (`Cargo.toml`) and Android (`build.gradle.kts`) are **TBD** until the first code increment lands.

```sh
unchained status --format json
unchained sync --update-lock
unchained check-invariants
unchained lint specs-workspace/specs --corpus
unchained doctor --format json
unchained memory search "<query>" --phase <explore|propose|apply|verify>
unchained memory check --format json
```

## Governance & Key Paths

- **Hard Plane:** `.unchained/project-profile.yaml`, `.unchained/invariants.yaml` (`invariants: []` until manifests exist), `.unchained/hooks.yaml`
- **Soft Plane:** `.unchained/project-guidelines.md` (`Prefer` / `Avoid` / `Context-Dependent`)
- **Project Memory:** `.unchained/memory/` (canonical, LF-normalized); `.unchained/.cache/memory/` (local index, ignored in `main`)
- **Rules:** `.agents/rules/`
  - Core: `user-language.md`, `git-branch-workflow.md`, `gherkin-semantics.md`
  - Docs: `docs-structure.md`, `post-verify-docs-sync.md`
  - Stack: `android-kotlin-stack.md`, `rust-jni-media-engine.md`, `legacy-tv-web-client.md`
- **Living Specs & Roadmap:** `specs-workspace/roadmap.md`, `specs-workspace/specs/` (single source of truth; no parallel `features/` folder)

## Permanent Workflow Invariants

- **Branching:** Lightweight trunk-based local branches from `main` (`feat/<slug>`, `fix/<slug>`, `chore/<slug>`, `docs/<slug>`, `hotfix/<slug>` for Lane 0). Merge to `main` only after Unchained gates exit `0`. Never force-push `main`. Always commit and `git push` the active branch to `origin` (without `--force`) before emitting any handoff block.
- **BDD Alignment:** Bind Rust `cucumber-rs` (`**/tests/bdd.rs`, `**/tests/bdd/**/*.rs`) directly to `specs-workspace/specs/`.
- **SoT Exclusivity:** Only `/spec-roadmap` (with human dialogue and `--seal`) may create or edit `specs-workspace/artifacts/<slug>/sot.md`.
- **Memory Quarantine:** Always pass `--phase <phase>` to `unchained memory search`; during `/spec-verify`, always pass `--phase verify --change <id>`. Never capture notes while `.unchained/.apply-lock.json` is active.
- **Laya Sidecar:** Disabled (`laya.enabled: false`, `use_calibrated_defaults: true`).
- **Docs Timing:** Defer `/spec-docs` until after the first increment with real code lands.
