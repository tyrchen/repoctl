<p align="center">
  <a href="README.md">English</a> · <strong>简体中文</strong> · <a href="https://tyrchen.github.io/repoctl/?lang=zh">交互式官网</a> · <a href="https://github.com/tyrchen/repoctl/releases">发布版本</a>
</p>

# repoctl

[![Release](https://img.shields.io/github/v/release/tyrchen/repoctl?color=D97757&label=release)](https://github.com/tyrchen/repoctl/releases)
[![License: MITNC-1.0](https://img.shields.io/badge/License-MITNC--1.0-red.svg)](LICENSE)
[![Rust 2024](https://img.shields.io/badge/Rust-2024%20Edition-orange.svg)](rust-toolchain.toml)
[![Safety: forbid(unsafe_code)](https://img.shields.io/badge/unsafe-forbid-1b7a4e.svg)](crates/core/src/lib.rs)

**纯 Rust、零 `unsafe` 的功能型 Monorepo 图感知控制面——将项目边界、离线多语言工作区发现、锁文件级受影响分析、源码级跨边界与安全卫士、写前路径门禁、缓存可证明验证闭环、内容寻址任务缓存、语法感知代码尺寸审查、有界仓库迁移、CI 矩阵、Proto/IaC/运维计划与 AI Agent 上下文统一收敛在单一 `repoctl` CLI 与强类型 Rust Facade 中。**

`repoctl` 通过仓库级 `repo.yaml` 与项目级 `project.yaml` 维护一张可验证的项目依赖图，让人、CI 流水线和 AI 编程助手围绕同一份事实来源协作：完全离线解析 Rust / TypeScript / Python 依赖边，统一执行 11 条清单与依赖图策略（含循环依赖、包私有性保护、依赖漂移与可编辑范围），通过 `inspect guard` 拦截源码级跨边界相对导入、unsafe/panic/调试残留与密钥/本机路径泄漏，在写入前用 `guard edit` 做毫秒级授权把关，用 `verify` 基于 v2 BLAKE3 缓存指纹证明所有受影响任务已通过，并用 9 模块并行的 `repoctl doctor` 快速完成交付前体检。

---

## 核心能力矩阵

全部能力打包为单一纯 Rust 二进制（`repoctl`）与强类型库 Facade（`repoctl`），全工作区强制启用 `#![forbid(unsafe_code)]`。

| 能力域 | 核心命令 | 关键特性 |
| :--- | :--- | :--- |
| **依赖图与策略治理** | `graph validate`、`graph print`、`explain`、`lint-boundaries` | 并行发现 `project.yaml`、离线提取 Cargo/Node/Python 依赖边、Mermaid 导出、全量接入 `deny\|warn\|allow` 策略模式、**非公开包防误发校验**（`publish = false` / `"private": true`）、**依赖漂移检测**（`depends_on` 同步）、**可编辑范围校验**、悬空前置检查与 Tarjan SCC **循环依赖检测** |
| **受影响分析与锁文件归因** | `affected`、`pr summary` | 基于 `merge-base` 的 Git 变更分析、反向依赖传播、可配置 `unowned_files` 策略模式、高风险标记（`core-infra`、`prod-iac`）、自动推荐 Reviewer，以及覆盖 Cargo、pnpm、uv 的**精准锁文件归因**与保守全仓回退 |
| **任务调度、验证与 v2 缓存** | `run`、`verify`、`cache status`、`cache prune` | 并发有界 DAG 调度、前置任务产物指纹传递、`--fail-fast` 失败即停、耗时统计、**v2 BLAKE3 二进制 Blob 缓存**，以及 **`repoctl verify`（`--check-only`）** 基于缓存指纹证明受影响任务全部通过 |
| **代码审查与安全卫士** | `inspect size`、`inspect guard`、`guard edit` | 基于 `tree-sitter` 的 Rust/TS/Python 有效行数统计与 `--top N` 排行；**源码级跨边界相对导入拦截**、unsafe/panic/调试残留与脱敏密钥/本机路径泄漏检查；以及毫秒级 **`guard edit`** 写前路径授权 |
| **体检门禁与 AI 协作** | `doctor`、`context`、`skills` | 9 模块并行只读体检（`graph`、`affected`、`skills`、`hygiene`、`codegen`、`inspect-size`、`guard`、`proto`、`iac`），支持 `--agent`、`--only`、`--skip` 与共享 `CachingGitProvider`；按项目裁剪 AI 上下文包与干净的技能同步 |
| **CI、迁移与卫生检查** | `ci matrix`、`ci workflow`、`ci run-step`、`adopt`、`hygiene` | 生成可执行 GitHub Actions 工作流与受影响矩阵、有界多仓库迁移（`adopt plan/apply/verify`，含依赖路径重写与锁文件刷新计划），以及生成产物泄漏清理 |
| **Proto、IaC 与运维** | `proto`、`iac`、`ops`、`provider` | Protobuf 归属与消费方查询、真实 `buf breaking` 兼容性校验、无副作用 Pulumi/Terraform/OpenTofu 预览计划、运维会话日志与手工状态对账、Pulumi Provider 能力缺口检测 |
| **脚手架与开发体验** | `init`、`new`、`template`、`completions` | 一键初始化功能型 Monorepo、生成可运行 `app` / `framework` / `foundation` / `tool` 项目、内置与本地 MiniJinja 模板引擎，以及 `bash` / `zsh` / `fish` / `powershell` / `elvish` Shell 补全脚本 |

---

## v0.12.0 重点更新

- **Manifest 策略护栏补全**：
  - 将 `PolicyMode`（`deny | warn | allow`）完整接入 `PolicyEngine`（`cross_app_dependency`、`framework_internal_dependency`、`generated_code`、`package_privacy`、`dependency_drift`、`editable_scope`）与 `affected`（`unowned_files`）。
  - 新增 `PackagePrivacyRule`（`policy.package_privacy`）：检测非公开 Rust 包是否遗漏 `publish = false`、非公开 Node 包是否遗漏 `"private": true`，防止内部包误发公网仓库。
  - 新增 `DependencyDriftRule`（`policy.undeclared_dependency`）：发现本地工作区实际引用但未写入 `project.yaml` `depends_on` 的跨项目依赖边。
  - 新增 `EditableScopeRule`（`policy.outside_editable_scope`）：开启后强制校验变更文件是否位于项目声明的 `ai.editable` 范围内。
- **源码级跨边界导入与安全卫士（`repoctl inspect guard` + `doctor` 第 9 模块 `guard`）**：
  - 复用 `tree-sitter` 拦截 TypeScript/TSX 与 Python 跨项目相对导入（`guard.import.cross_app`、`guard.import.framework_internal`、`guard.import.foundation_internal`、`guard.import.layer_violation`）。
  - 针对 diff 变更文件的 AST 安全与卫生检查（默认跳过测试代码，可通过 `--include-tests` 包含）：Rust `unsafe` 块/函数、`.unwrap()`/`.expect()`/`todo!`/`unimplemented!`、`dbg!`/`println!`；TS `console.log`/`debugger`；Python 裸 `except:`/`breakpoint()`/`pdb.set_trace()`。
  - 跨全类型文件的高置信度脱敏密钥检测（绝不回显原始密钥明文）与本机绝对路径泄漏检测（`/Users/...`、`/home/...`、`C:\Users\...`）。
- **Agent 写前门禁（`repoctl guard edit`）与缓存感知验证闭环（`repoctl verify`）**：
  - `repoctl guard edit [--allow-project <p>...] [--allow-prod-iac] [--enforce-editable] <path...>` 为 AI Agent 和 pre-commit 钩子提供毫秒级只读路径授权，提前拦截生成代码、生产 IaC、越权项目与 `ai.editable` 之外的文件写入。
  - `repoctl verify [--check-only] [--tasks check,test] [--base ... --head ...]` 基于 v2 BLAKE3 缓存指纹证明所有受影响任务均已通过：`--check-only` 仅核验缓存证明而不执行命令，默认模式复用命中缓存并仅补跑缺失/过期任务。

### v0.11.0 历史亮点

- **全链路性能瓶颈优化**：
  - `DiscoveryService` 通过 `RepoFileSystem::walk_named` 并行过滤遍历（跳过 `node_modules`、`target`、`dist`、`.venv` 等重目录）并结合 `rayon` 并行解析 `project.yaml`。
  - `LocalRustWorkspaceInspector` 实现 `inspect_all()` 与命令级 `CargoManifestCache`，彻底消除 `workspace = true` 继承依赖导致的数百上千次重复读盘与 TOML 解析。
  - 图构建改用 `HashSet` + `sort/dedup`（O(N log N)）；`PolicyEngine`、`affected` 与 `repoctl-inspect` 预编译/缓存 `GlobSet`；`repoctl-inspect` 在 Rayon 工作线程内复用 `tree_sitter::Parser`；`LocalProcessRunner` 复用共享 Tokio 运行时；任务缓存按依赖子树收窄扫描范围并缓存运行时版本探针；`Cargo.lock` 按包名哈希索引；`doctor` 通过 `CachingGitProvider` 消除重复 `git diff`。
- **多语言锁文件精准归因**：除根 `Cargo.toml`/`Cargo.lock` 外，新增对 `pnpm-lock.yaml`、`pnpm-workspace.yaml`、`uv.lock` 与根 `pyproject.toml` 的精准依赖归因，避免改一个第三方包导致全仓 CI 全量重跑。
- **v2 内容寻址任务缓存与管理命令**：缓存产物改存 `.repoctl/cache/blobs/<blake3>` 二进制文件（跨任务自动去重，避免 JSON 字节数组膨胀 3–4 倍），新增 `repoctl cache status` 与 `repoctl cache prune`。
- **治理与交互体验升级**：新增项目级循环依赖检测（`policy.dependency_cycle`）、`doctor --only/--skip`、`run --fail-fast` 与耗时/命中统计、`inspect size --top N` 排行榜、`repoctl completions <shell>`。
- **精简 Agent 规则面**：彻底移除旧的 `CLAUDE.md`、`.claude/skills`、`ai.claude_skills_root` 与 `check-agent-sync` 冗余同步逻辑。

---

## 功能型目录结构

`repoctl` 提倡按业务与能力分层，而不是按编程语言拆顶层目录：

```text
apps/<app>/              # 独立部署的业务应用（禁止 app 间互相依赖）
frameworks/<capability>/ # 可复用能力层（仅暴露声明的 public facade，内部私有）
foundations/<service>/   # 平台级基础服务（对外暴露 public client 与自有契约）
protos/                  # 源 Protobuf 契约（生成代码落在各消费方本地）
core-infra/              # 共享基础设施模块与生产环境栈
templates/               # 仓库级 MiniJinja 模板
tools/                   # 内部工程工具
```

各语言 workspace 放在对应功能项目内部（例如 `apps/catalog/api/Cargo.toml`、`apps/catalog/web/package.json`）；若仓库同时维护根级 Cargo、pnpm 或 uv workspace，`repoctl` 也能识别并精准归因。

---

## 快速上手

### 安装

```bash
# 从 crates.io 安装
cargo install repoctl-cli --locked

# 或从源码编译安装
git clone https://github.com/tyrchen/repoctl.git
cd repoctl
make install

repoctl --version
```

生成 Shell 自动补全（支持 `zsh`、`bash`、`fish`、`powershell`、`elvish`）：

```bash
repoctl completions zsh > ~/.zfunc/_repoctl
```

### 初始化仓库与创建项目

```bash
repoctl init --name acme --repo ./acme
cd acme

repoctl new app catalog --stack rust-api,bun-web --iac pulumi --owner @catalog
repoctl new framework runtime --languages rust,typescript --facade --owner @platform
repoctl new foundation identity --clients rust,typescript --proto company.identity.v1 --owner @identity
```

### 日常校验、影响分析与任务执行

```bash
# 交付前常规体检（9 模块并行，只输出需要修改的诊断）
repoctl doctor --agent
repoctl doctor --only graph,guard,skills,hygiene

# 写前路径授权把关（防止误改生成代码、生产 IaC 或越权项目）
repoctl guard edit --allow-project apps.catalog --enforce-editable apps/catalog/api/src/lib.rs

# 校验架构边界、包私有性、依赖漂移与循环依赖
repoctl graph validate
repoctl graph print --diagram mermaid
repoctl explain apps.catalog

# 计算受影响项目（含 Cargo / pnpm / uv 锁文件归因）
repoctl affected --base origin/main --head HEAD --tasks check,test,build

# 并发执行受影响任务，或通过 v2 缓存指纹证明全部受影响任务已通过
repoctl run check --affected --fail-fast --concurrency 4
repoctl verify --base origin/main --head HEAD --tasks check,test
repoctl verify --check-only --base origin/main --head HEAD --tasks check,test
repoctl cache status
repoctl cache prune --max-bytes 536870912 --dry-run

# 审查源码安全卫士（跨边界导入、unsafe/panic/调试残留、密钥泄漏）与代码尺寸
repoctl inspect guard --scope changed --base origin/main --head HEAD --fail-on error
repoctl inspect size --scope changed --base origin/main --head HEAD --fail-on warning
repoctl inspect size --scope all --top 10
```

---

## 完整 CLI 命令速查

全部 25 组一级子命令均按需支持 `--repo <路径>` 与 `--format human|json|github-actions`：

| 命令 | 说明 |
| :--- | :--- |
| `repoctl init` | 初始化功能型 Monorepo 骨架（`repo.yaml`、`AGENTS.md`、技能文件、CI 工作流）。 |
| `repoctl new` | 按内置规范创建可运行的 `app`、`framework`、`foundation` 或 `tool` 项目。 |
| `repoctl graph` | 校验（`metadata` / `structural` / `full`）或输出（`human` / `json` / `mermaid`）项目依赖图。 |
| `repoctl doctor` | 9 模块并行只读仓库体检（支持 `--agent`、`--only`、`--skip`）。 |
| `repoctl explain` | 解释某个项目或图节点的归属、可编辑区域与关联依赖边。 |
| `repoctl lint-boundaries` | 检查依赖图与变更路径是否违反边界策略。 |
| `repoctl affected` | 计算直接/传递受影响项目、工作区、任务、建议 Reviewer、风险标记与 Mermaid 影响图。 |
| `repoctl run` | 计划或并发执行清单任务（支持 `--affected`、`--fail-fast`、`--no-cache`、`--concurrency`、`--dry-run`）。 |
| `repoctl verify` | 基于 v2 BLAKE3 缓存指纹证明所有受影响任务通过（支持 `--check-only`、`--tasks`、`--fail-fast`）。 |
| `repoctl guard` | 写前路径授权卫士（`guard edit --allow-project ... --enforce-editable --allow-prod-iac`）。 |
| `repoctl cache` | 查看（`status`）或清理（`prune --max-bytes / --max-age-days / --all / --dry-run`）本地 v2 任务缓存。 |
| `repoctl ci` | 生成 GitHub Actions 工作流、受影响 CI 矩阵，或执行单步 CI 任务（`ci run-step`）。 |
| `repoctl adopt` | 规划、执行并校验既有仓库的有界安全迁入（`plan`、`apply`、`verify`）。 |
| `repoctl hygiene` | 检查并清理仓库内遗留的生成产物泄漏（`check`、`clean`）。 |
| `repoctl template` | 列出并渲染内置或本地 MiniJinja 模板（`list`、`render`）。 |
| `repoctl codegen` | 检查是否直接手工修改了受保护的生成代码（`check`）。 |
| `repoctl inspect` | Tree-sitter 代码尺寸审查（`size --top N`）与源码级跨边界/安全/密钥卫士（`guard`）。 |
| `repoctl proto` | 查询 Proto 归属方/消费方并执行 Buf 兼容性检查（`owners`、`consumers`、`check`）。 |
| `repoctl context` | 生成项目级、字节有界的 AI Agent 上下文包（`--include-docs`、`--max-bytes`）。 |
| `repoctl pr` | 生成融合受影响范围、风险标记与代码尺寸发现的 PR 摘要（`summary`）。 |
| `repoctl iac` | 生成无副作用的 Pulumi / Terraform / OpenTofu 预览计划（`plan`、`preview`）。 |
| `repoctl ops` | 生成运维变更计划、验证清单、会话日志与手工状态对账报告（`plan`、`verify`、`reconcile`、`journal`）。 |
| `repoctl provider` | 检查 IaC Provider 包能力与 Schema 缺口（`capabilities`）。 |
| `repoctl skills` | 检查、对比或同步生成的 Agent 技能文件（`check`、`diff`、`sync`）。 |
| `repoctl completions` | 生成 `bash`、`zsh`、`fish`、`powershell` 或 `elvish` 自动补全脚本。 |

---

## 清单示例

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
  instructions: files          # 或 `clade`（从 .agents/instructions.yaml 渲染）
  skills: files                # 或 `clade` 并配合 `skills_root: tools/skills/skills`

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

## 仓库架构

```text
repoctl/
├── crates/
│   ├── core/             # 基础设施无关的领域模型、诊断、YAML 解析与 Port Trait
│   ├── repoctl-engine/   # 并行发现、离线 Cargo/Node/Python 扫描、图构建与策略引擎
│   ├── repoctl-runner/   # 受影响分析、Cargo/pnpm/uv 锁文件归因、DAG 调度、verify 与 v2 Blob 缓存
│   ├── repoctl-inspect/  # Tree-sitter Rust/TS/Python 代码尺寸检查、Top-N 排行与源码安全卫士
│   ├── repoctl-scaffold/ # 仓库初始化、项目脚手架、MiniJinja 模板引擎与技能同步
│   └── repoctl/          # 对外强类型 Facade（`Repoctl`）、9 模块并行 `doctor`、`guard edit`、迁移与卫生编排
└── apps/
    └── repoctl-cli/      # 单一 `repoctl` CLI 二进制（25 组命令、交互提示与 Shell 补全）
```

---

## 文档索引

- [交互式 GitHub Pages](https://tyrchen.github.io/repoctl/?lang=zh)
- [中文使用指南](docs/guides/user-guide.zh-CN.md) · [User Guide](docs/guides/user-guide.md)
- [中文开发指南](docs/guides/developer-guide.zh-CN.md) · [Developer Guide](docs/guides/developer-guide.md)
- [多语言仓库治理与有界安全迁移](docs/guides/reliable-governance.zh-CN.md) · [English](docs/guides/reliable-governance.md)
- [文档总目录](docs/index.md) · [规格文档索引](specs/index.md)

## 参与开发

本仓库基于 Rust 2024 Edition（见 `rust-toolchain.toml`），使用 nightly `rustfmt` 格式化代码。

```bash
make build
make test
cargo +nightly fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo deny check && cargo audit
```

## 许可证

MIT + NO CLAUDE (`MITNC-1.0`)，详见 [LICENSE](LICENSE)。

Copyright © 2025–2026 Tyr Chen
