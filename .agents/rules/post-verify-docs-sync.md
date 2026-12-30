# Post-Verification Documentation Sync Rule — Vid2Local

This rule defines **when and how** contributors, coding agents, and automation synchronize documentation in `Vid2Local` using Diátaxis routing and Tier A/B/C impact classification. For structural layout rules, follow `.agents/rules/docs-structure.md`.

## 1. Conditional Applicability

Apply each check **only when its target artifact exists** in the repository:

- **`docs/USER_GUIDE.md`:** If absent (e.g., early greenfield), skip operational-hub updates until the first real user workflow ships.
- **`docs/.i18n-manifest.json`:** If absent (single-language repo), omit `--i18n` and `--update-manifest`; treat all tiers as `es-AR`-only (`mode: "none"`).
- **Drift guard (`the configured drift-guard command`):** If not yet configured, run manual link/heading checks until the script or native test is approved and installed.

## 2. Diátaxis + Tier A/B/C Routing Matrix

| Change surface | Target file(s) | Tier | Default `mode` (with i18n) |
| :--- | :--- | :---: | :--- |
| Public positioning / top-level pillars | `README.md` | **A** | `mirror` (CI-blocking when i18n active) |
| Operational workflows / troubleshooting hub | `docs/USER_GUIDE.md` *(if present)* | **A** | `mirror` (CI-blocking when i18n active) |
| Deep-dive guides & optional subsystems | `docs/guides/*` | **B** | `optional` (non-blocking) |
| Public CLI / API / config / contract specs | `docs/reference/*` | **C** | `none` |
| Agent operational index | `AGENTS.md` (`<=100` physical lines) | **C** | `none` (EN-only unless human confirms) |
| Meaningful non-doc change history | `CHANGELOG.md` (`## [Unreleased]`) | **C** | `none` |
| Constitutional architecture *(optional)* | `SOURCE_OF_TRUTH.md` *(if adopted)* | **C** | `none` (or `stub` `<=30L`) |

- **No orphan H3 headings (`R-04` / `GD-03`):** Reject any `###` subsection in `README.md` or narrative hubs that lacks a coherent parent `##` or sits detached after `---`. Route operational steps to `docs/USER_GUIDE.md`/`docs/guides/*` and exact specs to `docs/reference/*`.
- **No unnecessary churn:** If a change is purely internal and alters no public surface, workflow, or contract, explicitly state that no narrative doc update is required.

## 3. Role / Phase / Skill Matrix ("When and How")

| Role / Phase / Skill | When | Required Action |
| :--- | :--- | :--- |
| **Proposer / Planner** | During change proposal (`tasks.md`) | Classify doc impact using the Tier A/B/C table. Forbid orphan H3 headings. Assign `CHANGELOG.md` and `docs/.i18n-manifest.json` (if present) to a **single exclusive owner lane/wave**. Route constitutional updates to review notes rather than direct edits. |
| **Applier / Writer** | While implementing assigned tasks | Edit only documentation files inside assigned scope. Only the **exclusive owner** of `docs/.i18n-manifest.json` runs `--update-manifest` after Tier A edits are consolidated. Never edit a constitutional doc without explicit maintainer confirmation. |
| **Verifier / Gatekeeper** | Before approving merge or unlock | Audit Tier A/B/C compliance, reject orphan H3 headings, and require `the configured drift-guard command` (when installed) and `the configured CHANGELOG PR-check command` (when `CHANGELOG.md` is tracked) to exit `0`. Report remediable defects back to the owning lane instead of mutating out-of-scope files. |
| **Archiver / Maintainer** | Before merging to `main` | **Fail-closed gate:** abort if a non-doc change lacks a substantive entry under `CHANGELOG.md` `## [Unreleased]` or if any enabled drift-guard check fails. |
| **Hotfix Reconciliation** | After emergency production fixes | Synchronize impacted Tier A/B/C docs and record the fix under `CHANGELOG.md` `## [Unreleased]`. |
| **Repository Onboarding** | Initializing a new or brownfield repo | Install `.agents/rules/docs-structure.md` and this rule from the canonical templates without diluting clauses. |

## 4. Exclusive Shared-File Ownership & Lock Discipline

- **Exclusive ownership:** In parallel execution, `CHANGELOG.md` and `docs/.i18n-manifest.json` MUST each belong to at most one lane/wave so concurrent edits never collide or produce stale hashes.
- **Protected constitutional docs:** Never auto-edit an adopted `SOURCE_OF_TRUTH.md` (or equivalent constitutional file) without explicit human sign-off; emit constitutional change notes for maintainer review instead.
- **Fail-closed gate:** Any failing drift check, broken relative link, orphan H3, or missing non-doc `CHANGELOG.md` entry blocks merge/release until fixed.
- **Lock discipline:** When an oracle/apply lock is active, never modify lockfiles or files outside assigned lane scope.
