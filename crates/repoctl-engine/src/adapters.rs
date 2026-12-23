//! Concrete local adapters.
// Local discovery ports are synchronous by design in the phase 0-3 facade.
// These calls are not used from async request handlers, so blocking std fs is explicit here.
#![allow(clippy::disallowed_methods)]

use std::{
    fs,
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use camino::{Utf8Path, Utf8PathBuf};
use cargo_metadata::MetadataCommand;
use ignore::{DirEntry, WalkBuilder, WalkState};
use repoctl_core::{
    DependencySurface, DiscoveredEdge, EdgeKind, ProjectKind, RepoFileSystem, RepoLocator,
    RepoRelativePath, RepoRoot, RepoctlError, WalkRequest, WorkspaceInspectionInput,
    WorkspaceInspector, WorkspaceLanguage, utf8_path_buf,
};

/// Local repo locator using `repo.yaml` first and `.git` as a fallback root marker.
#[derive(Clone, Debug, Default)]
pub struct DefaultRepoLocator;

impl RepoLocator for DefaultRepoLocator {
    fn locate(&self, start: Option<&Path>) -> Result<RepoRoot, RepoctlError> {
        let start_path = match start {
            Some(path) => path.to_path_buf(),
            None => std::env::current_dir().map_err(|source| RepoctlError::io(".", source))?,
        };
        let canonical = fs::canonicalize(&start_path)
            .map_err(|source| RepoctlError::io(pathbuf_to_utf8_lossy(&start_path), source))?;
        let mut current = if canonical.is_file() {
            canonical.parent().map(Path::to_path_buf).ok_or_else(|| {
                RepoctlError::Internal("file path has no parent directory".to_string())
            })?
        } else {
            canonical
        };
        let mut git_root = None;
        loop {
            if current.join("repo.yaml").is_file() {
                return RepoRoot::new(utf8_path_buf(current).map_err(RepoctlError::diagnostic)?)
                    .map_err(RepoctlError::diagnostic);
            }
            if current.join(".git").exists() && git_root.is_none() {
                git_root = Some(current.clone());
            }
            let Some(parent) = current.parent() else {
                break;
            };
            current = parent.to_path_buf();
        }
        if let Some(root) = git_root {
            return RepoRoot::new(utf8_path_buf(root).map_err(RepoctlError::diagnostic)?)
                .map_err(RepoctlError::diagnostic);
        }
        Err(RepoctlError::diagnostic(
            repoctl_core::Diagnostic::error(
                "repo.root.not_found",
                "could not find repo.yaml or a Git root",
            )
            .with_help("pass --repo with the repository root"),
        ))
    }
}

/// Local filesystem adapter with `.gitignore` support.
#[derive(Clone, Debug, Default)]
pub struct LocalRepoFileSystem;

impl RepoFileSystem for LocalRepoFileSystem {
    fn read_file(&self, root: &RepoRoot, path: &RepoRelativePath) -> Result<Vec<u8>, RepoctlError> {
        let absolute = root.join(path);
        fs::read(absolute.as_std_path()).map_err(|source| RepoctlError::io(absolute, source))
    }

    fn walk(
        &self,
        root: &RepoRoot,
        request: &WalkRequest,
    ) -> Result<Vec<RepoRelativePath>, RepoctlError> {
        let mut files = Vec::new();
        for prefix in &request.roots {
            let start = root.join(prefix);
            if !start.exists() {
                continue;
            }
            let mut builder = WalkBuilder::new(start.as_std_path());
            builder
                .hidden(false)
                .parents(true)
                .git_ignore(true)
                .git_exclude(true)
                .git_global(true)
                .filter_entry(|entry| !is_excluded_entry(entry));
            for entry in builder.build() {
                let entry = entry.map_err(|error| {
                    RepoctlError::Environment(format!("failed to walk repository: {error}"))
                })?;
                if !entry
                    .file_type()
                    .is_some_and(|file_type| file_type.is_file())
                {
                    continue;
                }
                let relative = strip_repo_prefix(&root.absolute, entry.path())?;
                if is_excluded_path(&relative) {
                    continue;
                }
                files.push(relative);
                if files.len() > request.max_files {
                    return Err(RepoctlError::diagnostic(repoctl_core::Diagnostic::error(
                        "repo.walk.too_many_files",
                        format!("repository walk exceeded {} files", request.max_files),
                    )));
                }
            }
        }
        files.sort();
        files.dedup();
        Ok(files)
    }

    fn walk_named(
        &self,
        root: &RepoRoot,
        file_name: &str,
        request: &WalkRequest,
    ) -> Result<Vec<RepoRelativePath>, RepoctlError> {
        let files = Mutex::new(Vec::new());
        let first_error = Mutex::new(None::<RepoctlError>);
        let count = AtomicUsize::new(0);
        let limit_exceeded = AtomicBool::new(false);
        let max_files = request.max_files;

        for prefix in &request.roots {
            let start = root.join(prefix);
            if !start.exists() {
                continue;
            }
            let mut builder = WalkBuilder::new(start.as_std_path());
            builder
                .hidden(false)
                .parents(true)
                .git_ignore(true)
                .git_exclude(true)
                .git_global(true)
                .filter_entry(|entry| !is_heavy_discovery_entry(entry));
            builder.build_parallel().run(|| {
                let files = &files;
                let first_error = &first_error;
                let count = &count;
                let limit_exceeded = &limit_exceeded;
                Box::new(move |entry| {
                    if limit_exceeded.load(Ordering::Relaxed) {
                        return WalkState::Quit;
                    }
                    let entry = match entry {
                        Ok(entry) => entry,
                        Err(error) => {
                            if let Ok(mut guard) = first_error.lock()
                                && guard.is_none()
                            {
                                *guard = Some(RepoctlError::Environment(format!(
                                    "failed to walk repository: {error}"
                                )));
                            }
                            return WalkState::Quit;
                        }
                    };
                    if !entry
                        .file_type()
                        .is_some_and(|file_type| file_type.is_file())
                    {
                        return WalkState::Continue;
                    }
                    if entry.file_name().to_str() != Some(file_name) {
                        return WalkState::Continue;
                    }
                    let relative = match strip_repo_prefix(&root.absolute, entry.path()) {
                        Ok(relative) => relative,
                        Err(error) => {
                            if let Ok(mut guard) = first_error.lock()
                                && guard.is_none()
                            {
                                *guard = Some(error);
                            }
                            return WalkState::Quit;
                        }
                    };
                    if is_excluded_path(&relative) {
                        return WalkState::Continue;
                    }
                    if count.fetch_add(1, Ordering::Relaxed) >= max_files {
                        limit_exceeded.store(true, Ordering::Relaxed);
                        return WalkState::Quit;
                    }
                    if let Ok(mut guard) = files.lock() {
                        guard.push(relative);
                    }
                    WalkState::Continue
                })
            });
            if let Ok(mut guard) = first_error.lock()
                && let Some(error) = guard.take()
            {
                return Err(error);
            }
            if limit_exceeded.load(Ordering::Relaxed) {
                return Err(RepoctlError::diagnostic(repoctl_core::Diagnostic::error(
                    "repo.walk.too_many_files",
                    format!("repository walk exceeded {max_files} files"),
                )));
            }
        }
        let mut files = files
            .into_inner()
            .map_err(|_| RepoctlError::Internal("walk results lock poisoned".to_string()))?;
        files.sort();
        files.dedup();
        Ok(files)
    }
}

/// Rust workspace inspector backed by `cargo_metadata`.
#[derive(Clone, Debug, Default)]
pub struct RustWorkspaceInspector;

impl WorkspaceInspector for RustWorkspaceInspector {
    fn language(&self) -> WorkspaceLanguage {
        WorkspaceLanguage::Rust
    }

    fn inspect(
        &self,
        input: &WorkspaceInspectionInput<'_>,
    ) -> Result<Vec<DiscoveredEdge>, RepoctlError> {
        if input.workspace.language != WorkspaceLanguage::Rust {
            return Ok(Vec::new());
        }
        let manifest_relative = input
            .project
            .path
            .join_project(&input.workspace.manifest)
            .map_err(RepoctlError::diagnostic)?;
        let manifest_path = input.root.join(&manifest_relative);
        if !manifest_path.is_file() {
            return Ok(Vec::new());
        }
        let metadata = MetadataCommand::new()
            .manifest_path(manifest_path.as_std_path())
            .exec()
            .map_err(|error| {
                RepoctlError::Environment(format!(
                    "cargo metadata failed for {manifest_relative}: {error}"
                ))
            })?;
        let mut edges = Vec::new();
        for package in &metadata.packages {
            for dependency in &package.dependencies {
                let Some(path) = &dependency.path else {
                    continue;
                };
                let dependency_path = absolutize_dependency_path(&manifest_path, path);
                let relative =
                    strip_repo_prefix(&input.root.absolute, dependency_path.as_std_path())?;
                if let Some(edge) = classify_path_dependency(input, &relative) {
                    edges.push(edge);
                }
            }
        }
        edges.sort_by(|left, right| {
            (
                &left.from_project,
                &left.to_project,
                edge_rank(&left.kind),
                &left.evidence,
            )
                .cmp(&(
                    &right.from_project,
                    &right.to_project,
                    edge_rank(&right.kind),
                    &right.evidence,
                ))
        });
        edges.dedup();
        Ok(edges)
    }
}

pub(super) fn classify_path_dependency(
    input: &WorkspaceInspectionInput<'_>,
    relative: &RepoRelativePath,
) -> Option<DiscoveredEdge> {
    let target = input
        .projects
        .iter()
        .filter(|target| relative.starts_with(&target.path))
        .max_by_key(|target| target.path.as_str().len())?;
    if target.name == input.project.name {
        return None;
    }
    let kind = match target.kind {
        ProjectKind::Framework => {
            if path_matches_areas(relative, target, &target.areas.public_facades) {
                EdgeKind::UsesFrameworkFacade
            } else {
                EdgeKind::UsesFrameworkInternal
            }
        }
        ProjectKind::FoundationService => {
            if path_matches_areas(relative, target, &target.areas.public_clients) {
                EdgeKind::UsesFoundationClient
            } else {
                EdgeKind::UsesFoundationInternal
            }
        }
        ProjectKind::CoreInfra | ProjectKind::CoreInfraComponent => {
            let surface = classify_core_infra_module(relative, target);
            match surface {
                DependencySurface::CoreInfraPublicModule => EdgeKind::UsesCoreInfraModule,
                DependencySurface::CoreInfraInternalModule => EdgeKind::UsesCoreInfraInternalModule,
                _ => EdgeKind::DependsOnProject,
            }
        }
        ProjectKind::App | ProjectKind::ProtoRoot | ProjectKind::Tool => EdgeKind::DependsOnProject,
    };
    Some(DiscoveredEdge {
        from_project: input.project.name.to_string(),
        from_workspace: input.workspace.name.to_string(),
        to_project: target.name.to_string(),
        kind,
        evidence: Some(relative.to_string()),
    })
}

fn path_matches_areas(
    relative: &RepoRelativePath,
    target: &repoctl_core::ProjectManifest,
    areas: &std::collections::BTreeMap<String, Vec<repoctl_core::ProjectRelativePath>>,
) -> bool {
    areas.values().flatten().any(|area| {
        target
            .path
            .join_project(area)
            .is_ok_and(|repo_path| relative.starts_with(&repo_path))
    })
}

fn classify_core_infra_module(
    relative: &RepoRelativePath,
    target: &repoctl_core::ProjectManifest,
) -> DependencySurface {
    if target.areas.public_modules.iter().any(|area| {
        target
            .path
            .join_project(area)
            .is_ok_and(|repo_path| relative.starts_with(&repo_path))
    }) {
        DependencySurface::CoreInfraPublicModule
    } else if target.areas.internal_modules.iter().any(|area| {
        target
            .path
            .join_project(area)
            .is_ok_and(|repo_path| relative.starts_with(&repo_path))
    }) {
        DependencySurface::CoreInfraInternalModule
    } else {
        DependencySurface::Unspecified
    }
}

fn absolutize_dependency_path(manifest_path: &Utf8Path, dependency_path: &Utf8Path) -> Utf8PathBuf {
    if dependency_path.is_absolute() {
        dependency_path.to_path_buf()
    } else {
        manifest_path.parent().map_or_else(
            || dependency_path.to_path_buf(),
            |parent| parent.join(dependency_path),
        )
    }
}

fn strip_repo_prefix(root: &Utf8Path, path: &Path) -> Result<RepoRelativePath, RepoctlError> {
    let relative = path.strip_prefix(root.as_std_path()).map_err(|error| {
        RepoctlError::Environment(format!("walked path escaped repository root: {error}"))
    })?;
    let relative = utf8_path_buf(relative.to_path_buf()).map_err(RepoctlError::diagnostic)?;
    RepoRelativePath::new(relative.as_str().to_string()).map_err(RepoctlError::diagnostic)
}

fn is_excluded_entry(entry: &DirEntry) -> bool {
    entry
        .path()
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| matches!(name, ".git" | "target"))
}

fn is_heavy_discovery_entry(entry: &DirEntry) -> bool {
    if !entry.file_type().is_some_and(|kind| kind.is_dir()) {
        return false;
    }
    entry.file_name().to_str().is_some_and(|name| {
        matches!(
            name,
            ".git"
                | "target"
                | "node_modules"
                | "dist"
                | ".next"
                | ".turbo"
                | ".pnpm-store"
                | ".yarn"
                | ".cache"
                | ".venv"
                | "__pycache__"
                | ".repoctl"
        )
    })
}

fn is_excluded_path(path: &RepoRelativePath) -> bool {
    let value = path.as_str();
    value.starts_with("target/")
        || value == "target"
        || value.starts_with(".git/")
        || value == ".git"
        || value.starts_with(".repoctl/cache/")
}

fn pathbuf_to_utf8_lossy(path: &Path) -> Utf8PathBuf {
    Utf8PathBuf::from(path.to_string_lossy().to_string())
}

fn edge_rank(kind: &EdgeKind) -> u8 {
    match kind {
        EdgeKind::DependsOnProject => 0,
        EdgeKind::ContainsWorkspace => 1,
        EdgeKind::ConsumesProto => 2,
        EdgeKind::OwnsProto => 3,
        EdgeKind::UsesFrameworkFacade => 4,
        EdgeKind::UsesFrameworkInternal => 5,
        EdgeKind::UsesFoundationClient => 6,
        EdgeKind::UsesFoundationInternal => 7,
        EdgeKind::UsesCoreInfraModule => 8,
        EdgeKind::UsesCoreInfraInternalModule => 9,
        EdgeKind::OwnsIac => 10,
        EdgeKind::RunsTask => 11,
    }
}
