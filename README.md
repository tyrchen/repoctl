<p align="center">
  <strong>English</strong> · <a href="README.zh-CN.md">简体中文</a> · <a href="https://tyrchen.github.io/repoctl/">Interactive Site</a> · <a href="https://github.com/tyrchen/repoctl/releases">Releases</a>
</p>

# repoctl

[![Release](https://img.shields.io/github/v/release/tyrchen/repoctl?color=D97757&label=release)](https://github.com/tyrchen/repoctl/releases)
[![License: MITNC-1.0](https://img.shields.io/badge/License-MITNC--1.0-red.svg)](LICENSE)
[![Rust 2024](https://img.shields.io/badge/Rust-2024%20Edition-orange.svg)](rust-toolchain.toml)
[![Safety: forbid(unsafe_code)](https://img.shields.io/badge/unsafe-forbid-1b7a4e.svg)](crates/core/src/lib.rs)

**One pure-Rust, zero-unsafe, graph-aware control plane for functional monorepos — unifying project boundaries, offline multi-language workspace discovery, lockfile-aware affected analysis, content-addressed task caching, syntax-aware code-size inspection, bounded repository adoption, CI matrices, proto/IaC/ops planning, and AI agent context behind a single `repoctl` CLI and typed Rust facade.**

`repoctl` keeps humans, CI pipelines, and coding agents aligned on one validated repository graph built from `repo.yaml` and per-project `project.yaml` manifests. It discovers Rust, TypeScript/Node, and Python dependencies completely offline, detects architectural boundary violations and circular project dependencies, attributes root lockfile changes (`Cargo.lock`, `pnpm-lock.yaml`, `uv.lock`) to exact owning projects, executes dependency-ordered tasks with a v2 content-addressed blob cache, and runs an 8-section parallel `doctor` hand-off gate in milliseconds.

---

## Core Capabilities

All capabilities ship in a single Rust binary (`repoctl`) and typed Rust library facade (`repoctl`) with `#![forbid(unsafe_code)]` enforced across every workspace crate.

| Area | Primary Commands | Key Capabilities |
| :--- | :--- | :--- |
| **Graph & Policy** | `graph validate`, `graph print`, `explain`, `lint-boundaries` | Parallel `project.yaml` discovery, offline Cargo/Node/Python workspace edge extraction, Mermaid export, cross-app/internal boundary rules, dangling task prerequisite validation, and Tarjan SCC **project dependency cycle detection** (`policy.dependency_cycle`) |
| **Affected & Lockfiles** | `affected`, `pr summary` | Merge-base-aware Git diffing, reverse dependency propagation, risk flags (`core-infra`, `prod-iac`), reviewer routing, and **precise root lockfile/manifest attribution** for Cargo (`Cargo.toml`/`Cargo.lock`), pnpm (`pnpm-lock.yaml`/`pnpm-workspace.yaml`), and uv (`uv.lock`/`pyproject.toml`) with conservative repo-wide fallback |
| **Tasks & Cache v2** | `run`, `cache status`, `cache prune` | Concurrency-bounded DAG scheduler, prerequisite artifact chaining, `--fail-fast` short-circuiting, per-command timing (`durationMillis`), and **v2 content-addressed binary blob cache** (`.repoctl/cache/blobs/<blake3>` + lightweight JSON metadata + orphan GC and size/age pruning) |
| **Code-Size Inspection** | `inspect size` | Tree-sitter syntax-aware effective LOC checks for Rust, TypeScript/TSX, and Python (excluding comments and optional tests), path-scoped rule overrides, `--scope changed\|affected\|all`, and **`--top N` largest file/function leaderboard** |
| **Doctor & AI Agents** | `doctor`, `context`, `skills` | 8-section parallel read-only health gate (`graph`, `affected`, `skills`, `hygiene`, `codegen`, `inspect-size`, `proto`, `iac`) with `--agent`, `--only`, and `--skip` filters, shared `CachingGitProvider`, project-scoped AI context packs, and committed or Clade-neutral skill generation (`AGENTS.md` + `.agents/skills` or `ai.skills: clade`) |
| **CI, Adoption & Hygiene** | `ci matrix`, `ci workflow`, `ci run-step`, `adopt`, `hygiene` | Executable GitHub Actions matrix and workflow generation, bounded multi-repo migration (`adopt plan/apply/verify`) with dependency rewrites and lockfile refresh plans, and generated artifact hygiene cleanup |
| **Proto, IaC & Ops** | `proto`, `iac`, `ops`, `provider` | Protobuf ownership/consumer lookup, real `buf breaking` integration, non-mutating Pulumi/Terraform/OpenTofu preview plans, operational session journals and manual-state reconciliation, and Pulumi provider capability gap inspection |
| **Scaffolding & DX** | `init`, `new`, `template`, `completions` | Functional monorepo initialization, runnable `app` / `framework` / `foundation` / `tool` project scaffolding, built-in and local MiniJinja templates, and shell completion generation (`bash`, `zsh`, `fish`, `powershell`, `elvish`) |

---

## What's New in v0.11.0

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
# Routine agent/developer hand-off gate (parallel 8-section check)
repoctl doctor --agent
repoctl doctor --only graph,skills,hygiene

# Validate boundaries and detect circular dependencies
repoctl graph validate
repoctl graph print --diagram mermaid
repoctl explain apps.catalog

# Compute affected projects (with Cargo/pnpm/uv lockfile attribution)
repoctl affected --base origin/main --head HEAD --tasks check,test,build

# Execute affected tasks with fail-fast and local content-addressed caching
repoctl run check --affected --fail-fast --concurrency 4
repoctl cache status
repoctl cache prune --max-bytes 536870912 --dry-run

# Inspect oversized source files/functions or rank the top 10 largest items
repoctl inspect size --scope changed --base origin/main --head HEAD --fail-on warning
repoctl inspect size --scope all --top 10
```

---

## Complete CLI Reference

All 23 top-level command groups support `--repo <path>` and `--format human|json|github-actions` where applicable:

| Command | Purpose |
| :--- | :--- |
| `repoctl init` | Initialize a functional monorepo skeleton (`repo.yaml`, `AGENTS.md`, skills, CI workflow). |
| `repoctl new` | Scaffold runnable `app`, `framework`, `foundation`, or `tool` projects. |
| `repoctl graph` | Validate (`metadata` / `structural` / `full`) or print (`human` / `json` / `mermaid`) the repository graph. |
| `repoctl doctor` | Run 8-section parallel read-only health checks (`--agent`, `--only`, `--skip`). |
| `repoctl explain` | Explain a project or graph node, its ownership, areas, and connected edges. |
| `repoctl lint-boundaries` | Check graph and path boundary policies. |
| `repoctl affected` | Compute directly/transitively affected projects, workspaces, tasks, reviewers, risk flags, and Mermaid diagrams. |
| `repoctl run` | Plan or execute manifest-defined DAG tasks (`--affected`, `--fail-fast`, `--no-cache`, `--concurrency`, `--dry-run`). |
| `repoctl cache` | Inspect (`status`) or evict (`prune --max-bytes / --max-age-days / --all / --dry-run`) the v2 local task cache. |
| `repoctl ci` | Generate GitHub Actions workflows, affected CI matrices, or run scoped CI steps (`ci run-step`). |
| `repoctl adopt` | Plan, apply, and verify bounded migrations of existing repositories (`plan`, `apply`, `verify`). |
| `repoctl hygiene` | Detect and clean generated artifact leakage across the repository (`check`, `clean`). |
| `repoctl template` | List and render built-in or local MiniJinja templates (`list`, `render`). |
| `repoctl codegen` | Detect direct manual edits to generated code paths (`check`). |
| `repoctl inspect` | Syntax-aware code-size inspection for Rust, TypeScript/TSX, and Python (`size --top N`). |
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
│   ├── repoctl-runner/   # Affected engine, Cargo/pnpm/uv lockfile attribution, DAG runner, v2 blob cache, CI/Ops
│   ├── repoctl-inspect/  # Tree-sitter syntax-aware Rust/TS/Python code-size inspector & top-N ranker
│   ├── repoctl-scaffold/ # Repo init, project scaffolding, MiniJinja template engine & skill sync
│   └── repoctl/          # Public typed facade (`Repoctl`), parallel `doctor`, adoption & hygiene orchestration
└── apps/
    └── repoctl-cli/      # Single `repoctl` binary (23 command groups, interactive prompts, shell completions)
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
