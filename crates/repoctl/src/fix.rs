//! Automated repository fixes (`repoctl fix`) for package privacy, undeclared dependencies,
//! and generated agent skills.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
};

use repoctl_core::{
    Diagnostic, DiscoverRequest, EdgeKind, FixAction, FixKind, FixReport, FixRequest,
    ProjectManifest, RepoRelativePath, RepoSnapshot, RepoctlError, SkillsFacadeRequest, Visibility,
    WorkspaceLanguage,
};
use serde_json::Value;
use toml_edit::{DocumentMut, Item, value};

use crate::Repoctl;

pub(crate) fn run_fix(facade: &Repoctl, request: FixRequest) -> Result<FixReport, RepoctlError> {
    let selected: BTreeSet<FixKind> = if request.only.is_empty() {
        [FixKind::Privacy, FixKind::Deps, FixKind::Skills]
            .into_iter()
            .collect()
    } else {
        request.only.iter().copied().collect()
    };

    let snapshot = facade.discover(DiscoverRequest {
        repo: request.repo.clone(),
    })?;

    let mut actions = Vec::new();
    let mut diagnostics = Vec::new();

    if selected.contains(&FixKind::Privacy) {
        fix_package_privacy(&snapshot, request.dry_run, &mut actions, &mut diagnostics)?;
    }

    if selected.contains(&FixKind::Deps) {
        fix_undeclared_dependencies(&snapshot, request.dry_run, &mut actions, &mut diagnostics)?;
    }

    if selected.contains(&FixKind::Skills) {
        let skills_report = if request.dry_run {
            facade.skills().diff(SkillsFacadeRequest {
                repo: request.repo,
                sync: false,
                dry_run: true,
            })?
        } else {
            facade.skills().sync(SkillsFacadeRequest {
                repo: request.repo,
                sync: true,
                dry_run: false,
            })?
        };
        for diff in skills_report.diffs {
            actions.push(FixAction {
                kind: FixKind::Skills,
                path: diff.path,
                summary: if diff.current_exists {
                    "update generated agent skill".to_string()
                } else {
                    "create missing generated agent skill".to_string()
                },
                applied: !request.dry_run,
            });
        }
        diagnostics.extend(skills_report.diagnostics);
    }

    Ok(FixReport {
        dry_run: request.dry_run,
        actions,
        diagnostics,
    })
}

fn fix_package_privacy(
    snapshot: &RepoSnapshot,
    dry_run: bool,
    actions: &mut Vec<FixAction>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<(), RepoctlError> {
    for project in &snapshot.projects {
        if project.visibility == Visibility::Public {
            continue;
        }
        for workspace in &project.workspaces {
            let Ok(rel) = project.path.join_project(&workspace.manifest) else {
                continue;
            };
            let abs = snapshot.root.join(&rel);
            if !abs.is_file() {
                continue;
            }
            let Ok(text) = fs::read_to_string(abs.as_std_path()) else {
                continue;
            };
            match workspace.language {
                WorkspaceLanguage::Rust => {
                    let Ok(mut doc) = text.parse::<DocumentMut>() else {
                        diagnostics.push(
                            Diagnostic::warning(
                                "fix.privacy.parse_failed",
                                format!("could not parse `{rel}` as TOML"),
                            )
                            .with_path(rel.as_str()),
                        );
                        continue;
                    };
                    let Some(package) = doc.get_mut("package").and_then(Item::as_table_like_mut)
                    else {
                        continue;
                    };
                    let is_private = match package.get("publish") {
                        Some(item) if item.as_bool() == Some(false) => true,
                        Some(item) => item.as_array().is_some_and(|arr| arr.is_empty()),
                        None => false,
                    };
                    if !is_private {
                        package.insert("publish", value(false));
                        if !dry_run {
                            fs::write(abs.as_std_path(), doc.to_string()).map_err(|source| {
                                RepoctlError::io(abs.as_str().to_string(), source)
                            })?;
                        }
                        actions.push(FixAction {
                            kind: FixKind::Privacy,
                            path: rel,
                            summary: format!(
                                "set `publish = false` in non-public Rust crate for `{}`",
                                project.name
                            ),
                            applied: !dry_run,
                        });
                    }
                }
                WorkspaceLanguage::TypeScript => {
                    let Ok(mut doc) = serde_json::from_str::<Value>(&text) else {
                        diagnostics.push(
                            Diagnostic::warning(
                                "fix.privacy.parse_failed",
                                format!("could not parse `{rel}` as JSON"),
                            )
                            .with_path(rel.as_str()),
                        );
                        continue;
                    };
                    let Some(map) = doc.as_object_mut() else {
                        continue;
                    };
                    if map.get("private").and_then(Value::as_bool) != Some(true) {
                        map.insert("private".to_string(), Value::Bool(true));
                        if !dry_run {
                            let mut rendered =
                                serde_json::to_string_pretty(&doc).map_err(|error| {
                                    RepoctlError::Internal(format!(
                                        "failed to serialize `{rel}`: {error}"
                                    ))
                                })?;
                            rendered.push('\n');
                            fs::write(abs.as_std_path(), rendered).map_err(|source| {
                                RepoctlError::io(abs.as_str().to_string(), source)
                            })?;
                        }
                        actions.push(FixAction {
                            kind: FixKind::Privacy,
                            path: rel,
                            summary: format!(
                                "set `\"private\": true` in non-public Node package for `{}`",
                                project.name
                            ),
                            applied: !dry_run,
                        });
                    }
                }
                WorkspaceLanguage::Python | WorkspaceLanguage::Proto | WorkspaceLanguage::Iac => {}
            }
        }
    }
    Ok(())
}

fn fix_undeclared_dependencies(
    snapshot: &RepoSnapshot,
    dry_run: bool,
    actions: &mut Vec<FixAction>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<(), RepoctlError> {
    let by_node: BTreeMap<String, &ProjectManifest> = snapshot
        .projects
        .iter()
        .map(|project| (project.node_id(), project))
        .collect();
    let mut missing_by_project: BTreeMap<RepoRelativePath, BTreeSet<String>> = BTreeMap::new();

    for edge in &snapshot.graph.edges {
        if !matches!(
            edge.kind,
            EdgeKind::DependsOnProject
                | EdgeKind::UsesFrameworkFacade
                | EdgeKind::UsesFrameworkInternal
                | EdgeKind::UsesFoundationClient
                | EdgeKind::UsesFoundationInternal
                | EdgeKind::UsesCoreInfraModule
                | EdgeKind::UsesCoreInfraInternalModule
        ) {
            continue;
        }
        let Some(source) = by_node.get(&edge.from) else {
            continue;
        };
        let Some(target) = by_node.get(&edge.to) else {
            continue;
        };
        if source.name == target.name {
            continue;
        }
        let declared = source.depends_on.iter().any(|dep| {
            matches!(
                &dep.target,
                repoctl_core::DependencyTarget::Project(name) if *name == target.name
            )
        });
        if !declared {
            missing_by_project
                .entry(source.source.clone())
                .or_default()
                .insert(target.name.to_string());
        }
    }

    for (manifest_rel, missing) in missing_by_project {
        if missing.is_empty() {
            continue;
        }
        let abs = snapshot.root.join(&manifest_rel);
        let Ok(original) = fs::read_to_string(abs.as_std_path()) else {
            diagnostics.push(
                Diagnostic::warning(
                    "fix.deps.read_failed",
                    format!("could not read `{manifest_rel}`"),
                )
                .with_path(manifest_rel.as_str()),
            );
            continue;
        };
        let missing_list: Vec<String> = missing.into_iter().collect();
        let updated = insert_depends_on_yaml(&original, &missing_list);
        if !dry_run {
            fs::write(abs.as_std_path(), updated)
                .map_err(|source| RepoctlError::io(abs.as_str().to_string(), source))?;
        }
        actions.push(FixAction {
            kind: FixKind::Deps,
            path: manifest_rel,
            summary: format!("add `{}` to `depends_on`", missing_list.join(", ")),
            applied: !dry_run,
        });
    }
    Ok(())
}

/// Inserts missing dependency entries into a `project.yaml` document while preserving comments and
/// formatting for the rest of the file.
fn insert_depends_on_yaml(content: &str, additions: &[String]) -> String {
    let lines: Vec<&str> = content.lines().collect();
    if let Some(idx) = lines
        .iter()
        .position(|line| line.trim_start().starts_with("depends_on:") && !line.starts_with(' '))
    {
        let header = lines[idx].trim();
        let mut out = Vec::with_capacity(lines.len() + additions.len() + 1);
        if header == "depends_on: []" {
            out.extend(lines[..idx].iter().copied().map(str::to_string));
            out.push("depends_on:".to_string());
            for item in additions {
                out.push(format!("  - {item}"));
            }
            out.extend(lines[idx + 1..].iter().copied().map(str::to_string));
        } else if let Some(inner) = header
            .strip_prefix("depends_on:")
            .map(str::trim)
            .and_then(|v| v.strip_prefix('['))
            .and_then(|v| v.strip_suffix(']'))
        {
            out.extend(lines[..idx].iter().copied().map(str::to_string));
            out.push("depends_on:".to_string());
            for existing in inner.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                out.push(format!("  - {existing}"));
            }
            for item in additions {
                out.push(format!("  - {item}"));
            }
            out.extend(lines[idx + 1..].iter().copied().map(str::to_string));
        } else {
            // Multi-line YAML sequence under `depends_on:`.
            let mut insert_at = idx + 1;
            while insert_at < lines.len() {
                let candidate = lines[insert_at];
                if candidate.starts_with(' ')
                    || candidate.starts_with('\t')
                    || candidate.trim().is_empty()
                {
                    insert_at += 1;
                } else {
                    break;
                }
            }
            out.extend(lines[..insert_at].iter().copied().map(str::to_string));
            for item in additions {
                out.push(format!("  - {item}"));
            }
            out.extend(lines[insert_at..].iter().copied().map(str::to_string));
        }
        let mut joined = out.join("\n");
        joined.push('\n');
        return joined;
    }

    let mut out = content.trim_end_matches('\n').to_string();
    out.push_str("\ndepends_on:\n");
    for item in additions {
        out.push_str(&format!("  - {item}\n"));
    }
    out
}
