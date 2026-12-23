//! Merge-base-aware Git ranges, NUL-safe local change discovery, diff-hunk parsing, and
//! singleflight query memoization.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    hash::Hash,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};

use repoctl_core::{ProcessCommand, RepoRelativePath, RepoctlError, TaskExecutionOptions};

use super::{GitProvider, cargo_workspace::FileVersions, process::run_bytes};

type ChangedFilesKey = (Option<PathBuf>, String, String);
type FileVersionsKey = (Option<PathBuf>, String, String, String);
type LocalFileVersionsKey = (PathBuf, String);
type DiffAddedLinesKey = (Option<PathBuf>, Option<String>, Option<String>);
type DiffAddedLinesMap = BTreeMap<RepoRelativePath, BTreeSet<u32>>;

type SingleflightSlot<V> = Arc<OnceLock<Result<V, String>>>;

/// Per-key singleflight cache preventing concurrent `doctor` threads from spawning duplicate Git
/// processes on the same query.
struct SingleflightMap<K, V> {
    slots: Mutex<HashMap<K, SingleflightSlot<V>>>,
}

impl<K, V> Default for SingleflightMap<K, V> {
    fn default() -> Self {
        Self {
            slots: Mutex::new(HashMap::new()),
        }
    }
}

impl<K: Eq + Hash, V: Clone> SingleflightMap<K, V> {
    fn get_or_try_init<F>(&self, key: K, compute: F) -> Result<V, RepoctlError>
    where
        F: FnOnce() -> Result<V, RepoctlError>,
    {
        let slot = {
            let mut guard = self.slots.lock().map_err(|_| {
                RepoctlError::Internal("git singleflight lock poisoned".to_string())
            })?;
            Arc::clone(guard.entry(key).or_default())
        };
        let outcome = slot.get_or_init(|| compute().map_err(|error| error.to_string()));
        outcome.clone().map_err(RepoctlError::Environment)
    }
}

/// Command-scoped singleflight memoizing wrapper around any [`GitProvider`].
///
/// Deduplicates identical `git diff`, `git show`, and `git status` queries across parallel
/// `doctor` sections, even when multiple threads race on the first miss.
pub struct CachingGitProvider {
    inner: Arc<dyn GitProvider>,
    changed_files: SingleflightMap<ChangedFilesKey, Vec<RepoRelativePath>>,
    file_versions: SingleflightMap<FileVersionsKey, Option<FileVersions>>,
    local_changed_files: SingleflightMap<Option<PathBuf>, Vec<RepoRelativePath>>,
    local_file_versions: SingleflightMap<LocalFileVersionsKey, Option<FileVersions>>,
    diff_added_lines: SingleflightMap<DiffAddedLinesKey, DiffAddedLinesMap>,
}

impl std::fmt::Debug for CachingGitProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CachingGitProvider").finish_non_exhaustive()
    }
}

impl CachingGitProvider {
    /// Creates a singleflight caching wrapper around `inner`.
    pub fn new(inner: Arc<dyn GitProvider>) -> Self {
        Self {
            inner,
            changed_files: SingleflightMap::default(),
            file_versions: SingleflightMap::default(),
            local_changed_files: SingleflightMap::default(),
            local_file_versions: SingleflightMap::default(),
            diff_added_lines: SingleflightMap::default(),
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
        self.changed_files
            .get_or_try_init(key, || self.inner.changed_files(repo, base, head))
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
        self.file_versions
            .get_or_try_init(key, || self.inner.file_versions(repo, base, head, path))
    }

    fn local_changed_files(
        &self,
        repo: Option<&Path>,
    ) -> Result<Vec<RepoRelativePath>, RepoctlError> {
        let key = repo.map(Path::to_path_buf);
        self.local_changed_files
            .get_or_try_init(key, || self.inner.local_changed_files(repo))
    }

    fn local_file_versions(
        &self,
        repo: &Path,
        path: &RepoRelativePath,
    ) -> Result<Option<FileVersions>, RepoctlError> {
        let key = (repo.to_path_buf(), path.to_string());
        self.local_file_versions
            .get_or_try_init(key, || self.inner.local_file_versions(repo, path))
    }

    fn diff_added_lines(
        &self,
        repo: Option<&Path>,
        base: Option<&str>,
        head: Option<&str>,
    ) -> Result<DiffAddedLinesMap, RepoctlError> {
        let key = (
            repo.map(Path::to_path_buf),
            base.map(str::to_string),
            head.map(str::to_string),
        );
        self.diff_added_lines
            .get_or_try_init(key, || self.inner.diff_added_lines(repo, base, head))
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

    fn local_changed_files(
        &self,
        repo: Option<&Path>,
    ) -> Result<Vec<RepoRelativePath>, RepoctlError> {
        local_changes(repo)
    }

    fn local_file_versions(
        &self,
        repo: &Path,
        path: &RepoRelativePath,
    ) -> Result<Option<FileVersions>, RepoctlError> {
        Ok(Some(local_file_versions(repo, path)?))
    }

    fn diff_added_lines(
        &self,
        repo: Option<&Path>,
        base: Option<&str>,
        head: Option<&str>,
    ) -> Result<DiffAddedLinesMap, RepoctlError> {
        diff_added_lines(repo, base, head)
    }
}

/// Computes 1-based added/modified line numbers per file for either a `merge-base..head` range or
/// the local working tree (including untracked files).
pub(super) fn diff_added_lines(
    repo: Option<&Path>,
    base: Option<&str>,
    head: Option<&str>,
) -> Result<DiffAddedLinesMap, RepoctlError> {
    let mut map = match (base, head) {
        (Some(base), Some(head)) => {
            let head = resolve(repo, head)?;
            let base = resolve(repo, base)?;
            let common = git(repo, &["merge-base", &base, &head])?;
            let common = std::str::from_utf8(&common)
                .map_err(|error| RepoctlError::Environment(error.to_string()))?
                .trim();
            let raw = git(
                repo,
                &[
                    "diff",
                    "-U0",
                    "--no-color",
                    "--no-renames",
                    common,
                    &head,
                    "--",
                ],
            )?;
            parse_unified_diff_added_lines(&raw)
        }
        (None, None) => {
            let has_head = git(repo, &["rev-parse", "--verify", "--quiet", "HEAD"]).is_ok();
            let mut result = if has_head {
                let raw = git(
                    repo,
                    &["diff", "-U0", "--no-color", "--no-renames", "HEAD", "--"],
                )?;
                parse_unified_diff_added_lines(&raw)
            } else {
                BTreeMap::new()
            };
            // Include all lines of untracked files so new files are fully checked under
            // --diff-only.
            if let Some(root) = repo {
                let untracked = git(
                    Some(root),
                    &["ls-files", "--others", "--exclude-standard", "-z"],
                )?;
                for raw_path in untracked.split(|byte| *byte == 0).filter(|s| !s.is_empty()) {
                    if let Ok(rel) = parse_path(raw_path)
                        && let Ok(text) = std::fs::read_to_string(root.join(rel.as_str()))
                    {
                        let count = u32::try_from(text.lines().count().max(1)).unwrap_or(u32::MAX);
                        let lines = result.entry(rel).or_default();
                        for line in 1..=count {
                            lines.insert(line);
                        }
                    }
                }
            }
            result
        }
        _ => {
            return Err(RepoctlError::Environment(
                "both --base and --head are required for a git diff range".to_string(),
            ));
        }
    };
    map.retain(|_, lines| !lines.is_empty());
    Ok(map)
}

/// Parses `git diff -U0 --no-color` output and returns 1-based line numbers added/modified on the
/// new side of each hunk.
pub(crate) fn parse_unified_diff_added_lines(bytes: &[u8]) -> DiffAddedLinesMap {
    let text = String::from_utf8_lossy(bytes);
    let mut map: DiffAddedLinesMap = BTreeMap::new();
    let mut current_file: Option<RepoRelativePath> = None;

    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("+++ ") {
            if rest == "/dev/null" {
                current_file = None;
            } else {
                let cleaned = rest.strip_prefix("b/").unwrap_or(rest).trim_matches('"');
                current_file = RepoRelativePath::new(cleaned.to_string()).ok();
            }
            continue;
        }
        if let Some(file) = &current_file
            && line.starts_with("@@ ")
            && let Some(plus_part) = line.split(" +").nth(1)
            && let Some(range) = plus_part.split([' ', '@']).next()
        {
            let (start_str, count_str) =
                range.split_once(',').map_or((range, "1"), |(s, c)| (s, c));
            if let (Ok(start), Ok(count)) = (start_str.parse::<u32>(), count_str.parse::<u32>())
                && count > 0
            {
                let lines = map.entry(file.clone()).or_default();
                for offset in 0..count {
                    if let Some(line_no) = start.checked_add(offset) {
                        lines.insert(line_no);
                    }
                }
            }
        }
    }
    map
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
