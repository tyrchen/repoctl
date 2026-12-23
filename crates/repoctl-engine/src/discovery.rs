//! Repository discovery service.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use rayon::prelude::*;
use repoctl_core::{
    Diagnostic, DiscoverRequest, GraphBuildInput, GraphBuilder, ManifestParser, ManifestSource,
    ProjectManifest, ProjectRelativePath, RepoFileSystem, RepoLocator, RepoRelativePath,
    RepoSnapshot, RepoctlError, WalkRequest, YamlManifestParser, validate_project_convention,
};

use crate::{DefaultGraphBuilder, DefaultRepoLocator, LocalRepoFileSystem};

/// Discovers repo manifests and builds snapshots.
#[derive(Clone)]
pub struct DiscoveryService {
    snapshot: Option<Arc<RepoSnapshot>>,
    locator: Arc<dyn RepoLocator>,
    filesystem: Arc<dyn RepoFileSystem>,
    parser: Arc<dyn ManifestParser>,
    graph_builder: Arc<dyn GraphBuilder>,
}

impl std::fmt::Debug for DiscoveryService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DiscoveryService").finish_non_exhaustive()
    }
}

impl Default for DiscoveryService {
    fn default() -> Self {
        Self {
            snapshot: None,
            locator: Arc::new(DefaultRepoLocator),
            filesystem: Arc::new(LocalRepoFileSystem),
            parser: Arc::new(YamlManifestParser),
            graph_builder: Arc::new(DefaultGraphBuilder::default()),
        }
    }
}

impl DiscoveryService {
    /// Creates a discovery service from explicit adapters.
    pub fn new(
        locator: Arc<dyn RepoLocator>,
        filesystem: Arc<dyn RepoFileSystem>,
        parser: Arc<dyn ManifestParser>,
        graph_builder: Arc<dyn GraphBuilder>,
    ) -> Self {
        Self {
            snapshot: None,
            locator,
            filesystem,
            parser,
            graph_builder,
        }
    }

    /// Pins an immutable snapshot for one composite command.
    ///
    /// Callers must create a new service for a subsequent command invocation.
    ///
    /// ```no_run
    /// use std::sync::Arc;
    /// use repoctl_core::DiscoverRequest;
    /// use repoctl_engine::DiscoveryService;
    /// # fn main() -> Result<(), repoctl_core::RepoctlError> {
    /// let snapshot = DiscoveryService::default().discover(&DiscoverRequest::default())?;
    /// let service = DiscoveryService::from_snapshot(Arc::new(snapshot));
    /// # let _ = service;
    /// # Ok(())
    /// # }
    /// ```
    pub fn from_snapshot(snapshot: Arc<RepoSnapshot>) -> Self {
        Self {
            snapshot: Some(snapshot),
            ..Self::default()
        }
    }

    /// Discovers a repository and returns a shared validated snapshot without cloning when pinned.
    pub fn discover_arc(
        &self,
        request: &DiscoverRequest,
    ) -> Result<Arc<RepoSnapshot>, RepoctlError> {
        if let Some(snapshot) = &self.snapshot {
            return Ok(Arc::clone(snapshot));
        }
        Ok(Arc::new(self.discover(request)?))
    }

    /// Discovers a repository and returns a validated snapshot.
    pub fn discover(&self, request: &DiscoverRequest) -> Result<RepoSnapshot, RepoctlError> {
        if let Some(snapshot) = &self.snapshot {
            return Ok(snapshot.as_ref().clone());
        }
        let root = self.locator.locate(request.repo.as_deref())?;
        let repo_path = RepoRelativePath::new("repo.yaml").map_err(RepoctlError::diagnostic)?;
        let repo_bytes = self.filesystem.read_file(&root, &repo_path)?;
        let repo_manifest = self
            .parser
            .parse_repo(ManifestSource::new("repo.yaml", repo_bytes))?;
        let project_paths = self.discover_project_manifest_paths(&root)?;
        let parsed = project_paths
            .par_iter()
            .map(|path| {
                self.filesystem.read_file(&root, path).and_then(|bytes| {
                    self.parser
                        .parse_project(ManifestSource::new(path.as_str(), bytes))
                })
            })
            .collect::<Vec<_>>();
        let mut diagnostics = Vec::new();
        let mut projects = Vec::with_capacity(parsed.len());
        for outcome in parsed {
            match outcome {
                Ok(project) => projects.push(project),
                Err(error) => diagnostics.extend(error.diagnostics()),
            }
        }
        Self::apply_repo_defaults(&repo_manifest, &mut projects, &mut diagnostics);
        diagnostics.extend(validate_project_names(&projects));
        diagnostics.extend(validate_manifest_locations(&projects));
        diagnostics.extend(validate_project_dependencies(&projects));
        for project in &projects {
            diagnostics.extend(validate_project_convention(project));
        }
        if diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == repoctl_core::Severity::Error)
        {
            return Err(RepoctlError::Diagnostics { diagnostics });
        }
        projects.sort_by(|left, right| left.name.cmp(&right.name));
        let graph = self.graph_builder.build(GraphBuildInput {
            root: root.clone(),
            repo_manifest: repo_manifest.clone(),
            projects: projects.clone(),
        })?;
        Ok(RepoSnapshot::new(root, repo_manifest, projects, graph))
    }

    fn discover_project_manifest_paths(
        &self,
        root: &repoctl_core::RepoRoot,
    ) -> Result<Vec<RepoRelativePath>, RepoctlError> {
        let mut project_paths =
            self.filesystem
                .walk_named(root, "project.yaml", &WalkRequest::default())?;
        project_paths.sort();
        Ok(project_paths)
    }

    fn apply_repo_defaults(
        repo_manifest: &repoctl_core::RepoManifest,
        projects: &mut [ProjectManifest],
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        for project in projects {
            if project.owners.is_empty() {
                if let Some(owner) = &repo_manifest.default_owner {
                    project.owners.push(owner.clone());
                } else {
                    diagnostics.push(
                        Diagnostic::error(
                            "manifest.project.owner_missing",
                            format!("project `{}` must declare at least one owner", project.name),
                        )
                        .with_path(project.source.as_str())
                        .with_project(project.name.as_str()),
                    );
                }
            }
        }
    }
}

fn validate_project_names(projects: &[ProjectManifest]) -> Vec<Diagnostic> {
    let mut seen = BTreeSet::new();
    let mut diagnostics = Vec::new();
    for project in projects {
        if !seen.insert(project.name.clone()) {
            diagnostics.push(
                Diagnostic::error(
                    "manifest.project.duplicate_name",
                    format!("duplicate project name `{}`", project.name),
                )
                .with_path(project.source.as_str())
                .with_project(project.name.as_str()),
            );
        }
    }
    diagnostics
}

fn validate_manifest_locations(projects: &[ProjectManifest]) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    let project_manifest = ProjectRelativePath::new("project.yaml");
    let Ok(project_manifest) = project_manifest else {
        return diagnostics;
    };
    for project in projects {
        let expected = project.path.join_project(&project_manifest);
        match expected {
            Ok(expected) if expected == project.source => {}
            Ok(expected) => diagnostics.push(
                Diagnostic::error(
                    "manifest.project.path_mismatch",
                    format!(
                        "project `{}` declares path `{}` but manifest is at `{}`",
                        project.name, project.path, project.source
                    ),
                )
                .with_path(project.source.as_str())
                .with_project(project.name.as_str())
                .with_help(format!(
                    "move the manifest to `{expected}` or update `path`"
                )),
            ),
            Err(diagnostic) => diagnostics.push(diagnostic.with_path(project.source.as_str())),
        }
    }
    diagnostics
}

fn validate_project_dependencies(projects: &[ProjectManifest]) -> Vec<Diagnostic> {
    let by_name = projects
        .iter()
        .map(|project| (project.name.clone(), project))
        .collect::<BTreeMap<_, _>>();
    let mut diagnostics = Vec::new();
    for project in projects {
        for dependency in &project.depends_on {
            let repoctl_core::DependencyTarget::Project(target) = &dependency.target else {
                continue;
            };
            if !by_name.contains_key(target) {
                diagnostics.push(
                    Diagnostic::error(
                        "manifest.dependency.unknown_project",
                        format!(
                            "project `{}` depends on unknown project `{target}`",
                            project.name
                        ),
                    )
                    .with_path(project.source.as_str())
                    .with_project(project.name.as_str()),
                );
            }
        }
    }
    diagnostics
}
