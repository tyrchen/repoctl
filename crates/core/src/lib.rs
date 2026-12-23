#![forbid(unsafe_code)]
#![warn(rust_2024_compatibility, missing_docs, missing_debug_implementations)]
// The public API intentionally mirrors the vocabulary in the v0.2 specs.
#![allow(clippy::module_name_repetitions)]
// Constructors and accessors stay lightweight; callers can decide when `#[must_use]` is useful.
#![allow(clippy::must_use_candidate)]
// Every fallible public function is documented at the type/module level to avoid repetitive noise.
#![allow(clippy::missing_errors_doc)]

//! Core domain, manifest, diagnostic, graph, and port types for repoctl.
//!
//! This crate is intentionally infrastructure-neutral. Concrete filesystem,
//! Cargo, process, and template adapters live outside of it.

pub mod diagnostic;
pub mod domain;
pub mod execution;
pub mod manifest;
pub mod migration;
pub mod ports;

pub use diagnostic::{
    Diagnostic, DiagnosticSource, RepoctlError, Severity, SourceSpan, ValidationReport,
};
pub use domain::{
    AdoptedSource, AdoptionApplyRequest, AdoptionCiMode, AdoptionFileOperation,
    AdoptionOutputFormat, AdoptionPlan, AdoptionPlanRequest, AdoptionVerifyRequest, AffectedReason,
    AffectedReport, AffectedRequest, AgentInstructions, AgentSkills, AiContext, AiContextRequest,
    BoundaryLintReport, BoundaryLintRequest, CachePruneReport, CachePruneRequest,
    CacheStatusReport, CacheStatusRequest, CdnCheck, CdnSpec, CiFallback, CiMatrixReport,
    CiMatrixRequest, CiProvider, CiWorkflowReport, CiWorkflowRequest, CodeGuardCategory,
    CodeGuardConfig, CodeGuardFinding, CodeGuardReport, CodeGuardRequest, CodeLanguage,
    CodeLanguageConfig, CodeSizeConfig, CodeSizeFinding, CodeSizeInspectionReport,
    CodeSizeInspectionRequest, CodeSizeInspectionSummary, CodeSizeOverride, CodeSizeRankEntry,
    CodeSizeResolvedConfigSummary, CodeSizeRuleConfig, CodeSizeRuleConfigPatch,
    CodeSizeRuleConfigPatchSet, CodeSizeRuleConfigSet, CodeSizeRuleKind, CodeSizeScope,
    CodeSizeSkippedReason, CodegenCheckReport, CodegenCheckRequest, CommandSpec, DependencyRewrite,
    DependencyRewriteMode, DependencySurface, DependencyTarget, DeploySpec, DiscoverRequest,
    DnsOperation, DnsRecordSpec, DoctorReport, DoctorRequest, DoctorSection, DoctorStatus,
    EdgeKind, ExplainReport, ExplainRequest, FileOperation, FixAction, FixKind, FixReport,
    FixRequest, GeneratedCodeInspectionMode, GeneratedCodePolicy, GraphEdge, GraphNode,
    GraphNodeKind, GraphPrintReport, GraphPrintRequest, GraphValidateRequest, GuardEditDecision,
    GuardEditReport, GuardEditRequest, HooksInstallReport, HooksInstallRequest,
    HygieneCheckRequest, HygieneCleanRequest, HygieneReport, IacFacadeReport, IacFacadeRequest,
    IacOperation, IacProvider, IacSpec, InitPlan, InitProfile, InitRequest, InspectionFailOn,
    ManualStateRecord, NewProjectRequest, OpsJournalAction, OpsJournalReport, OpsJournalRequest,
    OpsPlan, OpsPlanRequest, OpsReconcileReport, OpsReconcileRequest, OpsVerifyReport,
    OpsVerifyRequest, OwnerHandle, PolicyMode, PrSummary, PrSummaryRequest, ProbeExpectation,
    ProbeSpec, ProcessCommand, ProcessOutput, ProjectAiSpec, ProjectAreas, ProjectDependency,
    ProjectDnsSpec, ProjectKind, ProjectManifest, ProjectManifestSynthesis, ProjectName,
    ProjectOpsSpec, ProjectProtoSpec, ProjectRelativePath, ProtoFacadeReport, ProtoFacadeRequest,
    ProtoOperation, ProtoPackageName, ProviderCapabilityReport, ProviderCapabilityRequest,
    RenderPlan, RepoGlob, RepoGraph, RepoInspectionConfig, RepoLayout, RepoManifest, RepoName,
    RepoPolicySet, RepoRelativePath, RepoRoot, RepoSnapshot, ResolvedTemplateSource,
    RuntimeDependencySpec, SchemaId, SessionEntry, SessionJournal, SkillAudience, SkillFileDiff,
    SkillRoot, SkillsFacadeReport, SkillsFacadeRequest, SourceInventory, TaskCommand,
    TaskCommandOutput, TaskDependency, TaskName, TaskRunPlan, TaskRunReport, TaskRunRequest,
    TemplateFile, TemplateInput, TemplateListReport, TemplateListRequest, TemplateManifest,
    TemplateRenderRequest, TemplateSource, TemplateSummary, ToolDirectory, ToolPrerequisite,
    Toolchain, ValidationMode, VerificationPlan, VerifyReport, VerifyRequest, VerifyTaskResult,
    VerifyTaskStatus, Visibility, WorkspaceLanguage, WorkspaceName, WorkspaceSpec, utf8_path_buf,
    validate_project_convention,
};
pub use execution::{TaskCacheConfig, TaskExecutionOptions};
pub use manifest::{
    ManifestSource, YamlManifestParser, project_manifest_schema_json, repo_manifest_schema_json,
};
pub use migration::LockfileRefresh;
pub use ports::{
    DiscoveredEdge, FixedRepoLocator, GraphBuildInput, GraphBuilder, InMemoryRepoFileSystem,
    ManifestParser, PolicyContext, PolicyRule, ProcessRunner, RenderRequest, RenderedTemplate,
    RepoFileSystem, RepoLocator, StaticGraphBuilder, TemplateEngine, TemplateSourceResolver,
    ToolchainAdapter, ToolchainEnvironmentInput, WalkRequest, WorkspaceInspectionInput,
    WorkspaceInspector, discovered_to_graph_edge,
};
