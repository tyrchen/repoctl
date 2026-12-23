# Changelog

All notable changes to this project will be documented in this file. See [conventional commits](https://www.conventionalcommits.org/) for commit guidelines.

---
## [0.13.0](https://github.com/compare/v0.7.5..v0.13.0) - 2026-12-23

### Bug Fixes

- **(inspect)** support TypeScript type-only star exports (#11) - ([cc74fe1](https://github.com/commit/cc74fe124b628e211baa24b83d1a161dc8bab159)) - Tyr Chen
- **(inspect)** align branch ranges and parse import-type calls (0.7.7) (#12) - ([77a9bb2](https://github.com/commit/77a9bb2608113b03aeb9b2a1ab1cc7eb70a6b20d)) - Tyr Chen
- **(pages)** fix inline code contrast on dark keynote stage and SVG badge overlap - ([92f48f0](https://github.com/commit/92f48f0fbe06d9f977c653b3c6e2e22f696ffe70)) - Tyr Chen
- **(runner)** hand toolchains absolute target and cache directories (#6) - ([6bf70d2](https://github.com/commit/6bf70d2dec99d8db0de6540b231fabd483bffbc6)) - Tyr Chen
- **(scaffold)** omit protos/ from generated skills when repo.yaml has no protos block (#10) - ([4dbb1c2](https://github.com/commit/4dbb1c2dbcb515600c22b47bc492f1fea92aab4e)) - Tyr Chen
- **(scaffold)** stop generating docs/index.md in init and new projects - ([ee3d81a](https://github.com/commit/ee3d81a9571b7c19a935bb2a64823231a6d03ed9)) - Tyr Chen
- fix init target directory - ([191400e](https://github.com/commit/191400eba661dceb05abe5e472d337821efac265)) - Tyr Chen
- keep generated CI version test in sync - ([d8339ff](https://github.com/commit/d8339ff7fa8282995566663a43d3fef9c1693df8)) - Tyr Chen
- shared build attribution and scoped provider diagnostics (0.7.8) (#13) - ([814f0dc](https://github.com/commit/814f0dc89dfd97c375604128e41f893378031dd0)) - Tyr Chen

### Documentation

- expand README and guides - ([81e90bb](https://github.com/commit/81e90bbb30f0749c2c60fd23cc8af915ee841713)) - Tyr Chen

### Features

- **(ai)** render agent instructions from Clade (ai.instructions: clade) (0.9.0) (#15) - ([28e16fd](https://github.com/commit/28e16fd0c2245c5f753a6994e0c7d601975a0ad7)) - Tyr Chen
- **(ai)** one harness-neutral skill copy when Clade materializes skills (0.10.0) (#16) - ([7e9f769](https://github.com/commit/7e9f7690e035804a3dfda4c55e004b0949ffb1f4)) - Tyr Chen
- **(runner)** attribute root Cargo workspace changes to the projects they reach (#8) - ([5360b4f](https://github.com/commit/5360b4f9ea21750c43618ca8ba7f3ab8e5a293da)) - Tyr Chen
- **(scaffold)** join new crates to a root Cargo workspace (#9) - ([e2c5605](https://github.com/commit/e2c5605a9984aeb964cbae840b8e933ea654bc57)) - Tyr Chen
- **(validate)** report dangling task prerequisites (0.8.0) (#14) - ([f3bfc6f](https://github.com/commit/f3bfc6f16e70d868439838dd31d291146673eab3)) - Tyr Chen
- generate usable monorepo scaffolds - ([aac6505](https://github.com/commit/aac650585264f1cbb0359324697e3daa281a4a07)) - Tyr Chen
- generate functional agent skills - ([b14a5da](https://github.com/commit/b14a5da83c5bdd3e12d2fb5430c0f8ddb20d1134)) - Tyr Chen
- upgrade to 0.11.0 (CLAUDE removal, deps, perf, cache & CLI) (#17) - ([3ae2243](https://github.com/commit/3ae22432410916f81308039385b5529168d2e66b)) - Tyr Chen
- v0.12.0 verification & guard rails (#18) - ([aa10e41](https://github.com/commit/aa10e410148754baeeb3228ee482471470b746f5)) - Tyr Chen
- v0.13.0 reliability, performance & DX upgrades (#19) - ([97c95e1](https://github.com/commit/97c95e11fee5f19096719a1228244cf3e5f87f3d)) - Tyr Chen

### Miscellaneous Chores

- int the project - ([34d26c2](https://github.com/commit/34d26c24ea4dd454b60c32467756d6f8a6c6e156)) - Tyr Chen
- add design/impl/verification specs - ([0f131e0](https://github.com/commit/0f131e064a47bf4728462e8696cff851a7cb42dd)) - Tyr Chen
- support gitignore - ([2313f0b](https://github.com/commit/2313f0b898719ebcec77f39978ee90457639080d)) - Tyr Chen
- make it ready for publish - ([82855ca](https://github.com/commit/82855ca4c87c6d3d27b3c8bccd9e25753f6d9f6d)) - Tyr Chen
- update docs - ([45ba105](https://github.com/commit/45ba105e24005eed98b099e4c4d586b028650883)) - Tyr Chen
- fix repoctl inspect size issue - ([98db0e9](https://github.com/commit/98db0e9e6807660da7fdcef039bf7fa3f855e4e1)) - Tyr Chen
- update deps - ([9f080af](https://github.com/commit/9f080affb26da7fbee1eec30b1ccc5e4e798fc42)) - Tyr Chen
- bump version to 0.7.1 (#7) - ([75104c9](https://github.com/commit/75104c92614ca92da79bd8d0b446474aa44be43b)) - Tyr Chen
- adopt MITNC-1.0 license and clean agent config - ([d002545](https://github.com/commit/d00254503d8d75e1a500a10c14c9c9b6a734917b)) - Tyr Chen

### Other

- Implement repoctl phase 0-3 baseline - ([426e8f9](https://github.com/commit/426e8f92e193d63e0b8eb8c6b86d137395efbefb)) - Tyr Chen
- Implement repoctl phase 4-6 workflows - ([00fbf7b](https://github.com/commit/00fbf7b1bb5993b3814f9cbb994d3d3efcb3054e)) - Tyr Chen
- Complete repoctl v0.2 command surface - ([a030696](https://github.com/commit/a030696446c02419cae0e03cd34e4b890f1e1abc)) - Tyr Chen
- Add interactive new project wizard - ([52a6869](https://github.com/commit/52a6869e47f0741f2802259062412cb344aafbea)) - Tyr Chen
- install rustfmt and clippy components - ([5ffb72d](https://github.com/commit/5ffb72d8739e74611100d55531a2a51c36b9dadb)) - Tyr Chen
- install components for pinned toolchain - ([f7bb7cd](https://github.com/commit/f7bb7cda0d72000ce9c2ab6f61bf1bfaf1aea6e7)) - Tyr Chen
- add rust components after toolchain install - ([ce74eb5](https://github.com/commit/ce74eb5cd9af96c0553d074686212c1c0c826631)) - Tyr Chen
- Implement repoctl v0.3 adoption workflow - ([9a20b8d](https://github.com/commit/9a20b8dd11b2e106691070fad1e5f1ba08902cc1)) - Tian Chen
- Add operations session planning - ([994f085](https://github.com/commit/994f08546ca58b685e884d0a45bf615b318252ca)) - Tyr Chen
- Bump version to 0.4.0 - ([08d5e8c](https://github.com/commit/08d5e8c8da183321da85c4b13c9ac5ffef3b1fdf)) - Tyr Chen
- Merge pull request #1 from tyrchen/feat/v0.4-ops-session-review

[codex] Add operations session planning - ([def56df](https://github.com/commit/def56dfde9fa129b012303e20671590193a250da)) - Tyr Chen
- [codex] Implement repoctl v0.5 code size inspection (#2)

## Summary

- Adds repoctl v0.5 code-size inspection specs and dependency research.
- Adds `repoctl-inspect` with syntax-aware Rust, TypeScript/TSX, and
Python scanning for oversized files, functions, and nested blocks.
- Adds repo manifest `inspection.code_size` configuration, CLI `repoctl
inspect size`, JSON/human reports, PR summary integration, and generated
CI workflow inspection step.
- Bumps workspace and internal crate versions to 0.5.0.

## Validation

- `cargo +nightly fmt --check`
- `cargo build`
- `cargo test`
- `cargo clippy -- -D warnings -W clippy::pedantic`
- `cargo audit`
- `cargo deny check` (passes; existing unmatched-license allowance
warnings only)
- `cargo install --path apps/repoctl-cli --locked --force` and `repoctl
--version` -> 0.5.0
- `repoctl inspect size --repo ~/projects/cellis/tesseract --scope all
--format human` -> 16 findings across 12 files
- `repoctl inspect size --repo ~/projects/cellis/universe --scope all
--format human` -> 24 findings across 17 files, plus 2 syntax
diagnostics in TSX files

## Notes

- A code-review subagent reviewed the implementation; valid findings
were fixed before this PR was created. - ([3d8ed07](https://github.com/commit/3d8ed07482e4a0eee61ac2aae36cfcb215fde63a)) - Tyr Chen
- Release repoctl 0.5.1 - ([c3dc5f0](https://github.com/commit/c3dc5f0fb255e817249061b618c2cf5e671d020c)) - Tyr Chen
- [codex] Add repoctl doctor agent handoff (#3)

## What changed

- Added `repoctl doctor` with `--agent` output that aggregates read-only
repo health sections and prints only actionable diagnostics for agent
hand-off.
- Added `repoctl skills diff` and skill drift diff payloads, plus
`skills sync --dry-run` parity through the shared skills report.
- Updated checked-in and generated root `AGENTS.md` / `CLAUDE.md`
guidance so routine repoctl verification uses `repoctl doctor --agent`.
- Wrote the v0.6 doctor/agent handoff spec under `specs/` and linked it
from the spec index.
- Fixed tesseract-observed usability gaps: changed-file inspect scope
default, unsupported local template schema diagnostics, root `.git`
hygiene exclusion, provider capability empty-state diagnostics, and
proto empty-state diagnostics.
- Bumped the workspace and internal crate versions to `0.6.0`.

## Why

The tesseract verification pass showed that repoctl had the right
primitives, but agents still had to run and interpret a noisy command
matrix. `doctor --agent` gives agents one final read-only repoctl
hand-off command while preserving deeper subcommands for targeted
investigation.

## Validation

- `cargo +nightly fmt`
- `cargo build`
- `cargo test`
- `cargo clippy -- -D warnings`
- `make check-agent-sync`
- `git diff --check`
- `/Users/tchen/.target/debug/repoctl --version` -> `repoctl 0.6.0`

Manual tesseract checks against
`/Users/tchen/projects/cellis/tesseract`:

- `repoctl doctor --agent --repo /Users/tchen/projects/cellis/tesseract
--base origin/main --head HEAD`
- `repoctl doctor --agent --repo /Users/tchen/projects/cellis/tesseract
--changed-file frameworks/tesseract-infra/src/stack.ts`
- `repoctl skills diff --repo /Users/tchen/projects/cellis/tesseract
--format human`
- `repoctl inspect size --repo /Users/tchen/projects/cellis/tesseract
--changed-file frameworks/tesseract-infra/src/stack.ts --format json`
- `repoctl template render local:templates/tesseract-api --repo
/Users/tchen/projects/cellis/tesseract --dry-run`
- `repoctl hygiene check --repo /Users/tchen/projects/cellis/tesseract`
- `repoctl provider capabilities --repo
/Users/tchen/projects/cellis/tesseract --workspace apps.todomvc:iac`
- `repoctl provider capabilities --repo
/Users/tchen/projects/cellis/tesseract`
- `repoctl proto owners cellis.auth.v1 --repo
/Users/tchen/projects/cellis/tesseract`
- `repoctl template list --repo /Users/tchen/projects/cellis/tesseract`

Expected tesseract diagnostics remain visible: `apps.todomvc` depends on
framework internals, generated skills are out of sync, generated
artifact directories exist, and the repo has no declared proto packages. - ([7427a6b](https://github.com/commit/7427a6be062b2d0a9533e05bb7471849bf575df1)) - Tyr Chen
- [codex] Parallelize repoctl doctor sections (#4)

## What changed

This PR includes the existing local `Improve doctor agent diagnostics`
commit plus a new `Parallelize doctor sections` commit.

The new commit changes `Repoctl::doctor` to run independent doctor
sections concurrently with `std::thread::scope`, while preserving the
original output order. It also converts a worker panic into a blocked
doctor section instead of letting the whole doctor call unwind, and adds
a test assertion that the reported section order remains stable.

## Why

`repoctl doctor` previously ran graph, affected, skills, hygiene,
codegen, inspect-size, proto, and iac sections sequentially. Several
sections repeat repo discovery and changed-file work, so the command's
wall-clock time was bounded by the sum of independent checks. Running
the sections in parallel should reduce latency without changing the
public request/report API.

A deeper optimization is still available later: sharing one discovered
snapshot and changed-file list across sections would remove duplicated
work inside runner/inspector calls, but that requires broader facade API
changes.

## Validation

- `cargo +nightly fmt --all --check`
- `cargo test -p repoctl doctor`
- `cargo build`
- `cargo test`
- `cargo clippy -- -D warnings`

Skipped repoctl hand-off gates:

- `repoctl doctor --agent` could not run in this checkout because no
`repo.yaml` is present at the repository root.
- `repoctl inspect size --scope changed --base origin/master --head HEAD
--fail-on warning` failed for the same missing `repo.yaml` reason. - ([8830b72](https://github.com/commit/8830b7201f221847917bfe10513cf3b5dca01c8a)) - Tyr Chen
- Fix ordered release publishing - ([d4592e8](https://github.com/commit/d4592e820ed6939decc41532919ded196c99c7c2)) - Tyr Chen
- Build reliable multilingual governance with Nx-style tasks and Buf checks (#5)

repoctl previously planned checks without reliably enforcing
prerequisite completion, bounded execution, complete change propagation
or standalone CI execution. This change makes its multilingual graph
drive dependable local tasks, CI and agent context, with Nx-inspired
explicit cache contracts and Buf-owned compatibility rules.

- Add dependency-aware task scheduling, bounded argv execution and
opt-in local BLAKE3 artifact caching. Input scans cap every visited
entry and depth; disabled cache outputs and explicit inputs inside other
output trees remain fingerprinted. Sequential commands hash preceding
artifact fingerprints; cached descendants bypass when prior commands or
prerequisites lack complete fingerprints; distinct task prerequisites
are capped before expansion.
- Correct merge-base, rename and local Git selection; treat pinned root
toolchains and root Cargo/pnpm workspace configuration and
Make/Just/Task routers as repo-wide inputs; propagate all dependency
surfaces with evidence and transitive reviewers, selecting sibling
consumers under the project-scoped graph model. Offline discovery covers
virtual Cargo members, inherited and ordinary-package path dependency
closures, Node packages and Python/Poetry groups, with per-graph
manifest reuse and deepest-owner public/internal classification for
nested projects.
- Generate executable CI matrices for selected tasks, preserving
prerequisite execution and toolchain setup. Detect protoc across
member/local dependency build scripts; independently install the pinned
CLI and enforce a required gate. Execute real Buf lint and breaking
checks.
- Adopt arbitrary Cargo/Node/Python and README-only documentation
sources with nearest lock ownership, option-preserving dependency
rewrites, explicit lock refreshes and verification enforcement. Preserve
legacy binary Bun locks or explicitly regenerate text locks after
rewrites. Cargo manifests resolve to actual workspace/lock owners and
produce one task group and full verification with existing locks
enforced per root; standalone nested packages remain separate; workspace
names are unique across languages. Unlocked Node packages honor the
nearest declared packageManager. Original source digests bind saved
plans to reviewed bytes and are preflighted before writes. Saved-plan
bytes and all collections are bounded at the shared apply/verify
boundary, with generated plans meeting the same limits. Canonical roots
and shared traversal budgets prevent recursive destination imports and
unbounded planning; preflight rejects duplicate project identities and
exclusive creation protects project files. Saved report-only CI previews
never write workflows.
- Add source/document context with a shared total documentation
traversal budget and repository-relative exclusions, escaped
deterministic Mermaid diagrams, bilingual guides, research and the
G1–G11 specification and verification contract under `specs/`.

Validation: `make build`, `cargo test --workspace` (150 regular tests +
9 doctests), `make test` (150 passes; real-Buf case separately
exercised), nightly format check, strict pedantic clippy, API docs,
Markdown links/indexes and diff checks pass. Supply-chain and agent-sync
checks passed for the original implementation; the latest review reuses
the existing BLAKE3 dependency and reruns audit/deny after the facade
dependency-list change. Buf 1.73.0 detects actual field removal with
directory and Git baselines; hosted Linux CI exercises real Buf.
Regression tests cover review findings, including saved-plan
application, binary locks, cross-source budgets, cache eligibility and
virtual workspaces. A real offline npm refresh also passes.

Release/maintenance boundaries: Rust API additions require 0.7.0 and
generated workflows pin it; publish the ordered crate chain before
external adoption. This PR performs no release or deployment. Timeout
cleanup covers the direct child rather than portable process-tree
isolation. This source repo has no `repo.yaml`, so doctor/size
verification uses temporary managed fixtures. Doctor and the latest
seven changed Rust files pass without findings. The previous scoped
check retained only the existing core/domain.rs file-size warning after
a documentation-only change; its other 13 changed Rust files were clean.
All-source inspection retains 13 existing size warnings (master has 14);
no thresholds were relaxed. See
`specs/repoctl-reliable-governance-verification-plan.md` for acceptance
evidence and skipped unrelated gates. - ([8a050eb](https://github.com/commit/8a050eb2baf4c29360d386e882005d3c94b05a96)) - Tyr Chen
- Update CHANGELOG.md - ([a38c6a3](https://github.com/commit/a38c6a3962aaea577f085e7cd39ae6c672fdb22b)) - Tyr Chen

### Tests

- allow sync fixture filesystem setup - ([7c35df1](https://github.com/commit/7c35df1937a15c656943f7ad489f9913ec37f327)) - Tyr Chen

<!-- generated by git-cliff -->
