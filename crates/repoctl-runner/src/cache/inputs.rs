//! Conservative cache keys including source closure, runtimes, environment, and a stat-indexed
//! parallel file digest cache.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    io::Write as _,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::UNIX_EPOCH,
};

use blake3::Hasher;
use globset::{Glob, GlobSet, GlobSetBuilder};
use ignore::WalkBuilder;
use rayon::prelude::*;
use repoctl_core::{
    CommandSpec, ProcessCommand, ProcessRunner, RepoGlob, RepoRelativePath, RepoSnapshot,
    RepoctlError,
};
use serde::{Deserialize, Serialize};

use super::{
    MAX_ENTRY_BYTES, ROOT_CONFIG_FILES, TEMP_ID, bounded_read, field, heavy, json_error, relative,
    root_config, safe_path,
};

const MAX_VISITED_ENTRIES: usize = 100_000;
const MAX_DEPTH: usize = 64;
const MAX_STAT_INDEX_ENTRIES: usize = 50_000;
const MAX_STAT_INDEX_BYTES: usize = 16_777_216;
const STAT_INDEX_VERSION: u32 = 1;

type FileStat = (u64, u32, u64);
type HashedFileItem = (usize, String, String, Option<FileStat>);

/// Command-scoped cache of runtime version probe outputs (`cargo --version`, etc.).
#[derive(Debug, Default)]
pub(crate) struct RuntimeProbeCache {
    entries: Mutex<HashMap<RuntimeProbeKey, (String, String)>>,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct RuntimeProbeKey {
    program: String,
    args: Vec<String>,
    cwd: PathBuf,
    resolved_program: Option<PathBuf>,
    toolchain_env: Option<Vec<u8>>,
    venv_env: Option<Vec<u8>>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct StatEntry {
    mtime_secs: u64,
    mtime_nanos: u32,
    size: u64,
    digest: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct StatIndexFile {
    version: u32,
    entries: BTreeMap<String, StatEntry>,
}

/// Command-scoped file digest cache backed by a persistent `(mtime, size) -> blake3` stat index
/// under `.repoctl/cache/stat-index.json`.
///
/// Deduplicates hashing of shared dependency subtrees across tasks in the same `run` / `verify`
/// invocation and avoids re-reading unchanged files across runs.
#[derive(Debug, Default)]
pub(crate) struct FileDigestCache {
    session: Mutex<HashMap<String, String>>,
    persisted: Mutex<BTreeMap<String, StatEntry>>,
    dirty: AtomicBool,
}

impl FileDigestCache {
    /// Loads the persistent stat index from `.repoctl/cache/stat-index.json` when present and
    /// valid, falling back silently to an empty index on miss or corruption.
    pub(crate) fn load(root: &Path) -> Self {
        let path = stat_index_path(root);
        let persisted = if path.is_file()
            && safe_path(root, &path).is_ok()
            && let Ok(bytes) = bounded_read(&path, MAX_STAT_INDEX_BYTES)
            && let Ok(parsed) = serde_json::from_slice::<StatIndexFile>(&bytes)
            && parsed.version == STAT_INDEX_VERSION
            && parsed.entries.len() <= MAX_STAT_INDEX_ENTRIES
        {
            parsed.entries
        } else {
            BTreeMap::new()
        };
        Self {
            session: Mutex::new(HashMap::new()),
            persisted: Mutex::new(persisted),
            dirty: AtomicBool::new(false),
        }
    }

    /// Atomically persists any newly observed file digests to `.repoctl/cache/stat-index.json`.
    pub(crate) fn save(&self, root: &Path) {
        if !self.dirty.load(Ordering::Relaxed) {
            return;
        }
        let dir = root.join(".repoctl/cache");
        if safe_path(root, &dir).is_err() || fs::create_dir_all(&dir).is_err() {
            return;
        }
        let Ok(mut entries) = self.persisted.lock().map(|guard| guard.clone()) else {
            return;
        };
        while entries.len() > MAX_STAT_INDEX_ENTRIES {
            let Some(first_key) = entries.keys().next().cloned() else {
                break;
            };
            entries.remove(&first_key);
        }
        let payload = StatIndexFile {
            version: STAT_INDEX_VERSION,
            entries,
        };
        let Ok(bytes) = serde_json::to_vec(&payload) else {
            return;
        };
        if bytes.len() > MAX_STAT_INDEX_BYTES {
            return;
        }
        let target = stat_index_path(root);
        if safe_path(root, &target).is_err() {
            return;
        }
        let temp = dir.join(format!(
            ".stat-{}-{}.tmp",
            std::process::id(),
            TEMP_ID.fetch_add(1, Ordering::Relaxed)
        ));
        if let Ok(mut file) = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            && file.write_all(&bytes).is_ok()
            && file.sync_all().is_ok()
            && fs::rename(&temp, &target).is_ok()
        {
            self.dirty.store(false, Ordering::Relaxed);
        } else {
            let _ = fs::remove_file(&temp);
        }
    }

    /// Computes or retrieves BLAKE3 hex digests for every repo-relative file in `files`,
    /// preserving sorted order while hashing uncached files in parallel with `rayon`.
    fn digests_for(
        &self,
        root: &Path,
        files: &BTreeSet<RepoRelativePath>,
    ) -> Result<Vec<(String, String)>, RepoctlError> {
        let mut resolved: Vec<Option<(String, String)>> = vec![None; files.len()];
        let mut pending: Vec<(usize, RepoRelativePath, Option<FileStat>)> = Vec::new();

        for (index, path) in files.iter().enumerate() {
            let key = path.as_str().to_string();
            if let Ok(session) = self.session.lock()
                && let Some(digest) = session.get(&key)
            {
                resolved[index] = Some((key, digest.clone()));
                continue;
            }
            let absolute = root.join(path.as_str());
            safe_path(root, &absolute)?;
            let stat = file_stat(&absolute);
            if let Some((mtime_secs, mtime_nanos, size)) = stat
                && let Ok(persisted) = self.persisted.lock()
                && let Some(entry) = persisted.get(&key)
                && entry.mtime_secs == mtime_secs
                && entry.mtime_nanos == mtime_nanos
                && entry.size == size
            {
                let digest = entry.digest.clone();
                if let Ok(mut session) = self.session.lock() {
                    session.insert(key.clone(), digest.clone());
                }
                resolved[index] = Some((key, digest));
                continue;
            }
            pending.push((index, path.clone(), stat));
        }

        if !pending.is_empty() {
            let hashed: Vec<Result<HashedFileItem, RepoctlError>> = pending
                .par_iter()
                .map(|(index, path, stat)| {
                    let absolute = root.join(path.as_str());
                    let bytes = bounded_read(&absolute, MAX_ENTRY_BYTES)?;
                    let digest = blake3::hash(&bytes).to_hex().to_string();
                    Ok((*index, path.as_str().to_string(), digest, *stat))
                })
                .collect();

            let mut session = self.session.lock().ok();
            let mut persisted = self.persisted.lock().ok();
            for item in hashed {
                let (index, key, digest, stat) = item?;
                if let Some(session_map) = session.as_deref_mut() {
                    session_map.insert(key.clone(), digest.clone());
                }
                if let (Some(persisted_map), Some((mtime_secs, mtime_nanos, size))) =
                    (persisted.as_deref_mut(), stat)
                {
                    persisted_map.insert(
                        key.clone(),
                        StatEntry {
                            mtime_secs,
                            mtime_nanos,
                            size,
                            digest: digest.clone(),
                        },
                    );
                    self.dirty.store(true, Ordering::Relaxed);
                }
                resolved[index] = Some((key, digest));
            }
        }

        Ok(resolved.into_iter().flatten().collect())
    }
}

fn stat_index_path(root: &Path) -> PathBuf {
    root.join(".repoctl/cache/stat-index.json")
}

fn file_stat(path: &Path) -> Option<(u64, u32, u64)> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some((modified.as_secs(), modified.subsec_nanos(), meta.len()))
}

pub(super) fn fingerprint(
    runner: &Arc<dyn ProcessRunner>,
    command: &ProcessCommand,
    snapshot: &RepoSnapshot,
    preceding_fingerprints: &[Option<String>],
    runtime_cache: &RuntimeProbeCache,
    digest_cache: &FileDigestCache,
) -> Result<String, RepoctlError> {
    let mut hasher = Hasher::new();
    field(&mut hasher, env!("CARGO_PKG_VERSION").as_bytes());
    field(&mut hasher, std::env::consts::OS.as_bytes());
    field(&mut hasher, std::env::consts::ARCH.as_bytes());

    // Exclude display-only `stream_prefix` so `--stream` never alters cache fingerprints.
    let mut key_command = command.clone();
    key_command.stream_prefix = None;
    field(
        &mut hasher,
        &serde_json::to_vec(&key_command).map_err(|error| json_error(&error))?,
    );
    field(&mut hasher, b"preceding-command-artifacts");
    field(
        &mut hasher,
        &serde_json::to_vec(preceding_fingerprints).map_err(|error| json_error(&error))?,
    );

    let probes = runtime_probes_for(command);
    let include_raw_path = probes.is_empty();
    for name in command
        .execution
        .cache
        .env
        .iter()
        .map(String::as_str)
        .chain(["PATHEXT", "RUSTUP_TOOLCHAIN", "VIRTUAL_ENV"])
    {
        field(&mut hasher, name.as_bytes());
        field(
            &mut hasher,
            std::env::var_os(name)
                .as_deref()
                .map_or(b"<unset>".as_slice(), |v| v.as_encoded_bytes()),
        );
    }
    if include_raw_path {
        field(&mut hasher, b"PATH");
        field(
            &mut hasher,
            std::env::var_os("PATH")
                .as_deref()
                .map_or(b"<unset>".as_slice(), |v| v.as_encoded_bytes()),
        );
    }
    hash_runtimes(&mut hasher, runner, command, &probes, runtime_cache)?;

    let mut builder = GlobSetBuilder::new();
    for pattern in &command.execution.cache.inputs {
        builder.add(
            Glob::new(pattern.as_str())
                .map_err(|error| RepoctlError::Environment(error.to_string()))?,
        );
    }
    let inputs = builder
        .build()
        .map_err(|error| RepoctlError::Environment(error.to_string()))?;
    let roots = dependency_roots(command, snapshot);
    let outputs = snapshot
        .projects
        .iter()
        .flat_map(|p| p.tasks.values().flatten())
        .filter(|task| task.execution.cache.enabled)
        .flat_map(|t| &t.execution.cache.outputs)
        .collect::<Vec<_>>();
    let root = snapshot.root.absolute.as_std_path();
    let files = collect_files_scoped(
        root,
        &inputs,
        &command.execution.cache.inputs,
        &roots,
        &outputs,
        MAX_VISITED_ENTRIES,
    )?;
    field(&mut hasher, b"file-blake3-v1");
    for (path, digest) in digest_cache.digests_for(root, &files)? {
        field(&mut hasher, path.as_bytes());
        field(&mut hasher, digest.as_bytes());
    }
    Ok(hasher.finalize().to_hex().to_string())
}

fn runtime_probes_for(command: &ProcessCommand) -> Vec<CommandSpec> {
    let mut probes = command.execution.cache.runtime.clone();
    if matches!(
        command.program.as_str(),
        "cargo" | "rustc" | "node" | "npm" | "pnpm" | "yarn" | "bun" | "uv" | "python" | "python3"
    ) {
        probes.push(CommandSpec {
            program: command.program.clone(),
            args: vec!["--version".to_string()],
        });
    }
    probes
}

fn resolve_program_on_path(program: &str) -> Option<PathBuf> {
    let candidate = Path::new(program);
    if candidate.components().count() > 1 {
        return candidate.is_file().then(|| candidate.to_path_buf());
    }
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let full = dir.join(program);
        if full.is_file() {
            return Some(full);
        }
    }
    None
}

fn collect_files_scoped(
    root: &Path,
    inputs: &GlobSet,
    input_globs: &[RepoGlob],
    roots: &[RepoRelativePath],
    outputs: &[&RepoRelativePath],
    entry_limit: usize,
) -> Result<BTreeSet<RepoRelativePath>, RepoctlError> {
    let Some(scoped_prefixes) = narrow_walk_prefixes(input_globs, roots) else {
        return collect_files(root, inputs, roots, outputs, entry_limit);
    };
    let mut files = BTreeSet::new();
    let mut visited = 0_usize;
    for candidate in ROOT_CONFIG_FILES {
        let path = root.join(candidate);
        if let Ok(meta) = std::fs::symlink_metadata(&path)
            && meta.file_type().is_file()
            && let Ok(rel) = RepoRelativePath::new(*candidate)
        {
            files.insert(rel);
        }
    }
    for prefix in scoped_prefixes {
        let start = root.join(prefix.as_str());
        if !start.exists() {
            continue;
        }
        walk_tree(
            root,
            &start,
            inputs,
            roots,
            outputs,
            entry_limit,
            &mut visited,
            &mut files,
        )?;
    }
    Ok(files)
}

fn narrow_walk_prefixes(
    input_globs: &[RepoGlob],
    roots: &[RepoRelativePath],
) -> Option<Vec<RepoRelativePath>> {
    let mut candidates = BTreeSet::new();
    for root in roots {
        if root.as_str() == "." {
            return None;
        }
        candidates.insert(root.clone());
    }
    for glob in input_globs {
        let static_prefix = glob
            .as_str()
            .split('/')
            .take_while(|segment| !segment.contains(['*', '?', '[', '{']))
            .collect::<Vec<_>>()
            .join("/");
        if static_prefix.is_empty() {
            return None;
        }
        candidates.insert(RepoRelativePath::new(static_prefix).ok()?);
    }
    if candidates.is_empty() {
        return None;
    }
    let mut minimal: Vec<RepoRelativePath> = Vec::new();
    for candidate in candidates {
        if minimal
            .iter()
            .any(|existing| candidate.starts_with(existing))
        {
            continue;
        }
        minimal.push(candidate);
    }
    Some(minimal)
}

fn collect_files(
    root: &Path,
    inputs: &GlobSet,
    roots: &[RepoRelativePath],
    outputs: &[&RepoRelativePath],
    entry_limit: usize,
) -> Result<BTreeSet<RepoRelativePath>, RepoctlError> {
    let mut files = BTreeSet::new();
    let mut visited = 0_usize;
    walk_tree(
        root,
        root,
        inputs,
        roots,
        outputs,
        entry_limit,
        &mut visited,
        &mut files,
    )?;
    Ok(files)
}

#[allow(clippy::too_many_arguments)]
fn walk_tree(
    root: &Path,
    start: &Path,
    inputs: &GlobSet,
    roots: &[RepoRelativePath],
    outputs: &[&RepoRelativePath],
    entry_limit: usize,
    visited: &mut usize,
    files: &mut BTreeSet<RepoRelativePath>,
) -> Result<(), RepoctlError> {
    let mut builder = WalkBuilder::new(start);
    builder
        .hidden(false)
        .git_ignore(false)
        .git_exclude(false)
        .git_global(false)
        .ignore(false)
        .parents(false)
        .filter_entry(|entry| !heavy(entry.file_name().to_string_lossy().as_ref()));
    let start_depth = start
        .strip_prefix(root)
        .map_or(0, |rel| rel.components().count());
    for entry in builder.build() {
        let entry = entry.map_err(|error| RepoctlError::Environment(error.to_string()))?;
        let depth = start_depth.saturating_add(entry.depth());
        if *visited >= entry_limit || depth > MAX_DEPTH {
            return Err(RepoctlError::Environment(format!(
                "cache input traversal exceeds {entry_limit} entries or {MAX_DEPTH} levels"
            )));
        }
        *visited = visited.saturating_add(1);
        if entry.path() == root {
            continue;
        }
        let relative = relative(root, entry.path())?;
        if entry.file_type().is_some_and(|kind| kind.is_symlink())
            && (inputs.is_match(relative.as_str())
                || roots.iter().any(|prefix| relative.starts_with(prefix)))
        {
            return Err(RepoctlError::Environment(
                "cache inputs cannot contain symlinks".to_string(),
            ));
        }
        if !entry.file_type().is_some_and(|kind| kind.is_file()) {
            continue;
        }
        if !inputs.is_match(relative.as_str())
            && outputs.iter().any(|output| relative.starts_with(output))
        {
            continue;
        }
        if inputs.is_match(relative.as_str())
            || roots.iter().any(|prefix| relative.starts_with(prefix))
            || root_config(relative.as_str())
        {
            files.insert(relative);
        }
        if files.len() > 20_000 {
            return Err(RepoctlError::Environment(
                "cache input set exceeds 20000 files".to_string(),
            ));
        }
    }
    Ok(())
}

fn hash_runtimes(
    hasher: &mut Hasher,
    runner: &Arc<dyn ProcessRunner>,
    command: &ProcessCommand,
    probes: &[CommandSpec],
    runtime_cache: &RuntimeProbeCache,
) -> Result<(), RepoctlError> {
    let cwd = command
        .absolute_cwd
        .clone()
        .unwrap_or_else(|| PathBuf::from(command.cwd.as_str()));
    let toolchain_env = std::env::var_os("RUSTUP_TOOLCHAIN").map(|v| v.as_encoded_bytes().to_vec());
    let venv_env = std::env::var_os("VIRTUAL_ENV").map(|v| v.as_encoded_bytes().to_vec());
    for probe in probes {
        let resolved_program = resolve_program_on_path(&probe.program);
        if let Some(resolved) = &resolved_program {
            field(hasher, resolved.as_os_str().as_encoded_bytes());
        }
        let cache_key = RuntimeProbeKey {
            program: probe.program.clone(),
            args: probe.args.clone(),
            cwd: cwd.clone(),
            resolved_program,
            toolchain_env: toolchain_env.clone(),
            venv_env: venv_env.clone(),
        };
        if let Ok(guard) = runtime_cache.entries.lock()
            && let Some((stdout, stderr)) = guard.get(&cache_key)
        {
            field(hasher, stdout.as_bytes());
            field(hasher, stderr.as_bytes());
            continue;
        }
        let probe_cmd = ProcessCommand {
            program: probe.program.clone(),
            args: probe.args.clone(),
            execution: command.execution.clone(),
            stream_prefix: None,
            ..command.clone()
        };
        let output = runner.run(&probe_cmd)?;
        if output.status != 0 {
            return Err(RepoctlError::Environment(format!(
                "cache runtime probe `{}` failed",
                probe_cmd.program
            )));
        }
        field(hasher, output.stdout.as_bytes());
        field(hasher, output.stderr.as_bytes());
        if let Ok(mut guard) = runtime_cache.entries.lock() {
            guard.insert(cache_key, (output.stdout, output.stderr));
        }
    }
    Ok(())
}

fn dependency_roots(command: &ProcessCommand, snapshot: &RepoSnapshot) -> Vec<RepoRelativePath> {
    let mut names = command
        .project
        .iter()
        .map(ToString::to_string)
        .chain(
            command
                .prerequisites
                .iter()
                .filter_map(|id| id.split_once(':').map(|(project, _)| project.to_string())),
        )
        .collect::<BTreeSet<_>>();
    loop {
        let mut changed = false;
        for edge in &snapshot.graph.edges {
            if let (Some(from), Some(to)) = (
                edge.from.strip_prefix("project:"),
                edge.to.strip_prefix("project:"),
            ) && names.contains(from)
            {
                changed |= names.insert(to.to_string());
            }
        }
        if !changed {
            break;
        }
    }
    snapshot
        .projects
        .iter()
        .filter(|p| names.contains(p.name.as_str()))
        .map(|p| p.path.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use std::{error::Error, fs};

    use globset::GlobSet;

    use super::{MAX_DEPTH, collect_files};

    #[test]
    fn test_should_cap_unmatched_files_and_empty_directories() -> Result<(), Box<dyn Error>> {
        for directories in [false, true] {
            let temp = tempfile::tempdir()?;
            for index in 0..5 {
                let path = temp.path().join(format!("unowned-{index}"));
                if directories {
                    fs::create_dir(path)?;
                } else {
                    fs::write(path, "data")?;
                }
            }
            let error = collect_files(temp.path(), &GlobSet::empty(), &[], &[], 4)
                .expect_err("must cap unmatched entries");
            assert!(error.to_string().contains("exceeds"));
        }
        Ok(())
    }

    #[test]
    fn test_should_bound_unmatched_directory_depth() -> Result<(), Box<dyn Error>> {
        let temp = tempfile::tempdir()?;
        let mut deep = temp.path().to_path_buf();
        for level in 0..=MAX_DEPTH {
            deep.push(format!("d{level}"));
        }
        fs::create_dir_all(&deep)?;
        let error = collect_files(temp.path(), &GlobSet::empty(), &[], &[], 10_000)
            .expect_err("must cap unmatched depth");
        assert!(error.to_string().contains("levels"));
        Ok(())
    }
}
