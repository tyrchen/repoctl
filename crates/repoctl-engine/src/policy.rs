// Policy checks run synchronously during CLI validation, never inside async request handlers.
#![allow(clippy::disallowed_methods)]

//! Boundary policy rules.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    sync::OnceLock,
};

use globset::{Glob, GlobSet, GlobSetBuilder};
use repoctl_core::{
    DependencyTarget, Diagnostic, EdgeKind, PolicyContext, PolicyMode, PolicyRule, ProjectKind,
    ProjectManifest, RepoRelativePath, RepoSnapshot, RepoctlError, Visibility, WorkspaceLanguage,
};
use serde_json::Value;
use toml_edit::{DocumentMut, Item};

/// Evaluates the default v0.2 policy rule set.
pub struct PolicyEngine {
    rules: Vec<Box<dyn PolicyRule>>,
}

impl std::fmt::Debug for PolicyEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PolicyEngine")
            .field("rules", &self.rules.len())
            .finish()
    }
}

impl Default for PolicyEngine {
    fn default() -> Self {
        Self {
            rules: vec![
                Box::new(CrossAppDependencyRule),
                Box::new(ProjectKindDependencyRule),
                Box::new(FrameworkFacadeOnlyRule),
                Box::new(FoundationPublicClientOnlyRule),
                Box::new(DependencyCycleRule),
                Box::new(DependencyDriftRule),
                Box::new(PackagePrivacyRule),
                Box::new(GeneratedCodeReadonlyRule),
                Box::new(EditableScopeRule),
                Box::new(HighRiskIacRule),
                Box::new(TaskPrerequisiteRule),
            ],
        }
    }
}

impl Clone for PolicyEngine {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PolicyEngine {
    /// Evaluates all rules against a snapshot.
    pub fn evaluate(
        &self,
        snapshot: &RepoSnapshot,
        changed_files: &[RepoRelativePath],
    ) -> Result<Vec<Diagnostic>, RepoctlError> {
        let context = PolicyContext {
            snapshot,
            changed_files,
        };
        let mut diagnostics = Vec::new();
        for rule in &self.rules {
            diagnostics.extend(rule.evaluate(&context)?);
        }
        diagnostics.sort_by(|left, right| {
            (
                &left.code,
                &left.message,
                &left.project,
                &left.source.as_ref().map(|s| &s.path),
            )
                .cmp(&(
                    &right.code,
                    &right.message,
                    &right.project,
                    &right.source.as_ref().map(|s| &s.path),
                ))
        });
        Ok(diagnostics)
    }
}

/// Denies app-to-app dependencies.
#[derive(Clone, Debug, Default)]
pub struct CrossAppDependencyRule;

impl PolicyRule for CrossAppDependencyRule {
    fn name(&self) -> &'static str {
        "no-cross-app-dependency"
    }

    fn evaluate(&self, context: &PolicyContext<'_>) -> Result<Vec<Diagnostic>, RepoctlError> {
        let mode = &context.snapshot.repo_manifest.policies.cross_app_dependency;
        if *mode == PolicyMode::Allow {
            return Ok(Vec::new());
        }
        let projects = projects_by_node(context.snapshot);
        let mut diagnostics = Vec::new();
        for edge in &context.snapshot.graph.edges {
            if edge.kind != EdgeKind::DependsOnProject {
                continue;
            }
            let Some(source) = projects.get(&edge.from) else {
                continue;
            };
            let Some(target) = projects.get(&edge.to) else {
                continue;
            };
            if source.kind == ProjectKind::App && target.kind == ProjectKind::App {
                diagnostics.push(policy_diagnostic(
                    mode,
                    "policy.cross_app_dependency",
                    format!(
                        "app `{}` must not depend on app `{}`",
                        source.name, target.name
                    ),
                    source,
                    edge.evidence.clone(),
                ));
            }
        }
        Ok(diagnostics)
    }
}

/// Denies framework and foundation dependencies on app projects.
#[derive(Clone, Debug, Default)]
pub struct ProjectKindDependencyRule;

impl PolicyRule for ProjectKindDependencyRule {
    fn name(&self) -> &'static str {
        "project-kind-dependency"
    }

    fn evaluate(&self, context: &PolicyContext<'_>) -> Result<Vec<Diagnostic>, RepoctlError> {
        let projects = projects_by_node(context.snapshot);
        let mut diagnostics = Vec::new();
        for edge in &context.snapshot.graph.edges {
            if edge.kind != EdgeKind::DependsOnProject {
                continue;
            }
            let Some(source) = projects.get(&edge.from) else {
                continue;
            };
            let Some(target) = projects.get(&edge.to) else {
                continue;
            };
            if target.kind == ProjectKind::App
                && !matches!(source.kind, ProjectKind::App | ProjectKind::Tool)
            {
                diagnostics.push(policy_error(
                    "policy.project_kind_dependency",
                    format!(
                        "{:?} `{}` must not depend on app `{}`",
                        source.kind, source.name, target.name
                    ),
                    source,
                    edge.evidence.clone(),
                ));
            }
            if target.kind == ProjectKind::Tool && source.kind == ProjectKind::App {
                diagnostics.push(policy_error(
                    "policy.project_kind_dependency",
                    format!(
                        "app `{}` must not depend on tool internals `{}`",
                        source.name, target.name
                    ),
                    source,
                    edge.evidence.clone(),
                ));
            }
        }
        Ok(diagnostics)
    }
}

/// Denies app dependencies on framework internal areas.
#[derive(Clone, Debug, Default)]
pub struct FrameworkFacadeOnlyRule;

impl PolicyRule for FrameworkFacadeOnlyRule {
    fn name(&self) -> &'static str {
        "app-must-use-framework-facade"
    }

    fn evaluate(&self, context: &PolicyContext<'_>) -> Result<Vec<Diagnostic>, RepoctlError> {
        let mode = &context
            .snapshot
            .repo_manifest
            .policies
            .framework_internal_dependency;
        if *mode == PolicyMode::Allow {
            return Ok(Vec::new());
        }
        let projects = projects_by_node(context.snapshot);
        let mut diagnostics = Vec::new();
        for edge in &context.snapshot.graph.edges {
            if edge.kind != EdgeKind::UsesFrameworkInternal {
                continue;
            }
            let Some(source) = projects.get(&edge.from) else {
                continue;
            };
            if source.kind != ProjectKind::App {
                continue;
            }
            diagnostics.push(policy_diagnostic(
                mode,
                "policy.framework_internal_dependency",
                format!(
                    "app `{}` must depend on framework facades only",
                    source.name
                ),
                source,
                edge.evidence.clone(),
            ));
        }
        Ok(diagnostics)
    }
}

/// Denies app dependencies on foundation internals.
#[derive(Clone, Debug, Default)]
pub struct FoundationPublicClientOnlyRule;

impl PolicyRule for FoundationPublicClientOnlyRule {
    fn name(&self) -> &'static str {
        "app-must-use-foundation-client"
    }

    fn evaluate(&self, context: &PolicyContext<'_>) -> Result<Vec<Diagnostic>, RepoctlError> {
        let projects = projects_by_node(context.snapshot);
        let mut diagnostics = Vec::new();
        for edge in &context.snapshot.graph.edges {
            if edge.kind != EdgeKind::UsesFoundationInternal {
                continue;
            }
            let Some(source) = projects.get(&edge.from) else {
                continue;
            };
            if source.kind != ProjectKind::App {
                continue;
            }
            diagnostics.push(
                policy_error(
                    "policy.foundation_internal_dependency",
                    format!(
                        "app `{}` must use foundation public clients instead of internals",
                        source.name
                    ),
                    source,
                    edge.evidence.clone(),
                )
                .with_help("depend on foundations.<service>.client"),
            );
        }
        Ok(diagnostics)
    }
}

/// Denies project-level dependency cycles in the repository graph.
#[derive(Clone, Debug, Default)]
pub struct DependencyCycleRule;

impl PolicyRule for DependencyCycleRule {
    fn name(&self) -> &'static str {
        "no-dependency-cycle"
    }

    fn evaluate(&self, context: &PolicyContext<'_>) -> Result<Vec<Diagnostic>, RepoctlError> {
        let projects = projects_by_node(context.snapshot);
        let mut adjacency: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for node_id in projects.keys() {
            adjacency.entry(node_id.as_str()).or_default();
        }
        for edge in &context.snapshot.graph.edges {
            if !is_project_dependency_edge(&edge.kind) {
                continue;
            }
            if projects.contains_key(&edge.from) && projects.contains_key(&edge.to) {
                adjacency
                    .entry(edge.from.as_str())
                    .or_default()
                    .insert(edge.to.as_str());
            }
        }

        let mut diagnostics = Vec::new();
        for component in strongly_connected_components(&adjacency) {
            let is_cycle = component.len() > 1
                || component.first().is_some_and(|node| {
                    adjacency
                        .get(node)
                        .is_some_and(|neighbors| neighbors.contains(node))
                });
            if !is_cycle {
                continue;
            }
            let Some(anchor_id) = component.first() else {
                continue;
            };
            let Some(anchor) = projects.get(*anchor_id) else {
                continue;
            };
            let chain = component
                .iter()
                .filter_map(|id| projects.get(*id).map(|project| project.name.as_str()))
                .chain(std::iter::once(anchor.name.as_str()))
                .collect::<Vec<_>>()
                .join(" -> ");
            diagnostics.push(
                Diagnostic::error(
                    "policy.dependency_cycle",
                    format!("project dependency cycle detected: {chain}"),
                )
                .with_path(anchor.source.as_str())
                .with_project(anchor.name.as_str())
                .with_help(
                    "break the circular dependency by extracting shared types into a lower-layer \
                     framework or contract",
                ),
            );
        }
        Ok(diagnostics)
    }
}

fn is_project_dependency_edge(kind: &EdgeKind) -> bool {
    matches!(
        kind,
        EdgeKind::DependsOnProject
            | EdgeKind::UsesFrameworkFacade
            | EdgeKind::UsesFrameworkInternal
            | EdgeKind::UsesFoundationClient
            | EdgeKind::UsesFoundationInternal
            | EdgeKind::UsesCoreInfraModule
            | EdgeKind::UsesCoreInfraInternalModule
    )
}

fn strongly_connected_components<'a>(
    adjacency: &BTreeMap<&'a str, BTreeSet<&'a str>>,
) -> Vec<Vec<&'a str>> {
    struct Tarjan<'a> {
        index: usize,
        indices: BTreeMap<&'a str, usize>,
        lowlink: BTreeMap<&'a str, usize>,
        stack: Vec<&'a str>,
        on_stack: BTreeSet<&'a str>,
        components: Vec<Vec<&'a str>>,
    }

    impl<'a> Tarjan<'a> {
        fn visit(&mut self, node: &'a str, adjacency: &BTreeMap<&'a str, BTreeSet<&'a str>>) {
            let current = self.index;
            self.index += 1;
            self.indices.insert(node, current);
            self.lowlink.insert(node, current);
            self.stack.push(node);
            self.on_stack.insert(node);

            if let Some(neighbors) = adjacency.get(node) {
                for &next in neighbors {
                    if !self.indices.contains_key(next) {
                        self.visit(next, adjacency);
                        let next_low = self.lowlink.get(next).copied().unwrap_or(usize::MAX);
                        if let Some(node_low) = self.lowlink.get_mut(node) {
                            *node_low = (*node_low).min(next_low);
                        }
                    } else if self.on_stack.contains(next) {
                        let next_idx = self.indices.get(next).copied().unwrap_or(usize::MAX);
                        if let Some(node_low) = self.lowlink.get_mut(node) {
                            *node_low = (*node_low).min(next_idx);
                        }
                    }
                }
            }

            if self.lowlink.get(node) == self.indices.get(node) {
                let mut component = Vec::new();
                while let Some(member) = self.stack.pop() {
                    self.on_stack.remove(member);
                    component.push(member);
                    if member == node {
                        break;
                    }
                }
                component.sort_unstable();
                self.components.push(component);
            }
        }
    }

    let mut state = Tarjan {
        index: 0,
        indices: BTreeMap::new(),
        lowlink: BTreeMap::new(),
        stack: Vec::new(),
        on_stack: BTreeSet::new(),
        components: Vec::new(),
    };
    for &node in adjacency.keys() {
        if !state.indices.contains_key(node) {
            state.visit(node, adjacency);
        }
    }
    state.components.sort();
    state.components
}

/// Reports workspace-discovered cross-project dependencies missing from `project.yaml`.
#[derive(Clone, Debug, Default)]
pub struct DependencyDriftRule;

impl PolicyRule for DependencyDriftRule {
    fn name(&self) -> &'static str {
        "no-undeclared-dependency-drift"
    }

    fn evaluate(&self, context: &PolicyContext<'_>) -> Result<Vec<Diagnostic>, RepoctlError> {
        let mode = &context.snapshot.repo_manifest.policies.dependency_drift;
        if *mode == PolicyMode::Allow {
            return Ok(Vec::new());
        }
        let projects = projects_by_node(context.snapshot);
        let mut declared: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for project in &context.snapshot.projects {
            let entry = declared.entry(project.name.as_str()).or_default();
            for dependency in &project.depends_on {
                if let DependencyTarget::Project(target) = &dependency.target {
                    entry.insert(target.as_str());
                }
            }
        }
        let mut seen = BTreeSet::new();
        let mut diagnostics = Vec::new();
        for edge in &context.snapshot.graph.edges {
            if !is_project_dependency_edge(&edge.kind) {
                continue;
            }
            let (Some(source), Some(target)) = (projects.get(&edge.from), projects.get(&edge.to))
            else {
                continue;
            };
            let is_declared = declared
                .get(source.name.as_str())
                .is_some_and(|targets| targets.contains(target.name.as_str()));
            if is_declared {
                continue;
            }
            if !seen.insert((source.name.as_str(), target.name.as_str())) {
                continue;
            }
            diagnostics.push(
                policy_diagnostic(
                    mode,
                    "policy.undeclared_dependency",
                    format!(
                        "project `{}` imports `{}` in workspace manifests without declaring it in \
                         `depends_on`",
                        source.name, target.name
                    ),
                    source,
                    edge.evidence.clone(),
                )
                .with_help(format!(
                    "add `{}` to `depends_on` in `{}` or remove the workspace dependency",
                    target.name, source.source
                )),
            );
        }
        Ok(diagnostics)
    }
}

/// Ensures non-public projects keep package publishing disabled (`publish = false` /
/// `"private": true`).
#[derive(Clone, Debug, Default)]
pub struct PackagePrivacyRule;

impl PolicyRule for PackagePrivacyRule {
    fn name(&self) -> &'static str {
        "non-public-package-privacy"
    }

    fn evaluate(&self, context: &PolicyContext<'_>) -> Result<Vec<Diagnostic>, RepoctlError> {
        let mode = &context.snapshot.repo_manifest.policies.package_privacy;
        if *mode == PolicyMode::Allow {
            return Ok(Vec::new());
        }
        let mut diagnostics = Vec::new();
        for project in &context.snapshot.projects {
            if project.visibility == Visibility::Public {
                continue;
            }
            for workspace in &project.workspaces {
                let Ok(rel) = project.path.join_project(&workspace.manifest) else {
                    continue;
                };
                let abs = context.snapshot.root.join(&rel);
                if !abs.is_file() {
                    continue;
                }
                let Ok(text) = fs::read_to_string(abs.as_std_path()) else {
                    continue;
                };
                match workspace.language {
                    WorkspaceLanguage::Rust => {
                        if let Ok(doc) = text.parse::<DocumentMut>()
                            && let Some(package) = doc.get("package").and_then(Item::as_table_like)
                        {
                            let is_private = match package.get("publish") {
                                Some(item) if item.as_bool() == Some(false) => true,
                                Some(item) => item.as_array().is_some_and(|arr| arr.is_empty()),
                                None => false,
                            };
                            if !is_private {
                                diagnostics.push(
                                    mode_diagnostic(
                                        mode,
                                        "policy.package_privacy",
                                        format!(
                                            "non-public Rust package `{rel}` in `{}` is missing \
                                             `publish = false`",
                                            project.name
                                        ),
                                    )
                                    .with_path(rel.as_str())
                                    .with_project(project.name.as_str())
                                    .with_workspace(workspace.name.as_str())
                                    .with_help(
                                        "add `publish = false` under `[package]` or set project \
                                         `visibility: public`",
                                    ),
                                );
                            }
                        }
                    }
                    WorkspaceLanguage::TypeScript => {
                        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&text)
                            && map.get("private").and_then(Value::as_bool) != Some(true)
                        {
                            diagnostics.push(
                                mode_diagnostic(
                                    mode,
                                    "policy.package_privacy",
                                    format!(
                                        "non-public Node package `{rel}` in `{}` is missing \
                                         `\"private\": true`",
                                        project.name
                                    ),
                                )
                                .with_path(rel.as_str())
                                .with_project(project.name.as_str())
                                .with_workspace(workspace.name.as_str())
                                .with_help(
                                    "add `\"private\": true` to `package.json` or set project \
                                     `visibility: public`",
                                ),
                            );
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(diagnostics)
    }
}

/// Checks changed files against declared project `ai.editable` boundaries when enabled.
#[derive(Clone, Debug, Default)]
pub struct EditableScopeRule;

impl PolicyRule for EditableScopeRule {
    fn name(&self) -> &'static str {
        "project-editable-scope"
    }

    fn evaluate(&self, context: &PolicyContext<'_>) -> Result<Vec<Diagnostic>, RepoctlError> {
        let mode = &context.snapshot.repo_manifest.policies.editable_scope;
        if *mode == PolicyMode::Allow || context.changed_files.is_empty() {
            return Ok(Vec::new());
        }
        let matchers = context
            .snapshot
            .projects
            .iter()
            .map(|project| (project, compile_project_editable_globs(project)))
            .collect::<Vec<_>>();
        let mut diagnostics = Vec::new();
        for changed_file in context.changed_files {
            let Some((project, editable_set)) = matchers
                .iter()
                .filter(|(project, _)| project.contains_path(changed_file))
                .max_by_key(|(project, _)| project.path.as_str().len())
            else {
                continue;
            };
            let Some(editable_set) = editable_set else {
                continue;
            };
            if !editable_set.is_match(changed_file.as_str()) {
                diagnostics.push(
                    mode_diagnostic(
                        mode,
                        "policy.outside_editable_scope",
                        format!(
                            "changed file `{changed_file}` is outside `ai.editable` for project \
                             `{}`",
                            project.name
                        ),
                    )
                    .with_path(changed_file.as_str())
                    .with_project(project.name.as_str())
                    .with_help(format!(
                        "restrict edits to paths listed under `ai.editable` in `{}`",
                        project.source
                    )),
                );
            }
        }
        Ok(diagnostics)
    }
}

/// Denies direct edits to generated code paths.
#[derive(Clone, Debug, Default)]
pub struct GeneratedCodeReadonlyRule;

impl PolicyRule for GeneratedCodeReadonlyRule {
    fn name(&self) -> &'static str {
        "generated-code-readonly"
    }

    fn evaluate(&self, context: &PolicyContext<'_>) -> Result<Vec<Diagnostic>, RepoctlError> {
        let mode = &context
            .snapshot
            .repo_manifest
            .policies
            .generated_code_direct_edit;
        if *mode == PolicyMode::Allow || context.changed_files.is_empty() {
            return Ok(Vec::new());
        }
        let generated = compile_generated_globs(context.snapshot)?;
        let mut diagnostics = Vec::new();
        for changed_file in context.changed_files {
            if generated.is_match(changed_file.as_str()) {
                diagnostics.push(
                    mode_diagnostic(
                        mode,
                        "policy.generated_code_readonly",
                        format!("generated file `{changed_file}` must not be edited directly"),
                    )
                    .with_path(changed_file.as_str()),
                );
            }
        }
        Ok(diagnostics)
    }
}

/// Reports high-risk infrastructure changes.
#[derive(Clone, Debug, Default)]
pub struct HighRiskIacRule;

impl PolicyRule for HighRiskIacRule {
    fn name(&self) -> &'static str {
        "high-risk-iac"
    }

    fn evaluate(&self, context: &PolicyContext<'_>) -> Result<Vec<Diagnostic>, RepoctlError> {
        if context.changed_files.is_empty() {
            return Ok(Vec::new());
        }
        let high_risk = high_risk_iac_globs()?;
        let mut diagnostics = Vec::new();
        for changed_file in context.changed_files {
            if !high_risk.is_match(changed_file.as_str()) {
                continue;
            }
            let reviewers = required_reviewers(context.snapshot, changed_file);
            diagnostics.push(
                Diagnostic::warning(
                    "policy.high_risk_iac",
                    format!("high-risk infrastructure change `{changed_file}` requires review"),
                )
                .with_path(changed_file.as_str())
                .with_help(format!("required reviewers: {}", reviewers.join(", "))),
            );
        }
        Ok(diagnostics)
    }
}

/// Denies task prerequisites that reference a missing project, task or workspace command.
///
/// Reports every dangling prerequisite with the codes task planning uses, through the
/// shared [`RepoSnapshot::resolve_task_dependency`] check.
#[derive(Clone, Debug, Default)]
pub struct TaskPrerequisiteRule;

impl PolicyRule for TaskPrerequisiteRule {
    fn name(&self) -> &'static str {
        "task-prerequisites-resolve"
    }

    fn evaluate(&self, context: &PolicyContext<'_>) -> Result<Vec<Diagnostic>, RepoctlError> {
        let mut diagnostics = Vec::new();
        for project in &context.snapshot.projects {
            for (task, commands) in &project.tasks {
                let dependencies = commands
                    .iter()
                    .flat_map(|command| {
                        command
                            .depends_on
                            .iter()
                            .map(move |dependency| (&command.workspace, dependency))
                    })
                    .collect::<BTreeSet<_>>();
                for (workspace, dependency) in dependencies {
                    let Err(diagnostic) = context.snapshot.resolve_task_dependency(dependency)
                    else {
                        continue;
                    };
                    diagnostics.push(
                        diagnostic
                            .with_path(project.source.as_str())
                            .with_project(project.name.as_str())
                            .with_workspace(workspace.as_str())
                            .with_help(format!(
                                "task `{task}` declares prerequisite `{}:{}:{}`; point it at an \
                                 existing project task or remove it",
                                dependency.project, dependency.workspace, dependency.task
                            )),
                    );
                }
            }
        }
        Ok(diagnostics)
    }
}

fn projects_by_node(snapshot: &RepoSnapshot) -> BTreeMap<String, &ProjectManifest> {
    snapshot
        .projects
        .iter()
        .map(|project| (project.node_id(), project))
        .collect()
}

fn mode_diagnostic(mode: &PolicyMode, code: &'static str, message: String) -> Diagnostic {
    match mode {
        PolicyMode::Warn => Diagnostic::warning(code, message),
        PolicyMode::Deny | PolicyMode::Allow => Diagnostic::error(code, message),
    }
}

fn policy_diagnostic(
    mode: &PolicyMode,
    code: &'static str,
    message: String,
    project: &ProjectManifest,
    evidence: Option<String>,
) -> Diagnostic {
    let mut diagnostic = mode_diagnostic(mode, code, message)
        .with_path(project.source.as_str())
        .with_project(project.name.as_str());
    if let Some(evidence) = evidence {
        diagnostic = diagnostic.with_help(format!("offending dependency: {evidence}"));
    }
    diagnostic
}

fn policy_error(
    code: &'static str,
    message: String,
    project: &ProjectManifest,
    evidence: Option<String>,
) -> Diagnostic {
    policy_diagnostic(&PolicyMode::Deny, code, message, project, evidence)
}

/// Returns whether a repo-relative path matches high-risk infrastructure (`core-infra` or prod
/// stacks).
pub fn is_high_risk_iac_path(path: &RepoRelativePath) -> Result<bool, RepoctlError> {
    Ok(high_risk_iac_globs()?.is_match(path.as_str()))
}

/// Compiles the global generated-code patterns combined with every project's `ai.do_not_edit`
/// globs.
pub fn compile_generated_globs(snapshot: &RepoSnapshot) -> Result<GlobSet, RepoctlError> {
    let mut builder = GlobSetBuilder::new();
    let global = Glob::new("**/generated/**").map_err(|error| {
        RepoctlError::Internal(format!("invalid built-in glob `**/generated/**`: {error}"))
    })?;
    builder.add(global);
    for project in &snapshot.projects {
        for pattern in &project.ai.do_not_edit {
            let full_pattern = if project.path.as_str() == "." {
                pattern.as_str().to_string()
            } else {
                format!("{}/{}", project.path, pattern.as_str())
            };
            if let Ok(glob) = Glob::new(&full_pattern) {
                builder.add(glob);
            }
        }
    }
    builder
        .build()
        .map_err(|error| RepoctlError::Internal(format!("failed to build glob set: {error}")))
}

/// Compiles a project's `ai.editable` globs into a repo-relative [`GlobSet`], or `None` if the
/// project declares no `ai.editable` globs.
pub fn compile_project_editable_globs(project: &ProjectManifest) -> Option<GlobSet> {
    if project.ai.editable.is_empty() {
        return None;
    }
    let mut builder = GlobSetBuilder::new();
    for pattern in &project.ai.editable {
        let full_pattern = if project.path.as_str() == "." {
            pattern.as_str().to_string()
        } else {
            format!("{}/{}", project.path, pattern.as_str())
        };
        if let Ok(glob) = Glob::new(&full_pattern) {
            builder.add(glob);
        }
    }
    builder.build().ok()
}

fn compile_globs<const N: usize>(patterns: [&str; N]) -> Result<GlobSet, RepoctlError> {
    let mut builder = GlobSetBuilder::new();
    for pattern in patterns {
        let glob = Glob::new(pattern).map_err(|error| {
            RepoctlError::Internal(format!("invalid built-in glob `{pattern}`: {error}"))
        })?;
        builder.add(glob);
    }
    builder
        .build()
        .map_err(|error| RepoctlError::Internal(format!("failed to build glob set: {error}")))
}

fn high_risk_iac_globs() -> Result<&'static GlobSet, RepoctlError> {
    static GLOBS: OnceLock<Result<GlobSet, String>> = OnceLock::new();
    let compiled = GLOBS.get_or_init(|| {
        compile_globs([
            "core-infra/**",
            "core-infra/**/prod/**",
            "core-infra/**/Pulumi.prod.yaml",
            "apps/*/iac/stacks/prod/**",
            "apps/*/iac/stacks/prod*",
            "foundations/*/iac/stacks/prod/**",
            "foundations/*/iac/stacks/prod*",
        ])
        .map_err(|error| error.to_string())
    });
    compiled
        .as_ref()
        .map_err(|message| RepoctlError::Internal(message.clone()))
}

fn required_reviewers(snapshot: &RepoSnapshot, changed_file: &RepoRelativePath) -> Vec<String> {
    let mut reviewers = snapshot
        .repo_manifest
        .policies
        .prod_change_required_owners
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    for project in &snapshot.projects {
        if project.contains_path(changed_file) {
            reviewers.extend(project.owners.iter().map(ToString::to_string));
        }
    }
    reviewers.sort();
    reviewers.dedup();
    if reviewers.is_empty() {
        reviewers.push("@platform".to_string());
    }
    reviewers
}
