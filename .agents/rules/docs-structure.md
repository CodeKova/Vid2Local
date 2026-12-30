# Documentation Structure Rule — Vid2Local

This rule defines the **structural layout** (Diátaxis Hub + Spokes) and authoring invariants for documentation in `Vid2Local`. For *when and how* roles synchronize docs during changes, follow `post-verify-docs-sync.md`.

## 1. File Roles (Mutually Exclusive)

| Path | Role | Tier | Default `mode` |
| :--- | :--- | :---: | :--- |
| `README.md` | Public positioning (`<60s` value), support matrix, Quick Start, links to docs | **A** | `none` (`mirror` if i18n enabled) |
| `docs/USER_GUIDE.md` | Operational hub (glossary, end-to-end workflows, real troubleshooting, links to spokes) | **A** | `none` (`mirror` if i18n enabled) |
| `docs/guides/*` | Deep-dive how-to guides (one focused topic per file) | **B** | `none` (`optional` if i18n enabled) |
| `docs/reference/*` | Exact lookup tables for commands, flags, APIs, schemas, and contracts | **C** | `none` |
| `AGENTS.md` | Compact operational index for agents (`<=100` physical lines, verified commands, pointers over copies) | **C** | `none` (EN-only unless confirmed) |
| `CHANGELOG.md` | Keep a Changelog history with `## [Unreleased]` | **C** | `none` |
| `SOURCE_OF_TRUTH.md` *(optional)* | Constitutional architecture & invariants (only if adopted by the maintainer) | **C** | `none` (or `stub` `<=30L`) |
| `docs/archive/*` | Superseded historical documents with mandatory Historical Banner | — | `none` |

## 2. Structural Invariants

1. **No SSG dependency:** All documentation must render cleanly in standard Git-host Markdown viewers using relative POSIX links (`/`).
2. **No orphan H3 headings:** Never add a `###` subsection detached from its parent `##` heading or appended to an unrelated section in `README.md` or narrative hubs. Route operational guidance to `docs/USER_GUIDE.md` / `docs/guides/*` and exact specs to `docs/reference/*`.
3. **One canonical home per fact:** Link to reference docs instead of duplicating command tables, config schemas, or full rule bodies in narrative files or `AGENTS.md`.
4. **No hardcoded drifting counts/versions:** Prefer links to the authoritative manifest, registry, or `docs/reference/*` over repeating raw item counts or pinned version strings across multiple files.
5. **Archive hygiene:** Never delete superseded knowledge docs silently; move them to `docs/archive/` only with human approval, a Historical Banner pointing to active docs, and verified incoming/outgoing links.
6. **Optional i18n parity:** When a secondary localized docs directory (e.g., docs/en/) is enabled, Tier A documents maintain matching H2/H3 structure with their primary-language counterpart (`mode: "mirror"`).
