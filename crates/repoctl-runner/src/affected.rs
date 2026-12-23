//! Deterministic ownership selection and evidence-preserving reverse impact traversal.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use globset::{Glob, GlobSet, GlobSetBuilder};
use repoctl_core::{
    AffectedReason, AffectedReport, Diagnostic, EdgeKind, PolicyMode, ProjectManifest, ProjectName,
    RepoRelativePath, RepoSnapshot, TaskName,
};

use super::unique_strings;

/// Projects that changes of repository-root workspace files (`Cargo.toml`, `Cargo.lock`,
/// `pnpm-lock.yaml`, `pnpm-workspace.yaml`, `uv.lock`, `pyproject.toml`) reach, keyed by the
/// changed file with a human-readable attribution reason. Any root workspace file absent here
/// falls back to repo-wide impact.
pub(super) type WorkspaceAttribution =
    BTreeMap<RepoRelativePath, (BTreeSet<ProjectName>, &'static str)>;

pub(super) fn compute_affected(
    snapshot: &RepoSnapshot,
    changed_files: &[RepoRelativePath],
    workspace: &WorkspaceAttribution,
    requested_tasks: &[TaskName],
) -> AffectedReport {
    let proto_matchers = compile_project_proto_matchers(&snapshot.projects);
    let mut direct = BTreeSet::new();
    let mut transitive = BTreeSet::new();
    let mut reasons = Vec::new();
    let mut risk_flags = Vec::new();
    let mut reviewers = BTreeSet::new();
    let mut diagnostics = Vec::new();
    for changed_file in changed_files {
        if let Some((projects, explanation)) = workspace.get(changed_file) {
            for project in projects {
                direct.insert(project.clone());
                reasons.push(reason(changed_file, project, explanation));
            }
            continue;
        }
        if repo_wide_change(snapshot, changed_file) || shared_make_fragment(snapshot, changed_file)
        {
            for project in &snapshot.projects {
                direct.insert(project.name.clone());
                reasons.push(reason(changed_file, &project.name, "repo-wide change"));
            }
            continue;
        }
        if changed_file.as_str().starts_with("core-infra/") {
            risk_flags.push("core-infra".to_string());
        }
        if changed_file.as_str().contains("/iac/stacks/prod") {
            risk_flags.push("prod-iac".to_string());
        }
        let mut owned = false;
        for (index, project) in snapshot.projects.iter().enumerate() {
            if project.contains_path(changed_file) {
                owned = true;
                direct.insert(project.name.clone());
                reasons.push(reason(changed_file, &project.name, "project file changed"));
                reviewers.extend(project.owners.iter().cloned());
            }
            if proto_matchers
                .get(index)
                .and_then(Option::as_ref)
                .is_some_and(|matcher| matcher.is_match(changed_file.as_str()))
            {
                owned = true;
                direct.insert(project.name.clone());
                reasons.push(reason(
                    changed_file,
                    &project.name,
                    "proto ownership or consumption",
                ));
                reviewers.extend(project.owners.iter().cloned());
            }
        }
        if !owned {
            match snapshot.repo_manifest.policies.unowned_files {
                PolicyMode::Allow => {}
                PolicyMode::Warn => diagnostics.push(Diagnostic::warning(
                    "affected.unowned_file",
                    format!("changed file `{changed_file}` has no declared owner"),
                )),
                PolicyMode::Deny => diagnostics.push(
                    Diagnostic::error(
                        "affected.unowned_file",
                        format!("changed file `{changed_file}` has no declared owner"),
                    )
                    .with_path(changed_file.as_str())
                    .with_help(
                        "move the file inside a project directory or register an owning project \
                         manifest",
                    ),
                ),
            }
        }
    }
    propagate_reverse_dependencies(snapshot, &direct, &mut transitive, &mut reasons);
    let all_projects = direct
        .iter()
        .chain(transitive.iter())
        .cloned()
        .collect::<BTreeSet<_>>();
    for project in &snapshot.projects {
        if all_projects.contains(&project.name) {
            reviewers.extend(project.owners.iter().cloned());
        }
    }
    let workspaces = affected_workspaces(snapshot, &all_projects);
    let tasks = affected_tasks(snapshot, &all_projects, &workspaces, requested_tasks);
    AffectedReport {
        directly_affected: direct.into_iter().collect(),
        transitively_affected: transitive.into_iter().collect(),
        workspaces,
        tasks,
        risk_flags: unique_strings(risk_flags),
        reasons,
        suggested_reviewers: reviewers.into_iter().collect(),
        diagnostics,
    }
}

fn repo_wide_change(snapshot: &RepoSnapshot, changed_file: &RepoRelativePath) -> bool {
    changed_file.as_str() == "repo.yaml"
        || snapshot
            .repo_manifest
            .agent_instructions
            .is_repo_wide_input(changed_file.as_str())
        || changed_file.as_str().starts_with("templates/")
        || snapshot
            .repo_manifest
            .skill_roots()
            .iter()
            .any(|root| root.contains(changed_file.as_str()))
        || changed_file.as_str().starts_with(".github/")
        || matches!(
            changed_file.as_str(),
            "Cargo.lock"
                | "Cargo.toml"
                | ".cargo/config.toml"
                | ".cargo/config"
                | "Makefile"
                | "makefile"
                | "GNUmakefile"
                | "Makefile.toml"
                | "Justfile"
                | "justfile"
                | ".justfile"
                | "Taskfile.yaml"
                | "Taskfile.yml"
                | "rust-toolchain.toml"
                | "rust-toolchain"
                | "package.json"
                | "package-lock.json"
                | "pnpm-lock.yaml"
                | "pnpm-workspace.yaml"
                | "bun.lock"
                | "bun.lockb"
                | "yarn.lock"
                | "uv.lock"
                | "pyproject.toml"
        )
}

// Unowned Make include fragments under tools are shared build inputs, like the root Makefile.
// A fragment inside a declared tool project retains that project's ordinary ownership.
fn shared_make_fragment(snapshot: &RepoSnapshot, path: &RepoRelativePath) -> bool {
    path.as_str().starts_with("tools/")
        && path.as_str().ends_with(".mk")
        && !snapshot
            .projects
            .iter()
            .any(|project| project.contains_path(path))
}

fn reason(path: &RepoRelativePath, project: &ProjectName, message: &str) -> AffectedReason {
    AffectedReason {
        edge_kind: None,
        evidence: None,
        source: path.to_string(),
        target: project.to_string(),
        reason: message.to_string(),
    }
}

fn compile_project_proto_matchers(projects: &[ProjectManifest]) -> Vec<Option<GlobSet>> {
    projects
        .iter()
        .map(|project| {
            let mut builder = GlobSetBuilder::new();
            let mut has_any = false;
            for pattern in project
                .protos
                .owns
                .iter()
                .chain(project.protos.consumes.iter())
            {
                if let Ok(glob) = Glob::new(pattern.as_str()) {
                    builder.add(glob);
                    has_any = true;
                }
            }
            has_any.then(|| builder.build().ok()).flatten()
        })
        .collect()
}

fn propagate_reverse_dependencies(
    snapshot: &RepoSnapshot,
    direct: &BTreeSet<ProjectName>,
    transitive: &mut BTreeSet<ProjectName>,
    reasons: &mut Vec<AffectedReason>,
) {
    let mut reverse = BTreeMap::new();
    for edge in &snapshot.graph.edges {
        if !matches!(
            edge.kind,
            EdgeKind::DependsOnProject
                | EdgeKind::UsesFrameworkFacade
                | EdgeKind::UsesFoundationClient
                | EdgeKind::ConsumesProto
                | EdgeKind::UsesFrameworkInternal
                | EdgeKind::UsesFoundationInternal
                | EdgeKind::UsesCoreInfraModule
                | EdgeKind::UsesCoreInfraInternalModule
        ) {
            continue;
        }
        let (Some(source), Some(target)) =
            (project_from_node(&edge.from), project_from_node(&edge.to))
        else {
            continue;
        };
        let (Ok(source), Ok(target)) = (ProjectName::new(source), ProjectName::new(target)) else {
            continue;
        };
        reverse
            .entry(target)
            .or_insert_with(Vec::new)
            .push((source, edge));
    }
    let mut pending = VecDeque::from_iter(direct.iter().cloned());
    while let Some(target) = pending.pop_front() {
        for (source, edge) in reverse.get(&target).into_iter().flatten() {
            if direct.contains(source) || !transitive.insert(source.clone()) {
                continue;
            }
            reasons.push(AffectedReason {
                source: target.to_string(),
                target: source.to_string(),
                reason: "reverse dependency propagation".to_string(),
                edge_kind: Some(edge.kind.clone()),
                evidence: edge.evidence.clone(),
            });
            pending.push_back(source.clone());
        }
    }
}

fn project_from_node(node: &str) -> Option<String> {
    node.strip_prefix("project:").map(ToString::to_string)
}

fn affected_workspaces(snapshot: &RepoSnapshot, projects: &BTreeSet<ProjectName>) -> Vec<String> {
    let mut workspaces = Vec::new();
    for project in &snapshot.projects {
        if !projects.contains(&project.name) {
            continue;
        }
        // Dependency edges are project-scoped, so retain intra-project consumers.
        for workspace in &project.workspaces {
            workspaces.push(format!("{}:{}", project.name, workspace.name));
        }
    }
    workspaces
}

fn affected_tasks(
    snapshot: &RepoSnapshot,
    projects: &BTreeSet<ProjectName>,
    workspaces: &[String],
    requested_tasks: &[TaskName],
) -> Vec<String> {
    let workspace_set = workspaces.iter().cloned().collect::<BTreeSet<_>>();
    let mut tasks = BTreeSet::new();
    for project in &snapshot.projects {
        if !projects.contains(&project.name) {
            continue;
        }
        for (task, commands) in &project.tasks {
            if !requested_tasks.is_empty() && !requested_tasks.contains(task) {
                continue;
            }
            for command in commands {
                let workspace_id = format!("{}:{}", project.name, command.workspace);
                if !workspace_set.is_empty() && !workspace_set.contains(&workspace_id) {
                    continue;
                }
                tasks.insert(format!("{}:{}:{}", project.name, command.workspace, task));
            }
        }
    }
    tasks.into_iter().collect()
}
