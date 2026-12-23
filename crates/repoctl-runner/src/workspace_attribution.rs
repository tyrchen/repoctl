//! Attribution of repository-root pnpm and uv workspace lockfile/manifest changes to affected
//! projects.
//!
//! Changes that affect workspace-wide settings, root importers, or unparsable files return
//! `None` so callers conservatively fall back to repo-wide impact.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

use repoctl_core::{ProjectManifest, ProjectName, RepoRelativePath};
use serde_json::{Map, Value};
use toml_edit::{DocumentMut, Item};

use crate::cargo_workspace::FileVersions;

/// Repository-relative path of the root pnpm lockfile.
pub(super) const PNPM_LOCK: &str = "pnpm-lock.yaml";
/// Repository-relative path of the root pnpm workspace manifest.
pub(super) const PNPM_WORKSPACE: &str = "pnpm-workspace.yaml";
/// Repository-relative path of the root uv lockfile.
pub(super) const UV_LOCK: &str = "uv.lock";
/// Repository-relative path of the root Python workspace manifest.
pub(super) const ROOT_PYPROJECT: &str = "pyproject.toml";

/// Attributes a changed root pnpm file (`pnpm-lock.yaml` or `pnpm-workspace.yaml`) to the
/// projects its changed packages or members reach.
pub(super) fn pnpm_affected_projects(
    projects: &[ProjectManifest],
    file: &str,
    versions: &FileVersions,
) -> Option<BTreeSet<ProjectName>> {
    let directories = match file {
        PNPM_LOCK => pnpm_lock_change(versions)?,
        PNPM_WORKSPACE => pnpm_workspace_change(versions)?,
        _ => return None,
    };
    owning_projects(projects, &directories)
}

/// Attributes a changed root uv file (`uv.lock` or `pyproject.toml`) to the projects its changed
/// packages or members reach.
pub(super) fn uv_affected_projects(
    projects: &[ProjectManifest],
    file: &str,
    versions: &FileVersions,
) -> Option<BTreeSet<ProjectName>> {
    let directories = match file {
        UV_LOCK => uv_lock_change(versions)?,
        ROOT_PYPROJECT => uv_manifest_change(versions)?,
        _ => return None,
    };
    owning_projects(projects, &directories)
}

fn pnpm_lock_change(versions: &FileVersions) -> Option<BTreeSet<String>> {
    let old: Value = serde_norway::from_str(versions.old.as_deref()?).ok()?;
    let new: Value = serde_norway::from_str(versions.new.as_deref()?).ok()?;
    if strip_pnpm_attributable(&old) != strip_pnpm_attributable(&new) {
        return None;
    }
    let old_importers = pnpm_importers(&old)?;
    let new_importers = pnpm_importers(&new)?;
    if old_importers.get(".") != new_importers.get(".") {
        return None;
    }

    let mut affected_importers = BTreeSet::new();
    for key in old_importers.keys().chain(new_importers.keys()) {
        if old_importers.get(key) != new_importers.get(key) {
            if key == "." {
                return None;
            }
            affected_importers.insert(key.clone());
        }
    }

    let old_graph = PnpmLockGraph::from_doc(&old);
    let new_graph = PnpmLockGraph::from_doc(&new);
    let changed_packages = changed_map_keys(&old_graph.nodes, &new_graph.nodes);

    let mut visited = BTreeSet::new();
    let mut queue = VecDeque::from_iter(changed_packages);
    while let Some(key) = queue.pop_front() {
        if !visited.insert(key.clone()) {
            continue;
        }
        for graph in [&old_graph, &new_graph] {
            if let Some(importers) = graph.importers_by_pkg.get(&key) {
                for importer in importers {
                    if importer == "." {
                        return None;
                    }
                    affected_importers.insert(importer.clone());
                }
            }
            if let Some(dependents) = graph.dependents.get(&key) {
                for dependent in dependents {
                    if !visited.contains(dependent) {
                        queue.push_back(dependent.clone());
                    }
                }
            }
        }
    }
    Some(affected_importers)
}

fn strip_pnpm_attributable(doc: &Value) -> Value {
    let mut cloned = doc.clone();
    if let Some(obj) = cloned.as_object_mut() {
        obj.remove("importers");
        obj.remove("packages");
        obj.remove("snapshots");
    }
    cloned
}

fn pnpm_importers(doc: &Value) -> Option<&Map<String, Value>> {
    doc.get("importers")?.as_object()
}

struct PnpmLockGraph {
    nodes: BTreeMap<String, Value>,
    dependents: HashMap<String, BTreeSet<String>>,
    importers_by_pkg: HashMap<String, BTreeSet<String>>,
}

impl PnpmLockGraph {
    fn from_doc(doc: &Value) -> Self {
        let mut nodes = BTreeMap::new();
        let mut dependents: HashMap<String, BTreeSet<String>> = HashMap::new();
        let mut importers_by_pkg: HashMap<String, BTreeSet<String>> = HashMap::new();

        // Collect package & snapshot entries; pnpm v9 places dependency edges in `snapshots`,
        // while pnpm v6 places them in `packages`.
        for section in ["packages", "snapshots"] {
            if let Some(map) = doc.get(section).and_then(Value::as_object) {
                for (key, value) in map {
                    let normalized = normalize_pnpm_key(key);
                    nodes.insert(format!("{section}:{normalized}"), value.clone());
                    for dep_section in ["dependencies", "optionalDependencies"] {
                        if let Some(deps) = value.get(dep_section).and_then(Value::as_object) {
                            for (dep_name, dep_ver) in deps {
                                if let Some(ver) = dep_ver.as_str() {
                                    for candidate in pnpm_dep_candidates(dep_name, ver) {
                                        dependents
                                            .entry(candidate)
                                            .or_default()
                                            .insert(format!("{section}:{normalized}"));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        if let Some(importers) = doc.get("importers").and_then(Value::as_object) {
            for (importer, value) in importers {
                for dep_section in ["dependencies", "devDependencies", "optionalDependencies"] {
                    if let Some(deps) = value.get(dep_section).and_then(Value::as_object) {
                        for (dep_name, dep_entry) in deps {
                            let ver = dep_entry
                                .as_str()
                                .or_else(|| dep_entry.get("version").and_then(Value::as_str));
                            if let Some(ver) = ver {
                                for candidate in pnpm_dep_candidates(dep_name, ver) {
                                    importers_by_pkg
                                        .entry(candidate)
                                        .or_default()
                                        .insert(importer.clone());
                                }
                            }
                        }
                    }
                }
            }
        }

        Self {
            nodes,
            dependents,
            importers_by_pkg,
        }
    }
}

fn normalize_pnpm_key(key: &str) -> String {
    key.trim_start_matches('/').to_string()
}

fn pnpm_dep_candidates(name: &str, version: &str) -> Vec<String> {
    if version.starts_with("link:") || version.starts_with("file:") {
        return Vec::new();
    }
    let trimmed = normalize_pnpm_key(version);
    let mut keys = Vec::new();
    for prefix in ["snapshots:", "packages:"] {
        if trimmed.starts_with(name) {
            keys.push(format!("{prefix}{trimmed}"));
        }
        keys.push(format!("{prefix}{name}@{trimmed}"));
        keys.push(format!("{prefix}{name}/{trimmed}"));
        // Strip peer suffix (e.g. `1.2.3(react@18)`) so base package entries match too.
        if let Some((base, _)) = trimmed.split_once('(') {
            keys.push(format!("{prefix}{name}@{base}"));
            keys.push(format!("{prefix}{name}/{base}"));
        }
    }
    keys
}

fn pnpm_workspace_change(versions: &FileVersions) -> Option<BTreeSet<String>> {
    let old: Value = serde_norway::from_str(versions.old.as_deref()?).ok()?;
    let new: Value = serde_norway::from_str(versions.new.as_deref()?).ok()?;
    let mut old_rest = old.clone();
    let mut new_rest = new.clone();
    if let Some(obj) = old_rest.as_object_mut() {
        obj.remove("packages");
    }
    if let Some(obj) = new_rest.as_object_mut() {
        obj.remove("packages");
    }
    if old_rest != new_rest {
        return None;
    }
    let old_pkgs = pnpm_workspace_packages(&old)?;
    let new_pkgs = pnpm_workspace_packages(&new)?;
    let mut directories = BTreeSet::new();
    for entry in old_pkgs.symmetric_difference(&new_pkgs) {
        if entry.starts_with('!') || entry.contains(['*', '?', '[', '{']) {
            return None;
        }
        directories.insert(entry.trim_end_matches('/').to_string());
    }
    Some(directories)
}

fn pnpm_workspace_packages(doc: &Value) -> Option<BTreeSet<String>> {
    let array = doc.get("packages")?.as_array()?;
    let mut set = BTreeSet::new();
    for value in array {
        set.insert(value.as_str()?.to_string());
    }
    Some(set)
}

type UvDepRef = (String, Option<String>);

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
struct UvPackageId {
    name: String,
    version: String,
    source: String,
}

struct UvLock {
    entries: BTreeMap<UvPackageId, Value>,
    local_dirs: HashMap<UvPackageId, String>,
    dependents: HashMap<UvPackageId, BTreeSet<UvPackageId>>,
}

impl UvLock {
    fn parse(text: &str) -> Option<(Value, Self)> {
        let doc = text.parse::<DocumentMut>().ok()?;
        let mut header = toml_item_to_json(doc.as_item());
        if let Some(obj) = header.as_object_mut() {
            obj.remove("package");
        }
        let tables = doc.get("package")?.as_array_of_tables()?;
        let mut entries = BTreeMap::new();
        let mut local_dirs = HashMap::new();
        let mut raw_deps: Vec<(UvPackageId, Vec<UvDepRef>)> = Vec::new();

        for table in tables {
            let name = normalize_python_name(table.get("name")?.as_str()?);
            let version = table
                .get("version")
                .and_then(Item::as_str)
                .unwrap_or_default()
                .to_string();
            let source_item = table.get("source")?;
            let source_json = toml_item_to_json(source_item);
            let id = UvPackageId {
                name,
                version,
                source: serde_json::to_string(&source_json).ok()?,
            };
            if let Some(dir) = local_uv_dir(source_item) {
                local_dirs.insert(id.clone(), dir);
            }
            let deps = extract_uv_deps(table);
            raw_deps.push((id.clone(), deps));
            entries.insert(id, toml_item_to_json(&Item::Table(table.clone())));
        }

        let mut by_name: HashMap<&str, Vec<&UvPackageId>> = HashMap::with_capacity(entries.len());
        for id in entries.keys() {
            by_name.entry(id.name.as_str()).or_default().push(id);
        }

        let mut dependents: HashMap<UvPackageId, BTreeSet<UvPackageId>> = HashMap::new();
        for (pkg, deps) in raw_deps {
            for (dep_name, dep_version) in deps {
                let Some(candidates) = by_name.get(dep_name.as_str()) else {
                    continue;
                };
                for candidate in candidates {
                    if dep_version
                        .as_deref()
                        .is_none_or(|ver| candidate.version == ver)
                    {
                        dependents
                            .entry((*candidate).clone())
                            .or_default()
                            .insert(pkg.clone());
                    }
                }
            }
        }

        Some((
            header,
            Self {
                entries,
                local_dirs,
                dependents,
            },
        ))
    }
}

fn uv_lock_change(versions: &FileVersions) -> Option<BTreeSet<String>> {
    let (old_header, old) = UvLock::parse(versions.old.as_deref()?)?;
    let (new_header, new) = UvLock::parse(versions.new.as_deref()?)?;
    if old_header != new_header {
        return None;
    }

    let changed = old
        .entries
        .keys()
        .chain(new.entries.keys())
        .filter(|id| old.entries.get(*id) != new.entries.get(*id))
        .cloned()
        .collect::<Vec<_>>();

    let mut reached = BTreeSet::new();
    let mut queue = VecDeque::from(changed);
    while let Some(id) = queue.pop_front() {
        if !reached.insert(id.clone()) {
            continue;
        }
        for lock in [&old, &new] {
            if let Some(deps) = lock.dependents.get(&id) {
                for dependent in deps {
                    if !reached.contains(dependent) {
                        queue.push_back(dependent.clone());
                    }
                }
            }
        }
    }

    let mut directories = BTreeSet::new();
    for id in &reached {
        if let Some(dir) = new.local_dirs.get(id).or_else(|| old.local_dirs.get(id)) {
            if dir == "." {
                return None;
            }
            directories.insert(dir.clone());
        }
    }
    Some(directories)
}

fn uv_manifest_change(versions: &FileVersions) -> Option<BTreeSet<String>> {
    let old = versions.old.as_deref()?.parse::<DocumentMut>().ok()?;
    let new = versions.new.as_deref()?.parse::<DocumentMut>().ok()?;
    if strip_uv_members(&old) != strip_uv_members(&new) {
        return None;
    }
    let old_members = uv_workspace_members(&old)?;
    let new_members = uv_workspace_members(&new)?;
    let mut directories = BTreeSet::new();
    for member in old_members.symmetric_difference(&new_members) {
        if member.contains(['*', '?', '[', '{']) {
            return None;
        }
        directories.insert(member.trim_end_matches('/').to_string());
    }
    Some(directories)
}

fn strip_uv_members(doc: &DocumentMut) -> Value {
    let mut value = toml_item_to_json(doc.as_item());
    if let Some(workspace) = value
        .get_mut("tool")
        .and_then(Value::as_object_mut)
        .and_then(|tool| tool.get_mut("uv"))
        .and_then(Value::as_object_mut)
        .and_then(|uv| uv.get_mut("workspace"))
        .and_then(Value::as_object_mut)
    {
        workspace.remove("members");
    }
    value
}

fn uv_workspace_members(doc: &DocumentMut) -> Option<BTreeSet<String>> {
    let array = doc
        .get("tool")?
        .get("uv")?
        .get("workspace")?
        .get("members")?
        .as_array()?;
    let mut members = BTreeSet::new();
    for item in array {
        members.insert(item.as_str()?.to_string());
    }
    Some(members)
}

fn local_uv_dir(source: &Item) -> Option<String> {
    let table = source.as_table_like()?;
    for key in ["editable", "directory", "virtual"] {
        if let Some(path) = table.get(key).and_then(Item::as_str) {
            return Some(path.trim_end_matches('/').to_string());
        }
    }
    None
}

fn extract_uv_deps(table: &toml_edit::Table) -> Vec<UvDepRef> {
    let mut deps = Vec::new();
    if let Some(array) = table.get("dependencies").and_then(Item::as_array) {
        collect_uv_dep_array(array, &mut deps);
    }
    for group_key in ["dev-dependencies", "optional-dependencies"] {
        if let Some(groups) = table.get(group_key).and_then(Item::as_table_like) {
            for (_, group) in groups.iter() {
                if let Some(array) = group.as_array() {
                    collect_uv_dep_array(array, &mut deps);
                }
            }
        }
    }
    deps
}

fn collect_uv_dep_array(array: &toml_edit::Array, deps: &mut Vec<UvDepRef>) {
    for item in array {
        if let Some(inline) = item.as_inline_table()
            && let Some(name) = inline.get("name").and_then(toml_edit::Value::as_str)
        {
            let version = inline
                .get("version")
                .and_then(toml_edit::Value::as_str)
                .map(str::to_string);
            deps.push((normalize_python_name(name), version));
        }
    }
}

fn normalize_python_name(name: &str) -> String {
    name.to_ascii_lowercase()
        .split(['-', '_', '.'])
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

fn changed_map_keys(old: &BTreeMap<String, Value>, new: &BTreeMap<String, Value>) -> Vec<String> {
    old.keys()
        .chain(new.keys())
        .filter(|key| old.get(*key) != new.get(*key))
        .cloned()
        .collect()
}

fn owning_projects(
    projects: &[ProjectManifest],
    directories: &BTreeSet<String>,
) -> Option<BTreeSet<ProjectName>> {
    let mut owned = BTreeSet::new();
    for directory in directories {
        let probe = RepoRelativePath::new(format!("{directory}/project.yaml")).ok()?;
        let mut matched = false;
        for project in projects {
            if project.contains_path(&probe) {
                owned.insert(project.name.clone());
                matched = true;
            }
        }
        if !matched {
            return None;
        }
    }
    Some(owned)
}

fn toml_item_to_json(item: &Item) -> Value {
    match item {
        Item::None => Value::Null,
        Item::Value(value) => toml_value_to_json(value),
        Item::Table(table) => Value::Object(
            table
                .iter()
                .map(|(k, v)| (k.to_string(), toml_item_to_json(v)))
                .collect(),
        ),
        Item::ArrayOfTables(array) => Value::Array(
            array
                .iter()
                .map(|table| {
                    Value::Object(
                        table
                            .iter()
                            .map(|(k, v)| (k.to_string(), toml_item_to_json(v)))
                            .collect(),
                    )
                })
                .collect(),
        ),
    }
}

fn toml_value_to_json(value: &toml_edit::Value) -> Value {
    match value {
        toml_edit::Value::String(s) => Value::String(s.value().clone()),
        toml_edit::Value::Integer(n) => Value::from(*n.value()),
        toml_edit::Value::Float(n) => Value::from(*n.value()),
        toml_edit::Value::Boolean(b) => Value::Bool(*b.value()),
        toml_edit::Value::Datetime(d) => Value::String(d.value().to_string()),
        toml_edit::Value::Array(a) => Value::Array(a.iter().map(toml_value_to_json).collect()),
        toml_edit::Value::InlineTable(t) => Value::Object(
            t.iter()
                .map(|(k, v)| (k.to_string(), toml_value_to_json(v)))
                .collect(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNPM_LOCK_V9: &str = r#"lockfileVersion: '9.0'
importers:
  apps/web:
    dependencies:
      zod:
        specifier: ^3.23.0
        version: 3.23.8
  apps/admin:
    dependencies:
      dayjs:
        specifier: ^1.11.0
        version: 1.11.13
packages:
  zod@3.23.8:
    resolution: {integrity: sha512-aaa}
  dayjs@1.11.13:
    resolution: {integrity: sha512-bbb}
snapshots:
  zod@3.23.8: {}
  dayjs@1.11.13: {}
"#;

    const UV_LOCK_SAMPLE: &str = r#"version = 1
requires-python = ">=3.12"

[[package]]
name = "svc-alpha"
version = "0.1.0"
source = { editable = "apps/alpha" }
dependencies = [
    { name = "httpx" },
]

[[package]]
name = "svc-beta"
version = "0.1.0"
source = { editable = "apps/beta" }
dependencies = [
    { name = "pydantic" },
]

[[package]]
name = "httpx"
version = "0.27.0"
source = { registry = "https://pypi.org/simple" }

[[package]]
name = "pydantic"
version = "2.9.0"
source = { registry = "https://pypi.org/simple" }
"#;

    #[test]
    fn test_should_attribute_pnpm_lock_update_only_to_consuming_importer() {
        let updated = PNPM_LOCK_V9.replace("3.23.8", "3.23.9");
        let dirs = pnpm_lock_change(&FileVersions {
            old: Some(PNPM_LOCK_V9.to_string()),
            new: Some(updated),
        });
        assert_eq!(dirs, Some(BTreeSet::from(["apps/web".to_string()])));
    }

    #[test]
    fn test_should_fallback_when_pnpm_lock_global_settings_change() {
        let updated = PNPM_LOCK_V9.replace("lockfileVersion: '9.0'", "lockfileVersion: '9.1'");
        let dirs = pnpm_lock_change(&FileVersions {
            old: Some(PNPM_LOCK_V9.to_string()),
            new: Some(updated),
        });
        assert_eq!(dirs, None);
    }

    #[test]
    fn test_should_attribute_uv_lock_update_only_to_consuming_member() {
        let updated = UV_LOCK_SAMPLE.replace("0.27.0", "0.28.0");
        let dirs = uv_lock_change(&FileVersions {
            old: Some(UV_LOCK_SAMPLE.to_string()),
            new: Some(updated),
        });
        assert_eq!(dirs, Some(BTreeSet::from(["apps/alpha".to_string()])));
    }

    #[test]
    fn test_should_fallback_when_uv_lock_requires_python_changes() {
        let updated = UV_LOCK_SAMPLE.replace(">=3.12", ">=3.13");
        let dirs = uv_lock_change(&FileVersions {
            old: Some(UV_LOCK_SAMPLE.to_string()),
            new: Some(updated),
        });
        assert_eq!(dirs, None);
    }
}
