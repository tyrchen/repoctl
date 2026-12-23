//! Conservative cache keys including source closure, runtimes and environment.

use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use blake3::Hasher;
use globset::{Glob, GlobSet, GlobSetBuilder};
use ignore::WalkBuilder;
use repoctl_core::{
    CommandSpec, ProcessCommand, ProcessRunner, RepoGlob, RepoRelativePath, RepoSnapshot,
    RepoctlError,
};

use super::{
    MAX_ENTRY_BYTES, ROOT_CONFIG_FILES, bounded_read, field, heavy, json_error, relative,
    root_config, safe_path,
};

const MAX_VISITED_ENTRIES: usize = 100_000;
const MAX_DEPTH: usize = 64;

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
    path_env: Option<Vec<u8>>,
    toolchain_env: Option<Vec<u8>>,
    venv_env: Option<Vec<u8>>,
}

pub(super) fn fingerprint(
    runner: &Arc<dyn ProcessRunner>,
    command: &ProcessCommand,
    snapshot: &RepoSnapshot,
    preceding_fingerprints: &[Option<String>],
    runtime_cache: &RuntimeProbeCache,
) -> Result<String, RepoctlError> {
    let mut hasher = Hasher::new();
    field(&mut hasher, env!("CARGO_PKG_VERSION").as_bytes());
    field(&mut hasher, std::env::consts::OS.as_bytes());
    field(&mut hasher, std::env::consts::ARCH.as_bytes());
    field(
        &mut hasher,
        &serde_json::to_vec(command).map_err(|error| json_error(&error))?,
    );
    field(&mut hasher, b"preceding-command-artifacts");
    field(
        &mut hasher,
        &serde_json::to_vec(preceding_fingerprints).map_err(|error| json_error(&error))?,
    );
    for name in command
        .execution
        .cache
        .env
        .iter()
        .map(String::as_str)
        .chain(["PATH", "PATHEXT", "RUSTUP_TOOLCHAIN", "VIRTUAL_ENV"])
    {
        field(&mut hasher, name.as_bytes());
        field(
            &mut hasher,
            std::env::var_os(name)
                .as_deref()
                .map_or(b"<unset>".as_slice(), |v| v.as_encoded_bytes()),
        );
    }
    hash_runtimes(&mut hasher, runner, command, runtime_cache)?;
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
    for path in files {
        let absolute = root.join(path.as_str());
        safe_path(root, &absolute)?;
        let bytes = bounded_read(&absolute, MAX_ENTRY_BYTES)?;
        field(&mut hasher, path.as_str().as_bytes());
        field(&mut hasher, &bytes);
    }
    Ok(hasher.finalize().to_hex().to_string())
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
    // Include any present root workspace configuration files (including `.cargo/config*`).
    for candidate in ROOT_CONFIG_FILES {
        let path = root.join(candidate);
        if let Ok(meta) = std::fs::symlink_metadata(&path)
            && meta.file_type().is_file()
            && let Ok(rel) = RepoRelativePath::new(*candidate)
        {
            files.insert(rel);
        }
    }
    // Scan each narrowed subtree without walking unrelated projects.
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

/// Returns narrowed repo-relative prefixes to walk when every input glob has a static leading
/// path segment and at least one prefix exists. Returns `None` when a full root walk is required.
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
    runtime_cache: &RuntimeProbeCache,
) -> Result<(), RepoctlError> {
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
    let cwd = command
        .absolute_cwd
        .clone()
        .unwrap_or_else(|| PathBuf::from(command.cwd.as_str()));
    let path_env = std::env::var_os("PATH").map(|v| v.as_encoded_bytes().to_vec());
    let toolchain_env = std::env::var_os("RUSTUP_TOOLCHAIN").map(|v| v.as_encoded_bytes().to_vec());
    let venv_env = std::env::var_os("VIRTUAL_ENV").map(|v| v.as_encoded_bytes().to_vec());
    for probe in &probes {
        let cache_key = RuntimeProbeKey {
            program: probe.program.clone(),
            args: probe.args.clone(),
            cwd: cwd.clone(),
            path_env: path_env.clone(),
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
        let probe = ProcessCommand {
            program: probe.program.clone(),
            args: probe.args.clone(),
            execution: command.execution.clone(),
            ..command.clone()
        };
        let output = runner.run(&probe)?;
        if output.status != 0 {
            return Err(RepoctlError::Environment(format!(
                "cache runtime probe `{}` failed",
                probe.program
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
                    fs::write(path, "unrelated")?;
                }
            }
            let error = collect_files(temp.path(), &GlobSet::empty(), &[], &[], 4)
                .expect_err("unmatched entries must count");
            assert!(error.to_string().contains("4 entries"));
        }
        Ok(())
    }

    #[test]
    fn test_should_bound_unmatched_directory_depth() -> Result<(), Box<dyn Error>> {
        let temp = tempfile::tempdir()?;
        let mut path = temp.path().to_path_buf();
        for _ in 0..=MAX_DEPTH {
            path.push("nested");
            fs::create_dir(&path)?;
        }
        assert!(collect_files(temp.path(), &GlobSet::empty(), &[], &[], 1000).is_err());
        Ok(())
    }
}
