//! Bounded offline traversal of Cargo members and project-local path packages.

use std::{
    collections::{BTreeSet, HashSet, VecDeque},
    path::{Component, Path, PathBuf},
    sync::Arc,
};

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use ignore::WalkBuilder;
use repoctl_core::{DiscoveredEdge, RepoctlError, WorkspaceInspectionInput};
use toml_edit::{DocumentMut, Item};

use super::{
    CargoManifestCache, append_path_edge, cargo_tables, manifest_error, parse_toml, read_manifest,
};

mod ownership;

pub(super) use ownership::workspace_roots;

const MAX_MEMBERS: usize = 4096;
const MAX_ENTRIES: usize = 100_000;

pub(super) fn inspect(
    input: &WorkspaceInspectionInput<'_>,
    manifest: &Path,
    doc: &Arc<DocumentMut>,
    cache: &mut CargoManifestCache,
) -> Result<Vec<DiscoveredEdge>, RepoctlError> {
    let mut edges = Vec::new();
    walk(
        input,
        manifest,
        doc,
        false,
        cache,
        &mut |_, _| Ok(()),
        &mut |origin, local, name| append_path_edge(input, origin, local, name, &mut edges),
    )?;
    Ok(edges)
}

pub(super) fn requires_protoc(
    input: &WorkspaceInspectionInput<'_>,
    manifest: &Path,
    doc: &Arc<DocumentMut>,
    cache: &mut CargoManifestCache,
) -> Result<bool, RepoctlError> {
    let mut required = false;
    walk(
        input,
        manifest,
        doc,
        true,
        cache,
        &mut |path, document| {
            let text = document.to_string();
            required |= text.contains("prost-build")
                || text.contains("tonic-build")
                || text.contains("protobuf-codegen");
            if let Some(package) = document.get("package") {
                let build = package.get("build");
                if build.and_then(Item::as_bool) != Some(false) {
                    let script = build.and_then(Item::as_str).unwrap_or("build.rs");
                    if script.len() > 4096 || script.contains('\0') {
                        return Err(manifest_error(path, "invalid Cargo build script path"));
                    }
                    let parent = path
                        .parent()
                        .ok_or_else(|| manifest_error(path, "manifest has no parent"))?;
                    if let Some(text) =
                        read_manifest(&parent.join(script), input.root.absolute.as_std_path())?
                    {
                        required |= text.contains("protoc")
                            || text.contains("prost_build")
                            || text.contains("tonic_build");
                    }
                }
            }
            Ok(())
        },
        &mut |_, _, _| Ok(()),
    )?;
    Ok(required)
}

#[derive(Debug)]
struct TraversalScope<'a> {
    root: &'a Path,
    exclusions: Option<(&'a GlobSet, &'a Path)>,
    inventory: Option<&'a BTreeSet<PathBuf>>,
}

fn walk(
    input: &WorkspaceInspectionInput<'_>,
    manifest: &Path,
    doc: &Arc<DocumentMut>,
    follow_external_paths: bool,
    cache: &mut CargoManifestCache,
    on_manifest: &mut impl FnMut(&Path, &DocumentMut) -> Result<(), RepoctlError>,
    on_dependency: &mut impl FnMut(&Path, &str, &str) -> Result<(), RepoctlError>,
) -> Result<(), RepoctlError> {
    let directory = manifest
        .parent()
        .ok_or_else(|| manifest_error(manifest, "manifest has no parent"))?;
    let excluded = patterns(doc, "exclude", manifest)?;
    let project_root = input.root.absolute.join(input.project.path.as_str());
    let scope = TraversalScope {
        root: if follow_external_paths {
            input.root.absolute.as_std_path()
        } else {
            project_root.as_std_path()
        },
        // Exclusions affect membership, not traversal of dependencies actually used.
        exclusions: None,
        inventory: None,
    };
    let mut queue = VecDeque::from([(manifest.to_path_buf(), Arc::clone(doc))]);
    let mut queued = HashSet::from([manifest.to_path_buf()]);
    for member in members(
        directory,
        manifest,
        doc,
        &excluded,
        input.root.absolute.as_std_path(),
        cache,
    )? {
        if queued.insert(member.clone()) {
            let member_doc = required_manifest(&member, input.root.absolute.as_std_path(), cache)?;
            queue.push_back((member, member_doc));
        }
    }
    let mut visited = HashSet::new();
    while let Some((path, document)) = queue.pop_front() {
        if !visited.insert(path.clone()) {
            continue;
        }
        if visited.len() > MAX_MEMBERS {
            return Err(manifest_error(
                manifest,
                "Cargo workspace exceeds 4096 packages",
            ));
        }
        on_manifest(&path, &document)?;
        visit_dependencies(
            &path,
            &document,
            input.root.absolute.as_std_path(),
            cache,
            &mut |origin, local, name, cache| {
                on_dependency(origin, local, name)?;
                enqueue_path_package(
                    origin,
                    local,
                    &scope,
                    input.root.absolute.as_std_path(),
                    cache,
                    &visited,
                    &mut queued,
                    &mut queue,
                )
            },
        )?;
    }
    Ok(())
}

fn visit_dependencies(
    path: &Path,
    document: &DocumentMut,
    repository: &Path,
    cache: &mut CargoManifestCache,
    visitor: &mut impl FnMut(&Path, &str, &str, &mut CargoManifestCache) -> Result<(), RepoctlError>,
) -> Result<(), RepoctlError> {
    cargo_tables(document, &mut |table| {
        for (name, item) in table.iter() {
            if let Some(local) = item.get("path").and_then(Item::as_str) {
                validate_dependency_path(path, local)?;
                visitor(path, local, name, cache)?;
            } else if item.get("workspace").and_then(Item::as_bool) == Some(true)
                && let Some((origin, local)) =
                    cache.inherited_cargo_dependency(path, name, repository)?
            {
                validate_dependency_path(&origin, &local)?;
                visitor(&origin, &local, name, cache)?;
            }
        }
        Ok(())
    })
}

fn validate_dependency_path(manifest: &Path, local: &str) -> Result<(), RepoctlError> {
    if local.len() > 4096 || local.contains('\0') {
        return Err(manifest_error(manifest, "invalid dependency path"));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn enqueue_path_package(
    origin: &Path,
    local: &str,
    scope: &TraversalScope<'_>,
    repository: &Path,
    cache: &mut CargoManifestCache,
    visited: &HashSet<PathBuf>,
    queued: &mut HashSet<PathBuf>,
    queue: &mut VecDeque<(PathBuf, Arc<DocumentMut>)>,
) -> Result<(), RepoctlError> {
    let Some(parent) = origin.parent() else {
        return Ok(());
    };
    let candidate = parent.join(local);
    if !candidate.exists() {
        return Ok(());
    }
    let candidate = candidate
        .canonicalize()
        .map_err(|error| RepoctlError::io(candidate.display().to_string(), error))?;
    if !candidate.starts_with(scope.root) {
        return Ok(());
    }
    let excluded = scope.exclusions.is_some_and(|(patterns, root)| {
        candidate
            .strip_prefix(root)
            .is_ok_and(|relative| patterns.is_match(relative))
    });
    let manifest = candidate.join("Cargo.toml");
    if !excluded
        && !visited.contains(&manifest)
        && !queued.contains(&manifest)
        && manifest.is_file()
    {
        if scope
            .inventory
            .is_some_and(|paths| !paths.contains(&manifest))
        {
            return Err(manifest_error(
                &manifest,
                "Cargo member is absent from the inventoried manifest set",
            ));
        }
        if queue.len().saturating_add(visited.len()) >= MAX_MEMBERS {
            return Err(manifest_error(
                &manifest,
                "Cargo workspace exceeds 4096 packages",
            ));
        }
        let doc = required_manifest(&manifest, repository, cache)?;
        queued.insert(manifest.clone());
        queue.push_back((manifest, doc));
    }
    Ok(())
}

fn required_manifest(
    path: &Path,
    repository: &Path,
    cache: &mut CargoManifestCache,
) -> Result<Arc<DocumentMut>, RepoctlError> {
    cache
        .load(path, repository)?
        .ok_or_else(|| manifest_error(path, "Cargo member manifest is missing"))
}

fn member_patterns<'a>(
    doc: &'a DocumentMut,
    key: &str,
    path: &Path,
) -> Result<Vec<&'a str>, RepoctlError> {
    let Some(value) = doc
        .get("workspace")
        .and_then(|workspace| workspace.get(key))
    else {
        return Ok(Vec::new());
    };
    let array = value
        .as_array()
        .ok_or_else(|| manifest_error(path, "Cargo workspace members/exclude must be arrays"))?;
    if array.len() > MAX_MEMBERS {
        return Err(manifest_error(path, "too many Cargo member patterns"));
    }
    array
        .iter()
        .map(|value| {
            let pattern = value
                .as_str()
                .ok_or_else(|| manifest_error(path, "Cargo member patterns must be strings"))?;
            if pattern.is_empty() || pattern.len() > 4096 || Path::new(pattern).is_absolute() {
                return Err(manifest_error(path, "invalid Cargo member pattern"));
            }
            Ok(pattern)
        })
        .collect()
}

fn patterns(doc: &DocumentMut, key: &str, path: &Path) -> Result<GlobSet, RepoctlError> {
    let mut builder = GlobSetBuilder::new();
    for pattern in member_patterns(doc, key, path)? {
        builder.add(
            GlobBuilder::new(pattern)
                .literal_separator(true)
                .build()
                .map_err(|error| manifest_error(path, &error.to_string()))?,
        );
    }
    builder
        .build()
        .map_err(|error| manifest_error(path, &error.to_string()))
}

fn members(
    root: &Path,
    manifest: &Path,
    doc: &DocumentMut,
    excluded: &GlobSet,
    repository: &Path,
    cache: &mut CargoManifestCache,
) -> Result<BTreeSet<PathBuf>, RepoctlError> {
    let mut result = BTreeSet::new();
    let mut count = 0_usize;
    let patterns = member_patterns(doc, "members", manifest)?;
    if patterns.is_empty() {
        return Ok(result);
    }
    for pattern in patterns {
        result.extend(expand_member_pattern(
            root, pattern, manifest, excluded, repository, cache, &mut count,
        )?);
        if result.len() > MAX_MEMBERS {
            return Err(manifest_error(
                manifest,
                "Cargo workspace exceeds 4096 packages",
            ));
        }
    }
    Ok(result)
}

fn expand_member_pattern(
    root: &Path,
    pattern: &str,
    manifest: &Path,
    excluded: &GlobSet,
    repository: &Path,
    cache: &mut CargoManifestCache,
    count: &mut usize,
) -> Result<BTreeSet<PathBuf>, RepoctlError> {
    let mut result = BTreeSet::new();
    let prefix = pattern
        .split('/')
        .take_while(|part| !part.contains(['*', '?', '[', '{']))
        .collect::<PathBuf>();
    if prefix == Path::new(pattern) {
        if excluded.is_match(pattern) {
            return Ok(result);
        }
        let member = root.join(pattern).join("Cargo.toml");
        required_manifest(&member, repository, cache)?;
        result.insert(
            member
                .canonicalize()
                .map_err(|error| RepoctlError::io(member.display().to_string(), error))?,
        );
        return Ok(result);
    }
    let Some(base) = member_base(root, &prefix, manifest, repository)? else {
        return Ok(result);
    };
    let suffix = Path::new(pattern)
        .strip_prefix(&prefix)
        .map_err(|error| manifest_error(manifest, &error.to_string()))?;
    let matcher = GlobBuilder::new(&base.join(suffix).to_string_lossy())
        .literal_separator(true)
        .build()
        .map_err(|error| manifest_error(manifest, &error.to_string()))?
        .compile_matcher();
    let walker = WalkBuilder::new(base)
        .standard_filters(false)
        .follow_links(false)
        .max_depth(Some(64))
        .filter_entry(|entry| !matches!(entry.file_name().to_str(), Some(".git" | "target")))
        .build();
    for entry in walker {
        if *count >= MAX_ENTRIES {
            return Err(manifest_error(
                manifest,
                "Cargo member traversal exceeds 100000 entries",
            ));
        }
        *count = count.saturating_add(1);
        let entry = entry.map_err(|error| manifest_error(manifest, &error.to_string()))?;
        if entry.depth() == 64 && entry.file_type().is_some_and(|kind| kind.is_dir()) {
            return Err(manifest_error(
                manifest,
                "Cargo member traversal exceeds 64 levels",
            ));
        }
        let directory = entry.path();
        if entry.file_type().is_some_and(|kind| kind.is_symlink()) && matcher.is_match(directory) {
            return Err(manifest_error(
                manifest,
                "Cargo member pattern matches a symlink",
            ));
        }
        if entry.file_type().is_some_and(|kind| kind.is_dir())
            && matcher.is_match(directory)
            && !excluded.is_match(directory.strip_prefix(root).unwrap_or(directory))
        {
            let member = directory.join("Cargo.toml");
            required_manifest(&member, repository, cache)?;
            result.insert(member);
            if result.len() > MAX_MEMBERS {
                return Err(manifest_error(
                    manifest,
                    "Cargo workspace exceeds 4096 packages",
                ));
            }
        }
    }
    Ok(result)
}

fn member_base(
    root: &Path,
    prefix: &Path,
    manifest: &Path,
    repository: &Path,
) -> Result<Option<PathBuf>, RepoctlError> {
    let mut base = PathBuf::new();
    for part in root.join(prefix).components() {
        match part {
            Component::ParentDir => {
                base.pop();
            }
            Component::CurDir => {}
            _ => base.push(part.as_os_str()),
        }
    }
    if !base.starts_with(repository) {
        return Err(manifest_error(manifest, "Cargo members escape repository"));
    }
    if !base.exists() {
        return Ok(None);
    }
    let base = base
        .canonicalize()
        .map_err(|error| RepoctlError::io(base.display().to_string(), error))?;
    if !base.starts_with(repository) {
        return Err(manifest_error(manifest, "Cargo members escape repository"));
    }
    Ok(Some(base))
}
