//! End-to-end regression tests using real argv execution and isolated repositories.
// Synchronous process fixtures are deliberate; these tests do not run inside Tokio.
#![allow(clippy::disallowed_methods, clippy::disallowed_types)]

use std::{
    error::Error,
    fs,
    path::Path,
    process::{Command, Output},
};

use serde_json::Value;
use tempfile::TempDir;

mod regressions;

type TestResult = Result<(), Box<dyn Error>>;

fn fixture() -> Result<TempDir, Box<dyn Error>> {
    let temp = tempfile::tempdir()?;
    fs::write(
        temp.path().join("repo.yaml"),
        "schema: company.repo/v1\nname: review\nlayout: functional\ndefaults:\n  owner: \
         \"@platform\"\n",
    )?;
    Ok(temp)
}

fn write(root: &Path, relative: &str, content: &str) -> Result<(), Box<dyn Error>> {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, content)?;
    Ok(())
}

fn app(root: &Path, tasks: &str) -> Result<(), Box<dyn Error>> {
    write(root, "apps/catalog/project.yaml", &format!("schema: company.project/v1\nname: apps.catalog\nkind: app\npath: apps/catalog\nworkspaces:\n  - name: api\n    language: python\n    toolchain: uv\n    root: .\n    manifest: pyproject.toml\n{tasks}"))
}

fn cli(root: &Path, args: &[&str]) -> Result<Output, Box<dyn Error>> {
    Ok(Command::new(env!("CARGO_BIN_EXE_repoctl"))
        .args(args)
        .arg("--repo")
        .arg(root)
        .args(["--format", "json"])
        .output()?)
}

fn json(output: &Output) -> Result<Value, Box<dyn Error>> {
    Ok(serde_json::from_slice(&output.stdout)?)
}

#[test]
fn test_should_wait_for_all_prerequisite_commands_at_high_concurrency() -> TestResult {
    let temp = fixture()?;
    app(
        temp.path(),
        "tasks:\n  prepare:\n    - workspace: api\n      command: python3 prepare.py first\n    - \
         workspace: api\n      command: python3 prepare.py second\n  check:\n    - workspace: \
         api\n      command: python3 check.py\n      depends_on:\n        - project: \
         apps.catalog\n          workspace: api\n          task: prepare\n",
    )?;
    write(
        temp.path(),
        "apps/catalog/prepare.py",
        r"import pathlib,time,sys
time.sleep(0.05)
pathlib.Path(sys.argv[1]).write_text('ready')
",
    )?;
    write(
        temp.path(),
        "apps/catalog/check.py",
        "import pathlib,sys\nsys.exit(0 if pathlib.Path('first').exists() and \
         pathlib.Path('second').exists() else 7)\n",
    )?;
    let output = cli(temp.path(), &["run", "check", "--concurrency", "8"])?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let data = json(&output)?;
    assert_eq!(data["outputs"].as_array().map(Vec::len), Some(3));
    Ok(())
}

#[test]
fn test_should_skip_failed_descendants_and_continue_independent_tasks() -> TestResult {
    let temp = fixture()?;
    app(
        temp.path(),
        "tasks:\n  prepare:\n    - workspace: api\n      command: python3 fail.py\n  check:\n    \
         - workspace: api\n      command: python3 mark.py\n      depends_on:\n        - project: \
         apps.catalog\n          workspace: api\n          task: prepare\n",
    )?;
    write(
        temp.path(),
        "apps/catalog/fail.py",
        "import sys\nsys.exit(7)\n",
    )?;
    write(
        temp.path(),
        "apps/catalog/mark.py",
        "import pathlib\npathlib.Path('should-not-exist').write_text('bad')\n",
    )?;
    write(temp.path(), "apps/other/project.yaml", "schema: company.project/v1\nname: apps.other\nkind: app\npath: apps/other\nworkspaces:\n  - name: api\n    language: python\n    root: .\n    manifest: pyproject.toml\ntasks:\n  check:\n    - workspace: api\n      command: python3 ok.py\n")?;
    write(
        temp.path(),
        "apps/other/ok.py",
        "import pathlib\npathlib.Path('passed').write_text('ok')\n",
    )?;
    let output = cli(temp.path(), &["run", "check", "--concurrency", "2"])?;
    assert!(!output.status.success());
    assert!(temp.path().join("apps/other/passed").exists());
    assert!(!temp.path().join("apps/catalog/should-not-exist").exists());
    assert!(
        json(&output)?["diagnostics"]
            .as_array()
            .is_some_and(|d| d.iter().any(|d| d["code"] == "task.skipped"))
    );
    Ok(())
}

#[test]
fn test_should_fail_bounded_execution_on_deadline_and_output_overflow() -> TestResult {
    let temp = fixture()?;
    app(temp.path(), "tasks:\n  timeout:\n    - workspace: api\n      command: python3 slow.py\n      timeout_seconds: 1\n  overflow:\n    - workspace: api\n      command: python3 noisy.py\n      max_output_bytes: 32\n")?;
    write(
        temp.path(),
        "apps/catalog/slow.py",
        "import time\ntime.sleep(10)\n",
    )?;
    write(temp.path(), "apps/catalog/noisy.py", "print('x' * 4096)\n")?;
    for (task, status) in [("timeout", 124), ("overflow", 125)] {
        let output = cli(temp.path(), &["run", task])?;
        assert!(!output.status.success());
        assert_eq!(json(&output)?["outputs"][0]["output"]["status"], status);
    }
    Ok(())
}

#[test]
fn test_should_restore_cached_artifacts_and_invalidate_changed_inputs() -> TestResult {
    let temp = fixture()?;
    app(temp.path(), "tasks:\n  build:\n    - workspace: api\n      command: python3 build.py\n      cache:\n        enabled: true\n        inputs: [apps/catalog/src/**]\n        outputs: [apps/catalog/dist]\n")?;
    write(temp.path(), "apps/catalog/src/input", "first")?;
    write(
        temp.path(),
        "apps/catalog/build.py",
        "import pathlib\np=pathlib.Path('dist')\np.mkdir(exist_ok=True)\nc=p/'count'\nc.\
         write_text(str(int(c.read_text())+1) if c.exists() else \
         '1')\n(p/'artifact').write_text(pathlib.Path('src/input').read_text())\n",
    )?;
    let first = cli(temp.path(), &["run", "build"])?;
    assert!(
        first.status.success(),
        "{}",
        format!(
            "{} {}",
            String::from_utf8_lossy(&first.stderr),
            String::from_utf8_lossy(&first.stdout)
        )
    );
    fs::remove_dir_all(temp.path().join("apps/catalog/dist"))?;
    let hit = cli(temp.path(), &["run", "build"])?;
    assert!(hit.status.success());
    assert_eq!(json(&hit)?["outputs"][0]["output"]["cached"], true);
    assert_eq!(
        fs::read_to_string(temp.path().join("apps/catalog/dist/count"))?,
        "1"
    );
    write(temp.path(), "apps/catalog/src/input", "second")?;
    let miss = cli(temp.path(), &["run", "build"])?;
    assert_eq!(json(&miss)?["outputs"][0]["output"]["cached"], false);
    assert_eq!(
        fs::read_to_string(temp.path().join("apps/catalog/dist/artifact"))?,
        "second"
    );
    let bypass = cli(temp.path(), &["run", "build", "--no-cache"])?;
    assert!(bypass.status.success());
    assert_eq!(
        fs::read_to_string(temp.path().join("apps/catalog/dist/count"))?,
        "3"
    );
    Ok(())
}

#[test]
fn test_should_propagate_infrastructure_changes_with_reviewers_and_evidence() -> TestResult {
    let temp = fixture()?;
    app(temp.path(), "depends_on: [core-infra.network]\n")?;
    write(
        temp.path(),
        "core-infra/network/project.yaml",
        "schema: company.project/v1\nname: core-infra.network\nkind: core-infra-component\npath: \
         core-infra/network\nowners: [\"@network\"]\n",
    )?;
    let output = cli(
        temp.path(),
        &["affected", "--changed-file", "core-infra/network/main.tf"],
    )?;
    assert!(output.status.success());
    let data = json(&output)?;
    assert_eq!(data["transitivelyAffected"][0], "apps.catalog");
    assert!(
        data["suggestedReviewers"]
            .as_array()
            .is_some_and(|r| r.contains(&Value::String("@platform".to_string())))
    );
    assert!(
        data["reasons"].as_array().is_some_and(|r| r
            .iter()
            .any(|r| r["edgeKind"] == "uses-core-infra-module"
                && r["evidence"] == "core-infra.network"))
    );
    Ok(())
}

#[test]
fn test_should_discover_node_and_normalized_python_dependencies_offline() -> TestResult {
    let temp = fixture()?;
    write(
        temp.path(),
        "apps/catalog/project.yaml",
        "schema: company.project/v1\nname: apps.catalog\nkind: app\npath: \
         apps/catalog\nworkspaces:\n  - name: web\n    language: typescript\n    root: web\n    \
         manifest: web/package.json\n  - name: jobs\n    language: python\n    root: jobs\n    \
         manifest: jobs/pyproject.toml\n",
    )?;
    write(temp.path(), "frameworks/shared/project.yaml", "schema: company.project/v1\nname: frameworks.shared\nkind: framework\npath: frameworks/shared\nworkspaces:\n  - name: web\n    language: typescript\n    root: web\n    manifest: web/package.json\n  - name: jobs\n    language: python\n    root: jobs\n    manifest: jobs/pyproject.toml\npublic_facades:\n  typescript: [web]\n  python: [jobs]\n")?;
    write(
        temp.path(),
        "apps/catalog/web/package.json",
        r#"{"name":"catalog","dependencies":{"@company/shared":"workspace:*"}}"#,
    )?;
    write(
        temp.path(),
        "frameworks/shared/web/package.json",
        r#"{"name":"@company/shared"}"#,
    )?;
    write(
        temp.path(),
        "apps/catalog/jobs/pyproject.toml",
        "[project]\nname='catalog-jobs'\ndependencies=['Shared_Lib>=1']\n",
    )?;
    write(
        temp.path(),
        "frameworks/shared/jobs/pyproject.toml",
        "[project]\nname='shared-lib'\n",
    )?;
    let output = cli(temp.path(), &["graph", "print"])?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let data = json(&output)?;
    let edges = data["snapshot"]["graph"]["edges"]
        .as_array()
        .ok_or("missing graph edges")?;
    assert_eq!(
        edges
            .iter()
            .filter(
                |e| e["from"] == "project:apps.catalog" && e["to"] == "project:frameworks.shared"
            )
            .count(),
        2
    );
    Ok(())
}

#[test]
fn test_should_generate_standalone_executable_ci_with_a_real_matrix() -> TestResult {
    let temp = fixture()?;
    app(
        temp.path(),
        "tasks:\n  check:\n    - workspace: api\n      command: python3 check.py\n",
    )?;
    write(temp.path(), "apps/catalog/check.py", "print('checked')\n")?;
    let output = cli(temp.path(), &["ci", "workflow"])?;
    assert!(output.status.success());
    let report = json(&output)?;
    let text = report["content"]
        .as_str()
        .ok_or("workflow content missing")?;
    let workflow: Value = serde_norway::from_str(text)?;
    let install = format!(
        "cargo install repoctl-cli --version '={}' --locked",
        env!("CARGO_PKG_VERSION")
    );
    assert_eq!(text.matches(&install).count(), 2);
    assert!(!text.contains("--dry-run"));
    assert!(!text.contains("--path apps/repoctl-cli"));
    assert_eq!(
        workflow["jobs"]["tasks"]["strategy"]["matrix"],
        "${{ fromJson(needs.graph.outputs.matrix) }}"
    );
    assert!(text.contains("test \"$TASKS\" = success"));
    let matrix = cli(temp.path(), &["ci", "matrix", "--fallback", "all"])?;
    assert_eq!(json(&matrix)?["entries"][0]["needsPython"], true);
    let step = cli(
        temp.path(),
        &[
            "ci",
            "run-step",
            "--project",
            "apps.catalog",
            "--workspace",
            "api",
            "--task",
            "check",
        ],
    )?;
    assert!(step.status.success());
    assert!(
        json(&step)?["outputs"][0]["output"]["stdout"]
            .as_str()
            .is_some_and(|s| s.contains("checked"))
    );
    Ok(())
}

#[test]
fn test_should_bound_context_and_exclude_protected_source() -> TestResult {
    let temp = fixture()?;
    app(
        temp.path(),
        "ai:\n  docs: [README.md]\n  do_not_edit: [private/**]\n",
    )?;
    write(
        temp.path(),
        "apps/catalog/README.md",
        "Project documentation",
    )?;
    write(
        temp.path(),
        "apps/catalog/source.py",
        &"中文内容\n".repeat(2000),
    )?;
    write(
        temp.path(),
        "apps/catalog/private/secret.py",
        "never include this",
    )?;
    let output = cli(
        temp.path(),
        &[
            "context",
            "apps.catalog",
            "--changed-file",
            "apps/catalog/source.py",
            "--changed-file",
            "apps/catalog/private/secret.py",
            "--include-docs",
            "--max-bytes",
            "4096",
        ],
    )?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stdout.len() <= 4097);
    let data = json(&output)?;
    assert!(!String::from_utf8_lossy(&output.stdout).contains("never include this"));
    assert!(
        data["payload"]["snippets"]
            .as_array()
            .or_else(|| data["snippets"].as_array())
            .is_some_and(|s| !s.is_empty())
    );
    Ok(())
}

#[test]
fn test_should_reject_cycles_and_missing_prerequisites() -> TestResult {
    let temp = fixture()?;
    for dependency in ["check", "missing"] {
        app(
            temp.path(),
            &format!(
                "tasks:\n  check:\n    - workspace: api\n      command: python3 check.py\n      \
                 depends_on:\n        - project: apps.catalog\n          workspace: api\n          \
                 task: {dependency}\n"
            ),
        )?;
        let output = cli(temp.path(), &["run", "check", "--dry-run"])?;
        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(if dependency == "check" {
            "task.dependency_cycle"
        } else {
            "task.dependency_task_missing"
        }));
    }
    Ok(())
}

fn prerequisite(project: &str, workspace: &str, task: &str) -> String {
    format!(
        "        - project: {project}\n          workspace: {workspace}\n          task: {task}\n"
    )
}

fn app_with_prerequisites(root: &Path, prerequisites: &[String]) -> TestResult {
    app(
        root,
        &format!(
            "tasks:\n  prepare:\n    - workspace: api\n      command: python3 prepare.py\n  \
             check:\n    - workspace: api\n      command: python3 check.py\n      depends_on:\n{}",
            prerequisites.concat()
        ),
    )
}

fn validation_codes(root: &Path) -> Result<(bool, Vec<String>), Box<dyn Error>> {
    let output = cli(root, &["graph", "validate"])?;
    let codes = json(&output)?["diagnostics"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|diagnostic| diagnostic["code"].as_str().map(str::to_string))
        .collect();
    Ok((output.status.success(), codes))
}

#[test]
fn test_should_reject_each_dangling_prerequisite_in_graph_validate() -> TestResult {
    let cases = [
        (
            prerequisite("apps.removed", "api", "prepare"),
            "task.dependency_project_missing",
        ),
        (
            prerequisite("apps.catalog", "api", "missing"),
            "task.dependency_task_missing",
        ),
        (
            prerequisite("apps.catalog", "web", "prepare"),
            "task.dependency_workspace_missing",
        ),
    ];
    for (dependency, code) in cases {
        let temp = fixture()?;
        app_with_prerequisites(temp.path(), &[dependency])?;
        let (success, codes) = validation_codes(temp.path())?;
        assert!(!success, "{code} must fail graph validate");
        assert_eq!(codes, vec![code.to_string()]);
    }
    Ok(())
}

#[test]
fn test_should_report_every_dangling_prerequisite_in_graph_validate() -> TestResult {
    let temp = fixture()?;
    app_with_prerequisites(
        temp.path(),
        &[
            prerequisite("apps.catalog", "api", "prepare"),
            prerequisite("apps.removed", "api", "prepare"),
            prerequisite("apps.catalog", "api", "missing"),
            prerequisite("apps.catalog", "web", "prepare"),
        ],
    )?;
    let (success, mut codes) = validation_codes(temp.path())?;
    codes.sort();
    assert!(!success);
    assert_eq!(
        codes,
        vec![
            "task.dependency_project_missing",
            "task.dependency_task_missing",
            "task.dependency_workspace_missing",
        ]
    );
    Ok(())
}

#[test]
fn test_should_accept_resolvable_prerequisites_in_graph_validate() -> TestResult {
    let temp = fixture()?;
    app_with_prerequisites(
        temp.path(),
        &[prerequisite("apps.catalog", "api", "prepare")],
    )?;
    let (success, codes) = validation_codes(temp.path())?;
    assert!(success, "{codes:?}");
    assert!(codes.is_empty(), "{codes:?}");
    Ok(())
}

#[test]
fn test_should_run_independent_ready_nodes_concurrently() -> TestResult {
    let temp = fixture()?;
    write(
        temp.path(),
        "apps/catalog/project.yaml",
        "schema: company.project/v1\nname: apps.catalog\nkind: app\npath: \
         apps/catalog\nworkspaces:\n  - name: one\n    language: python\n    root: one\n    \
         manifest: one/pyproject.toml\n  - name: two\n    language: python\n    root: two\n    \
         manifest: two/pyproject.toml\ntasks:\n  check:\n    - workspace: one\n      command: \
         python3 ../barrier.py one two\n    - workspace: two\n      command: python3 \
         ../barrier.py two one\n",
    )?;
    fs::create_dir_all(temp.path().join("apps/catalog/one"))?;
    fs::create_dir_all(temp.path().join("apps/catalog/two"))?;
    write(
        temp.path(),
        "apps/catalog/barrier.py",
        "import pathlib,sys,time\nr=pathlib.Path(__file__).parent\n(r/sys.argv[1]/'ready').\
         touch()\nfor _ in range(100):\n if (r/sys.argv[2]/'ready').exists(): sys.exit(0)\n \
         time.sleep(0.01)\nsys.exit(9)\n",
    )?;
    let output = cli(temp.path(), &["run", "check", "--concurrency", "2"])?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    Ok(())
}

#[test]
fn test_should_treat_corrupt_cache_entries_as_misses_without_restoring_escaped_paths() -> TestResult
{
    let temp = fixture()?;
    app(temp.path(), "tasks:\n  build:\n    - workspace: api\n      command: python3 build.py\n      cache:\n        enabled: true\n        inputs: [apps/catalog/build.py]\n        outputs: [apps/catalog/dist]\n")?;
    write(
        temp.path(),
        "apps/catalog/build.py",
        "import pathlib\np=pathlib.Path('dist')\np.mkdir(exist_ok=True)\n(p/'result').write_text('\
         safe')\n",
    )?;
    assert!(cli(temp.path(), &["run", "build"])?.status.success());
    let path = fs::read_dir(temp.path().join(".repoctl/cache/tasks"))?
        .next()
        .ok_or("cache entry missing")??
        .path();
    let mut entry: Value = serde_json::from_slice(&fs::read(&path)?)?;
    entry["artifacts"][0]["path"] = Value::String("apps/catalog/dist/../../../escaped".to_string());
    fs::write(&path, serde_json::to_vec(&entry)?)?;
    fs::remove_dir_all(temp.path().join("apps/catalog/dist"))?;
    let output = cli(temp.path(), &["run", "build"])?;
    assert!(output.status.success());
    assert_eq!(json(&output)?["outputs"][0]["output"]["cached"], false);
    assert!(!temp.path().join("escaped").exists());
    assert_eq!(
        fs::read_to_string(temp.path().join("apps/catalog/dist/result"))?,
        "safe"
    );
    Ok(())
}

fn git(root: &Path, args: &[&str]) -> Result<String, Box<dyn Error>> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args([
            "-c",
            "user.name=Repoctl Test",
            "-c",
            "user.email=repoctl-test@example.invalid",
        ])
        .args(args)
        .output()?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).to_string().into());
    }
    Ok(String::from_utf8(output.stdout)?.trim().to_string())
}

#[test]
fn test_should_select_both_rename_owners_and_local_untracked_files() -> TestResult {
    let temp = fixture()?;
    app(temp.path(), "")?;
    write(
        temp.path(),
        "apps/other/project.yaml",
        "schema: company.project/v1\nname: apps.other\nkind: app\npath: apps/other\n",
    )?;
    write(temp.path(), "apps/catalog/old.py", "old source")?;
    git(temp.path(), &["init", "--quiet", "--initial-branch=main"])?;
    git(temp.path(), &["add", "."])?;
    git(temp.path(), &["commit", "--quiet", "-m", "fixture"])?;
    let base = git(temp.path(), &["rev-parse", "HEAD"])?;
    git(
        temp.path(),
        &["mv", "apps/catalog/old.py", "apps/other/new.py"],
    )?;
    let local = cli(temp.path(), &["affected"])?;
    assert_eq!(
        json(&local)?["directlyAffected"].as_array().map(Vec::len),
        Some(2)
    );
    git(temp.path(), &["commit", "--quiet", "-m", "rename"])?;
    let range = cli(
        temp.path(),
        &["affected", "--base", &base, "--head", "HEAD"],
    )?;
    assert_eq!(
        json(&range)?["directlyAffected"].as_array().map(Vec::len),
        Some(2)
    );
    write(temp.path(), "apps/catalog/untracked.py", "new source")?;
    let untracked = cli(temp.path(), &["affected"])?;
    assert_eq!(json(&untracked)?["directlyAffected"][0], "apps.catalog");
    fs::remove_file(temp.path().join("apps/other/new.py"))?;
    let deleted = cli(temp.path(), &["affected"])?;
    assert_eq!(
        json(&deleted)?["directlyAffected"],
        serde_json::json!(["apps.catalog", "apps.other"])
    );
    Ok(())
}

#[test]
fn test_should_attribute_root_cargo_lock_changes_to_the_projects_they_reach() -> TestResult {
    let temp = fixture()?;
    app(temp.path(), "")?;
    write(
        temp.path(),
        "apps/other/project.yaml",
        "schema: company.project/v1\nname: apps.other\nkind: app\npath: apps/other\n",
    )?;
    let manifest = "[workspace]\nresolver = \"3\"\nmembers = [\"apps/catalog\", \
                    \"apps/other\"]\n\n[workspace.dependencies]\nserde = \"1\"\n";
    write(temp.path(), "Cargo.toml", manifest)?;
    let crate_manifest = |name: &str, version: &str| {
        format!(
            "[package]\nname = \"{name}\"\nversion = \
             \"{version}\"\n\n[dependencies]\nserde.workspace = true\n"
        )
    };
    write(
        temp.path(),
        "apps/catalog/Cargo.toml",
        &crate_manifest("catalog", "0.1.0"),
    )?;
    write(
        temp.path(),
        "apps/other/Cargo.toml",
        &crate_manifest("other", "0.1.0"),
    )?;
    let lock = |catalog: &str| {
        format!("version = 4\n\n[[package]]\nname = \"catalog\"\nversion = \"{catalog}\"\ndependencies = [\"serde\"]\n\n[[package]]\nname = \"other\"\nversion = \"0.1.0\"\ndependencies = [\"serde\"]\n\n[[package]]\nname = \"serde\"\nversion = \"1.0.200\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n")
    };
    write(temp.path(), "Cargo.lock", &lock("0.1.0"))?;
    git(temp.path(), &["init", "--quiet", "--initial-branch=main"])?;
    git(temp.path(), &["add", "."])?;
    git(temp.path(), &["commit", "--quiet", "-m", "fixture"])?;
    let base = git(temp.path(), &["rev-parse", "HEAD"])?;
    write(
        temp.path(),
        "apps/catalog/Cargo.toml",
        &crate_manifest("catalog", "0.1.1"),
    )?;
    write(temp.path(), "Cargo.lock", &lock("0.1.1"))?;
    let local = cli(temp.path(), &["affected"])?;
    assert_eq!(
        json(&local)?["directlyAffected"],
        serde_json::json!(["apps.catalog"])
    );
    git(temp.path(), &["commit", "--quiet", "-am", "bump catalog"])?;
    let range = cli(
        temp.path(),
        &["affected", "--base", &base, "--head", "HEAD"],
    )?;
    assert_eq!(
        json(&range)?["directlyAffected"],
        serde_json::json!(["apps.catalog"])
    );
    write(
        temp.path(),
        "Cargo.toml",
        &format!("{manifest}\n[profile.release]\nlto = true\n"),
    )?;
    let profile = cli(temp.path(), &["affected"])?;
    assert_eq!(
        json(&profile)?["directlyAffected"],
        serde_json::json!(["apps.catalog", "apps.other"])
    );
    Ok(())
}

#[test]
fn test_should_compare_merge_base_instead_of_unrelated_base_branch_changes() -> TestResult {
    let temp = fixture()?;
    app(temp.path(), "")?;
    write(
        temp.path(),
        "apps/other/project.yaml",
        "schema: company.project/v1\nname: apps.other\nkind: app\npath: apps/other\n",
    )?;
    git(temp.path(), &["init", "--quiet", "--initial-branch=main"])?;
    git(temp.path(), &["add", "."])?;
    git(temp.path(), &["commit", "--quiet", "-m", "fixture"])?;
    let common = git(temp.path(), &["rev-parse", "HEAD"])?;
    write(temp.path(), "apps/catalog/main.py", "base branch only")?;
    git(temp.path(), &["add", "."])?;
    git(temp.path(), &["commit", "--quiet", "-m", "base-only"])?;
    git(
        temp.path(),
        &["checkout", "--quiet", "-b", "feature", &common],
    )?;
    write(temp.path(), "apps/other/feature.py", "feature branch only")?;
    git(temp.path(), &["add", "."])?;
    git(temp.path(), &["commit", "--quiet", "-m", "feature-only"])?;
    let output = cli(
        temp.path(),
        &["affected", "--base", "main", "--head", "HEAD"],
    )?;
    assert_eq!(
        json(&output)?["directlyAffected"],
        serde_json::json!(["apps.other"])
    );
    Ok(())
}

#[test]
fn test_should_migrate_generic_packages_and_preserve_alias_and_target_options() -> TestResult {
    let temp = fixture()?;
    let source = temp.path().join("source");
    write(
        &source,
        "shared/Cargo.toml",
        "[package]\nname='shared'\nversion='0.1.0'\nedition='2024'\n[features]\nserde=[]\n",
    )?;
    write(&source, "shared/src/lib.rs", "pub fn value() {}\n")?;
    write(
        &source,
        "consumer/Cargo.toml",
        r"[package]
name='consumer'
version='0.1.0'
edition='2024'
[dependencies]
renamed={package='shared',version='0.1',features=['serde'],default-features=false,optional=true}
[target.'cfg(unix)'.dependencies]
shared={version='0.1',features=['serde']}
",
    )?;
    write(&source, "consumer/src/lib.rs", "pub fn value() {}\n")?;
    let output = Command::new(env!("CARGO_BIN_EXE_repoctl"))
        .args(["adopt", "plan", "--source"])
        .arg(&source)
        .arg("--dest")
        .arg(temp.path())
        .args([
            "--ci",
            "off",
            "--verification",
            "structural",
            "--format",
            "json",
        ])
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let plan = json(&output)?;
    assert_eq!(plan["dependencyRewrites"].as_array().map(Vec::len), Some(2));
    let operations = plan["operations"].as_array().ok_or("operations missing")?;
    let content = operations
        .iter()
        .find(|op| {
            op["destinationPath"]
                .as_str()
                .is_some_and(|p| p.ends_with("consumer/Cargo.toml"))
        })
        .and_then(|op| op["content"].as_str())
        .ok_or("rewritten Cargo manifest missing")?;
    assert!(content.contains("package='shared'") || content.contains("package = 'shared'"));
    assert!(content.contains("optional=true") || content.contains("optional = true"));
    assert!(
        content.contains("default-features=false") || content.contains("default-features = false")
    );
    assert!(content.contains("features=['serde']") || content.contains("features = ['serde']"));
    assert!(content.contains("path"));
    Ok(())
}

#[test]
fn test_should_plan_buf_breaking_with_comparison_as_one_argument() -> TestResult {
    let temp = fixture()?;
    write(temp.path(), "protos/buf.yaml", "version: v2\n")?;
    let against = ".git#branch=main,subdir=protos";
    let output = cli(temp.path(), &["proto", "check", "--against", against])?;
    assert!(output.status.success());
    let data = json(&output)?;
    assert_eq!(
        data["commands"][1]["args"],
        serde_json::json!(["breaking", "protos", "--against", against])
    );
    assert_eq!(data["outputs"], serde_json::json!([]));
    Ok(())
}

#[test]
fn test_should_export_deterministic_impact_diagrams_with_selected_tasks() -> TestResult {
    let temp = fixture()?;
    app(
        temp.path(),
        "tasks:\n  check:\n    - workspace: api\n      command: python3 check.py\n",
    )?;
    let args = [
        "affected",
        "--changed-file",
        "apps/catalog/check.py",
        "--diagram",
        "mermaid",
    ];
    let first = cli(temp.path(), &args)?;
    let second = cli(temp.path(), &args)?;
    assert!(first.status.success());
    assert_eq!(first.stdout, second.stdout);
    let text = String::from_utf8(first.stdout)?;
    assert!(text.starts_with("flowchart LR"));
    assert!(text.contains("selected task"));
    assert!(text.contains("apps.catalog:api:check"));
    Ok(())
}

#[test]
fn test_should_report_and_prune_content_addressed_task_cache() -> TestResult {
    let temp = fixture()?;
    app(
        temp.path(),
        "tasks:\n  build:\n    - workspace: api\n      command: python3 build.py\n      \
         cache:\n\x20       enabled: true\n        inputs: [apps/catalog/src/**]\n        \
         outputs: [apps/catalog/out]\n",
    )?;
    write(temp.path(), "apps/catalog/src/input.txt", "hello")?;
    write(
        temp.path(),
        "apps/catalog/build.py",
        "import pathlib\np=pathlib.Path('out')\np.mkdir(exist_ok=True)\n(p/'artifact.bin').\
         write_bytes(b'binary-payload-v2')\n",
    )?;

    let first = json(&cli(temp.path(), &["run", "build"])?)?;
    assert_eq!(first["outputs"][0]["output"]["cached"], false);
    assert!(first["outputs"][0]["output"]["durationMillis"].is_number());
    let second = json(&cli(temp.path(), &["run", "build"])?)?;
    assert_eq!(second["outputs"][0]["output"]["cached"], true);

    let status = json(&cli(temp.path(), &["cache", "status"])?)?;
    assert_eq!(status["taskEntries"], 1);
    assert_eq!(status["blobCount"], 1);
    assert_eq!(status["orphanBlobs"], 0);
    assert!(status["blobBytes"].as_u64().unwrap_or(0) > 0);

    let dry_run = json(&cli(
        temp.path(),
        &["cache", "prune", "--all", "--dry-run"],
    )?)?;
    assert_eq!(dry_run["dryRun"], true);
    assert_eq!(dry_run["removedEntries"], 1);
    assert_eq!(dry_run["removedBlobs"], 1);

    let pruned = json(&cli(temp.path(), &["cache", "prune", "--all"])?)?;
    assert_eq!(pruned["dryRun"], false);
    assert_eq!(pruned["removedEntries"], 1);
    assert_eq!(pruned["removedBlobs"], 1);
    assert_eq!(pruned["remainingEntries"], 0);
    assert_eq!(pruned["remainingBytes"], 0);

    let after = json(&cli(temp.path(), &["run", "build"])?)?;
    assert_eq!(after["outputs"][0]["output"]["cached"], false);
    Ok(())
}

#[test]
fn test_should_stop_scheduling_remaining_tasks_on_fail_fast() -> TestResult {
    let temp = fixture()?;
    app(
        temp.path(),
        "tasks:\n  check:\n    - workspace: api\n      command: python3 fail.py\n",
    )?;
    write(
        temp.path(),
        "apps/catalog/fail.py",
        "import sys\nsys.exit(3)\n",
    )?;
    write(
        temp.path(),
        "apps/zzz/project.yaml",
        "schema: company.project/v1\nname: apps.zzz\nkind: app\npath: apps/zzz\nworkspaces:\n  - \
         name: api\n    language: python\n    root: .\n    manifest: pyproject.toml\ntasks:\n  \
         check:\n    - workspace: api\n      command: python3 mark.py\n",
    )?;
    write(
        temp.path(),
        "apps/zzz/mark.py",
        "import pathlib\npathlib.Path('ran').write_text('yes')\n",
    )?;

    let output = cli(
        temp.path(),
        &["run", "check", "--concurrency", "1", "--fail-fast"],
    )?;
    assert!(!output.status.success());
    assert!(!temp.path().join("apps/zzz/ran").exists());
    let data = json(&output)?;
    let zzz = data["outputs"]
        .as_array()
        .and_then(|items| items.iter().find(|item| item["project"] == "apps.zzz"))
        .ok_or("missing apps.zzz output")?;
    assert_eq!(zzz["output"]["status"], 125);
    assert!(
        zzz["output"]["stderr"]
            .as_str()
            .is_some_and(|text| text.contains("fail-fast"))
    );
    Ok(())
}

#[test]
fn test_should_generate_shell_completions_and_inspect_top() -> TestResult {
    let completion = Command::new(env!("CARGO_BIN_EXE_repoctl"))
        .args(["completions", "zsh"])
        .output()?;
    assert!(completion.status.success());
    let script = String::from_utf8(completion.stdout)?;
    assert!(script.contains("#compdef repoctl"));

    let temp = fixture()?;
    app(temp.path(), "")?;
    write(
        temp.path(),
        "apps/catalog/main.py",
        "def alpha():\n    x = 1\n    y = 2\n    return x + y\n",
    )?;
    let output = cli(temp.path(), &["inspect", "size", "--top", "2"])?;
    assert!(output.status.success());
    let data = json(&output)?;
    assert_eq!(data["largest"].as_array().map(Vec::len), Some(2));
    Ok(())
}

#[test]
fn test_should_run_inspect_guard_and_doctor_guard_section() -> TestResult {
    let temp = fixture()?;
    write(
        temp.path(),
        "apps/catalog/project.yaml",
        "schema: company.project/v1\nname: apps.catalog\nkind: app\npath: \
         apps/catalog\nworkspaces:\n  - name: api\n    language: rust\n    root: .\n    manifest: \
         Cargo.toml\n",
    )?;
    let fake_token = format!("{}{}", "ghp_", "AbCdEfGhIjKlMnOpQrStUvWxYz0123456789");
    write(
        temp.path(),
        "apps/catalog/src/lib.rs",
        &format!(
            "pub fn danger() {{\n    let _k = \"{fake_token}\";\n    unsafe {{}}\n    let _ = \
             Some(1).unwrap();\n}}\n"
        ),
    )?;

    let guard = cli(
        temp.path(),
        &[
            "inspect",
            "guard",
            "--changed-file",
            "apps/catalog/src/lib.rs",
        ],
    )?;
    assert!(!guard.status.success());
    let stdout = String::from_utf8_lossy(&guard.stdout);
    assert!(
        !stdout.contains(&fake_token),
        "raw secret must never be echoed"
    );
    let data = json(&guard)?;
    let findings = data["findings"].as_array().ok_or("findings missing")?;
    assert!(findings.iter().any(|f| f["rule"] == "guard.secret.leak"));
    assert!(
        findings
            .iter()
            .any(|f| f["rule"] == "guard.rust.unsafe_block")
    );
    assert!(
        findings
            .iter()
            .any(|f| f["rule"] == "guard.rust.panic_call")
    );

    let doctor = cli(
        temp.path(),
        &[
            "doctor",
            "--only",
            "guard",
            "--changed-file",
            "apps/catalog/src/lib.rs",
        ],
    )?;
    assert!(!doctor.status.success());
    let doc_json = json(&doctor)?;
    assert_eq!(doc_json["sections"][0]["name"], "guard");
    assert!(
        doc_json["sections"][0]["diagnostics"]
            .as_array()
            .is_some_and(|d| d.iter().any(|item| item["code"] == "guard.secret.leak"))
    );
    Ok(())
}

#[test]
fn test_should_authorize_and_block_paths_with_guard_edit() -> TestResult {
    let temp = fixture()?;
    app(
        temp.path(),
        "ai:\n  editable:\n    - src/**\n  do_not_edit:\n    - generated/**\n",
    )?;
    write(
        temp.path(),
        "apps/other/project.yaml",
        "schema: company.project/v1\nname: apps.other\nkind: app\npath: apps/other\n",
    )?;

    let ok = cli(
        temp.path(),
        &[
            "guard",
            "edit",
            "--allow-project",
            "apps.catalog",
            "--enforce-editable",
            "apps/catalog/src/app.py",
        ],
    )?;
    assert!(ok.status.success());
    assert_eq!(json(&ok)?["allowed"], true);

    let blocked = cli(
        temp.path(),
        &[
            "guard",
            "edit",
            "--allow-project",
            "apps.catalog",
            "--enforce-editable",
            "apps/catalog/generated/schema.py",
            "apps/catalog/iac/stacks/prod.yaml",
            "apps/other/main.py",
            "apps/catalog/README.md",
        ],
    )?;
    assert!(!blocked.status.success());
    let data = json(&blocked)?;
    assert_eq!(data["allowed"], false);
    let codes: Vec<&str> = data["diagnostics"]
        .as_array()
        .ok_or("diagnostics missing")?
        .iter()
        .filter_map(|d| d["code"].as_str())
        .collect();
    assert!(codes.contains(&"guard.edit.do_not_edit"));
    assert!(codes.contains(&"guard.edit.prod_iac"));
    assert!(codes.contains(&"guard.edit.out_of_scope"));
    assert!(codes.contains(&"guard.edit.not_editable"));

    let prod_allowed = cli(
        temp.path(),
        &[
            "guard",
            "edit",
            "--allow-prod-iac",
            "apps/catalog/iac/stacks/prod.yaml",
        ],
    )?;
    assert!(prod_allowed.status.success());
    assert_eq!(json(&prod_allowed)?["allowed"], true);
    Ok(())
}

#[test]
fn test_should_verify_cached_tasks_with_check_only_and_execute_mode() -> TestResult {
    let temp = fixture()?;
    app(
        temp.path(),
        "tasks:\n  check:\n    - workspace: api\n      command: python3 check.py\n      \
         cache:\n\x20       enabled: true\n        inputs: [apps/catalog/src/**, \
         apps/catalog/check.py]\n\x20       outputs: [apps/catalog/out]\n  lint:\n    - \
         workspace: api\n      command: python3 check.py\n",
    )?;
    write(temp.path(), "apps/catalog/src/mod.py", "VALUE = 1\n")?;
    write(
        temp.path(),
        "apps/catalog/check.py",
        "import pathlib\np=pathlib.Path('out')\np.mkdir(exist_ok=True)\n(p/'ok').write_text('1')\n",
    )?;

    let before = cli(
        temp.path(),
        &[
            "verify",
            "--check-only",
            "--tasks",
            "check",
            "--changed-file",
            "apps/catalog/src/mod.py",
        ],
    )?;
    assert!(!before.status.success());
    let before_json = json(&before)?;
    assert_eq!(before_json["verified"], false);
    assert_eq!(before_json["results"][0]["status"], "missing-cache");

    let run = cli(
        temp.path(),
        &[
            "verify",
            "--tasks",
            "check",
            "--changed-file",
            "apps/catalog/src/mod.py",
        ],
    )?;
    assert!(run.status.success());
    let run_json = json(&run)?;
    assert_eq!(run_json["verified"], true);
    assert_eq!(run_json["results"][0]["status"], "executed-pass");

    let proved = cli(
        temp.path(),
        &[
            "verify",
            "--check-only",
            "--tasks",
            "check",
            "--changed-file",
            "apps/catalog/src/mod.py",
        ],
    )?;
    assert!(proved.status.success());
    let proved_json = json(&proved)?;
    assert_eq!(proved_json["verified"], true);
    assert_eq!(proved_json["results"][0]["status"], "cached-pass");

    write(temp.path(), "apps/catalog/src/mod.py", "VALUE = 2\n")?;
    let stale = cli(
        temp.path(),
        &[
            "verify",
            "--check-only",
            "--tasks",
            "check",
            "--changed-file",
            "apps/catalog/src/mod.py",
        ],
    )?;
    assert!(!stale.status.success());
    assert_eq!(json(&stale)?["results"][0]["status"], "missing-cache");

    let uncacheable = cli(
        temp.path(),
        &[
            "verify",
            "--check-only",
            "--tasks",
            "lint",
            "--changed-file",
            "apps/catalog/src/mod.py",
        ],
    )?;
    assert!(!uncacheable.status.success());
    assert_eq!(json(&uncacheable)?["results"][0]["status"], "uncacheable");
    Ok(())
}

#[test]
fn test_should_honor_unowned_files_policy_mode_in_affected() -> TestResult {
    let temp = fixture()?;
    write(
        temp.path(),
        "repo.yaml",
        "schema: company.repo/v1\nname: review\nlayout: functional\ndefaults:\n  owner: \
         \"@platform\"\npolicies:\n  unowned_files:\n    mode: deny\n",
    )?;
    app(temp.path(), "")?;

    let denied = cli(temp.path(), &["affected", "--changed-file", "orphan.txt"])?;
    assert!(!denied.status.success());
    let denied_json = json(&denied)?;
    assert_eq!(
        denied_json["diagnostics"][0]["code"],
        "affected.unowned_file"
    );
    assert_eq!(denied_json["diagnostics"][0]["severity"], "error");

    write(
        temp.path(),
        "repo.yaml",
        "schema: company.repo/v1\nname: review\nlayout: functional\ndefaults:\n  owner: \
         \"@platform\"\npolicies:\n  unowned_files:\n    mode: allow\n",
    )?;
    let allowed = cli(temp.path(), &["affected", "--changed-file", "orphan.txt"])?;
    assert!(allowed.status.success());
    assert_eq!(
        json(&allowed)?["diagnostics"].as_array().map(Vec::len),
        Some(0)
    );
    Ok(())
}

#[test]
fn test_should_filter_inspect_guard_with_diff_only_in_git_repo() -> TestResult {
    let temp = fixture()?;
    write(
        temp.path(),
        "apps/catalog/project.yaml",
        "schema: company.project/v1\nname: apps.catalog\nkind: app\npath: \
         apps/catalog\nworkspaces:\n  - name: api\n    language: rust\n    root: .\n    manifest: \
         Cargo.toml\n",
    )?;
    write(
        temp.path(),
        "apps/catalog/src/lib.rs",
        "pub fn legacy() -> i32 {\n    Some(1).unwrap()\n}\n",
    )?;
    git(temp.path(), &["init", "--quiet", "--initial-branch=main"])?;
    git(temp.path(), &["add", "."])?;
    git(temp.path(), &["commit", "--quiet", "-m", "initial"])?;

    // Add a clean function without touching legacy unwrap on line 2.
    write(
        temp.path(),
        "apps/catalog/src/lib.rs",
        "pub fn legacy() -> i32 {\n    Some(1).unwrap()\n}\n\npub fn clean() -> i32 {\n    42\n}\n",
    )?;
    let clean = cli(
        temp.path(),
        &[
            "inspect",
            "guard",
            "--scope",
            "changed",
            "--diff-only",
            "--fail-on",
            "warning",
        ],
    )?;
    assert!(
        clean.status.success(),
        "legacy line should be ignored under --diff-only: {}",
        String::from_utf8_lossy(&clean.stdout)
    );
    assert_eq!(json(&clean)?["findings"].as_array().map(Vec::len), Some(0));

    // Now add an unsafe block on the new lines.
    write(
        temp.path(),
        "apps/catalog/src/lib.rs",
        "pub fn legacy() -> i32 {\n    Some(1).unwrap()\n}\n\npub fn clean() -> i32 {\n    unsafe \
         {}\n    42\n}\n",
    )?;
    let failed = cli(
        temp.path(),
        &[
            "inspect",
            "guard",
            "--scope",
            "changed",
            "--diff-only",
            "--fail-on",
            "error",
        ],
    )?;
    assert!(!failed.status.success());
    let findings = json(&failed)?["findings"]
        .as_array()
        .cloned()
        .ok_or("findings missing")?;
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0]["rule"], "guard.rust.unsafe_block");
    Ok(())
}

#[test]
fn test_should_export_valid_json_schemas_and_sarif_reports() -> TestResult {
    for target in ["repo", "project"] {
        let out = Command::new(env!("CARGO_BIN_EXE_repoctl"))
            .args(["schema", target])
            .output()?;
        assert!(out.status.success());
        let schema: Value = serde_json::from_slice(&out.stdout)?;
        assert!(schema.get("$schema").is_some());
        assert!(schema.get("properties").is_some());
    }

    let temp = fixture()?;
    write(
        temp.path(),
        "apps/catalog/project.yaml",
        "schema: company.project/v1\nname: apps.catalog\nkind: app\npath: apps/catalog\n",
    )?;
    write(
        temp.path(),
        "apps/catalog/src/lib.rs",
        "pub fn bad() { unsafe {} }\n",
    )?;
    let sarif_out = Command::new(env!("CARGO_BIN_EXE_repoctl"))
        .args([
            "inspect",
            "guard",
            "--changed-file",
            "apps/catalog/src/lib.rs",
            "--repo",
        ])
        .arg(temp.path())
        .args(["--format", "sarif"])
        .output()?;
    assert!(!sarif_out.status.success());
    let sarif: Value = serde_json::from_slice(&sarif_out.stdout)?;
    assert_eq!(sarif["version"], "2.1.0");
    assert_eq!(sarif["runs"][0]["tool"]["driver"]["name"], "repoctl");
    assert_eq!(
        sarif["runs"][0]["results"][0]["ruleId"],
        "guard.rust.unsafe_block"
    );
    Ok(())
}

#[test]
fn test_should_auto_fix_privacy_and_undeclared_dependencies() -> TestResult {
    let temp = fixture()?;
    write(
        temp.path(),
        "repo.yaml",
        "schema: company.repo/v1\nname: review\nlayout: functional\ndefaults:\n  owner: \
         \"@platform\"\npolicies:\n  package_privacy:\n    mode: deny\n  dependency_drift:\n    \
         mode: deny\n",
    )?;
    write(
        temp.path(),
        "apps/catalog/project.yaml",
        "schema: company.project/v1\nname: apps.catalog\nkind: app\npath: \
         apps/catalog\nworkspaces:\n  - name: api\n    language: rust\n    root: api\n    \
         manifest: api/Cargo.toml\n  - name: web\n    language: typescript\n    root: web\n    \
         manifest: web/package.json\n",
    )?;
    write(
        temp.path(),
        "frameworks/shared/project.yaml",
        "schema: company.project/v1\nname: frameworks.shared\nkind: framework\npath: \
         frameworks/shared\nvisibility: public\nworkspaces:\n  - name: web\n    language: \
         typescript\n    root: web\n    manifest: web/package.json\npublic_facades:\n  \
         typescript: [web]\n",
    )?;
    write(
        temp.path(),
        "apps/catalog/api/Cargo.toml",
        "[package]\nname = \"catalog-api\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )?;
    write(
        temp.path(),
        "apps/catalog/web/package.json",
        r#"{"name":"catalog-web","dependencies":{"@acme/shared":"workspace:*"}}"#,
    )?;
    write(
        temp.path(),
        "frameworks/shared/web/package.json",
        r#"{"name":"@acme/shared"}"#,
    )?;

    let dry = cli(temp.path(), &["fix", "--only", "privacy,deps", "--dry-run"])?;
    assert!(dry.status.success());
    assert_eq!(json(&dry)?["actions"].as_array().map(Vec::len), Some(3));
    assert!(
        !fs::read_to_string(temp.path().join("apps/catalog/api/Cargo.toml"))?
            .contains("publish = false")
    );

    let applied = cli(temp.path(), &["fix", "--only", "privacy,deps"])?;
    assert!(applied.status.success());
    assert_eq!(json(&applied)?["actions"].as_array().map(Vec::len), Some(3));

    let validated = cli(temp.path(), &["graph", "validate", "--mode", "metadata"])?;
    assert!(
        validated.status.success(),
        "{}",
        String::from_utf8_lossy(&validated.stdout)
    );
    Ok(())
}

#[test]
fn test_should_install_managed_git_and_agent_hooks_safely() -> TestResult {
    let temp = fixture()?;
    git(temp.path(), &["init", "--quiet", "--initial-branch=main"])?;

    let installed = cli(temp.path(), &["hooks", "install", "--git", "--agent"])?;
    assert!(installed.status.success());
    assert!(temp.path().join(".git/hooks/pre-commit").is_file());
    assert!(temp.path().join(".git/hooks/pre-push").is_file());
    assert!(
        temp.path()
            .join(".repoctl/hooks/pre-edit-guard.sh")
            .is_file()
    );
    assert!(
        temp.path()
            .join(".repoctl/hooks/agent-hooks.json")
            .is_file()
    );

    // Re-running on managed hooks is idempotent.
    let rerun = cli(temp.path(), &["hooks", "install", "--git", "--agent"])?;
    assert!(rerun.status.success());

    // Custom unmanaged hook is protected unless --force is passed.
    fs::write(
        temp.path().join(".git/hooks/pre-commit"),
        "#!/bin/sh\necho custom\n",
    )?;
    let refused = cli(temp.path(), &["hooks", "install", "--git"])?;
    assert!(!refused.status.success());
    assert!(json(&refused)?["diagnostics"].as_array().is_some_and(|d| {
        d.iter()
            .any(|item| item["code"] == "hooks.unmanaged_exists")
    }));

    let forced = cli(temp.path(), &["hooks", "install", "--git", "--force"])?;
    assert!(forced.status.success());
    Ok(())
}

#[test]
fn test_should_stream_without_breaking_cache_across_path_changes_and_persist_stat_index()
-> TestResult {
    let temp = fixture()?;
    app(
        temp.path(),
        "tasks:\n  check:\n    - workspace: api\n      command: python3 check.py\n      \
         cache:\n\x20       enabled: true\n        inputs: [apps/catalog/src/**, \
         apps/catalog/check.py]\n\x20       outputs: [apps/catalog/out]\n",
    )?;
    write(temp.path(), "apps/catalog/src/mod.py", "X = 1\n")?;
    write(
        temp.path(),
        "apps/catalog/check.py",
        "import pathlib\nprint('hello-stream')\np=pathlib.Path('out')\np.mkdir(exist_ok=True)\n(p/\
         'ok').write_text('ok')\n",
    )?;

    let run = cli(
        temp.path(),
        &["run", "check", "--project", "apps.catalog", "--stream"],
    )?;
    assert!(run.status.success());
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(
        stderr.contains("[apps.catalog:api:check] hello-stream"),
        "expected prefixed stream line on stderr, got: {stderr}"
    );
    assert!(temp.path().join(".repoctl/cache/stat-index.json").is_file());

    // Append an unrelated dummy directory to PATH and verify without --stream: must still hit!
    let extra_dir = temp.path().join("unrelated-bin");
    fs::create_dir_all(&extra_dir)?;
    let base_path = std::env::var_os("PATH").unwrap_or_default();
    let mut paths: Vec<_> = std::env::split_paths(&base_path).collect();
    paths.push(extra_dir);
    let mutated_path = std::env::join_paths(paths)?;

    let verify = Command::new(env!("CARGO_BIN_EXE_repoctl"))
        .env("PATH", mutated_path)
        .args([
            "verify",
            "--check-only",
            "--tasks",
            "check",
            "--project",
            "apps.catalog",
            "--repo",
        ])
        .arg(temp.path())
        .args(["--format", "json"])
        .output()?;
    assert!(
        verify.status.success(),
        "cache proof should remain stable across unrelated PATH entries and --stream: {}",
        String::from_utf8_lossy(&verify.stdout)
    );
    assert_eq!(json(&verify)?["results"][0]["status"], "cached-pass");
    Ok(())
}

#[cfg(unix)]
#[test]
fn test_should_terminate_grandchild_processes_on_timeout() -> TestResult {
    let temp = fixture()?;
    app(
        temp.path(),
        "tasks:\n  hang:\n    - workspace: api\n      command: python3 spawn_grandchild.py\n      \
         timeout_seconds: 1\n",
    )?;
    write(
        temp.path(),
        "apps/catalog/spawn_grandchild.py",
        "import pathlib, subprocess, time\nchild = subprocess.Popen(['python3', '-c', 'import \
         time; time.sleep(30)'])\npathlib.Path('grandchild.pid').write_text(str(child.pid))\ntime.\
         sleep(30)\n",
    )?;

    let out = cli(temp.path(), &["run", "hang"])?;
    assert!(!out.status.success());
    assert_eq!(json(&out)?["outputs"][0]["output"]["status"], 124);

    let pid_text = fs::read_to_string(temp.path().join("apps/catalog/grandchild.pid"))?;
    let pid = pid_text.trim();
    let probe = Command::new("/bin/kill").args(["-0", pid]).status()?;
    assert!(
        !probe.success(),
        "grandchild pid {pid} should have been terminated with its process group"
    );
    Ok(())
}
