//! Managed Git and coding-agent hook installer (`repoctl hooks install`).

use std::{fs, path::Path};

use repoctl_core::{
    Diagnostic, FileOperation, HooksInstallReport, HooksInstallRequest, RepoRelativePath,
    RepoctlError,
};

use crate::locate_repo_path;

const MANAGED_MARKER: &str = "Managed by repoctl hooks install";

const PRE_COMMIT_SCRIPT: &str = r#"#!/usr/bin/env sh
# Managed by repoctl hooks install — safe to re-run `repoctl hooks install`.
set -eu

exec repoctl inspect guard --scope changed --diff-only --fail-on error
"#;

const PRE_PUSH_SCRIPT: &str = r#"#!/usr/bin/env sh
# Managed by repoctl hooks install — safe to re-run `repoctl hooks install`.
set -eu

repoctl doctor --agent
repoctl verify --check-only
"#;

const AGENT_PRE_EDIT_SCRIPT: &str = r#"#!/usr/bin/env sh
# Managed by repoctl hooks install — PreToolUse path authorization helper.
set -eu

if [ "$#" -gt 0 ]; then
  exec repoctl guard edit --enforce-editable "$@"
fi

if command -v python3 >/dev/null 2>&1; then
  TARGET="$(python3 -c 'import json,sys
data = json.load(sys.stdin)
ti = data.get("tool_input") or {}
print(ti.get("file_path") or ti.get("path") or ti.get("Path") or "")
' 2>/dev/null || true)"
  if [ -n "$TARGET" ]; then
    exec repoctl guard edit --enforce-editable "$TARGET"
  fi
fi
"#;

const AGENT_HOOKS_JSON: &str = r#"{
  "_comment": "Managed by repoctl hooks install — wire into your coding agent PreToolUse / Stop hooks.",
  "hooks": {
    "PreToolUse": [
      {
        "matcher": "Edit|Write",
        "command": ".repoctl/hooks/pre-edit-guard.sh"
      }
    ],
    "Stop": [
      {
        "command": "repoctl doctor --agent && repoctl verify --check-only"
      }
    ]
  }
}
"#;

pub(crate) fn install_hooks(
    request: HooksInstallRequest,
) -> Result<HooksInstallReport, RepoctlError> {
    let root = locate_repo_path(request.repo.as_deref())?;
    let install_git = request.git || !request.agent;
    let install_agent = request.agent;

    let mut operations = Vec::new();
    let mut diagnostics = Vec::new();

    if install_git {
        let git_dir = root.join(".git");
        if !git_dir.is_dir() {
            diagnostics.push(
                Diagnostic::error(
                    "hooks.git.missing",
                    "cannot install git hooks because `.git/` directory does not exist",
                )
                .with_help("initialize git first (`git init`) or pass `--agent`"),
            );
        } else {
            plan_or_write_hook(
                &root,
                ".git/hooks/pre-commit",
                PRE_COMMIT_SCRIPT,
                true,
                request.force,
                request.dry_run,
                &mut operations,
                &mut diagnostics,
            )?;
            plan_or_write_hook(
                &root,
                ".git/hooks/pre-push",
                PRE_PUSH_SCRIPT,
                true,
                request.force,
                request.dry_run,
                &mut operations,
                &mut diagnostics,
            )?;
        }
    }

    if install_agent {
        plan_or_write_hook(
            &root,
            ".repoctl/hooks/pre-edit-guard.sh",
            AGENT_PRE_EDIT_SCRIPT,
            true,
            request.force,
            request.dry_run,
            &mut operations,
            &mut diagnostics,
        )?;
        plan_or_write_hook(
            &root,
            ".repoctl/hooks/agent-hooks.json",
            AGENT_HOOKS_JSON,
            false,
            request.force,
            request.dry_run,
            &mut operations,
            &mut diagnostics,
        )?;
    }

    Ok(HooksInstallReport {
        dry_run: request.dry_run,
        operations,
        diagnostics,
    })
}

#[allow(clippy::too_many_arguments)]
fn plan_or_write_hook(
    root: &Path,
    relative: &str,
    content: &str,
    executable: bool,
    force: bool,
    dry_run: bool,
    operations: &mut Vec<FileOperation>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<(), RepoctlError> {
    let rel = RepoRelativePath::new(relative).map_err(RepoctlError::diagnostic)?;
    let target = root.join(relative);
    if target.exists() {
        let existing = fs::read_to_string(&target).unwrap_or_default();
        if !existing.contains(MANAGED_MARKER) && !force {
            diagnostics.push(
                Diagnostic::error(
                    "hooks.unmanaged_exists",
                    format!("refusing to overwrite existing unmanaged hook `{relative}`"),
                )
                .with_path(relative)
                .with_help("merge manually or rerun with `--force` to overwrite"),
            );
            return Ok(());
        }
    }
    if !dry_run {
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .map_err(|source| RepoctlError::io(parent.display().to_string(), source))?;
        }
        fs::write(&target, content)
            .map_err(|source| RepoctlError::io(target.display().to_string(), source))?;
        if executable {
            set_executable(&target)?;
        }
    }
    operations.push(FileOperation {
        path: rel,
        operation: if dry_run {
            "plan-hook".to_string()
        } else {
            "write-hook".to_string()
        },
        content: None,
    });
    Ok(())
}

#[cfg(unix)]
fn set_executable(path: &Path) -> Result<(), RepoctlError> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))
        .map_err(|source| RepoctlError::io(path.display().to_string(), source))
}

#[cfg(not(unix))]
fn set_executable(_path: &Path) -> Result<(), RepoctlError> {
    Ok(())
}
