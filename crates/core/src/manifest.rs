//! YAML manifest parsing and raw-to-domain validation.

use std::collections::{BTreeMap, BTreeSet};

use schemars::{JsonSchema, schema_for};
use serde::Deserialize;

use crate::{
    diagnostic::{Diagnostic, RepoctlError, Severity},
    domain::{
        AgentInstructions, AgentSkills, CdnSpec, CodeGuardConfig, CodeLanguage, CodeSizeConfig,
        CodeSizeOverride, CodeSizeRuleConfig, CodeSizeRuleConfigPatch, CodeSizeRuleConfigPatchSet,
        CodeSizeRuleConfigSet, CommandSpec, DeploySpec, GeneratedCodeInspectionMode,
        GeneratedCodePolicy, IacProvider, IacSpec, ManualStateRecord, OwnerHandle, PolicyMode,
        ProbeExpectation, ProbeSpec, ProcessCommand, ProjectAiSpec, ProjectAreas,
        ProjectDependency, ProjectDnsSpec, ProjectKind, ProjectManifest, ProjectName,
        ProjectOpsSpec, ProjectProtoSpec, ProjectRelativePath, RepoGlob, RepoInspectionConfig,
        RepoLayout, RepoManifest, RepoName, RepoPolicySet, RepoRelativePath, RuntimeDependencySpec,
        SchemaId, SkillRoot, TaskCommand, TaskDependency, TaskName, TemplateFile, TemplateInput,
        TemplateManifest, ToolDirectory, Toolchain, Visibility, WorkspaceLanguage, WorkspaceName,
        WorkspaceSpec,
    },
    execution::{TaskCacheConfig, TaskExecutionOptions},
    ports::ManifestParser,
};

const MANIFEST_MAX_BYTES: usize = 256 * 1024;
const OWNER_LIMIT: usize = 32;
const WORKSPACE_LIMIT: usize = 64;
const TASK_LIMIT: usize = 128;
const TASK_COMMAND_LIMIT: usize = 64;
const DEPENDENCY_LIMIT: usize = 256;
const PATTERN_LIMIT: usize = 256;
const OPS_RECORD_LIMIT: usize = 128;
const OPS_TEXT_MAX_BYTES: usize = 512;
const TEMPLATE_INPUT_LIMIT: usize = 64;
const TEMPLATE_FILE_LIMIT: usize = 512;
const INSPECTION_GLOB_LIMIT: usize = 512;
const INSPECTION_OVERRIDE_LIMIT: usize = 512;
const INSPECTION_OVERRIDE_REASON_MAX_BYTES: usize = 512;
const INSPECTION_MAX_LINES: u32 = 100_000;
const INSPECTION_MAX_FILES: usize = 1_000_000;
const INSPECTION_MAX_FILE_BYTES: usize = 50_000_000;

/// Source bytes for one manifest.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ManifestSource {
    /// Source path used in diagnostics.
    pub path: String,
    /// Raw manifest bytes.
    pub bytes: Vec<u8>,
}

impl ManifestSource {
    /// Creates a manifest source from bytes.
    pub fn new(path: impl Into<String>, bytes: impl Into<Vec<u8>>) -> Self {
        Self {
            path: path.into(),
            bytes: bytes.into(),
        }
    }
}

/// Returns the pretty-printed JSON Schema for `repo.yaml` (`company.repo/v1`).
pub fn repo_manifest_schema_json() -> Result<String, RepoctlError> {
    let schema = schema_for!(RawRepoManifest);
    serde_json::to_string_pretty(&schema).map_err(|error| {
        RepoctlError::Internal(format!("failed to serialize repo schema: {error}"))
    })
}

/// Returns the pretty-printed JSON Schema for `project.yaml` (`company.project/v1`).
pub fn project_manifest_schema_json() -> Result<String, RepoctlError> {
    let schema = schema_for!(RawProjectManifest);
    serde_json::to_string_pretty(&schema).map_err(|error| {
        RepoctlError::Internal(format!("failed to serialize project schema: {error}"))
    })
}

/// YAML-backed manifest parser using `serde_norway`.
#[derive(Clone, Debug, Default)]
pub struct YamlManifestParser;

impl YamlManifestParser {
    /// Parses a repo manifest from bytes.
    pub fn parse_repo_bytes(
        &self,
        path: impl Into<String>,
        bytes: &[u8],
    ) -> Result<RepoManifest, RepoctlError> {
        self.parse_repo(ManifestSource::new(path, bytes.to_vec()))
    }

    /// Parses a project manifest from bytes.
    pub fn parse_project_bytes(
        &self,
        path: impl Into<String>,
        bytes: &[u8],
    ) -> Result<ProjectManifest, RepoctlError> {
        self.parse_project(ManifestSource::new(path, bytes.to_vec()))
    }

    /// Parses a template manifest from bytes.
    pub fn parse_template_bytes(
        &self,
        path: impl Into<String>,
        bytes: &[u8],
    ) -> Result<TemplateManifest, RepoctlError> {
        self.parse_template(ManifestSource::new(path, bytes.to_vec()))
    }

    /// Reports whether a repo manifest declares a top-level `protos` block.
    ///
    /// The block is optional and `protos.root` defaults to `protos`; this tells a repository that
    /// configured proto contracts apart from one that never mentions them.
    pub fn repo_declares_protos(bytes: &[u8]) -> Result<bool, RepoctlError> {
        let value: serde_norway::Value = serde_norway::from_slice(bytes).map_err(|error| {
            RepoctlError::diagnostic(Diagnostic::error(
                "manifest.yaml",
                format!("failed to parse YAML: {error}"),
            ))
        })?;
        Ok(value.get("protos").is_some())
    }

    /// Reads where a repo manifest says its agent instruction files come from (`ai.instructions`),
    /// without validating the rest of the manifest.
    pub fn repo_agent_instructions(bytes: &[u8]) -> Result<AgentInstructions, RepoctlError> {
        let value: serde_norway::Value = serde_norway::from_slice(bytes).map_err(|error| {
            RepoctlError::diagnostic(Diagnostic::error(
                "manifest.yaml",
                format!("failed to parse YAML: {error}"),
            ))
        })?;
        let Some(setting) = value.get("ai").and_then(|ai| ai.get("instructions")) else {
            return Ok(AgentInstructions::default());
        };
        serde_norway::from_value(setting.clone()).map_err(|error| {
            RepoctlError::diagnostic(Diagnostic::error(
                "manifest.repo.ai_instructions",
                format!("`ai.instructions` must be `files` or `clade`: {error}"),
            ))
        })
    }

    /// Reads the directories a repo manifest's generated skills go to (`ai.skills`,
    /// `ai.skills_root` and the harness roots), without validating the rest of the manifest.
    pub fn repo_skill_roots(bytes: &[u8]) -> Result<Vec<SkillRoot>, RepoctlError> {
        let value: serde_norway::Value = serde_norway::from_slice(bytes).map_err(|error| {
            RepoctlError::diagnostic(Diagnostic::error(
                "manifest.yaml",
                format!("failed to parse YAML: {error}"),
            ))
        })?;
        let ai = match value.get("ai") {
            Some(ai) => serde_norway::from_value::<RawRepoAi>(ai.clone()).map_err(|error| {
                RepoctlError::diagnostic(Diagnostic::error(
                    "manifest.repo.ai",
                    format!("`ai` does not parse: {error}"),
                ))
            })?,
            None => RawRepoAi::default(),
        };
        ai.skill_roots().map_err(RepoctlError::diagnostic)
    }

    /// Returns the generated JSON Schema for repo manifests.
    pub fn repo_schema() -> serde_json::Value {
        serde_json::to_value(schema_for!(RawRepoManifest)).unwrap_or_else(|_| serde_json::json!({}))
    }

    /// Returns the generated JSON Schema for project manifests.
    pub fn project_schema() -> serde_json::Value {
        serde_json::to_value(schema_for!(RawProjectManifest))
            .unwrap_or_else(|_| serde_json::json!({}))
    }

    /// Returns the generated JSON Schema for template manifests.
    pub fn template_schema() -> serde_json::Value {
        serde_json::to_value(schema_for!(RawTemplateManifest))
            .unwrap_or_else(|_| serde_json::json!({}))
    }
}

impl ManifestParser for YamlManifestParser {
    fn parse_repo(&self, source: ManifestSource) -> Result<RepoManifest, RepoctlError> {
        ensure_size(&source)?;
        let raw: RawRepoManifest = parse_yaml(&source)?;
        raw.into_domain().map_err(|diagnostic| {
            RepoctlError::diagnostic(diagnostic.with_path(source.path.clone()))
        })
    }

    fn parse_project(&self, source: ManifestSource) -> Result<ProjectManifest, RepoctlError> {
        ensure_size(&source)?;
        let raw: RawProjectManifest = parse_yaml(&source)?;
        let source_path = RepoRelativePath::new(source.path.clone()).map_err(|diagnostic| {
            RepoctlError::diagnostic(diagnostic.with_path(source.path.clone()))
        })?;
        raw.into_domain(source_path).map_err(|diagnostic| {
            RepoctlError::diagnostic(diagnostic.with_path(source.path.clone()))
        })
    }

    fn parse_template(&self, source: ManifestSource) -> Result<TemplateManifest, RepoctlError> {
        ensure_size(&source)?;
        let raw: RawTemplateManifest = parse_yaml(&source)?;
        raw.into_domain().map_err(|diagnostic| {
            RepoctlError::diagnostic(diagnostic.with_path(source.path.clone()))
        })
    }
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawRepoManifest {
    schema: String,
    name: String,
    layout: String,
    #[serde(default)]
    defaults: RawRepoDefaults,
    #[serde(default)]
    #[serde(rename = "languages")]
    _languages: serde_json::Value,
    #[serde(default)]
    protos: RawRepoProtos,
    #[serde(default)]
    #[serde(rename = "ci")]
    _ci: serde_json::Value,
    #[serde(default)]
    iac: RawRepoIac,
    #[serde(default)]
    #[serde(rename = "templates")]
    _templates: serde_json::Value,
    #[serde(default)]
    ai: RawRepoAi,
    #[serde(default)]
    policies: RawRepoPolicies,
    #[serde(default)]
    inspection: RawRepoInspection,
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawRepoDefaults {
    owner: Option<String>,
    #[serde(default)]
    #[serde(rename = "visibility")]
    _visibility: Option<String>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawRepoProtos {
    #[serde(default = "default_protos_root")]
    root: String,
    #[serde(default)]
    #[serde(rename = "toolchain")]
    _toolchain: Option<String>,
    #[serde(default = "default_generated_policy")]
    generated_code_policy: String,
}

impl Default for RawRepoProtos {
    fn default() -> Self {
        Self {
            root: default_protos_root(),
            _toolchain: None,
            generated_code_policy: default_generated_policy(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawRepoIac {
    #[serde(default = "default_core_infra_root")]
    core_infra_root: String,
    #[serde(default)]
    #[serde(rename = "app_iac_mode")]
    _app_iac_mode: Option<String>,
    #[serde(default)]
    #[serde(rename = "supported")]
    _supported: Vec<String>,
}

impl Default for RawRepoIac {
    fn default() -> Self {
        Self {
            core_infra_root: default_core_infra_root(),
            _app_iac_mode: None,
            _supported: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawRepoAi {
    #[serde(default = "default_agent_skills_root")]
    agent_skills_root: String,
    #[serde(default = "default_context_output")]
    context_output: String,
    #[serde(default)]
    instructions: AgentInstructions,
    #[serde(default)]
    skills: AgentSkills,
    #[serde(default)]
    skills_root: Option<String>,
}

impl Default for RawRepoAi {
    fn default() -> Self {
        Self {
            agent_skills_root: default_agent_skills_root(),
            context_output: default_context_output(),
            instructions: AgentInstructions::default(),
            skills: AgentSkills::default(),
            skills_root: None,
        }
    }
}

impl RawRepoAi {
    /// The skills root `ai.skills` needs: required under `clade`, refused under `files`, which
    /// writes `ai.agent_skills_root` instead.
    fn skills_root(&self) -> Result<Option<RepoRelativePath>, Diagnostic> {
        match (self.skills, &self.skills_root) {
            (AgentSkills::Clade, Some(root)) => RepoRelativePath::new(root.clone()).map(Some),
            (AgentSkills::Clade, None) => Err(Diagnostic::error(
                "manifest.repo.ai_skills_root",
                "`ai.skills: clade` needs `ai.skills_root`, the directory that holds the \
                 generated skills",
            )),
            (AgentSkills::Files, Some(_)) => Err(Diagnostic::error(
                "manifest.repo.ai_skills_root",
                "`ai.skills_root` applies to `ai.skills: clade` only; `files` writes \
                 `ai.agent_skills_root`",
            )),
            (AgentSkills::Files, None) => Ok(None),
        }
    }

    /// The directories the generated skills go to.
    fn skill_roots(&self) -> Result<Vec<SkillRoot>, Diagnostic> {
        Ok(SkillRoot::of(
            self.skills,
            &RepoRelativePath::new(self.agent_skills_root.clone())?,
            self.skills_root()?.as_ref(),
        ))
    }
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawRepoPolicies {
    #[serde(default)]
    cross_app_dependency: Option<RawModePolicy>,
    #[serde(default)]
    framework_internal_dependency: Option<RawModePolicy>,
    #[serde(default)]
    generated_code: Option<RawGeneratedPolicy>,
    #[serde(default)]
    package_privacy: Option<RawModePolicy>,
    #[serde(default)]
    dependency_drift: Option<RawModePolicy>,
    #[serde(default)]
    unowned_files: Option<RawModePolicy>,
    #[serde(default)]
    editable_scope: Option<RawModePolicy>,
    #[serde(default)]
    prod_change: Option<RawProdChangePolicy>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawModePolicy {
    mode: String,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawGeneratedPolicy {
    direct_edit: String,
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawProdChangePolicy {
    #[serde(default)]
    required_owners: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawRepoInspection {
    #[serde(default)]
    code_size: RawCodeSizeConfig,
    #[serde(default)]
    guard: RawCodeGuardConfig,
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawCodeGuardConfig {
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    rules: BTreeMap<String, String>,
    #[serde(default)]
    allow_secret_patterns: Vec<String>,
    #[serde(default)]
    excludes: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawCodeSizeConfig {
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    generated_code: Option<String>,
    #[serde(default)]
    max_files: Option<usize>,
    #[serde(default)]
    max_file_bytes: Option<usize>,
    #[serde(default)]
    rules: RawCodeSizeRuleConfigSet,
    #[serde(default)]
    languages: BTreeMap<String, RawCodeLanguageConfig>,
    #[serde(default)]
    excludes: Vec<String>,
    #[serde(default)]
    overrides: Vec<RawCodeSizeOverride>,
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawCodeLanguageConfig {
    #[serde(default)]
    enabled: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawCodeSizeRuleConfigSet {
    #[serde(default)]
    file: Option<RawCodeSizeRuleConfig>,
    #[serde(default)]
    function: Option<RawCodeSizeRuleConfig>,
    #[serde(default)]
    block: Option<RawCodeSizeRuleConfig>,
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawCodeSizeRuleConfig {
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    max_lines: Option<u32>,
    #[serde(default)]
    severity: Option<String>,
    #[serde(default)]
    include_tests: Option<bool>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawCodeSizeOverride {
    paths: Vec<String>,
    #[serde(default)]
    rules: RawCodeSizeRuleConfigSet,
    reason: String,
}

impl RawRepoInspection {
    fn into_domain(self) -> Result<RepoInspectionConfig, Diagnostic> {
        Ok(RepoInspectionConfig {
            code_size: self.code_size.into_domain()?,
            guard: self.guard.into_domain()?,
        })
    }
}

impl RawCodeGuardConfig {
    fn into_domain(self) -> Result<CodeGuardConfig, Diagnostic> {
        let mut config = CodeGuardConfig::default();
        if let Some(enabled) = self.enabled {
            config.enabled = enabled;
        }
        for (rule, mode) in bounded_map(self.rules, 64, "manifest.inspection.guard.too_many_rules")?
        {
            if rule.is_empty() || rule.len() > 128 {
                return Err(Diagnostic::error(
                    "manifest.inspection.guard.rule_invalid",
                    "guard rule name must be 1..=128 bytes",
                ));
            }
            config.rules.insert(rule, parse_policy_mode(&mode)?);
        }
        if self.allow_secret_patterns.len() > 64 {
            return Err(Diagnostic::error(
                "manifest.inspection.guard.too_many_secret_patterns",
                "inspection.guard.allow_secret_patterns cannot exceed 64 entries",
            ));
        }
        for pattern in self.allow_secret_patterns {
            if pattern.is_empty() || pattern.len() > 256 {
                return Err(Diagnostic::error(
                    "manifest.inspection.guard.secret_pattern_invalid",
                    "allow_secret_patterns entries must be 1..=256 bytes",
                ));
            }
            config.allow_secret_patterns.push(pattern);
        }
        if self.excludes.len() > 64 {
            return Err(Diagnostic::error(
                "manifest.inspection.guard.too_many_excludes",
                "inspection.guard.excludes cannot exceed 64 entries",
            ));
        }
        for glob in self.excludes {
            config.excludes.push(RepoGlob::new(glob)?);
        }
        Ok(config)
    }
}

impl RawCodeSizeConfig {
    fn into_domain(self) -> Result<CodeSizeConfig, Diagnostic> {
        let mut config = CodeSizeConfig::default();
        if let Some(enabled) = self.enabled {
            config.enabled = enabled;
        }
        if let Some(generated_code) = self.generated_code {
            config.generated_code = parse_generated_code_inspection_mode(&generated_code)?;
        }
        if let Some(max_files) = self.max_files {
            config.max_files = nonzero_usize_bounded(
                max_files,
                INSPECTION_MAX_FILES,
                "manifest.inspection.max_files",
                "inspection.code_size.max_files",
            )?;
        }
        if let Some(max_file_bytes) = self.max_file_bytes {
            config.max_file_bytes = nonzero_usize_bounded(
                max_file_bytes,
                INSPECTION_MAX_FILE_BYTES,
                "manifest.inspection.max_file_bytes",
                "inspection.code_size.max_file_bytes",
            )?;
        }
        self.rules.apply_to(&mut config.rules)?;
        for (name, raw) in bounded_map(self.languages, 16, "manifest.inspection.language.too_many")?
        {
            let language = parse_code_language(&name)?;
            let entry = config.languages.entry(language).or_default();
            if let Some(enabled) = raw.enabled {
                entry.enabled = enabled;
            }
        }
        if !self.excludes.is_empty() {
            config.excludes = bounded_vec(
                self.excludes,
                INSPECTION_GLOB_LIMIT,
                "manifest.inspection.exclude.too_many",
            )?
            .into_iter()
            .map(RepoGlob::new)
            .collect::<Result<Vec<_>, _>>()?;
        }
        config.overrides = bounded_vec(
            self.overrides,
            INSPECTION_OVERRIDE_LIMIT,
            "manifest.inspection.override.too_many",
        )?
        .into_iter()
        .map(RawCodeSizeOverride::into_domain)
        .collect::<Result<Vec<_>, _>>()?;
        Ok(config)
    }
}

impl RawCodeSizeRuleConfigSet {
    fn apply_to(self, rules: &mut CodeSizeRuleConfigSet) -> Result<(), Diagnostic> {
        if let Some(file) = self.file {
            file.apply_to(&mut rules.file)?;
        }
        if let Some(function) = self.function {
            function.apply_to(&mut rules.function)?;
        }
        if let Some(block) = self.block {
            block.apply_to(&mut rules.block)?;
        }
        Ok(())
    }

    fn into_patch_set(self) -> Result<CodeSizeRuleConfigPatchSet, Diagnostic> {
        Ok(CodeSizeRuleConfigPatchSet {
            file: self
                .file
                .map(RawCodeSizeRuleConfig::into_patch)
                .transpose()?,
            function: self
                .function
                .map(RawCodeSizeRuleConfig::into_patch)
                .transpose()?,
            block: self
                .block
                .map(RawCodeSizeRuleConfig::into_patch)
                .transpose()?,
        })
    }
}

impl RawCodeSizeRuleConfig {
    fn apply_to(self, rule: &mut CodeSizeRuleConfig) -> Result<(), Diagnostic> {
        if let Some(enabled) = self.enabled {
            rule.enabled = enabled;
        }
        if let Some(max_lines) = self.max_lines {
            rule.max_lines = nonzero_u32_bounded(
                max_lines,
                INSPECTION_MAX_LINES,
                "manifest.inspection.max_lines",
                "inspection.code_size.rules.*.max_lines",
            )?;
        }
        if let Some(severity) = self.severity {
            rule.severity = parse_severity(&severity)?;
        }
        if let Some(include_tests) = self.include_tests {
            rule.include_tests = include_tests;
        }
        Ok(())
    }

    fn into_patch(self) -> Result<CodeSizeRuleConfigPatch, Diagnostic> {
        Ok(CodeSizeRuleConfigPatch {
            enabled: self.enabled,
            max_lines: self
                .max_lines
                .map(|value| {
                    nonzero_u32_bounded(
                        value,
                        INSPECTION_MAX_LINES,
                        "manifest.inspection.max_lines",
                        "inspection.code_size.overrides.*.rules.*.max_lines",
                    )
                })
                .transpose()?,
            severity: self.severity.as_deref().map(parse_severity).transpose()?,
            include_tests: self.include_tests,
        })
    }
}

impl RawCodeSizeOverride {
    fn into_domain(self) -> Result<CodeSizeOverride, Diagnostic> {
        if self.reason.trim().is_empty()
            || self.reason.len() > INSPECTION_OVERRIDE_REASON_MAX_BYTES
            || self.reason.bytes().any(|byte| byte.is_ascii_control())
        {
            return Err(Diagnostic::error(
                "manifest.inspection.override.reason",
                "inspection override reason must be non-empty, length-bounded, and single-line",
            ));
        }
        Ok(CodeSizeOverride {
            paths: bounded_vec(
                self.paths,
                INSPECTION_GLOB_LIMIT,
                "manifest.inspection.override.path.too_many",
            )?
            .into_iter()
            .map(RepoGlob::new)
            .collect::<Result<Vec<_>, _>>()?,
            rules: self.rules.into_patch_set()?,
            reason: self.reason,
        })
    }
}

impl RawRepoManifest {
    fn into_domain(self) -> Result<RepoManifest, Diagnostic> {
        let schema = SchemaId::new(self.schema)?;
        if schema.as_str() != "company.repo/v1" {
            return Err(Diagnostic::error(
                "manifest.schema.unsupported",
                "repo manifest schema must be company.repo/v1",
            ));
        }
        let layout = parse_repo_layout(&self.layout)?;
        let default_owner = self.defaults.owner.map(OwnerHandle::new).transpose()?;
        let policies = RepoPolicySet {
            cross_app_dependency: self
                .policies
                .cross_app_dependency
                .map_or(Ok(PolicyMode::Deny), |policy| {
                    parse_policy_mode(&policy.mode)
                })?,
            framework_internal_dependency: self
                .policies
                .framework_internal_dependency
                .map_or(Ok(PolicyMode::Deny), |policy| {
                    parse_policy_mode(&policy.mode)
                })?,
            generated_code_direct_edit: self
                .policies
                .generated_code
                .map_or(Ok(PolicyMode::Deny), |policy| {
                    parse_policy_mode(&policy.direct_edit)
                })?,
            package_privacy: self
                .policies
                .package_privacy
                .map_or(Ok(PolicyMode::Warn), |policy| {
                    parse_policy_mode(&policy.mode)
                })?,
            dependency_drift: self
                .policies
                .dependency_drift
                .map_or(Ok(PolicyMode::Warn), |policy| {
                    parse_policy_mode(&policy.mode)
                })?,
            unowned_files: self
                .policies
                .unowned_files
                .map_or(Ok(PolicyMode::Warn), |policy| {
                    parse_policy_mode(&policy.mode)
                })?,
            editable_scope: self
                .policies
                .editable_scope
                .map_or(Ok(PolicyMode::Allow), |policy| {
                    parse_policy_mode(&policy.mode)
                })?,
            prod_change_required_owners: bounded_vec(
                self.policies
                    .prod_change
                    .map_or_else(Vec::new, |policy| policy.required_owners),
                OWNER_LIMIT,
                "manifest.owner.too_many",
            )?
            .into_iter()
            .map(OwnerHandle::new)
            .collect::<Result<Vec<_>, _>>()?,
        };
        Ok(RepoManifest {
            schema,
            name: RepoName::new(self.name)?,
            layout,
            default_owner,
            protos_root: RepoRelativePath::new(self.protos.root)?,
            core_infra_root: RepoRelativePath::new(self.iac.core_infra_root)?,
            skills_root: self.ai.skills_root()?,
            agent_skills: self.ai.skills,
            agent_skills_root: RepoRelativePath::new(self.ai.agent_skills_root)?,
            context_output: RepoRelativePath::new(self.ai.context_output)?,
            agent_instructions: self.ai.instructions,
            generated_code_policy: parse_generated_policy(&self.protos.generated_code_policy)?,
            policies,
            inspection: self.inspection.into_domain()?,
        })
    }
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawProjectManifest {
    schema: String,
    name: String,
    kind: String,
    path: String,
    #[serde(default)]
    owners: Vec<String>,
    #[serde(default)]
    visibility: Option<String>,
    #[serde(default)]
    workspaces: Vec<RawWorkspaceSpec>,
    #[serde(default)]
    depends_on: Vec<String>,
    #[serde(default)]
    tasks: BTreeMap<String, Vec<RawTaskCommand>>,
    #[serde(default)]
    iac: Option<RawIacSpec>,
    #[serde(default)]
    deploy: Option<RawDeploySpec>,
    #[serde(default)]
    dns: RawProjectDnsSpec,
    #[serde(default)]
    cdn: Option<RawCdnSpec>,
    #[serde(default)]
    ops: RawProjectOpsSpec,
    #[serde(default)]
    protos: RawProjectProtoSpec,
    #[serde(default)]
    ai: RawProjectAiSpec,
    #[serde(default)]
    public_facades: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    public_clients: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    internal: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    modules: RawModulesSpec,
    #[serde(default)]
    policies: BTreeMap<String, serde_json::Value>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawWorkspaceSpec {
    name: String,
    language: String,
    #[serde(default)]
    toolchain: Option<String>,
    root: String,
    manifest: String,
    #[serde(default)]
    lockfile: Option<String>,
    #[serde(default)]
    target_dir: Option<String>,
    #[serde(default)]
    cache_dir: Option<String>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawTaskCommand {
    #[serde(default)]
    timeout_seconds: Option<u64>,
    #[serde(default)]
    max_output_bytes: Option<usize>,
    #[serde(default)]
    cache: RawTaskCacheConfig,
    workspace: String,
    command: String,
    #[serde(default)]
    depends_on: Vec<RawTaskDependency>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawTaskDependency {
    project: String,
    workspace: String,
    task: String,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawIacSpec {
    root: String,
    provider: String,
    #[serde(default)]
    stacks: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawDeploySpec {
    root: String,
    #[serde(default)]
    environments: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawProjectDnsSpec {
    #[serde(default)]
    provider: Option<String>,
    #[serde(default)]
    records: Vec<RawDnsRecordSpec>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawDnsRecordSpec {
    name: String,
    #[serde(rename = "type")]
    record_type: String,
    #[serde(default)]
    target: Option<RawDnsTargetSpec>,
    #[serde(default)]
    value: Option<String>,
    #[serde(default)]
    proxied: Option<bool>,
    #[serde(default)]
    ttl: Option<u32>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawDnsTargetSpec {
    kind: String,
    output: String,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawCdnSpec {
    provider: String,
    #[serde(default)]
    aliases: Vec<String>,
    #[serde(default)]
    expected_response_headers: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawProjectOpsSpec {
    #[serde(default)]
    probes: Vec<RawProbeSpec>,
    #[serde(default)]
    runtime_dependencies: Vec<RawRuntimeDependencySpec>,
    #[serde(default)]
    manual_state: Vec<RawManualStateRecord>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawProbeSpec {
    name: String,
    method: String,
    url: String,
    #[serde(default)]
    expect: RawProbeExpectation,
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawProbeExpectation {
    #[serde(default)]
    status: Option<u16>,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    #[serde(default)]
    body_contains: Option<String>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawRuntimeDependencySpec {
    project: String,
    endpoint: String,
    purpose: String,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawManualStateRecord {
    kind: String,
    resource: String,
    status: String,
    #[serde(default)]
    managed_equivalent: Option<String>,
    #[serde(default)]
    cleanup_command: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawProjectProtoSpec {
    #[serde(default)]
    owns: Vec<String>,
    #[serde(default)]
    consumes: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawProjectAiSpec {
    #[serde(default)]
    editable: Vec<String>,
    #[serde(default)]
    do_not_edit: Vec<String>,
    #[serde(default)]
    docs: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawModulesSpec {
    #[serde(default)]
    public: Vec<String>,
    #[serde(default)]
    internal: Vec<String>,
}

impl RawProjectManifest {
    fn into_domain(self, source: RepoRelativePath) -> Result<ProjectManifest, Diagnostic> {
        let schema = SchemaId::new(self.schema)?;
        if schema.as_str() != "company.project/v1" {
            return Err(Diagnostic::error(
                "manifest.schema.unsupported",
                "project manifest schema must be company.project/v1",
            ));
        }
        let workspaces = bounded_vec(
            self.workspaces,
            WORKSPACE_LIMIT,
            "manifest.workspace.too_many",
        )?
        .into_iter()
        .map(RawWorkspaceSpec::into_domain)
        .collect::<Result<Vec<_>, _>>()?;
        validate_unique_workspace_names(&workspaces)?;
        let workspace_names = workspaces
            .iter()
            .map(|workspace| workspace.name.clone())
            .collect::<BTreeSet<_>>();
        let tasks = bounded_map(self.tasks, TASK_LIMIT, "manifest.task.too_many")?
            .into_iter()
            .map(|(name, commands)| {
                let name = TaskName::new(name)?;
                let commands = bounded_vec(
                    commands,
                    TASK_COMMAND_LIMIT,
                    "manifest.task_command.too_many",
                )?
                .into_iter()
                .map(RawTaskCommand::into_domain)
                .collect::<Result<Vec<_>, _>>()?;
                for command in &commands {
                    if !workspace_names.contains(&command.workspace) {
                        return Err(Diagnostic::error(
                            "manifest.task.unknown_workspace",
                            format!(
                                "task `{name}` references unknown workspace `{}`",
                                command.workspace
                            ),
                        ));
                    }
                }
                Ok((name, commands))
            })
            .collect::<Result<BTreeMap<_, _>, _>>()?;
        Ok(ProjectManifest {
            schema,
            name: ProjectName::new(self.name)?,
            kind: parse_project_kind(&self.kind)?,
            path: RepoRelativePath::new(self.path)?,
            owners: bounded_vec(self.owners, OWNER_LIMIT, "manifest.owner.too_many")?
                .into_iter()
                .map(OwnerHandle::new)
                .collect::<Result<Vec<_>, _>>()?,
            visibility: self
                .visibility
                .as_deref()
                .map_or(Ok(Visibility::Internal), parse_visibility)?,
            workspaces,
            depends_on: bounded_vec(
                self.depends_on,
                DEPENDENCY_LIMIT,
                "manifest.dependency.too_many",
            )?
            .into_iter()
            .map(ProjectDependency::parse)
            .collect::<Result<Vec<_>, _>>()?,
            tasks,
            iac: self.iac.map(RawIacSpec::into_domain).transpose()?,
            deploy: self.deploy.map(RawDeploySpec::into_domain).transpose()?,
            dns: self.dns.into_domain()?,
            cdn: self.cdn.map(RawCdnSpec::into_domain).transpose()?,
            ops: self.ops.into_domain()?,
            protos: self.protos.into_domain()?,
            ai: self.ai.into_domain()?,
            areas: ProjectAreas {
                public_facades: parse_area_map(self.public_facades)?,
                public_clients: parse_area_map(self.public_clients)?,
                internal: parse_area_map(self.internal)?,
                public_modules: bounded_vec(
                    self.modules.public,
                    PATTERN_LIMIT,
                    "manifest.module.too_many",
                )?
                .into_iter()
                .map(ProjectRelativePath::new)
                .collect::<Result<Vec<_>, _>>()?,
                internal_modules: bounded_vec(
                    self.modules.internal,
                    PATTERN_LIMIT,
                    "manifest.module.too_many",
                )?
                .into_iter()
                .map(ProjectRelativePath::new)
                .collect::<Result<Vec<_>, _>>()?,
            },
            policies: self.policies,
            source,
        })
    }
}

impl RawWorkspaceSpec {
    fn into_domain(self) -> Result<WorkspaceSpec, Diagnostic> {
        let root = ProjectRelativePath::new(self.root)?;
        let manifest = ProjectRelativePath::new(self.manifest)?;
        if root.as_str() != "."
            && !manifest
                .as_str()
                .starts_with(&format!("{}/", root.as_str()))
        {
            return Err(Diagnostic::error(
                "manifest.workspace.manifest_outside_root",
                "workspace manifest must live under the workspace root",
            ));
        }
        Ok(WorkspaceSpec {
            name: WorkspaceName::new(self.name)?,
            language: parse_workspace_language(&self.language)?,
            toolchain: self
                .toolchain
                .as_deref()
                .map(Toolchain::parse)
                .transpose()?,
            root,
            manifest,
            lockfile: self.lockfile.map(ProjectRelativePath::new).transpose()?,
            target_dir: self
                .target_dir
                .as_deref()
                .map(ToolDirectory::parse)
                .transpose()?,
            cache_dir: self
                .cache_dir
                .as_deref()
                .map(ToolDirectory::parse)
                .transpose()?,
        })
    }
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawTaskCacheConfig {
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    inputs: Vec<String>,
    #[serde(default)]
    outputs: Vec<String>,
    #[serde(default)]
    env: Vec<String>,
    #[serde(default)]
    runtime: Vec<String>,
}

impl RawTaskCacheConfig {
    fn into_domain(self) -> Result<TaskCacheConfig, Diagnostic> {
        let config = TaskCacheConfig {
            enabled: self.enabled,
            inputs: bounded_vec(self.inputs, 256, "manifest.cache.inputs")?
                .into_iter()
                .map(RepoGlob::new)
                .collect::<Result<_, _>>()?,
            outputs: bounded_vec(self.outputs, 64, "manifest.cache.outputs")?
                .into_iter()
                .map(RepoRelativePath::new)
                .collect::<Result<_, _>>()?,
            env: bounded_vec(self.env, 64, "manifest.cache.env")?,
            runtime: bounded_vec(self.runtime, 16, "manifest.cache.runtime")?
                .into_iter()
                .map(|command| CommandSpec::parse(&command))
                .collect::<Result<_, _>>()?,
        };
        if config.env.iter().any(|name| {
            name.is_empty()
                || name.len() > 128
                || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        }) {
            return Err(Diagnostic::error(
                "manifest.cache.env",
                "cache environment names must be bounded ASCII identifiers",
            ));
        }
        if config.enabled && config.inputs.is_empty() {
            return Err(Diagnostic::error(
                "manifest.cache.inputs",
                "enabled task cache requires explicit input patterns",
            ));
        }
        Ok(config)
    }
}

impl RawTaskCommand {
    fn into_domain(self) -> Result<TaskCommand, Diagnostic> {
        let mut execution = TaskExecutionOptions::default();
        execution.timeout_seconds = self.timeout_seconds.unwrap_or(execution.timeout_seconds);
        execution.max_output_bytes = self.max_output_bytes.unwrap_or(execution.max_output_bytes);
        if !(1..=86_400).contains(&execution.timeout_seconds)
            || !(1..=16_777_216).contains(&execution.max_output_bytes)
        {
            return Err(Diagnostic::error(
                "manifest.task.limits",
                "task deadline or output limit is outside the supported range",
            ));
        }
        execution.cache = self.cache.into_domain()?;
        Ok(TaskCommand {
            execution,
            workspace: WorkspaceName::new(self.workspace)?,
            command: CommandSpec::parse(&self.command)?,
            depends_on: bounded_vec(self.depends_on, 256, "manifest.task.depends_on")?
                .into_iter()
                .map(RawTaskDependency::into_domain)
                .collect::<Result<Vec<_>, _>>()?,
        })
    }
}

impl RawTaskDependency {
    fn into_domain(self) -> Result<TaskDependency, Diagnostic> {
        Ok(TaskDependency {
            project: ProjectName::new(self.project)?,
            workspace: WorkspaceName::new(self.workspace)?,
            task: TaskName::new(self.task)?,
        })
    }
}

impl RawIacSpec {
    fn into_domain(self) -> Result<IacSpec, Diagnostic> {
        Ok(IacSpec {
            root: ProjectRelativePath::new(self.root)?,
            provider: parse_iac_provider(&self.provider)?,
            stacks: self.stacks,
        })
    }
}

impl RawDeploySpec {
    fn into_domain(self) -> Result<DeploySpec, Diagnostic> {
        Ok(DeploySpec {
            root: ProjectRelativePath::new(self.root)?,
            environments: self.environments,
        })
    }
}

impl RawProjectDnsSpec {
    fn into_domain(self) -> Result<ProjectDnsSpec, Diagnostic> {
        if let Some(provider) = &self.provider {
            validate_ops_text("dns provider", provider)?;
        }
        Ok(ProjectDnsSpec {
            provider: self.provider,
            records: bounded_vec(self.records, OPS_RECORD_LIMIT, "manifest.dns.too_many")?
                .into_iter()
                .map(RawDnsRecordSpec::into_domain)
                .collect::<Result<Vec<_>, _>>()?,
        })
    }
}

impl RawDnsRecordSpec {
    fn into_domain(self) -> Result<crate::domain::DnsRecordSpec, Diagnostic> {
        validate_ops_text("dns record", &self.name)?;
        validate_ops_text("dns record type", &self.record_type)?;
        let target = match (self.target, self.value) {
            (Some(target), None) => target.into_domain()?,
            (None, Some(value)) => {
                validate_ops_text("dns target", &value)?;
                value
            }
            (None, None) => {
                return Err(Diagnostic::error(
                    "manifest.dns.target_missing",
                    "dns records require either target or value",
                ));
            }
            (Some(_), Some(_)) => {
                return Err(Diagnostic::error(
                    "manifest.dns.target_ambiguous",
                    "dns records cannot declare both target and value",
                ));
            }
        };
        Ok(crate::domain::DnsRecordSpec {
            name: self.name,
            record_type: self.record_type,
            target,
            proxied: self.proxied,
            ttl: self.ttl,
        })
    }
}

impl RawDnsTargetSpec {
    fn into_domain(self) -> Result<String, Diagnostic> {
        validate_ops_text("dns target kind", &self.kind)?;
        validate_ops_text("dns target output", &self.output)?;
        Ok(format!("{}:{}", self.kind, self.output))
    }
}

impl RawCdnSpec {
    fn into_domain(self) -> Result<CdnSpec, Diagnostic> {
        validate_ops_text("cdn provider", &self.provider)?;
        let aliases = bounded_vec(self.aliases, OPS_RECORD_LIMIT, "manifest.cdn.too_many")?
            .into_iter()
            .map(|alias| {
                validate_ops_text("cdn alias", &alias)?;
                Ok(alias)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let expected_response_headers = bounded_vec(
            self.expected_response_headers,
            OPS_RECORD_LIMIT,
            "manifest.cdn.header_too_many",
        )?
        .into_iter()
        .map(|header| {
            validate_ops_text("cdn expected header", &header)?;
            Ok(header)
        })
        .collect::<Result<Vec<_>, _>>()?;
        Ok(CdnSpec {
            provider: self.provider,
            aliases,
            expected_response_headers,
        })
    }
}

impl RawProjectOpsSpec {
    fn into_domain(self) -> Result<ProjectOpsSpec, Diagnostic> {
        Ok(ProjectOpsSpec {
            probes: bounded_vec(self.probes, OPS_RECORD_LIMIT, "manifest.ops.probe_too_many")?
                .into_iter()
                .map(RawProbeSpec::into_domain)
                .collect::<Result<Vec<_>, _>>()?,
            runtime_dependencies: bounded_vec(
                self.runtime_dependencies,
                OPS_RECORD_LIMIT,
                "manifest.ops.runtime_dependency_too_many",
            )?
            .into_iter()
            .map(RawRuntimeDependencySpec::into_domain)
            .collect::<Result<Vec<_>, _>>()?,
            manual_state: bounded_vec(
                self.manual_state,
                OPS_RECORD_LIMIT,
                "manifest.ops.manual_state_too_many",
            )?
            .into_iter()
            .map(RawManualStateRecord::into_domain)
            .collect::<Result<Vec<_>, _>>()?,
        })
    }
}

impl RawProbeSpec {
    fn into_domain(self) -> Result<ProbeSpec, Diagnostic> {
        validate_ops_text("probe name", &self.name)?;
        validate_ops_text("probe method", &self.method)?;
        validate_ops_text("probe url", &self.url)?;
        Ok(ProbeSpec {
            name: self.name,
            method: self.method,
            url: self.url,
            expect: self.expect.into_domain()?,
            classification: None,
        })
    }
}

impl RawProbeExpectation {
    fn into_domain(self) -> Result<ProbeExpectation, Diagnostic> {
        let headers = bounded_map(
            self.headers,
            OPS_RECORD_LIMIT,
            "manifest.ops.probe_header_too_many",
        )?
        .into_iter()
        .map(|(name, value)| {
            validate_ops_text("probe header name", &name)?;
            validate_ops_text("probe header value", &value)?;
            Ok((name, value))
        })
        .collect::<Result<BTreeMap<_, _>, _>>()?;
        if let Some(body) = &self.body_contains {
            validate_ops_text("probe body expectation", body)?;
        }
        Ok(ProbeExpectation {
            status: self.status,
            headers,
            body_contains: self.body_contains,
        })
    }
}

impl RawRuntimeDependencySpec {
    fn into_domain(self) -> Result<RuntimeDependencySpec, Diagnostic> {
        validate_ops_text("runtime endpoint", &self.endpoint)?;
        validate_ops_text("runtime dependency purpose", &self.purpose)?;
        Ok(RuntimeDependencySpec {
            project: ProjectName::new(self.project)?,
            endpoint: self.endpoint,
            purpose: self.purpose,
        })
    }
}

impl RawManualStateRecord {
    fn into_domain(self) -> Result<ManualStateRecord, Diagnostic> {
        validate_ops_text("manual state kind", &self.kind)?;
        validate_ops_text("manual state resource", &self.resource)?;
        validate_ops_text("manual state status", &self.status)?;
        if let Some(value) = &self.managed_equivalent {
            validate_ops_text("manual state managed equivalent", value)?;
        }
        let cleanup_command = self
            .cleanup_command
            .map(|command| {
                let spec = CommandSpec::parse(&command)?;
                Ok(ProcessCommand {
                    program: spec.program,
                    args: spec.args,
                    ..ProcessCommand::default()
                })
            })
            .transpose()?;
        Ok(ManualStateRecord {
            kind: self.kind,
            resource: self.resource,
            status: self.status,
            managed_equivalent: self.managed_equivalent,
            cleanup_command,
        })
    }
}

impl RawProjectProtoSpec {
    fn into_domain(self) -> Result<ProjectProtoSpec, Diagnostic> {
        Ok(ProjectProtoSpec {
            owns: bounded_vec(self.owns, PATTERN_LIMIT, "manifest.proto.too_many")?
                .into_iter()
                .map(RepoGlob::new)
                .collect::<Result<Vec<_>, _>>()?,
            consumes: bounded_vec(self.consumes, PATTERN_LIMIT, "manifest.proto.too_many")?
                .into_iter()
                .map(RepoGlob::new)
                .collect::<Result<Vec<_>, _>>()?,
        })
    }
}

impl RawProjectAiSpec {
    fn into_domain(self) -> Result<ProjectAiSpec, Diagnostic> {
        Ok(ProjectAiSpec {
            editable: bounded_vec(self.editable, PATTERN_LIMIT, "manifest.ai.too_many")?
                .into_iter()
                .map(RepoGlob::new)
                .collect::<Result<Vec<_>, _>>()?,
            do_not_edit: bounded_vec(self.do_not_edit, PATTERN_LIMIT, "manifest.ai.too_many")?
                .into_iter()
                .map(RepoGlob::new)
                .collect::<Result<Vec<_>, _>>()?,
            docs: bounded_vec(self.docs, PATTERN_LIMIT, "manifest.ai.too_many")?
                .into_iter()
                .map(ProjectRelativePath::new)
                .collect::<Result<Vec<_>, _>>()?,
        })
    }
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawTemplateManifest {
    schema: String,
    name: String,
    kind: String,
    engine: String,
    #[serde(default)]
    inputs: Vec<RawTemplateInput>,
    #[serde(default)]
    files: Vec<RawTemplateFile>,
    #[serde(default)]
    post_render: RawTemplatePostRender,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawTemplateInput {
    name: String,
    #[serde(rename = "type")]
    input_type: String,
    #[serde(default)]
    required: bool,
    #[serde(default)]
    default: Option<serde_json::Value>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawTemplateFile {
    source: String,
    target: String,
    #[serde(default = "default_template_mode")]
    mode: String,
    #[serde(default)]
    when: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RawTemplatePostRender {
    #[serde(default)]
    validate: Vec<String>,
}

impl RawTemplateManifest {
    fn into_domain(self) -> Result<TemplateManifest, Diagnostic> {
        let schema = SchemaId::new(self.schema)?;
        if schema.as_str() != "repoctl.template/v1" {
            return Err(Diagnostic::error(
                "manifest.schema.unsupported",
                "template manifest schema must be repoctl.template/v1",
            ));
        }
        Ok(TemplateManifest {
            schema,
            name: self.name,
            kind: self.kind,
            engine: self.engine,
            inputs: bounded_vec(
                self.inputs,
                TEMPLATE_INPUT_LIMIT,
                "manifest.template.input_too_many",
            )?
            .into_iter()
            .map(RawTemplateInput::into_domain)
            .collect::<Result<Vec<_>, _>>()?,
            files: bounded_vec(
                self.files,
                TEMPLATE_FILE_LIMIT,
                "manifest.template.file_too_many",
            )?
            .into_iter()
            .map(RawTemplateFile::into_domain)
            .collect::<Result<Vec<_>, _>>()?,
            post_render_validate: self
                .post_render
                .validate
                .into_iter()
                .map(|command| {
                    let spec = CommandSpec::parse(&command)?;
                    if spec.program != "repoctl" {
                        return Err(Diagnostic::error(
                            "manifest.template.post_render",
                            "post-render validate commands must call repoctl",
                        ));
                    }
                    Ok(spec)
                })
                .collect::<Result<Vec<_>, _>>()?,
        })
    }
}

impl RawTemplateInput {
    fn into_domain(self) -> Result<TemplateInput, Diagnostic> {
        validate_template_identifier(&self.name)?;
        Ok(TemplateInput {
            name: self.name,
            input_type: self.input_type,
            required: self.required,
            default: self.default,
        })
    }
}

impl RawTemplateFile {
    fn into_domain(self) -> Result<TemplateFile, Diagnostic> {
        Ok(TemplateFile {
            source: ProjectRelativePath::new(self.source)?,
            target: self.target,
            mode: self.mode,
            when: self.when,
        })
    }
}

fn ensure_size(source: &ManifestSource) -> Result<(), RepoctlError> {
    if source.bytes.len() > MANIFEST_MAX_BYTES {
        return Err(RepoctlError::diagnostic(
            Diagnostic::error(
                "manifest.too_large",
                format!("manifest exceeds {MANIFEST_MAX_BYTES} byte limit"),
            )
            .with_path(source.path.clone()),
        ));
    }
    Ok(())
}

fn parse_yaml<T>(source: &ManifestSource) -> Result<T, RepoctlError>
where
    T: for<'de> Deserialize<'de>,
{
    let text = std::str::from_utf8(&source.bytes).map_err(|error| {
        RepoctlError::diagnostic(
            Diagnostic::error("manifest.utf8", format!("manifest is not UTF-8: {error}"))
                .with_path(source.path.clone()),
        )
    })?;
    serde_norway::from_str(text).map_err(|error| {
        RepoctlError::diagnostic(
            Diagnostic::error("manifest.yaml", format!("failed to parse YAML: {error}"))
                .with_path(source.path.clone()),
        )
    })
}

fn parse_repo_layout(value: &str) -> Result<RepoLayout, Diagnostic> {
    match value {
        "functional" => Ok(RepoLayout::Functional),
        _ => Err(Diagnostic::error(
            "manifest.repo.layout",
            "layout must be functional for v0.2",
        )),
    }
}

fn parse_policy_mode(value: &str) -> Result<PolicyMode, Diagnostic> {
    match value {
        "deny" => Ok(PolicyMode::Deny),
        "warn" => Ok(PolicyMode::Warn),
        "allow" => Ok(PolicyMode::Allow),
        _ => Err(Diagnostic::error(
            "manifest.policy.mode",
            format!("unsupported policy mode `{value}`"),
        )),
    }
}

fn parse_generated_policy(value: &str) -> Result<GeneratedCodePolicy, Diagnostic> {
    match value {
        "consumer-local" => Ok(GeneratedCodePolicy::ConsumerLocal),
        _ => Err(Diagnostic::error(
            "manifest.repo.generated_policy",
            "generated_code_policy must be consumer-local for v0.2",
        )),
    }
}

fn parse_generated_code_inspection_mode(
    value: &str,
) -> Result<GeneratedCodeInspectionMode, Diagnostic> {
    match value {
        "skip" => Ok(GeneratedCodeInspectionMode::Skip),
        "inspect" => Ok(GeneratedCodeInspectionMode::Inspect),
        _ => Err(Diagnostic::error(
            "manifest.inspection.generated_code",
            format!("unsupported generated-code inspection mode `{value}`"),
        )),
    }
}

fn parse_code_language(value: &str) -> Result<CodeLanguage, Diagnostic> {
    match value {
        "rust" => Ok(CodeLanguage::Rust),
        "typescript" => Ok(CodeLanguage::TypeScript),
        "python" => Ok(CodeLanguage::Python),
        _ => Err(Diagnostic::error(
            "manifest.inspection.language",
            format!("unsupported code-size language `{value}`"),
        )),
    }
}

fn parse_severity(value: &str) -> Result<Severity, Diagnostic> {
    match value {
        "info" => Ok(Severity::Info),
        "warning" => Ok(Severity::Warning),
        "error" => Ok(Severity::Error),
        _ => Err(Diagnostic::error(
            "manifest.inspection.severity",
            format!("unsupported inspection severity `{value}`"),
        )),
    }
}

fn parse_project_kind(value: &str) -> Result<ProjectKind, Diagnostic> {
    match value {
        "app" => Ok(ProjectKind::App),
        "framework" => Ok(ProjectKind::Framework),
        "foundation-service" => Ok(ProjectKind::FoundationService),
        "proto-root" => Ok(ProjectKind::ProtoRoot),
        "core-infra" => Ok(ProjectKind::CoreInfra),
        "core-infra-component" => Ok(ProjectKind::CoreInfraComponent),
        "tool" => Ok(ProjectKind::Tool),
        _ => Err(Diagnostic::error(
            "manifest.project.kind",
            format!("unsupported project kind `{value}`"),
        )),
    }
}

fn parse_visibility(value: &str) -> Result<Visibility, Diagnostic> {
    match value {
        "internal" => Ok(Visibility::Internal),
        "public" => Ok(Visibility::Public),
        _ => Err(Diagnostic::error(
            "manifest.project.visibility",
            format!("unsupported visibility `{value}`"),
        )),
    }
}

fn parse_workspace_language(value: &str) -> Result<WorkspaceLanguage, Diagnostic> {
    match value {
        "rust" => Ok(WorkspaceLanguage::Rust),
        "typescript" => Ok(WorkspaceLanguage::TypeScript),
        "python" => Ok(WorkspaceLanguage::Python),
        "proto" => Ok(WorkspaceLanguage::Proto),
        "iac" => Ok(WorkspaceLanguage::Iac),
        _ => Err(Diagnostic::error(
            "manifest.workspace.language",
            format!("unsupported workspace language `{value}`"),
        )),
    }
}

fn parse_iac_provider(value: &str) -> Result<IacProvider, Diagnostic> {
    match value {
        "pulumi" => Ok(IacProvider::Pulumi),
        "terraform" => Ok(IacProvider::Terraform),
        "opentofu" => Ok(IacProvider::OpenTofu),
        _ => Err(Diagnostic::error(
            "manifest.iac.provider",
            format!("unsupported IaC provider `{value}`"),
        )),
    }
}

fn parse_area_map(
    raw: BTreeMap<String, Vec<String>>,
) -> Result<BTreeMap<String, Vec<ProjectRelativePath>>, Diagnostic> {
    raw.into_iter()
        .map(|(language, paths)| {
            let paths = bounded_vec(paths, PATTERN_LIMIT, "manifest.area.too_many")?
                .into_iter()
                .map(ProjectRelativePath::new)
                .collect::<Result<Vec<_>, _>>()?;
            Ok((language, paths))
        })
        .collect::<Result<BTreeMap<_, _>, _>>()
}

fn validate_unique_workspace_names(workspaces: &[WorkspaceSpec]) -> Result<(), Diagnostic> {
    let mut seen = BTreeSet::new();
    for workspace in workspaces {
        if !seen.insert(workspace.name.clone()) {
            return Err(Diagnostic::error(
                "manifest.workspace.duplicate_name",
                format!("duplicate workspace name `{}`", workspace.name),
            ));
        }
    }
    Ok(())
}

fn validate_template_identifier(value: &str) -> Result<(), Diagnostic> {
    if value.is_empty()
        || value.len() > 64
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
    {
        return Err(Diagnostic::error(
            "manifest.template.input_name",
            "template input names must use lowercase snake_case",
        ));
    }
    Ok(())
}

fn validate_ops_text(label: &str, value: &str) -> Result<(), Diagnostic> {
    if value.is_empty() || value.len() > OPS_TEXT_MAX_BYTES {
        return Err(Diagnostic::error(
            "manifest.ops.text_invalid",
            format!("{label} must be non-empty and length-bounded"),
        ));
    }
    if value.bytes().any(|byte| byte.is_ascii_control()) {
        return Err(Diagnostic::error(
            "manifest.ops.text_invalid",
            format!("{label} cannot contain control characters"),
        ));
    }
    Ok(())
}

fn bounded_vec<T>(values: Vec<T>, limit: usize, code: &str) -> Result<Vec<T>, Diagnostic> {
    if values.len() > limit {
        Err(Diagnostic::error(
            code,
            format!("collection exceeds limit of {limit}"),
        ))
    } else {
        Ok(values)
    }
}

fn bounded_map<K, V>(
    values: BTreeMap<K, V>,
    limit: usize,
    code: &str,
) -> Result<BTreeMap<K, V>, Diagnostic> {
    if values.len() > limit {
        Err(Diagnostic::error(
            code,
            format!("map exceeds limit of {limit}"),
        ))
    } else {
        Ok(values)
    }
}

fn nonzero_u32_bounded(
    value: u32,
    max: u32,
    code: &str,
    label: &str,
) -> Result<std::num::NonZeroU32, Diagnostic> {
    if value == 0 || value > max {
        return Err(Diagnostic::error(
            code,
            format!("{label} must be in range 1..={max}"),
        ));
    }
    std::num::NonZeroU32::new(value)
        .ok_or_else(|| Diagnostic::error(code, format!("{label} must be in range 1..={max}")))
}

fn nonzero_usize_bounded(
    value: usize,
    max: usize,
    code: &str,
    label: &str,
) -> Result<std::num::NonZeroUsize, Diagnostic> {
    if value == 0 || value > max {
        return Err(Diagnostic::error(
            code,
            format!("{label} must be in range 1..={max}"),
        ));
    }
    std::num::NonZeroUsize::new(value)
        .ok_or_else(|| Diagnostic::error(code, format!("{label} must be in range 1..={max}")))
}

fn default_protos_root() -> String {
    "protos".to_string()
}

fn default_generated_policy() -> String {
    "consumer-local".to_string()
}

fn default_core_infra_root() -> String {
    "core-infra".to_string()
}

fn default_agent_skills_root() -> String {
    ".agents/skills".to_string()
}

fn default_context_output() -> String {
    "target/repoctl/context-packs".to_string()
}

fn default_template_mode() -> String {
    "managed".to_string()
}

#[cfg(test)]
mod tests {
    use super::YamlManifestParser;
    use crate::domain::{
        AgentInstructions, AgentSkills, CodeLanguage, CodeSizeRuleKind, DependencyTarget,
        ProjectKind,
    };

    const REPO: &str = r#"
schema: company.repo/v1
name: acme
layout: functional
defaults:
  owner: "@platform"
protos:
  root: protos
  generated_code_policy: consumer-local
"#;

    const PROJECT: &str = r#"
schema: company.project/v1
name: apps.catalog
kind: app
path: apps/catalog
owners:
  - "@catalog"
workspaces:
  - name: api
    language: rust
    root: api
    manifest: api/Cargo.toml
depends_on:
  - frameworks.service-runtime
  - foundations.identity.client
tasks:
  check:
    - workspace: api
      command: cargo check --workspace
"#;

    const TEMPLATE: &str = r#"
schema: repoctl.template/v1
name: app-fullstack
kind: app
engine: minijinja
inputs:
  - name: app_name
    type: string
    required: true
files:
  - source: files/project.yaml.j2
    target: "{{ app.path }}/project.yaml"
post_render:
  validate:
    - repoctl graph validate
"#;

    #[test]
    fn test_should_parse_valid_repo_manifest() {
        let manifest = YamlManifestParser
            .parse_repo_bytes("repo.yaml", REPO.as_bytes())
            .expect("repo parses");
        assert_eq!(manifest.name.as_str(), "acme");
        assert_eq!(
            manifest
                .inspection
                .code_size
                .rules
                .get(CodeSizeRuleKind::File)
                .max_lines
                .get(),
            1_000
        );
        assert!(
            manifest
                .inspection
                .code_size
                .languages
                .get(&CodeLanguage::Rust)
                .is_some_and(|config| config.enabled)
        );
    }

    #[test]
    fn test_should_default_agent_instructions_to_committed_files() {
        let manifest = YamlManifestParser
            .parse_repo_bytes("repo.yaml", REPO.as_bytes())
            .expect("repo parses");
        assert_eq!(manifest.agent_instructions, AgentInstructions::Files);
        assert_eq!(
            YamlManifestParser::repo_agent_instructions(REPO.as_bytes()).expect("setting"),
            AgentInstructions::Files
        );
    }

    #[test]
    fn test_should_parse_clade_agent_instructions() {
        let yaml =
            format!("{REPO}ai:\n  agent_skills_root: .agents/skills\n  instructions: clade\n");
        let manifest = YamlManifestParser
            .parse_repo_bytes("repo.yaml", yaml.as_bytes())
            .expect("repo parses");
        assert_eq!(manifest.agent_instructions, AgentInstructions::Clade);
        assert_eq!(
            YamlManifestParser::repo_agent_instructions(yaml.as_bytes()).expect("setting"),
            AgentInstructions::Clade
        );
    }

    #[test]
    fn test_should_default_skills_to_the_harness_roots() {
        let manifest = YamlManifestParser
            .parse_repo_bytes("repo.yaml", REPO.as_bytes())
            .expect("repo parses");
        assert_eq!(manifest.agent_skills, AgentSkills::Files);
        let roots = manifest
            .skill_roots()
            .into_iter()
            .map(|root| (root.path.to_string(), root.audience))
            .collect::<Vec<_>>();
        assert_eq!(
            roots,
            [(".agents/skills".to_string(), crate::SkillAudience::Codex),]
        );
        assert_eq!(
            YamlManifestParser::repo_skill_roots(REPO.as_bytes()).expect("roots"),
            manifest.skill_roots()
        );
    }

    #[test]
    fn test_should_parse_clade_skills_with_one_neutral_root() {
        let yaml = format!("{REPO}ai:\n  skills: clade\n  skills_root: tools/skills/skills\n");
        let manifest = YamlManifestParser
            .parse_repo_bytes("repo.yaml", yaml.as_bytes())
            .expect("repo parses");
        assert_eq!(manifest.agent_skills, AgentSkills::Clade);
        let roots = manifest.skill_roots();
        assert_eq!(roots.len(), 1);
        assert_eq!(roots[0].path.as_str(), "tools/skills/skills");
        assert_eq!(roots[0].audience, crate::SkillAudience::Any);
        assert!(roots[0].contains("tools/skills/skills/repoctl/SKILL.md"));
        assert!(!roots[0].contains("tools/skills/skills-old/SKILL.md"));
        assert_eq!(
            YamlManifestParser::repo_skill_roots(yaml.as_bytes()).expect("roots"),
            roots
        );
    }

    #[test]
    fn test_should_reject_a_skills_root_that_does_not_match_the_skills_source() {
        for ai in [
            "ai:\n  skills: clade\n",
            "ai:\n  skills_root: tools/skills/skills\n",
            "ai:\n  skills: wiki\n",
        ] {
            let yaml = format!("{REPO}{ai}");
            assert!(
                YamlManifestParser
                    .parse_repo_bytes("repo.yaml", yaml.as_bytes())
                    .is_err(),
                "{ai}"
            );
            assert!(
                YamlManifestParser::repo_skill_roots(yaml.as_bytes()).is_err(),
                "{ai}"
            );
        }
    }

    #[test]
    fn test_should_reject_unknown_agent_instructions_source() {
        let yaml = format!("{REPO}ai:\n  instructions: wiki\n");
        assert!(
            YamlManifestParser
                .parse_repo_bytes("repo.yaml", yaml.as_bytes())
                .is_err()
        );
        assert!(YamlManifestParser::repo_agent_instructions(yaml.as_bytes()).is_err());
    }

    #[test]
    fn test_should_parse_code_size_override() {
        let yaml = format!(
            "{REPO}\ninspection:\n  code_size:\n    rules:\n      function:\n        \
                 max_lines: 120\n    overrides:\n      - paths:\n          - \
                 \"crates/core/src/domain.rs\"\n        rules:\n          file:\n            \
                 max_lines: 1600\n        reason: \"public schema module\"\n"
        );
        let manifest = YamlManifestParser
            .parse_repo_bytes("repo.yaml", yaml.as_bytes())
            .expect("repo parses");
        assert_eq!(
            manifest
                .inspection
                .code_size
                .rules
                .get(CodeSizeRuleKind::Function)
                .max_lines
                .get(),
            120
        );
        assert_eq!(manifest.inspection.code_size.overrides.len(), 1);
    }

    #[test]
    fn test_should_parse_valid_project_manifest() {
        let manifest = YamlManifestParser
            .parse_project_bytes("apps/catalog/project.yaml", PROJECT.as_bytes())
            .expect("project parses");
        assert_eq!(manifest.kind, ProjectKind::App);
        assert_eq!(manifest.tasks.len(), 1);
        match &manifest.depends_on[1].target {
            DependencyTarget::Project(name) => assert_eq!(name.as_str(), "foundations.identity"),
            DependencyTarget::ProtoPackage(_) => panic!("expected project dependency"),
        }
    }

    #[test]
    fn test_should_reject_unknown_project_schema() {
        let yaml = PROJECT.replace("company.project/v1", "company.project/v9");
        let error = YamlManifestParser
            .parse_project_bytes("apps/catalog/project.yaml", yaml.as_bytes())
            .expect_err("schema is rejected");
        assert_eq!(
            error.diagnostics()[0].code.as_ref(),
            "manifest.schema.unsupported"
        );
    }

    #[test]
    fn test_should_parse_valid_template_manifest() {
        let manifest = YamlManifestParser
            .parse_template_bytes("templates/app/template.yaml", TEMPLATE.as_bytes())
            .expect("template parses");
        assert_eq!(manifest.files.len(), 1);
    }
}
