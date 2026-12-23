<p align="center">
  <strong>English</strong> · <a href="README.zh-CN.md">简体中文</a> · <a href="https://tyrchen.github.io/repoctl/">Interactive Site</a> · <a href="https://github.com/tyrchen/repoctl/releases">Releases</a>
</p>

# repoctl

[![Release](https://img.shields.io/github/v/release/tyrchen/repoctl?color=D97757&label=release)](https://github.com/tyrchen/repoctl/releases)
[![License: MITNC-1.0](https://img.shields.io/badge/License-MITNC--1.0-red.svg)](LICENSE)
[![Rust 2024](https://img.shields.io/badge/Rust-2024%20Edition-orange.svg)](rust-toolchain.toml)
[![Safety: forbid(unsafe_code)](https://img.shields.io/badge/unsafe-forbid-1b7a4e.svg)](crates/core/src/lib.rs)

**One pure-Rust, zero-unsafe, graph-aware control plane for functional monorepos — unifying project boundaries, offline multi-language workspace discovery, lockfile-aware affected analysis, source-level boundary/safety guards, pre-edit authorization, cache-proved verification, content-addressed task caching, syntax-aware code-size inspection, bounded repository adoption, CI matrices, proto/IaC/ops planning, and AI agent context behind a single `repoctl` CLI and typed Rust facade.**

`repoctl` keeps humans, CI pipelines, and coding agents aligned on one validated repository graph built from `repo.yaml` and per-project `project.yaml` manifests. It discovers Rust, TypeScript/Node, and Python dependencies completely offline, enforces 11 manifest & graph policy rules (including cycles, package privacy, dependency drift, and editable scope), catches source-level cross-boundary imports, unsafe/panic/debug leftovers, and redacted secrets with `inspect guard`, gates edits before writes with `guard edit`, proves affected tasks passed for the current v2 BLAKE3 cache fingerprint with `verify`, and runs a 9-section parallel `doctor` hand-off gate in milliseconds.

---

## Core Capabilities

All capabilities ship in a single Rust binary (`repoctl`) and typed Rust library facade (`repoctl`) with `#![forbid(unsafe_code)]` enforced across every workspace crate.

| Area | Primary Commands | Key Capabilities |
| :--- | :--- | :--- |
| **Graph & Policy** | `graph validate`, `graph print`, `explain`, `lint-boundaries` | Parallel `project.yaml` discovery, offline Cargo/Node/Python workspace edge extraction, Mermaid export, configurable `deny\|warn\|allow` policy modes, **package privacy** (`publish = false` / `"private": true`), **dependency drift** (`depends_on` sync), **editable scope**, dangling prerequisite checks, and Tarjan SCC **cycle detection** |
| **Affected & Lockfiles** | `affected`, `pr summary` | Merge-base-aware Git diffing, reverse dependency propagation, configurable `unowned_files` mode, risk flags (`core-infra`, `prod-iac`), reviewer routing, and **precise root lockfile/manifest attribution** for Cargo, pnpm, and uv with conservative repo-wide fallback |
| **Tasks, Verify & Cache v2** | `run`, `verify`, `cache status`, `cache prune` | Concurrency-bounded DAG scheduler, prerequisite artifact chaining, `--fail-fast`, per-command timing, **v2 BLAKE3 binary blob cache**, and **`repoctl verify` (`--check-only`)** proving every affected task passed for the current input fingerprint |
| **Code Inspection & Guards** | `inspect size`, `inspect guard`, `guard edit` | Tree-sitter Rust/TypeScript/Python code-size checks + `--top N` leaderboard; **source-level cross-boundary relative import guards**, Rust/TS/Python unsafe/panic/debug checks, redacted secret & host-path leak detection; and fast **`guard edit`** pre-edit authorization |
| **Doctor & AI Agents** | `doctor`, `context`, `skills` | 9-section parallel read-only health gate (`graph`, `affected`, `skills`, `hygiene`, `codegen`, `inspect-size`, `guard`, `proto`, `iac`) with `--agent`, `--only`, and `--skip` filters, shared `CachingGitProvider`, project-scoped AI context packs, and clean `AGENTS.md` / Clade skills |
| **CI, Adoption & Hygiene** | `ci matrix`, `ci workflow`, `ci run-step`, `adopt`, `hygiene` | Executable GitHub Actions matrix and workflow generation, bounded multi-repo migration (`adopt plan/apply/verify`) with dependency rewrites and lockfile refresh plans, and generated artifact hygiene cleanup |
| **Proto, IaC & Ops** | `proto`, `iac`, `ops`, `provider` | Protobuf ownership/consumer lookup, real `buf breaking` integration, non-mutating Pulumi/Terraform/OpenTofu preview plans, operational session journals and manual-state reconciliation, and Pulumi provider capability gap inspection |
| **Scaffolding & DX** | `init`, `new`, `template`, `completions` | Functional monorepo initialization, runnable `app` / `framework` / `foundation` / `tool` project scaffolding, built-in and local MiniJinja templates, and shell completion generation (`bash`, `zsh`, `fish`, `powershell`, `elvish`) |

---

## What's New in v0.13.0

- **Reliability Hardening**:
  - **Process-group isolation & zero-orphan cleanup**: Unix tasks run in isolated process groups (`process_group(0)`); timeout or output-limit enforcement sends `SIGTERM` -> grace -> `SIGKILL` to the entire process group so descendant processes (`rustc`, `node`, `pytest`) are never orphaned.
  - **Cross-process cache locking**: `.repoctl/cache/.lock` uses Rust's standard `File::lock_shared()` (`run`/`verify`/`status`) and `File::lock_exclusive()` (`prune`), preventing concurrent `cache prune` from deleting blobs mid-write.
  - **Stable cache keys across shells & agents**: when runtime probes (`cargo --version`, `python3 --version`, etc.) are active, cache fingerprints hash the resolved executable path + probe output instead of raw `PATH`, avoiding false cache misses across shell/agent environments.
  - **Singleflight `CachingGitProvider` + local dirty-tree caching**: per-key singleflight deduplicates parallel `doctor` Git queries (`git diff`, `git show`, `git status`), and `inspect guard` now shares `GitProvider` with ref validation and local uncommitted change detection.
- **Performance Upgrades**:
  - **In-process & persistent `stat-index` digest cache**: `.repoctl/cache/stat-index.json` + in-memory `FileDigestCache` with `rayon` parallel hashing avoids re-reading unchanged files across runs and eliminates redundant hashing of shared dependency subtrees.
  - **Parallel multi-language workspace inspection & zero-copy `Arc<RepoSnapshot>`**: Rust, TypeScript, and Python workspace inspectors run concurrently in `DefaultGraphBuilder::build`, and internal services use `discover_arc()` to share pinned snapshots with zero cloning.
- **Production-Grade Source Guards**:
  - **`--diff-only`** on `repoctl inspect guard` scopes findings to added/modified lines in the current Git diff so legacy debt doesn't block new PRs.
  - **`repo.yaml` `inspection.guard` config** (`enabled`, per-rule `deny|warn|allow` overrides, `allow_secret_patterns`, `excludes`) + reason-mandatory inline suppressions (`// repoctl-allow: <rule> -- <reason>`; secrets can never be suppressed inline).
  - **TypeScript `tsconfig.json` `paths` alias boundary checks** (JSONC-aware) catch cross-app and framework/foundation internal imports even through path aliases.
- **Developer Experience Leap**:
  - **`repoctl schema <repo|project>`**: exports JSON Schema for `repo.yaml` and `project.yaml` IDE autocomplete and validation.
  - **`repoctl fix [--dry-run] [--only privacy,deps,skills]`**: automatically inserts `publish = false` / `"private": true`, syncs undeclared cross-project dependencies into `depends_on`, and updates drifted agent skills.
  - **`repoctl hooks install [--git] [--agent] [--force] [--dry-run]`**: installs idempotent managed Git (`pre-commit`, `pre-push`) and coding-agent (`PreToolUse`, `Stop`) hooks without clobbering custom hooks.
  - **`--format sarif`** (SARIF 2.1.0) on `inspect guard`, `inspect size`, `graph validate`, `lint-boundaries`, and `doctor` + **`--stream`** real-time `[project:workspace:task]` output on `run` and `verify`.

### Highlights from v0.12.0

- **Manifest Guard Rails Completion**:
  - Wired `PolicyMode` (`deny | warn | allow`) consistently into `PolicyEngine` (`cross_app_dependency`, `framework_internal_dependency`, `generated_code`, `package_privacy`, `dependency_drift`, `editable_scope`) and `affected` (`unowned_files`).
  - Added `PackagePrivacyRule` (`policy.package_privacy`) to catch non-public Rust crates missing `publish = false` and non-public Node packages missing `"private": true`.
  - Added `DependencyDriftRule` (`policy.undeclared_dependency`) to detect workspace-discovered cross-project dependencies missing from `project.yaml` `depends_on`.
  - Added `EditableScopeRule` (`policy.outside_editable_scope`) to enforce `project.ai.editable` globs when enabled.
- **Source-Level Boundary & Safety Guards (`repoctl inspect guard` + `doctor` `guard` section)**:
  - Uses `tree-sitter` to catch TypeScript/TSX and Python relative imports crossing project boundaries (`guard.import.cross_app`, `guard.import.framework_internal`, `guard.import.foundation_internal`, `guard.import.layer_violation`).
  - Diff-scoped AST safety/hygiene checks (excluding tests by default unless `--include-tests`): Rust `unsafe` blocks/fns, `.unwrap()`/`.expect()`/`todo!`/`unimplemented!`, `dbg!`/`println!`; TS `console.log`/`debugger`; Python bare `except:`/`breakpoint()`/`pdb.set_trace()`.
  - High-confidence redacted secret detection (checked even in test/config files, never echoing raw tokens) and host absolute path leak detection (`/Users/...`, `/home/...`, `C:\Users\...`).
- **Pre-Edit Authorization (`repoctl guard edit`) & Cache-Aware Verification (`repoctl verify`)**:
  - `repoctl guard edit [--allow-project <p>...] [--allow-prod-iac] [--enforce-editable] <path...>` gives coding agents and pre-commit hooks a millisecond structural pre-write gate against generated files, prod IaC, out-of-scope projects, and non-editable paths.
  - `repoctl verify [--check-only] [--tasks check,test] [--base ... --head ...]` proves every required affected task passed for the exact current BLAKE3 v2 cache fingerprint — either verifying existing cache proofs without running commands (`--check-only`) or reusing hits and executing only stale/missing tasks.

### Highlights from v0.11.0

- **High-Throughput Engine & Hot-Path Optimizations**:
  - Parallel `project.yaml` discovery (`RepoFileSystem::walk_named` via `ignore::WalkBuilder::build_parallel`) skipping heavy directories and parsing manifests concurrently with `rayon`.
  - Command-scoped `CargoManifestCache` in `LocalRustWorkspaceInspector::inspect_all`, eliminating redundant disk reads and TOML parses on inherited workspace dependencies.
  - O(N log N) graph construction (`HashSet` node dedup + sorted edge dedup), precompiled `GlobSet` matchers across `PolicyEngine`, `affected`, and `repoctl-inspect`, thread-local `tree_sitter::Parser` reuse, shared Tokio runtime in `LocalProcessRunner`, memoized runtime version probes, dependency-scoped cache input walks, O(1) package-name lookup in `Cargo.lock` attribution, and `CachingGitProvider` deduplicating parallel `doctor` Git calls.
- **Multi-Language Lockfile Attribution**: `pnpm-lock.yaml`, `pnpm-workspace.yaml`, `uv.lock`, and root `pyproject.toml` changes now attribute precisely to affected projects — alongside `Cargo.toml` / `Cargo.lock` — while conservatively falling back to repo-wide impact whenever global workspace settings change.
- **v2 Content-Addressed Task Cache & Management CLI**: Artifacts are stored once as BLAKE3-verified binary blobs under `.repoctl/cache/blobs/` instead of inline JSON byte arrays, paired with `repoctl cache status` and `repoctl cache prune --max-bytes / --max-age-days / --all / --dry-run`.
- **Stronger Governance & Better CLI Ergonomics**: Tarjan SCC `DependencyCycleRule` in `graph validate`, `doctor --only/--skip`, `run --fail-fast` with per-task duration and cache-hit tables, `inspect size --top N`, and `repoctl completions <shell>`.
- **Clean Agent Policy Surface**: Removed legacy `CLAUDE.md`, `.claude/skills`, `ai.claude_skills_root`, and `check-agent-sync` duplication; `files` mode manages `AGENTS.md` + `.agents/skills` cleanly while `clade` mode renders one harness-neutral skill set under `ai.skills_root`.

---

## Functional Repository Layout

`repoctl` organizes business monorepos by product and capability rather than by programming language:

```text
apps/<app>/              # Deployable product applications (no app-to-app imports)
frameworks/<capability>/ # Reusable capabilities with public facades and private internals
foundations/<service>/   # Shared platform services with public clients and owned contracts
protos/                  # Source protobuf contracts (generated code stays consumer-local)
core-infra/              # Shared infrastructure modules and production stacks
templates/               # Local MiniJinja templates
tools/                   # Internal engineering tools
```

Language workspaces live inside each functional project (for example `apps/catalog/api/Cargo.toml` or `apps/catalog/web/package.json`), while root Cargo, pnpm, or uv workspaces — when present — are understood and precisely attributed by `repoctl`.

---

## Quick Start

### Install

```bash
# Install from crates.io
cargo install repoctl-cli --locked

# Or build and install from source
git clone https://github.com/tyrchen/repoctl.git
cd repoctl
make install

repoctl --version
```

Enable shell completions (`zsh`, `bash`, `fish`, `powershell`, `elvish`):

```bash
repoctl completions zsh > ~/.zfunc/_repoctl
```

### Initialize and Scaffold a Functional Monorepo

```bash
repoctl init --name acme --repo ./acme
cd acme

repoctl new app catalog --stack rust-api,bun-web --iac pulumi --owner @catalog
repoctl new framework runtime --languages rust,typescript --facade --owner @platform
repoctl new foundation identity --clients rust,typescript --proto company.identity.v1 --owner @identity
```

### Routine Validation, Affected Analysis & Task Execution

```bash
# Routine agent/developer hand-off gate (parallel 9-section check)
repoctl doctor --agent
repoctl doctor --only graph,guard,skills,hygiene

# Fast pre-edit authorization before writing files
repoctl guard edit --allow-project apps.catalog --enforce-editable apps/catalog/api/src/lib.rs

# Validate boundaries, privacy, dependency drift, and circular dependencies
repoctl graph validate
repoctl graph print --diagram mermaid
repoctl explain apps.catalog

# Compute affected projects (with Cargo/pnpm/uv lockfile attribution)
repoctl affected --base origin/main --head HEAD --tasks check,test,build

# Execute affected tasks with real-time streaming or prove all required tasks pass via v2 cache
repoctl run check --affected --fail-fast --stream --concurrency 4
repoctl verify --base origin/main --head HEAD --tasks check,test
repoctl verify --check-only --base origin/main --head HEAD --tasks check,test
repoctl cache status
repoctl cache prune --max-bytes 536870912 --dry-run

# Inspect source guards on newly added lines only (--diff-only) & export SARIF 2.1.0
repoctl inspect guard --scope changed --diff-only --fail-on error
repoctl inspect guard --scope changed --format sarif > target/repoctl-guard.sarif
repoctl inspect size --scope all --top 10

# Auto-fix package privacy, undeclared dependencies, & skills; install managed hooks; export schemas
repoctl fix --dry-run
repoctl fix
repoctl hooks install --git --agent
repoctl schema repo > .repoctl/schemas/repo.schema.json
```

---

## Complete CLI Reference

All 28 top-level command groups support `--repo <path>` and `--format human|json|github-actions|sarif` where applicable:

| Command | Purpose |
| :--- | :--- |
| `repoctl init` | Initialize a functional monorepo skeleton (`repo.yaml`, `AGENTS.md`, skills, CI workflow). |
| `repoctl new` | Scaffold runnable `app`, `framework`, `foundation`, or `tool` projects. |
| `repoctl graph` | Validate (`metadata` / `structural` / `full`) or print (`human` / `json` / `mermaid`) the repository graph. |
| `repoctl doctor` | Run 9-section parallel read-only health checks (`--agent`, `--only`, `--skip`). |
| `repoctl explain` | Explain a project or graph node, its ownership, areas, and connected edges. |
| `repoctl lint-boundaries` | Check graph and path boundary policies. |
| `repoctl affected` | Compute directly/transitively affected projects, workspaces, tasks, reviewers, risk flags, and Mermaid diagrams. |
| `repoctl run` | Plan or execute manifest-defined DAG tasks (`--affected`, `--fail-fast`, `--stream`, `--no-cache`, `--concurrency`, `--dry-run`). |
| `repoctl verify` | Prove every required affected task passes for the current v2 cache fingerprint (`--check-only`, `--tasks`, `--fail-fast`, `--stream`). |
| `repoctl guard` | Pre-edit authorization guard (`guard edit --allow-project ... --enforce-editable --allow-prod-iac`). |
| `repoctl fix` | Auto-fix non-public package privacy, undeclared `depends_on` drift, and drifted agent skills (`--dry-run`, `--only`). |
| `repoctl hooks` | Install managed Git (`pre-commit`, `pre-push`) and coding-agent (`PreToolUse`, `Stop`) hooks (`install`). |
| `repoctl schema` | Export JSON Schema for `repo.yaml` (`repo`) or `project.yaml` (`project`) for IDE autocomplete. |
| `repoctl cache` | Inspect (`status`) or evict (`prune --max-bytes / --max-age-days / --all / --dry-run`) the v2 local task cache. |
| `repoctl ci` | Generate GitHub Actions workflows, affected CI matrices, or run scoped CI steps (`ci run-step`). |
| `repoctl adopt` | Plan, apply, and verify bounded migrations of existing repositories (`plan`, `apply`, `verify`). |
| `repoctl hygiene` | Detect and clean generated artifact leakage across the repository (`check`, `clean`). |
| `repoctl template` | List and render built-in or local MiniJinja templates (`list`, `render`). |
| `repoctl codegen` | Detect direct manual edits to generated code paths (`check`). |
| `repoctl inspect` | Tree-sitter code-size (`size --top N`) and source-level boundary/safety/secret guards (`guard`). |
| `repoctl proto` | Query proto owners/consumers and run Buf compatibility checks (`owners`, `consumers`, `check`). |
| `repoctl context` | Build bounded, project-scoped AI context packs (`--include-docs`, `--max-bytes`). |
| `repoctl pr` | Build PR impact summaries combining affected projects, risks, and changed code-size findings (`summary`). |
| `repoctl iac` | Plan non-mutating Pulumi, Terraform, or OpenTofu preview commands (`plan`, `preview`). |
| `repoctl ops` | Build operational change plans, verification checklists, session journals, and reconciliation reports (`plan`, `verify`, `reconcile`, `journal`). |
| `repoctl provider` | Inspect provider package capabilities and schema gaps (`capabilities`). |
| `repoctl skills` | Check, diff, or synchronize generated agent skills (`check`, `diff`, `sync`). |
| `repoctl completions` | Generate shell completion scripts for `bash`, `zsh`, `fish`, `powershell`, or `elvish`. |

---

## Manifest Overview

### `repo.yaml`

```yaml
schema: company.repo/v1
name: acme
layout: functional

defaults:
  owner: "@platform"
  visibility: internal

protos:
  root: protos
  toolchain: buf
  generated_code_policy: consumer-local

ai:
  agent_skills_root: .agents/skills
  context_output: target/repoctl/context-packs
  instructions: files          # or `clade` (reads .agents/instructions.yaml)
  skills: files                # or `clade` with `skills_root: tools/skills/skills`

policies:
  cross_app_dependency: { mode: deny }
  framework_internal_dependency: { mode: deny }
  generated_code: { direct_edit: deny }
  package_privacy: { mode: warn }       # deny | warn | allow
  dependency_drift: { mode: warn }      # deny | warn | allow
  unowned_files: { mode: warn }         # deny | warn | allow
  editable_scope: { mode: allow }       # deny | warn | allow
  prod_change:
    required_owners: ["@platform", "@security"]
```

### `project.yaml`

```yaml
schema: company.project/v1
name: apps.catalog
kind: app
path: apps/catalog
owners: ["@catalog"]
depends_on:
  - frameworks.runtime
workspaces:
  - name: api
    language: rust
    toolchain: cargo
    root: api
    manifest: api/Cargo.toml
tasks:
  check:
    - workspace: api
      command: cargo check --all-targets
      cache:
        enabled: true
        inputs: ["apps/catalog/api/src/**"]
        outputs: ["apps/catalog/api/out"]
```

---

## Architecture

```text
repoctl/
├── crates/
│   ├── core/             # Infrastructure-neutral domain models, diagnostics, YAML parser & ports
│   ├── repoctl-engine/   # Parallel discovery, offline Cargo/Node/Python inspectors, graph builder & policy rules
│   ├── repoctl-runner/   # Affected engine, Cargo/pnpm/uv lockfile attribution, DAG runner, verify & v2 blob cache
│   ├── repoctl-inspect/  # Tree-sitter Rust/TS/Python code-size inspector, top-N ranker & source safety guards
│   ├── repoctl-scaffold/ # Repo init, project scaffolding, MiniJinja template engine & skill sync
│   └── repoctl/          # Public typed facade (`Repoctl`), parallel 9-section `doctor`, `guard edit`, adoption & hygiene
└── apps/
    └── repoctl-cli/      # Single `repoctl` binary (28 command groups, SARIF 2.1.0, streaming & shell completions)
```

---

## Documentation

- [Interactive GitHub Pages](https://tyrchen.github.io/repoctl/)
- [User Guide](docs/guides/user-guide.md) · [中文使用指南](docs/guides/user-guide.zh-CN.md)
- [Developer Guide](docs/guides/developer-guide.md) · [中文开发指南](docs/guides/developer-guide.zh-CN.md)
- [Reliable Governance & Bounded Adoption](docs/guides/reliable-governance.md) · [中文版](docs/guides/reliable-governance.zh-CN.md)
- [Docs Index](docs/index.md) · [Specs Index](specs/index.md)

## Developing

This workspace targets Rust 2024 (`rust-toolchain.toml`) and formats with nightly `rustfmt`.

```bash
make build
make test
cargo +nightly fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo deny check && cargo audit
```

## License

MIT + NO CLAUDE (`MITNC-1.0`) — see [LICENSE](LICENSE).

Copyright © 2025–2026 Tyr Chen
