//! Boundary policy rules.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::OnceLock,
};

use globset::{Glob, GlobSet, GlobSetBuilder};
use repoctl_core::{
    Diagnostic, EdgeKind, PolicyContext, PolicyRule, ProjectKind, ProjectManifest,
    RepoRelativePath, RepoSnapshot, RepoctlError,
};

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
                Box::new(GeneratedCodeReadonlyRule),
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
                diagnostics.push(policy_error(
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
            diagnostics.push(policy_error(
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

/// Denies direct edits to generated code paths.
#[derive(Clone, Debug, Default)]
pub struct GeneratedCodeReadonlyRule;

impl PolicyRule for GeneratedCodeReadonlyRule {
    fn name(&self) -> &'static str {
        "generated-code-readonly"
    }

    fn evaluate(&self, context: &PolicyContext<'_>) -> Result<Vec<Diagnostic>, RepoctlError> {
        if context.changed_files.is_empty() {
            return Ok(Vec::new());
        }
        let generated = compile_generated_globs(context.snapshot)?;
        let mut diagnostics = Vec::new();
        for changed_file in context.changed_files {
            if generated.is_match(changed_file.as_str()) {
                diagnostics.push(
                    Diagnostic::error(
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

fn policy_error(
    code: &'static str,
    message: String,
    project: &ProjectManifest,
    evidence: Option<String>,
) -> Diagnostic {
    let mut diagnostic = Diagnostic::error(code, message)
        .with_path(project.source.as_str())
        .with_project(project.name.as_str());
    if let Some(evidence) = evidence {
        diagnostic = diagnostic.with_help(format!("offending dependency: {evidence}"));
    }
    diagnostic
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

fn compile_generated_globs(snapshot: &RepoSnapshot) -> Result<GlobSet, RepoctlError> {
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
