//! Bounded cache decoding, content-addressed blob snapshots, and validated restoration.

use std::{
    collections::BTreeSet,
    fs,
    io::Write as _,
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};

use repoctl_core::{ProcessCommand, RepoRelativePath, RepoctlError};

use super::{
    Artifact, CACHE_VERSION, Entry, MAX_ARTIFACTS, MAX_ENTRY_BYTES, TEMP_ID, artifact_fingerprint,
    blobs_dir, bounded_read, relative, safe_path,
};

pub(super) fn read_entry(
    root: &Path,
    path: &Path,
    key: &str,
    command: &ProcessCommand,
) -> Option<Entry> {
    if !path.is_file() {
        return None;
    }
    let Ok(bytes) = bounded_read(path, MAX_ENTRY_BYTES) else {
        return None;
    };
    let Ok(entry) = serde_json::from_slice::<Entry>(&bytes) else {
        return None;
    };
    if entry.version != CACHE_VERSION
        || entry.key != key
        || entry.output.status != 0
        || entry.roots != command.execution.cache.outputs
        || entry.artifacts.len() > MAX_ARTIFACTS
    {
        return None;
    }
    if entry.output.stdout.len() > command.execution.max_output_bytes
        || entry.output.stderr.len() > command.execution.max_output_bytes
    {
        return None;
    }
    let blob_root = blobs_dir(root);
    let mut paths = BTreeSet::new();
    let mut total_bytes = 0_u64;
    for artifact in &entry.artifacts {
        if RepoRelativePath::new(artifact.path.as_str()).is_err()
            || !paths.insert(artifact.path.clone())
            || !entry
                .roots
                .iter()
                .any(|root| artifact.path.starts_with(root))
        {
            return None;
        }
        if artifact.directory {
            if artifact.size_bytes != 0 || artifact.digest != empty_digest() {
                return None;
            }
            continue;
        }
        if !is_valid_digest(&artifact.digest) {
            return None;
        }
        total_bytes = total_bytes.saturating_add(artifact.size_bytes);
        if total_bytes > MAX_ENTRY_BYTES as u64 {
            return None;
        }
        let blob_path = blob_root.join(&artifact.digest);
        if safe_path(root, &blob_path).is_err() {
            return None;
        }
        let Ok(blob_bytes) = bounded_read(&blob_path, MAX_ENTRY_BYTES) else {
            return None;
        };
        if blob_bytes.len() as u64 != artifact.size_bytes
            || blake3::hash(&blob_bytes).to_hex().as_str() != artifact.digest
        {
            return None;
        }
    }
    if entry.output.fingerprint.as_deref()
        != Some(artifact_fingerprint(key, &entry.artifacts).as_str())
    {
        return None;
    }
    let directories = entry
        .artifacts
        .iter()
        .filter(|artifact| artifact.directory)
        .map(|artifact| artifact.path.as_str())
        .collect::<BTreeSet<_>>();
    if entry.roots.iter().any(|root| !paths.contains(root)) {
        return None;
    }
    for artifact in &entry.artifacts {
        let mut parent = Path::new(artifact.path.as_str()).parent();
        while let Some(path) = parent {
            let path_str = path.to_str()?;
            if !entry.roots.iter().any(|root| {
                path_str == root.as_str()
                    || path_str
                        .strip_prefix(root.as_str())
                        .is_some_and(|rest| rest.starts_with('/'))
            }) {
                break;
            }
            if !directories.contains(path_str) {
                return None;
            }
            parent = path.parent();
        }
    }
    Some(entry)
}

pub(super) fn snapshot_artifacts(
    root: &Path,
    outputs: &[RepoRelativePath],
) -> Result<Vec<Artifact>, RepoctlError> {
    let mut artifacts = Vec::new();
    let mut staged_blobs: Vec<(String, Vec<u8>)> = Vec::new();
    let mut total_bytes = 0_usize;
    for output in outputs {
        let path = root.join(output.as_str());
        if !path.exists() {
            return Err(RepoctlError::Environment(format!(
                "declared cache output `{output}` is missing"
            )));
        }
        collect_artifacts(
            root,
            &path,
            &mut artifacts,
            &mut staged_blobs,
            &mut total_bytes,
            0,
        )?;
    }
    let blob_root = blobs_dir(root);
    safe_path(root, &blob_root)?;
    if !staged_blobs.is_empty() {
        fs::create_dir_all(&blob_root)
            .map_err(|source| RepoctlError::io(blob_root.display().to_string(), source))?;
        safe_path(root, &blob_root)?;
        for (digest, bytes) in staged_blobs {
            write_blob_if_absent(root, &blob_root, &digest, &bytes)?;
        }
    }
    artifacts.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(artifacts)
}

fn collect_artifacts(
    root: &Path,
    path: &Path,
    artifacts: &mut Vec<Artifact>,
    staged_blobs: &mut Vec<(String, Vec<u8>)>,
    total_bytes: &mut usize,
    depth: u32,
) -> Result<(), RepoctlError> {
    safe_path(root, path)?;
    if depth > 64 {
        return Err(RepoctlError::Environment(
            "cache artifacts exceed 64 directory levels".to_string(),
        ));
    }
    if artifacts.len() >= MAX_ARTIFACTS {
        return Err(RepoctlError::Environment(
            "too many cache artifacts".to_string(),
        ));
    }
    if path.is_dir() {
        artifacts.push(Artifact {
            path: relative(root, path)?,
            digest: empty_digest().to_string(),
            size_bytes: 0,
            executable: false,
            directory: true,
        });
        for entry in fs::read_dir(path)
            .map_err(|source| RepoctlError::io(path.display().to_string(), source))?
        {
            let entry =
                entry.map_err(|source| RepoctlError::io(path.display().to_string(), source))?;
            collect_artifacts(
                root,
                &entry.path(),
                artifacts,
                staged_blobs,
                total_bytes,
                depth.saturating_add(1),
            )?;
        }
    } else {
        let bytes = bounded_read(path, MAX_ENTRY_BYTES)?;
        *total_bytes = total_bytes.saturating_add(bytes.len());
        if *total_bytes > MAX_ENTRY_BYTES {
            return Err(RepoctlError::Environment(
                "cache artifacts exceed 64 MiB".to_string(),
            ));
        }
        let digest = blake3::hash(&bytes).to_hex().to_string();
        let size_bytes = bytes.len() as u64;
        staged_blobs.push((digest.clone(), bytes));
        artifacts.push(Artifact {
            path: relative(root, path)?,
            digest,
            size_bytes,
            executable: executable(path)?,
            directory: false,
        });
    }
    Ok(())
}

fn write_blob_if_absent(
    root: &Path,
    blob_root: &Path,
    digest: &str,
    bytes: &[u8],
) -> Result<(), RepoctlError> {
    let target = blob_root.join(digest);
    safe_path(root, &target)?;
    if target.is_file() {
        return Ok(());
    }
    let temp: PathBuf = blob_root.join(format!(
        ".{}-{}.blob.tmp",
        std::process::id(),
        TEMP_ID.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .map_err(|source| RepoctlError::io(temp.display().to_string(), source))?;
    file.write_all(bytes)
        .map_err(|source| RepoctlError::io(temp.display().to_string(), source))?;
    file.sync_all()
        .map_err(|source| RepoctlError::io(temp.display().to_string(), source))?;
    if let Err(source) = fs::rename(&temp, &target) {
        let _ = fs::remove_file(&temp);
        // Another concurrent worker may have materialized the same content-addressed blob.
        if target.is_file() {
            return Ok(());
        }
        return Err(RepoctlError::io(target.display().to_string(), source));
    }
    Ok(())
}

pub(super) fn restore(root: &Path, entry: &Entry) -> Result<(), RepoctlError> {
    let blob_root = blobs_dir(root);
    for output in &entry.roots {
        safe_path(root, &root.join(output.as_str()))?;
    }
    for artifact in &entry.artifacts {
        safe_path(root, &root.join(artifact.path.as_str()))?;
    }
    for output in &entry.roots {
        let path = root.join(output.as_str());
        if path.is_dir() {
            fs::remove_dir_all(&path)
                .map_err(|source| RepoctlError::io(path.display().to_string(), source))?;
        } else if path.exists() {
            fs::remove_file(&path)
                .map_err(|source| RepoctlError::io(path.display().to_string(), source))?;
        }
    }
    for output in &entry.roots {
        if !entry
            .artifacts
            .iter()
            .any(|artifact| artifact.path == *output)
        {
            let path = root.join(output.as_str());
            fs::create_dir_all(&path)
                .map_err(|source| RepoctlError::io(path.display().to_string(), source))?;
        }
    }
    for artifact in &entry.artifacts {
        let path = root.join(artifact.path.as_str());
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|source| RepoctlError::io(parent.display().to_string(), source))?;
        }
        if artifact.directory {
            fs::create_dir_all(&path)
                .map_err(|source| RepoctlError::io(path.display().to_string(), source))?;
            continue;
        }
        let blob_path = blob_root.join(&artifact.digest);
        safe_path(root, &blob_path)?;
        let bytes = bounded_read(&blob_path, MAX_ENTRY_BYTES)?;
        fs::write(&path, &bytes)
            .map_err(|source| RepoctlError::io(path.display().to_string(), source))?;
        set_executable(&path, artifact.executable)?;
    }
    Ok(())
}

pub(super) fn is_valid_digest(digest: &str) -> bool {
    digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn empty_digest() -> String {
    blake3::hash(b"").to_hex().to_string()
}

#[cfg(unix)]
fn executable(path: &Path) -> Result<bool, RepoctlError> {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path)
        .map(|m| m.permissions().mode() & 0o111 != 0)
        .map_err(|source| RepoctlError::io(path.display().to_string(), source))
}
#[cfg(not(unix))]
fn executable(_path: &Path) -> Result<bool, RepoctlError> {
    Ok(false)
}
#[cfg(unix)]
fn set_executable(path: &Path, enabled: bool) -> Result<(), RepoctlError> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(
        path,
        fs::Permissions::from_mode(if enabled { 0o755 } else { 0o644 }),
    )
    .map_err(|source| RepoctlError::io(path.display().to_string(), source))
}
#[cfg(not(unix))]
fn set_executable(_path: &Path, _enabled: bool) -> Result<(), RepoctlError> {
    Ok(())
}
