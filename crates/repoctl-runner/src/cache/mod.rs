//! Versioned local task-result caching with explicit input/output contracts.

mod artifacts;
mod inputs;

use std::{
    collections::BTreeSet,
    fs,
    io::{Read as _, Write as _},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime},
};

use artifacts::{read_entry, restore, snapshot_artifacts};
use blake3::Hasher;
use inputs::fingerprint;
pub(crate) use inputs::{FileDigestCache, RuntimeProbeCache};
use repoctl_core::{
    CachePruneReport, CachePruneRequest, CacheStatusReport, ProcessCommand, ProcessOutput,
    ProcessRunner, RepoRelativePath, RepoSnapshot, RepoctlError,
};
use serde::{Deserialize, Serialize};

pub(super) const CACHE_VERSION: u32 = 2;
const MAX_ENTRY_BYTES: usize = 67_108_864;
const MAX_ARTIFACTS: usize = 4096;
static TEMP_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Entry {
    version: u32,
    key: String,
    output: ProcessOutput,
    roots: Vec<RepoRelativePath>,
    artifacts: Vec<Artifact>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Artifact {
    path: RepoRelativePath,
    digest: String,
    #[serde(default)]
    size_bytes: u64,
    executable: bool,
    #[serde(default)]
    directory: bool,
}

pub(super) fn tasks_dir(root: &Path) -> PathBuf {
    root.join(".repoctl/cache/tasks")
}

pub(super) fn blobs_dir(root: &Path) -> PathBuf {
    root.join(".repoctl/cache/blobs")
}

/// Acquires an advisory cross-process lock on `.repoctl/cache/.lock` using Rust's standard
/// `File::lock_shared` / `File::lock_exclusive` API so concurrent `run`/`verify` and `cache prune`
/// never race on blob visibility.
pub(crate) fn acquire_lock(root: &Path, exclusive: bool) -> Result<Option<fs::File>, RepoctlError> {
    let dir = root.join(".repoctl/cache");
    if !exclusive && !dir.exists() {
        return Ok(None);
    }
    safe_path(root, &dir)?;
    fs::create_dir_all(&dir)
        .map_err(|source| RepoctlError::io(dir.display().to_string(), source))?;
    let lock_path = dir.join(".lock");
    safe_path(root, &lock_path)?;
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|source| RepoctlError::io(lock_path.display().to_string(), source))?;
    if exclusive {
        file.lock()
            .map_err(|source| RepoctlError::io(lock_path.display().to_string(), source))?;
    } else {
        file.lock_shared()
            .map_err(|source| RepoctlError::io(lock_path.display().to_string(), source))?;
    }
    Ok(Some(file))
}

pub(crate) fn status(root: &Path) -> Result<CacheStatusReport, RepoctlError> {
    let _lock = acquire_lock(root, false)?;
    let tasks = tasks_dir(root);
    let blobs = blobs_dir(root);
    let mut task_entries = 0_u64;
    let mut metadata_bytes = 0_u64;
    let mut referenced_blobs = BTreeSet::new();

    if tasks.is_dir() {
        for entry in fs::read_dir(&tasks)
            .map_err(|source| RepoctlError::io(tasks.display().to_string(), source))?
        {
            let entry =
                entry.map_err(|source| RepoctlError::io(tasks.display().to_string(), source))?;
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
                continue;
            }
            if let Ok(meta) = entry.metadata()
                && meta.is_file()
            {
                task_entries = task_entries.saturating_add(1);
                metadata_bytes = metadata_bytes.saturating_add(meta.len());
                if let Ok(bytes) = bounded_read(&path, MAX_ENTRY_BYTES)
                    && let Ok(parsed) = serde_json::from_slice::<Entry>(&bytes)
                {
                    for artifact in parsed.artifacts {
                        if !artifact.directory {
                            referenced_blobs.insert(artifact.digest);
                        }
                    }
                }
            }
        }
    }

    let mut blob_count = 0_u64;
    let mut blob_bytes = 0_u64;
    let mut orphan_blobs = 0_u64;
    if blobs.is_dir() {
        for entry in fs::read_dir(&blobs)
            .map_err(|source| RepoctlError::io(blobs.display().to_string(), source))?
        {
            let entry =
                entry.map_err(|source| RepoctlError::io(blobs.display().to_string(), source))?;
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            if let Ok(meta) = entry.metadata()
                && meta.is_file()
            {
                blob_count = blob_count.saturating_add(1);
                blob_bytes = blob_bytes.saturating_add(meta.len());
                if !referenced_blobs.contains(name) {
                    orphan_blobs = orphan_blobs.saturating_add(1);
                }
            }
        }
    }

    Ok(CacheStatusReport {
        cache_dir: ".repoctl/cache".to_string(),
        task_entries,
        blob_count,
        total_bytes: metadata_bytes.saturating_add(blob_bytes),
        metadata_bytes,
        blob_bytes,
        orphan_blobs,
    })
}

pub(crate) fn prune(
    root: &Path,
    request: &CachePruneRequest,
) -> Result<CachePruneReport, RepoctlError> {
    let _lock = acquire_lock(root, !request.dry_run)?;
    let tasks = tasks_dir(root);
    let blobs = blobs_dir(root);
    let now = SystemTime::now();
    let max_age = request
        .max_age_days
        .map(|days| Duration::from_secs(days.saturating_mul(86_400)));

    struct TaskMeta {
        path: PathBuf,
        bytes: u64,
        modified: SystemTime,
        referenced: Vec<String>,
        remove: bool,
    }

    let mut entries = Vec::new();
    if tasks.is_dir() {
        for entry in fs::read_dir(&tasks)
            .map_err(|source| RepoctlError::io(tasks.display().to_string(), source))?
        {
            let entry =
                entry.map_err(|source| RepoctlError::io(tasks.display().to_string(), source))?;
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            let referenced = bounded_read(&path, MAX_ENTRY_BYTES)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Entry>(&bytes).ok())
                .map(|parsed| {
                    parsed
                        .artifacts
                        .into_iter()
                        .filter(|artifact| !artifact.directory)
                        .map(|artifact| artifact.digest)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let expired = max_age
                .is_some_and(|limit| now.duration_since(modified).is_ok_and(|age| age > limit));
            entries.push(TaskMeta {
                path,
                bytes: meta.len(),
                modified,
                referenced,
                remove: request.all || expired,
            });
        }
    }

    let mut blob_sizes = std::collections::BTreeMap::<String, (PathBuf, u64)>::new();
    if blobs.is_dir() {
        for entry in fs::read_dir(&blobs)
            .map_err(|source| RepoctlError::io(blobs.display().to_string(), source))?
        {
            let entry =
                entry.map_err(|source| RepoctlError::io(blobs.display().to_string(), source))?;
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            if let Ok(meta) = entry.metadata()
                && meta.is_file()
            {
                blob_sizes.insert(name.to_string(), (path, meta.len()));
            }
        }
    }

    if let Some(max_bytes) = request.max_bytes {
        // Evict oldest surviving entries until total surviving metadata + referenced blobs fits.
        entries.sort_by_key(|entry| entry.modified);
        loop {
            let live_meta: u64 = entries
                .iter()
                .filter(|entry| !entry.remove)
                .map(|entry| entry.bytes)
                .sum();
            let live_blobs: BTreeSet<&str> = entries
                .iter()
                .filter(|entry| !entry.remove)
                .flat_map(|entry| entry.referenced.iter().map(String::as_str))
                .collect();
            let live_blob_bytes: u64 = live_blobs
                .iter()
                .filter_map(|digest| blob_sizes.get(*digest).map(|(_, size)| *size))
                .sum();
            if live_meta.saturating_add(live_blob_bytes) <= max_bytes {
                break;
            }
            let Some(oldest) = entries.iter_mut().find(|entry| !entry.remove) else {
                break;
            };
            oldest.remove = true;
        }
    }

    let surviving_blobs: BTreeSet<String> = entries
        .iter()
        .filter(|entry| !entry.remove)
        .flat_map(|entry| entry.referenced.iter().cloned())
        .collect();

    let mut removed_entries = 0_u64;
    let mut reclaimed_bytes = 0_u64;
    let mut remaining_entries = 0_u64;
    let mut remaining_bytes = 0_u64;

    for entry in &entries {
        if entry.remove {
            removed_entries = removed_entries.saturating_add(1);
            reclaimed_bytes = reclaimed_bytes.saturating_add(entry.bytes);
            if !request.dry_run {
                safe_path(root, &entry.path)?;
                let _ = fs::remove_file(&entry.path);
            }
        } else {
            remaining_entries = remaining_entries.saturating_add(1);
            remaining_bytes = remaining_bytes.saturating_add(entry.bytes);
        }
    }

    let mut removed_blobs = 0_u64;
    for (digest, (path, size)) in &blob_sizes {
        if request.all || !surviving_blobs.contains(digest) {
            removed_blobs = removed_blobs.saturating_add(1);
            reclaimed_bytes = reclaimed_bytes.saturating_add(*size);
            if !request.dry_run {
                safe_path(root, path)?;
                let _ = fs::remove_file(path);
            }
        } else {
            remaining_bytes = remaining_bytes.saturating_add(*size);
        }
    }

    Ok(CachePruneReport {
        removed_entries,
        removed_blobs,
        reclaimed_bytes,
        remaining_entries,
        remaining_bytes,
        dry_run: request.dry_run,
    })
}

/// Read-only probe result for a cached task command.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ProbeOutcome {
    /// Task does not enable local caching.
    Uncacheable,
    /// A prerequisite or earlier command in the task group lacks an artifact-aware fingerprint.
    MissingPrerequisite,
    /// Validated passing v2 cache entry matched the computed input key.
    Hit {
        cache_key: String,
        output_fingerprint: Option<String>,
    },
    /// No valid passing v2 cache entry matched the computed input key.
    Miss { cache_key: String },
}

pub(crate) fn probe(
    runner: &Arc<dyn ProcessRunner>,
    command: &ProcessCommand,
    snapshot: &RepoSnapshot,
    preceding_fingerprints: &[Option<String>],
    runtime_cache: &RuntimeProbeCache,
    digest_cache: &FileDigestCache,
) -> Result<ProbeOutcome, RepoctlError> {
    if !command.execution.cache.enabled {
        return Ok(ProbeOutcome::Uncacheable);
    }
    validate_outputs(command, snapshot)?;
    if command.prerequisite_fingerprints.len() != command.prerequisites.len()
        || preceding_fingerprints.iter().any(Option::is_none)
    {
        return Ok(ProbeOutcome::MissingPrerequisite);
    }
    let root = snapshot.root.absolute.as_std_path();
    let _lock = acquire_lock(root, false)?;
    let key = fingerprint(
        runner,
        command,
        snapshot,
        preceding_fingerprints,
        runtime_cache,
        digest_cache,
    )?;
    let dir = root.join(".repoctl/cache/tasks");
    safe_path(root, &dir)?;
    let path = dir.join(format!("{key}.json"));
    safe_path(root, &path)?;
    if let Some(entry) = read_entry(root, &path, &key, command) {
        return Ok(ProbeOutcome::Hit {
            cache_key: key,
            output_fingerprint: entry.output.fingerprint,
        });
    }
    Ok(ProbeOutcome::Miss { cache_key: key })
}

pub(super) fn run(
    runner: &Arc<dyn ProcessRunner>,
    command: &ProcessCommand,
    snapshot: &RepoSnapshot,
    no_cache: bool,
    preceding_fingerprints: &[Option<String>],
    runtime_cache: &RuntimeProbeCache,
    digest_cache: &FileDigestCache,
) -> Result<ProcessOutput, RepoctlError> {
    if no_cache || !command.execution.cache.enabled {
        return runner.run(command);
    }
    validate_outputs(command, snapshot)?;
    if command.prerequisite_fingerprints.len() != command.prerequisites.len()
        || preceding_fingerprints.iter().any(Option::is_none)
    {
        let mut output = runner.run(command)?;
        output.fingerprint = None;
        output.cache_warning = Some(
            "cache bypassed: prerequisite task or earlier command has no artifact-aware \
             fingerprint"
                .to_string(),
        );
        return Ok(output);
    }
    let root = snapshot.root.absolute.as_std_path();
    let key = fingerprint(
        runner,
        command,
        snapshot,
        preceding_fingerprints,
        runtime_cache,
        digest_cache,
    )?;
    let dir = root.join(".repoctl/cache/tasks");
    safe_path(root, &dir)?;
    let path = dir.join(format!("{key}.json"));
    safe_path(root, &path)?;
    let existed = {
        let _lock = acquire_lock(root, false)?;
        let existed = path.exists();
        if let Some(entry) = read_entry(root, &path, &key, command) {
            restore(root, &entry)?;
            let mut output = entry.output;
            output.cached = true;
            return Ok(output);
        }
        existed
    };
    let mut output = runner.run(command)?;
    if output.status != 0 {
        return Ok(output);
    }
    let _lock = acquire_lock(root, false)?;
    let artifacts = snapshot_artifacts(root, &command.execution.cache.outputs)?;
    output.fingerprint = Some(artifact_fingerprint(&key, &artifacts));
    if existed {
        output.cache_warning =
            Some("ignored corrupt or incompatible local task cache entry".to_string());
    }
    let mut stored_output = output.clone();
    stored_output.cache_warning = None;
    let entry = Entry {
        version: CACHE_VERSION,
        key,
        output: stored_output,
        roots: command.execution.cache.outputs.clone(),
        artifacts,
    };
    let bytes = serde_json::to_vec(&entry).map_err(|error| json_error(&error))?;
    if bytes.len() > MAX_ENTRY_BYTES {
        return Err(RepoctlError::Environment(
            "task cache entry exceeds 64 MiB".to_string(),
        ));
    }
    fs::create_dir_all(&dir)
        .map_err(|source| RepoctlError::io(dir.display().to_string(), source))?;
    safe_path(root, &dir)?;
    let temp = dir.join(format!(
        ".{}-{}.tmp",
        std::process::id(),
        TEMP_ID.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .map_err(|source| RepoctlError::io(temp.display().to_string(), source))?;
    file.write_all(&bytes)
        .map_err(|source| RepoctlError::io(temp.display().to_string(), source))?;
    file.sync_all()
        .map_err(|source| RepoctlError::io(temp.display().to_string(), source))?;
    if let Err(source) = fs::rename(&temp, &path) {
        let _ = fs::remove_file(&temp);
        return Err(RepoctlError::io(path.display().to_string(), source));
    }
    Ok(output)
}

pub(super) fn validate_outputs(
    command: &ProcessCommand,
    snapshot: &RepoSnapshot,
) -> Result<(), RepoctlError> {
    if !command.execution.cache.enabled {
        return Ok(());
    }
    if command
        .execution
        .cache
        .inputs
        .iter()
        .any(|pattern| pattern.as_str().split('/').any(heavy))
    {
        return Err(RepoctlError::Environment(
            "cache source patterns cannot select excluded output or cache trees".to_string(),
        ));
    }
    let own = &command.execution.cache.outputs;
    let project = command
        .project
        .as_ref()
        .and_then(|name| snapshot.project(name))
        .ok_or_else(|| {
            RepoctlError::Environment("cached task requires an owned project".to_string())
        })?;
    let configs = project
        .workspaces
        .iter()
        .map(|workspace| {
            project
                .path
                .join_project(&workspace.manifest)
                .map_err(RepoctlError::diagnostic)
        })
        .collect::<Result<Vec<_>, _>>()?;
    for (index, output) in own.iter().enumerate() {
        let input_overlap = overlaps_input(command, output);
        if !output.starts_with(&command.cwd)
            || output == &command.cwd
            || input_overlap
            || output.as_str().split('/').any(|part| {
                matches!(part, ".git" | ".repoctl" | ".cargo")
                    || root_config(part)
                    || part == "project.yaml"
            })
            || configs.iter().any(|config| config.starts_with(output))
            || project.source.starts_with(output)
            || own.iter().enumerate().any(|(other_index, other)| {
                index != other_index && (output.starts_with(other) || other.starts_with(output))
            })
        {
            return Err(RepoctlError::Environment(format!(
                "unsafe or overlapping cache output `{output}`"
            )));
        }
        for project in &snapshot.projects {
            for (task, commands) in &project.tasks {
                for candidate in commands {
                    if command.project.as_ref() == Some(&project.name)
                        && command.task.as_ref() == Some(task)
                        && command.workspace.as_ref() == Some(&candidate.workspace)
                    {
                        continue;
                    }
                    if candidate.execution.cache.enabled
                        && candidate
                            .execution
                            .cache
                            .outputs
                            .iter()
                            .any(|other| output.starts_with(other) || other.starts_with(output))
                    {
                        return Err(RepoctlError::Environment(format!(
                            "cache output `{output}` overlaps another task"
                        )));
                    }
                }
            }
        }
    }
    Ok(())
}

fn overlaps_input(command: &ProcessCommand, output: &RepoRelativePath) -> bool {
    command.execution.cache.inputs.iter().any(|pattern| {
        let pattern = pattern.as_str();
        let literal = pattern.split(['*', '?', '[', '{']).next().unwrap_or("");
        let prefix = if literal.len() == pattern.len() || literal.ends_with('/') {
            literal.trim_end_matches('/')
        } else {
            literal.rsplit_once('/').map_or("", |(parent, _)| parent)
        };
        prefix.is_empty()
            || output.as_str() == prefix
            || output
                .as_str()
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.starts_with('/'))
            || prefix
                .strip_prefix(output.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

pub(super) const ROOT_CONFIG_FILES: &[&str] = &[
    "repo.yaml",
    "Cargo.toml",
    "Cargo.lock",
    "package.json",
    "package-lock.json",
    "pnpm-lock.yaml",
    "pnpm-workspace.yaml",
    "yarn.lock",
    "bun.lock",
    "bun.lockb",
    "pyproject.toml",
    "uv.lock",
    "rust-toolchain.toml",
    "rust-toolchain",
    ".cargo/config.toml",
    ".cargo/config",
    "Makefile",
    "makefile",
    "GNUmakefile",
    "Makefile.toml",
    "Justfile",
    "justfile",
    ".justfile",
    "Taskfile.yaml",
    "Taskfile.yml",
];

fn root_config(path: &str) -> bool {
    ROOT_CONFIG_FILES.contains(&path)
}

fn artifact_fingerprint(key: &str, artifacts: &[Artifact]) -> String {
    let mut digest = Hasher::new();
    field(&mut digest, key.as_bytes());
    for artifact in artifacts {
        field(&mut digest, artifact.path.as_str().as_bytes());
        field(&mut digest, artifact.digest.as_bytes());
        field(
            &mut digest,
            &[u8::from(artifact.executable), u8::from(artifact.directory)],
        );
    }
    digest.finalize().to_hex().to_string()
}

fn safe_path(root: &Path, path: &Path) -> Result<(), RepoctlError> {
    if !path.starts_with(root) {
        return Err(RepoctlError::Environment(
            "cache path escaped repository".to_string(),
        ));
    }
    for ancestor in path.ancestors().take_while(|p| p.starts_with(root)) {
        if fs::symlink_metadata(ancestor).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(RepoctlError::Environment(
                "cache paths cannot contain symlinks".to_string(),
            ));
        }
    }
    Ok(())
}

fn relative(root: &Path, path: &Path) -> Result<RepoRelativePath, RepoctlError> {
    RepoRelativePath::new(
        path.strip_prefix(root)
            .map_err(|error| RepoctlError::Environment(error.to_string()))?
            .to_string_lossy()
            .replace('\\', "/"),
    )
    .map_err(RepoctlError::diagnostic)
}

fn bounded_read(path: &Path, limit: usize) -> Result<Vec<u8>, RepoctlError> {
    let metadata = fs::metadata(path)
        .map_err(|source| RepoctlError::io(path.display().to_string(), source))?;
    if !metadata.is_file() {
        return Err(RepoctlError::Environment(
            "cache reads require regular files".to_string(),
        ));
    }
    if metadata.len() > limit as u64 {
        return Err(RepoctlError::Environment(format!(
            "cache file `{}` exceeds limit",
            path.display()
        )));
    }
    let file = fs::File::open(path)
        .map_err(|source| RepoctlError::io(path.display().to_string(), source))?;
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|source| RepoctlError::io(path.display().to_string(), source))?;
    if bytes.len() > limit {
        return Err(RepoctlError::Environment(
            "cache read exceeded limit".to_string(),
        ));
    }
    Ok(bytes)
}

fn field(hasher: &mut Hasher, bytes: &[u8]) {
    hasher.update(&(bytes.len() as u64).to_le_bytes());
    hasher.update(bytes);
}
fn heavy(name: &str) -> bool {
    matches!(
        name,
        ".git"
            | ".repoctl"
            | "node_modules"
            | "target"
            | "dist"
            | "build"
            | ".venv"
            | "__pycache__"
            | ".next"
            | ".cache"
    )
}
fn json_error(error: &serde_json::Error) -> RepoctlError {
    RepoctlError::Environment(format!("task cache JSON: {error}"))
}
