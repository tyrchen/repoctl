//! Merge-base-aware Git ranges and NUL-safe local change discovery.

use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use repoctl_core::{ProcessCommand, RepoRelativePath, RepoctlError, TaskExecutionOptions};

use super::{GitProvider, cargo_workspace::FileVersions, process::run_bytes};

type ChangedFilesKey = (Option<PathBuf>, String, String);
type FileVersionsKey = (Option<PathBuf>, String, String, String);

/// Command-scoped memoizing wrapper around any [`GitProvider`].
///
/// Deduplicates identical `git diff` and `git show` queries across parallel `doctor` sections.
pub struct CachingGitProvider {
    inner: Arc<dyn GitProvider>,
    changed_files: Mutex<HashMap<ChangedFilesKey, Vec<RepoRelativePath>>>,
    file_versions: Mutex<HashMap<FileVersionsKey, Option<FileVersions>>>,
}

impl std::fmt::Debug for CachingGitProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CachingGitProvider").finish_non_exhaustive()
    }
}

impl CachingGitProvider {
    /// Creates a caching wrapper around `inner`.
    pub fn new(inner: Arc<dyn GitProvider>) -> Self {
        Self {
            inner,
            changed_files: Mutex::new(HashMap::new()),
            file_versions: Mutex::new(HashMap::new()),
        }
    }
}

impl GitProvider for CachingGitProvider {
    fn changed_files(
        &self,
        repo: Option<&Path>,
        base: &str,
        head: &str,
    ) -> Result<Vec<RepoRelativePath>, RepoctlError> {
        let key = (
            repo.map(Path::to_path_buf),
            base.to_string(),
            head.to_string(),
        );
        if let Ok(guard) = self.changed_files.lock()
            && let Some(cached) = guard.get(&key)
        {
            return Ok(cached.clone());
        }
        let result = self.inner.changed_files(repo, base, head)?;
        if let Ok(mut guard) = self.changed_files.lock() {
            guard.insert(key, result.clone());
        }
        Ok(result)
    }

    fn file_versions(
        &self,
        repo: Option<&Path>,
        base: &str,
        head: &str,
        path: &RepoRelativePath,
    ) -> Result<Option<FileVersions>, RepoctlError> {
        let key = (
            repo.map(Path::to_path_buf),
            base.to_string(),
            head.to_string(),
            path.to_string(),
        );
        if let Ok(guard) = self.file_versions.lock()
            && let Some(cached) = guard.get(&key)
        {
            return Ok(cached.clone());
        }
        let result = self.inner.file_versions(repo, base, head, path)?;
        if let Ok(mut guard) = self.file_versions.lock() {
            guard.insert(key, result.clone());
        }
        Ok(result)
    }
}

/// Local Git provider including both sides of renamed paths.
#[derive(Clone, Debug, Default)]
pub struct LocalGitProvider;

impl GitProvider for LocalGitProvider {
    fn changed_files(
        &self,
        repo: Option<&Path>,
        base: &str,
        head: &str,
    ) -> Result<Vec<RepoRelativePath>, RepoctlError> {
        let head = resolve(repo, head)?;
        let base = resolve(repo, base)?;
        let common = git(repo, &["merge-base", &base, &head])?;
        let common = std::str::from_utf8(&common)
            .map_err(|error| RepoctlError::Environment(error.to_string()))?
            .trim();
        parse_status(&git(
            repo,
            &[
                "diff",
                "--name-status",
                "-z",
                "--find-renames",
                common,
                &head,
                "--",
            ],
        )?)
    }

    fn file_versions(
        &self,
        repo: Option<&Path>,
        base: &str,
        head: &str,
        path: &RepoRelativePath,
    ) -> Result<Option<FileVersions>, RepoctlError> {
        let head = resolve(repo, head)?;
        let base = resolve(repo, base)?;
        let common = git(repo, &["merge-base", &base, &head])?;
        let common = std::str::from_utf8(&common)
            .map_err(|error| RepoctlError::Environment(error.to_string()))?
            .trim();
        Ok(Some(FileVersions {
            old: blob(repo, common, path)?,
            new: blob(repo, &head, path)?,
        }))
    }
}

/// A working-tree file against its `HEAD` version, for local (uncommitted) changes.
pub(super) fn local_file_versions(
    repo: &Path,
    path: &RepoRelativePath,
) -> Result<FileVersions, RepoctlError> {
    let has_head = git(Some(repo), &["rev-parse", "--verify", "--quiet", "HEAD"]).is_ok();
    Ok(FileVersions {
        old: if has_head {
            blob(Some(repo), "HEAD", path)?
        } else {
            None
        },
        new: std::fs::read_to_string(repo.join(path.as_str())).ok(),
    })
}

/// A file's content at `commit`, or `None` when the commit has no such file.
fn blob(
    repo: Option<&Path>,
    commit: &str,
    path: &RepoRelativePath,
) -> Result<Option<String>, RepoctlError> {
    let listed = git(
        repo,
        &["ls-tree", "--name-only", commit, "--", path.as_str()],
    )?;
    if listed.is_empty() {
        return Ok(None);
    }
    let bytes = git(repo, &["show", &format!("{commit}:{}", path.as_str())])?;
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|error| RepoctlError::Environment(format!("{path} is not UTF-8: {error}")))
}

/// Includes staged, unstaged, deleted and untracked files for local commands.
pub(super) fn local_changes(repo: Option<&Path>) -> Result<Vec<RepoRelativePath>, RepoctlError> {
    let bytes = git(
        repo,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    )?;
    let mut fields = bytes
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty());
    let mut paths = BTreeSet::new();
    while let Some(field) = fields.next() {
        let status = field
            .get(..2)
            .ok_or_else(|| RepoctlError::Environment("malformed git status".to_string()))?;
        let path = field
            .get(3..)
            .ok_or_else(|| RepoctlError::Environment("malformed git status path".to_string()))?;
        paths.insert(parse_path(path)?);
        if status.contains(&b'R') || status.contains(&b'C') {
            paths.insert(parse_path(fields.next().ok_or_else(|| {
                RepoctlError::Environment("missing rename source".to_string())
            })?)?);
        }
    }
    Ok(paths.into_iter().collect())
}

fn parse_status(bytes: &[u8]) -> Result<Vec<RepoRelativePath>, RepoctlError> {
    let mut fields = bytes
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty());
    let mut paths = BTreeSet::new();
    while let Some(status) = fields.next() {
        paths.insert(parse_path(fields.next().ok_or_else(|| {
            RepoctlError::Environment("missing diff path".to_string())
        })?)?);
        if status.starts_with(b"R") || status.starts_with(b"C") {
            paths.insert(parse_path(fields.next().ok_or_else(|| {
                RepoctlError::Environment("missing rename destination".to_string())
            })?)?);
        }
    }
    Ok(paths.into_iter().collect())
}

fn parse_path(bytes: &[u8]) -> Result<RepoRelativePath, RepoctlError> {
    let path = std::str::from_utf8(bytes)
        .map_err(|error| RepoctlError::Environment(format!("git path is not UTF-8: {error}")))?;
    RepoRelativePath::new(path).map_err(RepoctlError::diagnostic)
}

fn resolve(repo: Option<&Path>, reference: &str) -> Result<String, RepoctlError> {
    if reference.is_empty()
        || reference.len() > 256
        || reference.starts_with('-')
        || reference.bytes().any(|byte| byte.is_ascii_control())
    {
        return Err(RepoctlError::Environment(
            "invalid bounded git ref".to_string(),
        ));
    }
    let object = git(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{reference}^{{commit}}"),
        ],
    )?;
    Ok(std::str::from_utf8(&object)
        .map_err(|error| RepoctlError::Environment(error.to_string()))?
        .trim()
        .to_string())
}

fn git(repo: Option<&Path>, args: &[&str]) -> Result<Vec<u8>, RepoctlError> {
    let mut execution = TaskExecutionOptions::default();
    execution.max_output_bytes = 16_777_216;
    execution.timeout_seconds = 30;
    let command = ProcessCommand {
        program: "git".to_string(),
        args: args.iter().map(|arg| (*arg).to_string()).collect(),
        absolute_cwd: repo.map(Path::to_path_buf),
        execution,
        ..ProcessCommand::default()
    };
    let output = run_bytes(&command)?;
    if output.status != 0 {
        return Err(RepoctlError::Environment(format!(
            "git failed: {}",
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    Ok(output.stdout)
}
