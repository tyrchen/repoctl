//! Source-level boundary and safety guard inspection built on `tree-sitter`.

use std::{
    collections::BTreeSet,
    fs,
    num::NonZeroU32,
    path::{Component, Path, PathBuf},
    time::Instant,
};

use rayon::prelude::*;
use repoctl_core::{
    AffectedRequest, CodeGuardCategory, CodeGuardFinding, CodeGuardReport, CodeGuardRequest,
    CodeLanguage, CodeSizeScope, Diagnostic, DiscoverRequest, ProjectKind, ProjectManifest,
    RepoRelativePath, RepoSnapshot, RepoctlError, Severity,
};
use tree_sitter::{Node, Parser};

use crate::{
    InspectorService, LineIndex, compile_generated_globs, compile_globs, detect_language,
    is_binary, is_comment_node, is_test_node, is_test_path, node_text, nonzero_u32,
    project_for_path, tree_sitter_language, typescript, walk_roots,
};

const MAX_GUARD_FILE_BYTES: u64 = 1_048_576;

impl InspectorService {
    /// Runs source-level cross-boundary import, safety, debug, and secret guard checks.
    pub fn inspect_guard(
        &self,
        request: &CodeGuardRequest,
    ) -> Result<CodeGuardReport, RepoctlError> {
        let started = Instant::now();
        let snapshot = self.engine.discovery().discover(&DiscoverRequest {
            repo: request.repo.clone(),
        })?;
        let config = &snapshot.repo_manifest.inspection.code_size;
        let mut diagnostics = Vec::new();
        let selected = self.select_guard_files(request, &snapshot, &mut diagnostics)?;
        let excludes = compile_globs(&config.excludes)?;
        let generated = compile_generated_globs(&snapshot)?;

        let filtered = selected
            .into_iter()
            .filter(|file| {
                !excludes.is_match(file.path.as_str()) && !generated.is_match(file.path.as_str())
            })
            .collect::<Vec<_>>();

        let outcomes = filtered
            .par_iter()
            .map_init(Parser::new, |parser, file| {
                scan_guard_file(file, parser, request, &snapshot)
            })
            .collect::<Vec<_>>();

        let mut findings = Vec::new();
        let mut files_scanned = 0_u64;
        for outcome in outcomes {
            if outcome.scanned {
                files_scanned = files_scanned.saturating_add(1);
            }
            findings.extend(outcome.findings);
            diagnostics.extend(outcome.diagnostics);
        }
        sort_guard_findings(&mut findings);
        Ok(CodeGuardReport {
            scope: request.scope,
            base: request.base.clone(),
            head: request.head.clone(),
            files_scanned,
            findings,
            diagnostics,
            duration_millis: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        })
    }

    fn select_guard_files(
        &self,
        request: &CodeGuardRequest,
        snapshot: &RepoSnapshot,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Result<Vec<GuardSourceFile>, RepoctlError> {
        let raw_paths = match request.scope {
            CodeSizeScope::All => walk_roots(&snapshot.root, &[RepoRelativePath::root()])?,
            CodeSizeScope::Changed => guard_changed_files(request, snapshot, diagnostics)?,
            CodeSizeScope::Affected => {
                let changed = guard_changed_files(request, snapshot, diagnostics)?;
                if changed.is_empty() {
                    Vec::new()
                } else {
                    let affected = self.runner.affected(&AffectedRequest {
                        repo: request.repo.clone(),
                        base: request.base.clone(),
                        head: request.head.clone(),
                        changed_files: changed,
                        tasks: Vec::new(),
                    })?;
                    let names = affected
                        .directly_affected
                        .iter()
                        .map(|name| name.as_str().to_string())
                        .collect::<BTreeSet<_>>();
                    let roots = snapshot
                        .projects
                        .iter()
                        .filter(|project| names.contains(project.name.as_str()))
                        .map(|project| project.path.clone())
                        .collect::<Vec<_>>();
                    walk_roots(&snapshot.root, &roots)?
                }
            }
        };

        let language_filter = request.languages.iter().copied().collect::<BTreeSet<_>>();
        let mut files = Vec::new();
        for path in raw_paths {
            let language = detect_language(&path);
            if !language_filter.is_empty()
                && language.is_none_or(|lang| !language_filter.contains(&lang))
            {
                continue;
            }
            // For `--scope all` / `--scope affected` without explicit changed files, focus on
            // recognized source files and text manifests/configs to keep scans bounded and fast.
            if language.is_none() && !is_scannable_text_config(&path) {
                continue;
            }
            let absolute = snapshot.root.join(&path);
            if !absolute.is_file() {
                continue;
            }
            files.push(GuardSourceFile {
                path,
                absolute: absolute.as_std_path().to_path_buf(),
                language,
            });
        }
        files.sort_by(|left, right| left.path.cmp(&right.path));
        files.dedup_by(|left, right| left.path == right.path);
        Ok(files)
    }
}

#[derive(Clone, Debug)]
struct GuardSourceFile {
    path: RepoRelativePath,
    absolute: PathBuf,
    language: Option<CodeLanguage>,
}

#[derive(Default)]
struct GuardScanOutcome {
    scanned: bool,
    findings: Vec<CodeGuardFinding>,
    diagnostics: Vec<Diagnostic>,
}

fn guard_changed_files(
    request: &CodeGuardRequest,
    snapshot: &RepoSnapshot,
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<Vec<RepoRelativePath>, RepoctlError> {
    if !request.changed_files.is_empty() {
        return Ok(request.changed_files.clone());
    }
    let (Some(base), Some(head)) = (&request.base, &request.head) else {
        diagnostics.push(Diagnostic::warning(
            "inspect.guard.no_base_head",
            "changed or affected guard inspection requires --base and --head or --changed-file",
        ));
        return Ok(Vec::new());
    };
    let output = std::process::Command::new("git")
        .arg("diff")
        .arg("--name-only")
        .arg("-z")
        .arg("--diff-filter=ACMR")
        .arg(format!("{base}...{head}"))
        .arg("--")
        .current_dir(snapshot.root.absolute.as_std_path())
        .output()
        .map_err(|source| {
            RepoctlError::Environment(format!("failed to execute git diff: {source}"))
        })?;
    if !output.status.success() {
        return Err(RepoctlError::Environment(format!(
            "git diff failed: {}",
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    String::from_utf8_lossy(&output.stdout)
        .split('\0')
        .filter(|line| !line.is_empty())
        .map(|line| RepoRelativePath::new(line.to_string()).map_err(RepoctlError::diagnostic))
        .collect()
}

fn scan_guard_file(
    file: &GuardSourceFile,
    parser: &mut Parser,
    request: &CodeGuardRequest,
    snapshot: &RepoSnapshot,
) -> GuardScanOutcome {
    let mut outcome = GuardScanOutcome::default();
    let Ok(metadata) = fs::metadata(&file.absolute) else {
        return outcome;
    };
    if metadata.len() > MAX_GUARD_FILE_BYTES {
        return outcome;
    }
    let Ok(bytes) = fs::read(&file.absolute) else {
        return outcome;
    };
    if is_binary(&bytes) {
        return outcome;
    }
    let Ok(line_index) = LineIndex::new(&bytes) else {
        return outcome;
    };
    outcome.scanned = true;
    let project = project_for_path(snapshot, &file.path);
    let test_path = file
        .language
        .is_some_and(|language| is_test_path(&file.path, language));

    // Secret leaks are checked in every file, including tests and config files.
    if let Ok(text) = std::str::from_utf8(&bytes) {
        scan_secrets(text, file, &project, &mut outcome.findings);
    }

    let Some(language) = file.language else {
        return outcome;
    };

    if parser
        .set_language(&tree_sitter_language(language, &file.path))
        .is_err()
    {
        return outcome;
    }
    let tree = if language == CodeLanguage::TypeScript {
        typescript::parse(parser, &bytes)
    } else {
        parser.parse(&bytes, None)
    };
    let Some(tree) = tree else {
        return outcome;
    };

    let mut test_ranges = Vec::new();
    let mut comment_ranges = Vec::new();
    collect_excluded_ranges(
        tree.root_node(),
        &bytes,
        language,
        test_path,
        &mut test_ranges,
        &mut comment_ranges,
    );

    let ctx = AstGuardContext {
        file,
        snapshot,
        project: &project,
        language,
        bytes: &bytes,
        line_index: &line_index,
        test_path,
        include_tests: request.include_tests,
        test_ranges: &test_ranges,
    };
    walk_ast_guards(tree.root_node(), &ctx, &mut outcome.findings);

    if (request.include_tests || !test_path)
        && let Ok(text) = std::str::from_utf8(&bytes)
    {
        scan_local_absolute_paths(
            text,
            file,
            &project,
            &line_index,
            &comment_ranges,
            if request.include_tests {
                &[]
            } else {
                &test_ranges
            },
            &mut outcome.findings,
        );
    }

    outcome
}

struct AstGuardContext<'a> {
    file: &'a GuardSourceFile,
    snapshot: &'a RepoSnapshot,
    project: &'a Option<repoctl_core::ProjectName>,
    language: CodeLanguage,
    bytes: &'a [u8],
    line_index: &'a LineIndex,
    test_path: bool,
    include_tests: bool,
    test_ranges: &'a [(usize, usize)],
}

impl AstGuardContext<'_> {
    fn in_test_code(&self, node: Node<'_>) -> bool {
        if self.include_tests {
            return false;
        }
        self.test_path
            || self
                .test_ranges
                .iter()
                .any(|&(start, end)| node.start_byte() >= start && node.end_byte() <= end)
    }
}

fn collect_excluded_ranges(
    node: Node<'_>,
    bytes: &[u8],
    language: CodeLanguage,
    test_path: bool,
    test_ranges: &mut Vec<(usize, usize)>,
    comment_ranges: &mut Vec<(usize, usize)>,
) {
    if is_comment_node(node.kind()) {
        comment_ranges.push((node.start_byte(), node.end_byte()));
    }
    if is_test_node(node, bytes, language, test_path) {
        test_ranges.push((node.start_byte(), node.end_byte()));
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_excluded_ranges(
            child,
            bytes,
            language,
            test_path,
            test_ranges,
            comment_ranges,
        );
    }
}

fn walk_ast_guards(
    node: Node<'_>,
    ctx: &AstGuardContext<'_>,
    findings: &mut Vec<CodeGuardFinding>,
) {
    match ctx.language {
        CodeLanguage::Rust => check_rust_node(node, ctx, findings),
        CodeLanguage::TypeScript => check_ts_node(node, ctx, findings),
        CodeLanguage::Python => check_python_node(node, ctx, findings),
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk_ast_guards(child, ctx, findings);
    }
}

fn check_rust_node(
    node: Node<'_>,
    ctx: &AstGuardContext<'_>,
    findings: &mut Vec<CodeGuardFinding>,
) {
    if ctx.in_test_code(node) {
        return;
    }
    let kind = node.kind();
    let line = ctx.line_index.line_for_start(node.start_byte());
    match kind {
        "unsafe_block" => {
            findings.push(CodeGuardFinding {
                category: CodeGuardCategory::UnsafeCode,
                rule: "guard.rust.unsafe_block".to_string(),
                severity: Severity::Error,
                path: ctx.file.path.clone(),
                project: ctx.project.clone(),
                language: Some(CodeLanguage::Rust),
                line,
                message: "unsafe block found in production Rust code".to_string(),
                snippet: Some("unsafe { ... }".to_string()),
                help: Some(
                    "remove `unsafe` or isolate behind a documented safe wrapper".to_string(),
                ),
            });
        }
        "function_modifiers" => {
            let text = node_text(node, ctx.bytes);
            if text.split_whitespace().any(|token| token == "unsafe") {
                findings.push(CodeGuardFinding {
                    category: CodeGuardCategory::UnsafeCode,
                    rule: "guard.rust.unsafe_fn".to_string(),
                    severity: Severity::Error,
                    path: ctx.file.path.clone(),
                    project: ctx.project.clone(),
                    language: Some(CodeLanguage::Rust),
                    line,
                    message: "unsafe function modifier found in production Rust code".to_string(),
                    snippet: Some(text.trim().to_string()),
                    help: Some("avoid unsafe fn in production modules".to_string()),
                });
            }
        }
        "call_expression" => {
            if let Some(function) = node.child_by_field_name("function")
                && function.kind() == "field_expression"
                && let Some(field) = function.child_by_field_name("field")
            {
                let method = node_text(field, ctx.bytes);
                if matches!(method, "unwrap" | "expect") {
                    findings.push(CodeGuardFinding {
                        category: CodeGuardCategory::PanicRisk,
                        rule: "guard.rust.panic_call".to_string(),
                        severity: Severity::Warning,
                        path: ctx.file.path.clone(),
                        project: ctx.project.clone(),
                        language: Some(CodeLanguage::Rust),
                        line,
                        message: format!(
                            "`.{method}()` in production Rust code can panic on unexpected input"
                        ),
                        snippet: Some(format!(".{method}(...)")),
                        help: Some("propagate errors with `?` or explicit `match`".to_string()),
                    });
                }
            }
        }
        "macro_invocation" => {
            if let Some(macro_node) = node.child_by_field_name("macro") {
                let name = node_text(macro_node, ctx.bytes);
                if matches!(name, "todo" | "unimplemented") {
                    findings.push(CodeGuardFinding {
                        category: CodeGuardCategory::PanicRisk,
                        rule: "guard.rust.panic_macro".to_string(),
                        severity: Severity::Warning,
                        path: ctx.file.path.clone(),
                        project: ctx.project.clone(),
                        language: Some(CodeLanguage::Rust),
                        line,
                        message: format!("`{name}!` macro left in production Rust code"),
                        snippet: Some(format!("{name}!(...)")),
                        help: Some("complete the implementation before shipping".to_string()),
                    });
                } else if matches!(name, "dbg" | "println") {
                    findings.push(CodeGuardFinding {
                        category: CodeGuardCategory::DebugLeftover,
                        rule: "guard.rust.debug_macro".to_string(),
                        severity: Severity::Warning,
                        path: ctx.file.path.clone(),
                        project: ctx.project.clone(),
                        language: Some(CodeLanguage::Rust),
                        line,
                        message: format!("`{name}!` left in production Rust code"),
                        snippet: Some(format!("{name}!(...)")),
                        help: Some("use structured logging (`tracing`) instead".to_string()),
                    });
                }
            }
        }
        _ => {}
    }
}

fn check_ts_node(node: Node<'_>, ctx: &AstGuardContext<'_>, findings: &mut Vec<CodeGuardFinding>) {
    let kind = node.kind();
    let line = ctx.line_index.line_for_start(node.start_byte());
    match kind {
        "import_statement" | "export_statement" => {
            if let Some(source) = node.child_by_field_name("source")
                && let Some(specifier) = unquote_string_literal(node_text(source, ctx.bytes))
            {
                check_relative_import(specifier, line, ctx, findings);
            }
        }
        "call_expression" => {
            if let Some(function) = node.child_by_field_name("function") {
                let callee = node_text(function, ctx.bytes).trim();
                if matches!(callee, "require" | "import")
                    && let Some(args) = node.child_by_field_name("arguments")
                    && let Some(first) = args.named_child(0)
                    && let Some(specifier) = unquote_string_literal(node_text(first, ctx.bytes))
                {
                    check_relative_import(specifier, line, ctx, findings);
                } else if !ctx.in_test_code(node) && callee == "console.log" {
                    findings.push(CodeGuardFinding {
                        category: CodeGuardCategory::DebugLeftover,
                        rule: "guard.ts.debug_call".to_string(),
                        severity: Severity::Warning,
                        path: ctx.file.path.clone(),
                        project: ctx.project.clone(),
                        language: Some(CodeLanguage::TypeScript),
                        line,
                        message: "`console.log(...)` left in production TypeScript code"
                            .to_string(),
                        snippet: Some("console.log(...)".to_string()),
                        help: Some("remove debug logging or use a structured logger".to_string()),
                    });
                }
            }
        }
        "debugger_statement" if !ctx.in_test_code(node) => {
            findings.push(CodeGuardFinding {
                category: CodeGuardCategory::DebugLeftover,
                rule: "guard.ts.debugger".to_string(),
                severity: Severity::Warning,
                path: ctx.file.path.clone(),
                project: ctx.project.clone(),
                language: Some(CodeLanguage::TypeScript),
                line,
                message: "`debugger` statement left in production TypeScript code".to_string(),
                snippet: Some("debugger".to_string()),
                help: Some("remove the `debugger` statement".to_string()),
            });
        }
        _ => {}
    }
}

fn check_python_node(
    node: Node<'_>,
    ctx: &AstGuardContext<'_>,
    findings: &mut Vec<CodeGuardFinding>,
) {
    let kind = node.kind();
    let line = ctx.line_index.line_for_start(node.start_byte());
    match kind {
        "import_from_statement" => {
            if let Some(module) = node.child_by_field_name("module_name")
                && module.kind() == "relative_import"
            {
                let raw = node_text(module, ctx.bytes).trim();
                let dots = raw.bytes().take_while(|byte| *byte == b'.').count();
                if dots > 0 {
                    let rest = raw.get(dots..).unwrap_or("").replace('.', "/");
                    let ups = dots.saturating_sub(1);
                    let mut relative = String::new();
                    if ups == 0 {
                        relative.push_str("./");
                    } else {
                        for _ in 0..ups {
                            relative.push_str("../");
                        }
                    }
                    relative.push_str(&rest);
                    check_relative_import(&relative, line, ctx, findings);
                }
            }
        }
        "except_clause" if !ctx.in_test_code(node) => {
            let mut cursor = node.walk();
            let has_exception_type = node
                .named_children(&mut cursor)
                .any(|child| child.kind() != "block");
            if !has_exception_type {
                findings.push(CodeGuardFinding {
                    category: CodeGuardCategory::PanicRisk,
                    rule: "guard.python.bare_except".to_string(),
                    severity: Severity::Warning,
                    path: ctx.file.path.clone(),
                    project: ctx.project.clone(),
                    language: Some(CodeLanguage::Python),
                    line,
                    message: "bare `except:` clause catches system exits and keyboard interrupts"
                        .to_string(),
                    snippet: Some("except:".to_string()),
                    help: Some(
                        "catch a specific exception type such as `except Exception:`".to_string(),
                    ),
                });
            }
        }
        "call" if !ctx.in_test_code(node) => {
            if let Some(function) = node.child_by_field_name("function") {
                let callee = node_text(function, ctx.bytes).trim();
                if matches!(callee, "breakpoint" | "pdb.set_trace") {
                    findings.push(CodeGuardFinding {
                        category: CodeGuardCategory::DebugLeftover,
                        rule: "guard.python.debug_call".to_string(),
                        severity: Severity::Warning,
                        path: ctx.file.path.clone(),
                        project: ctx.project.clone(),
                        language: Some(CodeLanguage::Python),
                        line,
                        message: format!("`{callee}()` left in production Python code"),
                        snippet: Some(format!("{callee}()")),
                        help: Some("remove debugger breakpoints before committing".to_string()),
                    });
                }
            }
        }
        _ => {}
    }
}

fn check_relative_import(
    specifier: &str,
    line: NonZeroU32,
    ctx: &AstGuardContext<'_>,
    findings: &mut Vec<CodeGuardFinding>,
) {
    if !(specifier.starts_with("./") || specifier.starts_with("../")) {
        return;
    }
    let Some(source_project) = owning_project(ctx.snapshot, &ctx.file.path) else {
        return;
    };
    let Some(target_rel) = resolve_relative_repo_path(&ctx.file.path, specifier) else {
        return;
    };
    let Some(target_project) = owning_project(ctx.snapshot, &target_rel) else {
        return;
    };
    if target_project.name == source_project.name {
        return;
    }

    let violation = match (&source_project.kind, &target_project.kind) {
        (ProjectKind::App, ProjectKind::App) => Some((
            "guard.import.cross_app",
            format!(
                "app `{}` directly imports app `{}` via relative path `{specifier}`",
                source_project.name, target_project.name
            ),
            "move shared logic into a framework facade or foundation service".to_string(),
        )),
        (ProjectKind::App, ProjectKind::Framework)
            if !path_in_area_map(
                &target_rel,
                target_project,
                &target_project.areas.public_facades,
            ) =>
        {
            Some((
                "guard.import.framework_internal",
                format!(
                    "app `{}` imports framework `{}` internal path `{target_rel}`",
                    source_project.name, target_project.name
                ),
                format!(
                    "import through a declared public facade of `{}`",
                    target_project.name
                ),
            ))
        }
        (ProjectKind::App, ProjectKind::FoundationService)
            if !path_in_area_map(
                &target_rel,
                target_project,
                &target_project.areas.public_clients,
            ) =>
        {
            Some((
                "guard.import.foundation_internal",
                format!(
                    "app `{}` imports foundation `{}` internal path `{target_rel}`",
                    source_project.name, target_project.name
                ),
                format!(
                    "import through a declared public client of `{}`",
                    target_project.name
                ),
            ))
        }
        (kind, ProjectKind::App) if !matches!(kind, ProjectKind::App | ProjectKind::Tool) => {
            Some((
                "guard.import.layer_violation",
                format!(
                    "{kind:?} `{}` must not import app `{}` via `{specifier}`",
                    source_project.name, target_project.name
                ),
                "keep lower layers independent of product apps".to_string(),
            ))
        }
        _ => None,
    };

    if let Some((rule, message, help)) = violation {
        findings.push(CodeGuardFinding {
            category: CodeGuardCategory::CrossBoundaryImport,
            rule: rule.to_string(),
            severity: Severity::Error,
            path: ctx.file.path.clone(),
            project: ctx.project.clone(),
            language: Some(ctx.language),
            line,
            message,
            snippet: Some(specifier.to_string()),
            help: Some(help),
        });
    }
}

fn resolve_relative_repo_path(
    from_file: &RepoRelativePath,
    specifier: &str,
) -> Option<RepoRelativePath> {
    let parent = Path::new(from_file.as_str()).parent()?;
    let mut normalized = PathBuf::new();
    for component in parent.join(specifier).components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    return None;
                }
            }
            Component::Normal(part) => normalized.push(part),
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    let text = normalized.to_string_lossy().replace('\\', "/");
    if text.is_empty() {
        return None;
    }
    RepoRelativePath::new(text).ok()
}

fn owning_project<'a>(
    snapshot: &'a RepoSnapshot,
    path: &RepoRelativePath,
) -> Option<&'a ProjectManifest> {
    snapshot
        .projects
        .iter()
        .filter(|project| project.contains_path(path))
        .max_by_key(|project| project.path.as_str().len())
}

fn path_in_area_map(
    relative: &RepoRelativePath,
    target: &ProjectManifest,
    areas: &std::collections::BTreeMap<String, Vec<repoctl_core::ProjectRelativePath>>,
) -> bool {
    areas.values().flatten().any(|area| {
        target
            .path
            .join_project(area)
            .is_ok_and(|repo_path| relative.starts_with(&repo_path))
    })
}

fn unquote_string_literal(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        trimmed.get(1..trimmed.len() - 1)
    } else {
        None
    }
}

fn scan_secrets(
    text: &str,
    file: &GuardSourceFile,
    project: &Option<repoctl_core::ProjectName>,
    findings: &mut Vec<CodeGuardFinding>,
) {
    for (idx, line) in text.lines().enumerate() {
        let line_no = nonzero_u32(u32::try_from(idx.saturating_add(1)).unwrap_or(u32::MAX));
        if let Some((label, redacted)) = detect_secret_in_line(line) {
            findings.push(CodeGuardFinding {
                category: CodeGuardCategory::SecretLeak,
                rule: "guard.secret.leak".to_string(),
                severity: Severity::Error,
                path: file.path.clone(),
                project: project.clone(),
                language: file.language,
                line: line_no,
                message: format!("potential {label} detected in repository file"),
                snippet: Some(redacted),
                help: Some(
                    "remove the credential from source control, rotate it immediately, and load \
                     secrets from environment or a secret manager"
                        .to_string(),
                ),
            });
        }
    }
}

fn detect_secret_in_line(line: &str) -> Option<(&'static str, String)> {
    for header in [
        "-----BEGIN RSA PRIVATE KEY-----",
        "-----BEGIN OPENSSH PRIVATE KEY-----",
        "-----BEGIN EC PRIVATE KEY-----",
        "-----BEGIN PRIVATE KEY-----",
        "-----BEGIN PGP PRIVATE KEY BLOCK-----",
    ] {
        if line.contains(header) {
            return Some((
                "PEM private key",
                "-----BEGIN *** PRIVATE KEY-----".to_string(),
            ));
        }
    }
    for token in line.split(|ch: char| {
        ch.is_whitespace() || matches!(ch, '"' | '\'' | '=' | ':' | ',' | ';' | '(' | ')' | '`')
    }) {
        if token.len() == 20
            && token.starts_with("AKIA")
            && token[4..]
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        {
            return Some(("AWS access key ID", format!("{}***", &token[..6])));
        }
        if token.len() >= 40
            && ["ghp_", "gho_", "ghu_", "ghs_", "ghr_"]
                .iter()
                .any(|prefix| token.starts_with(prefix))
            && token[4..].bytes().all(|b| b.is_ascii_alphanumeric())
        {
            return Some(("GitHub access token", format!("{}***", &token[..6])));
        }
        if token.len() >= 30
            && token.starts_with("github_pat_")
            && token[11..]
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return Some(("GitHub personal access token", "github_pat_***".to_string()));
        }
        if token.len() >= 24
            && token.starts_with("sk-ant-")
            && token[7..]
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Some(("Anthropic API key", "sk-ant-***".to_string()));
        }
        if token.len() >= 20
            && ["xoxb-", "xoxp-", "xoxa-", "xoxs-"]
                .iter()
                .any(|prefix| token.starts_with(prefix))
            && token[5..]
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Some(("Slack token", format!("{}***", &token[..6])));
        }
    }
    None
}

fn scan_local_absolute_paths(
    text: &str,
    file: &GuardSourceFile,
    project: &Option<repoctl_core::ProjectName>,
    line_index: &LineIndex,
    comment_ranges: &[(usize, usize)],
    test_ranges: &[(usize, usize)],
    findings: &mut Vec<CodeGuardFinding>,
) {
    let mut byte_offset = 0_usize;
    for (idx, line) in text.split_inclusive('\n').enumerate() {
        let start = byte_offset;
        let end = byte_offset.saturating_add(line.len());
        byte_offset = end;
        let line_no = nonzero_u32(u32::try_from(idx.saturating_add(1)).unwrap_or(u32::MAX));
        let _ = line_index;
        let in_comment = comment_ranges
            .iter()
            .any(|&(cs, ce)| start >= cs && end <= ce.saturating_add(1));
        let in_test = test_ranges
            .iter()
            .any(|&(ts, te)| start >= ts && end <= te.saturating_add(1));
        if in_comment || in_test {
            continue;
        }
        if let Some(prefix) = detect_host_path(line) {
            findings.push(CodeGuardFinding {
                category: CodeGuardCategory::AbsolutePathLeak,
                rule: "guard.path.local_absolute".to_string(),
                severity: Severity::Warning,
                path: file.path.clone(),
                project: project.clone(),
                language: file.language,
                line: line_no,
                message: format!(
                    "hardcoded host absolute path prefix `{prefix}` found in source code"
                ),
                snippet: Some(prefix.to_string()),
                help: Some(
                    "resolve paths relative to the repository root, config, or environment"
                        .to_string(),
                ),
            });
        }
    }
}

fn detect_host_path(line: &str) -> Option<&'static str> {
    for (needle, label) in [
        ("/Users/", "/Users/..."),
        ("/home/", "/home/..."),
        ("C:\\Users\\", "C:\\Users\\..."),
    ] {
        if let Some(pos) = line.find(needle) {
            let after = &line[pos + needle.len()..];
            let has_user_segment = after
                .bytes()
                .next()
                .is_some_and(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
            if has_user_segment {
                return Some(label);
            }
        }
    }
    None
}

fn is_scannable_text_config(path: &RepoRelativePath) -> bool {
    let value = path.as_str();
    let name = value.rsplit('/').next().unwrap_or(value);
    name.starts_with(".env")
        || matches!(
            Path::new(name)
                .extension()
                .and_then(std::ffi::OsStr::to_str),
            Some("yaml" | "yml" | "toml" | "json" | "sh" | "env")
        )
}

fn sort_guard_findings(findings: &mut [CodeGuardFinding]) {
    findings.sort_by(|left, right| {
        (left.path.as_str(), left.line, &left.rule, &left.message).cmp(&(
            right.path.as_str(),
            right.line,
            &right.rule,
            &right.message,
        ))
    });
}

#[cfg(test)]
mod tests {
    use std::fs;

    use repoctl_core::{
        CodeGuardCategory, CodeGuardRequest, CodeSizeScope, InspectionFailOn, RepoRelativePath,
        Severity,
    };

    use crate::InspectorService;

    fn write(root: &std::path::Path, rel: &str, content: &str) {
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("mkdir");
        }
        fs::write(path, content).expect("write");
    }

    fn base_repo() -> tempfile::TempDir {
        let temp = tempfile::tempdir().expect("tempdir");
        write(
            temp.path(),
            "repo.yaml",
            "schema: company.repo/v1\nname: acme\nlayout: functional\ndefaults:\n  owner: \
             \"@platform\"\n",
        );
        write(
            temp.path(),
            "apps/web/project.yaml",
            "schema: company.project/v1\nname: apps.web\nkind: app\npath: apps/web\n",
        );
        write(
            temp.path(),
            "apps/billing/project.yaml",
            "schema: company.project/v1\nname: apps.billing\nkind: app\npath: apps/billing\n",
        );
        write(
            temp.path(),
            "frameworks/auth/project.yaml",
            "schema: company.project/v1\nname: frameworks.auth\nkind: framework\npath: \
             frameworks/auth\npublic_facades:\n  typescript: [facade]\ninternal:\n  typescript: \
             [internal]\n",
        );
        temp
    }

    #[test]
    fn test_should_detect_ts_cross_app_and_framework_internal_relative_imports() {
        let temp = base_repo();
        write(
            temp.path(),
            "apps/web/src/index.ts",
            "import { a } from '../../billing/src/secret';\nimport { b } from \
             '../../../frameworks/auth/internal/token';\nimport { c } from \
             '../../../frameworks/auth/facade/index';\nconsole.log(a, b, c);\n",
        );
        let report = InspectorService::with_default_adapters()
            .inspect_guard(&CodeGuardRequest {
                repo: Some(temp.path().to_path_buf()),
                scope: CodeSizeScope::Changed,
                changed_files: vec![RepoRelativePath::new("apps/web/src/index.ts").expect("path")],
                fail_on: InspectionFailOn::Never,
                ..CodeGuardRequest::default()
            })
            .expect("guard");
        let rules = report
            .findings
            .iter()
            .map(|f| f.rule.as_str())
            .collect::<Vec<_>>();
        assert!(rules.contains(&"guard.import.cross_app"));
        assert!(rules.contains(&"guard.import.framework_internal"));
        assert!(rules.contains(&"guard.ts.debug_call"));
        assert_eq!(
            report
                .findings
                .iter()
                .filter(|f| f.category == CodeGuardCategory::CrossBoundaryImport)
                .count(),
            2
        );
    }

    #[test]
    fn test_should_detect_rust_unsafe_unwrap_dbg_and_skip_inline_tests() {
        let temp = base_repo();
        write(
            temp.path(),
            "apps/web/src/lib.rs",
            "pub fn bad(v: Option<u32>) -> u32 {\nunsafe { std::hint::unreachable_unchecked(); \
             }\ndbg!(v);\nv.unwrap()\n}\n#[cfg(test)]\nmod tests {\n#[test]\nfn ok_in_test() \
             {\nlet x: Option<u32> = Some(1);\nassert_eq!(x.unwrap(), 1);\n}\n}\n",
        );
        let report = InspectorService::with_default_adapters()
            .inspect_guard(&CodeGuardRequest {
                repo: Some(temp.path().to_path_buf()),
                scope: CodeSizeScope::Changed,
                changed_files: vec![RepoRelativePath::new("apps/web/src/lib.rs").expect("path")],
                ..CodeGuardRequest::default()
            })
            .expect("guard");
        let rules = report
            .findings
            .iter()
            .map(|f| f.rule.as_str())
            .collect::<Vec<_>>();
        assert!(rules.contains(&"guard.rust.unsafe_block"));
        assert!(rules.contains(&"guard.rust.debug_macro"));
        assert!(rules.contains(&"guard.rust.panic_call"));
        // The unwrap inside #[cfg(test)] must be ignored when include_tests is false.
        assert_eq!(
            report
                .findings
                .iter()
                .filter(|f| f.rule == "guard.rust.panic_call")
                .count(),
            1
        );
    }

    #[test]
    fn test_should_detect_redacted_secrets_and_python_bare_except() {
        let temp = base_repo();
        let fake_aws = ["AKIA", "IOSFODNN7EXAMPLE"].concat();
        write(
            temp.path(),
            "apps/web/worker.py",
            &format!(
                "KEY = \"{fake_aws}\"\ndef run():\n    try:\n        breakpoint()\n    except:\n        pass\n"
            ),
        );
        let report = InspectorService::with_default_adapters()
            .inspect_guard(&CodeGuardRequest {
                repo: Some(temp.path().to_path_buf()),
                scope: CodeSizeScope::Changed,
                changed_files: vec![RepoRelativePath::new("apps/web/worker.py").expect("path")],
                ..CodeGuardRequest::default()
            })
            .expect("guard");
        let secret = report
            .findings
            .iter()
            .find(|f| f.rule == "guard.secret.leak")
            .expect("secret finding");
        assert_eq!(secret.severity, Severity::Error);
        assert!(
            secret
                .snippet
                .as_deref()
                .is_some_and(|s| !s.contains(&fake_aws) && s.ends_with("***"))
        );
        assert!(
            report
                .findings
                .iter()
                .any(|f| f.rule == "guard.python.bare_except")
        );
        assert!(
            report
                .findings
                .iter()
                .any(|f| f.rule == "guard.python.debug_call")
        );
    }
}
