<p align="center">
  <a href="README.md">English</a> · <strong>简体中文</strong> · <a href="https://tyrchen.github.io/repoctl/?lang=zh">交互式官网</a> · <a href="https://github.com/tyrchen/repoctl/releases">发布版本</a>
</p>

# repoctl

[![Release](https://img.shields.io/github/v/release/tyrchen/repoctl?color=D97757&label=release)](https://github.com/tyrchen/repoctl/releases)
[![License: MITNC-1.0](https://img.shields.io/badge/License-MITNC--1.0-red.svg)](LICENSE)
[![Rust 2024](https://img.shields.io/badge/Rust-2024%20Edition-orange.svg)](rust-toolchain.toml)
[![Safety: forbid(unsafe_code)](https://img.shields.io/badge/unsafe-forbid-1b7a4e.svg)](crates/core/src/lib.rs)

**纯 Rust、零 `unsafe` 的功能型 Monorepo 图感知控制面——将项目边界、离线多语言工作区发现、锁文件级受影响分析、内容寻址任务缓存、语法感知代码尺寸审查、有界仓库迁移、CI 矩阵、Proto/IaC/运维计划与 AI Agent 上下文统一收敛在单一 `repoctl` CLI 与强类型 Rust Facade 中。**

`repoctl` 通过仓库级 `repo.yaml` 与项目级 `project.yaml` 维护一张可验证的项目依赖图，让人、CI 流水线和 AI 编程助手围绕同一份事实来源协作：完全离线解析 Rust / TypeScript / Python 依赖边，拦截跨边界引用与项目级循环依赖，将根目录锁文件变更（`Cargo.lock`、`pnpm-lock.yaml`、`uv.lock`）精准归因到受影响项目，使用 v2 内容寻址 Blob 缓存并发执行任务，并用 8 模块并行的 `repoctl doctor` 快速完成交付前体检。

---

## 核心能力矩阵

全部能力打包为单一纯 Rust 二进制（`repoctl`）与强类型库 Facade（`repoctl`），全工作区强制启用 `#![forbid(unsafe_code)]`。

| 能力域 | 核心命令 | 关键特性 |
| :--- | :--- | :--- |
| **依赖图与策略治理** | `graph validate`、`graph print`、`explain`、`lint-boundaries` | 并行发现 `project.yaml`、离线提取 Cargo/Node/Python 依赖边、Mermaid 导出、跨 App / 内部模块访问边界校验、悬空任务前置检查、基于 Tarjan SCC 的**项目级循环依赖检测**（`policy.dependency_cycle`） |
| **受影响分析与锁文件归因** | `affected`、`pr summary` | 基于 `merge-base` 的 Git 变更分析、反向依赖传播、高风险标记（`core-infra`、`prod-iac`）、自动推荐 Reviewer，以及覆盖 Cargo（`Cargo.toml`/`Cargo.lock`）、pnpm（`pnpm-lock.yaml`/`pnpm-workspace.yaml`）、uv（`uv.lock`/`pyproject.toml`）的**精准锁文件归因**与保守全仓回退 |
| **任务调度与 v2 缓存** | `run`、`cache status`、`cache prune` | 并发有界 DAG 调度、前置任务产物指纹传递、`--fail-fast` 失败即停、单命令耗时统计（`durationMillis`），以及 **v2 内容寻址二进制 Blob 缓存**（`.repoctl/cache/blobs/<blake3>` + 轻量 JSON 元数据 + 孤儿清理与容量/过期淘汰） |
| **语法感知代码尺寸检查** | `inspect size` | 基于 `tree-sitter` 的 Rust、TypeScript/TSX、Python 有效行数统计（自动排除注释与可选测试代码）、路径级规则覆写、`--scope changed\|affected\|all`，以及 **`--top N` 最大文件/函数排行榜** |
| **体检门禁与 AI 协作** | `doctor`、`context`、`skills` | 8 模块并行只读体检（`graph`、`affected`、`skills`、`hygiene`、`codegen`、`inspect-size`、`proto`、`iac`），支持 `--agent`、`--only`、`--skip` 与共享 `CachingGitProvider`；按项目裁剪 AI 上下文包；支持本地 `AGENTS.md` + `.agents/skills` 或 `ai.skills: clade` 中性技能同步 |
| **CI、迁移与卫生检查** | `ci matrix`、`ci workflow`、`ci run-step`、`adopt`、`hygiene` | 生成可执行 GitHub Actions 工作流与受影响矩阵、有界多仓库迁移（`adopt plan/apply/verify`，含依赖路径重写与锁文件刷新计划），以及生成产物泄漏清理 |
| **Proto、IaC 与运维** | `proto`、`iac`、`ops`、`provider` | Protobuf 归属与消费方查询、真实 `buf breaking` 兼容性校验、无副作用 Pulumi/Terraform/OpenTofu 预览计划、运维会话日志与手工状态对账、Pulumi Provider 能力缺口检测 |
| **脚手架与开发体验** | `init`、`new`、`template`、`completions` | 一键初始化功能型 Monorepo、生成可运行 `app` / `framework` / `foundation` / `tool` 项目、内置与本地 MiniJinja 模板引擎，以及 `bash` / `zsh` / `fish` / `powershell` / `elvish` Shell 补全脚本 |

---

## v0.11.0 重点更新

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
# 交付前常规体检（8 模块并行，只输出需要修改的诊断）
repoctl doctor --agent
repoctl doctor --only graph,skills,hygiene

# 校验架构边界与循环依赖
repoctl graph validate
repoctl graph print --diagram mermaid
repoctl explain apps.catalog

# 计算受影响项目（含 Cargo / pnpm / uv 锁文件归因）
repoctl affected --base origin/main --head HEAD --tasks check,test,build

# 并发执行受影响任务（失败即停 + v2 内容寻址缓存）
repoctl run check --affected --fail-fast --concurrency 4
repoctl cache status
repoctl cache prune --max-bytes 536870912 --dry-run

# 审查代码尺寸，或输出全仓最大的 10 个文件/函数排行
repoctl inspect size --scope changed --base origin/main --head HEAD --fail-on warning
repoctl inspect size --scope all --top 10
```

---

## 完整 CLI 命令速查

全部 23 组一级子命令均按需支持 `--repo <路径>` 与 `--format human|json|github-actions`：

| 命令 | 说明 |
| :--- | :--- |
| `repoctl init` | 初始化功能型 Monorepo 骨架（`repo.yaml`、`AGENTS.md`、技能文件、CI 工作流）。 |
| `repoctl new` | 按内置规范创建可运行的 `app`、`framework`、`foundation` 或 `tool` 项目。 |
| `repoctl graph` | 校验（`metadata` / `structural` / `full`）或输出（`human` / `json` / `mermaid`）项目依赖图。 |
| `repoctl doctor` | 8 模块并行只读仓库体检（支持 `--agent`、`--only`、`--skip`）。 |
| `repoctl explain` | 解释某个项目或图节点的归属、可编辑区域与关联依赖边。 |
| `repoctl lint-boundaries` | 检查依赖图与变更路径是否违反边界策略。 |
| `repoctl affected` | 计算直接/传递受影响项目、工作区、任务、建议 Reviewer、风险标记与 Mermaid 影响图。 |
| `repoctl run` | 计划或并发执行清单任务（支持 `--affected`、`--fail-fast`、`--no-cache`、`--concurrency`、`--dry-run`）。 |
| `repoctl cache` | 查看（`status`）或清理（`prune --max-bytes / --max-age-days / --all / --dry-run`）本地 v2 任务缓存。 |
| `repoctl ci` | 生成 GitHub Actions 工作流、受影响 CI 矩阵，或执行单步 CI 任务（`ci run-step`）。 |
| `repoctl adopt` | 规划、执行并校验既有仓库的有界安全迁入（`plan`、`apply`、`verify`）。 |
| `repoctl hygiene` | 检查并清理仓库内遗留的生成产物泄漏（`check`、`clean`）。 |
| `repoctl template` | 列出并渲染内置或本地 MiniJinja 模板（`list`、`render`）。 |
| `repoctl codegen` | 检查是否直接手工修改了受保护的生成代码（`check`）。 |
| `repoctl inspect` | 语法感知的代码尺寸审查（Rust / TypeScript / Python，支持 `size --top N` 排行榜）。 |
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
│   ├── repoctl-runner/   # 受影响分析、Cargo/pnpm/uv 锁文件归因、DAG 调度、v2 Blob 缓存、CI/Ops
│   ├── repoctl-inspect/  # Tree-sitter 语法感知 Rust/TS/Python 代码尺寸检查与 Top-N 排行
│   ├── repoctl-scaffold/ # 仓库初始化、项目脚手架、MiniJinja 模板引擎与技能同步
│   └── repoctl/          # 对外强类型 Facade（`Repoctl`）、并行 `doctor`、迁移与卫生编排
└── apps/
    └── repoctl-cli/      # 单一 `repoctl` CLI 二进制（23 组命令、交互提示与 Shell 补全）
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
