//! SARIF 2.1.0 serialization for `repoctl` diagnostics, code guards, code size, and doctor.

use std::collections::BTreeMap;

use repoctl::{CodeGuardReport, CodeSizeInspectionReport, Diagnostic, DoctorReport, Severity};
use serde_json::{Value, json};

const SARIF_SCHEMA: &str = "https://json.schemastore.org/sarif-2.1.0.json";
const SARIF_VERSION: &str = "2.1.0";

struct SarifFinding {
    rule_id: String,
    level: &'static str,
    message: String,
    path: Option<String>,
    line: Option<u32>,
    help: Option<String>,
}

pub(crate) fn diagnostics_to_sarif(diagnostics: &[Diagnostic]) -> Value {
    let findings = diagnostics.iter().map(from_diagnostic).collect::<Vec<_>>();
    build_sarif_log(&findings)
}

pub(crate) fn doctor_to_sarif(report: &DoctorReport) -> Value {
    let findings = report
        .sections
        .iter()
        .flat_map(|section| section.diagnostics.iter().map(from_diagnostic))
        .collect::<Vec<_>>();
    build_sarif_log(&findings)
}

pub(crate) fn code_guard_to_sarif(report: &CodeGuardReport) -> Value {
    let mut findings: Vec<SarifFinding> = report.diagnostics.iter().map(from_diagnostic).collect();
    for finding in &report.findings {
        findings.push(SarifFinding {
            rule_id: finding.rule.clone(),
            level: sarif_level(&finding.severity),
            message: finding.message.clone(),
            path: Some(finding.path.to_string()),
            line: Some(finding.line.get()),
            help: finding.help.clone(),
        });
    }
    build_sarif_log(&findings)
}

pub(crate) fn code_size_to_sarif(report: &CodeSizeInspectionReport) -> Value {
    let mut findings: Vec<SarifFinding> = report.diagnostics.iter().map(from_diagnostic).collect();
    for finding in &report.findings {
        findings.push(SarifFinding {
            rule_id: format!("inspect.code_size.{:?}", finding.rule).to_ascii_lowercase(),
            level: sarif_level(&finding.severity),
            message: finding.message.clone(),
            path: Some(finding.path.to_string()),
            line: Some(finding.start_line.get()),
            help: None,
        });
    }
    build_sarif_log(&findings)
}

fn from_diagnostic(diagnostic: &Diagnostic) -> SarifFinding {
    SarifFinding {
        rule_id: diagnostic.code.to_string(),
        level: sarif_level(&diagnostic.severity),
        message: diagnostic.message.to_string(),
        path: diagnostic
            .source
            .as_ref()
            .map(|source| source.path.to_string()),
        line: diagnostic
            .source
            .as_ref()
            .and_then(|source| source.span.as_ref())
            .map(|span| u32::try_from(span.line).unwrap_or(1)),
        help: diagnostic.help.as_deref().map(str::to_string),
    }
}

fn sarif_level(severity: &Severity) -> &'static str {
    match severity {
        Severity::Error => "error",
        Severity::Warning => "warning",
        Severity::Info => "note",
    }
}

fn build_sarif_log(findings: &[SarifFinding]) -> Value {
    let mut rules_map: BTreeMap<&str, Option<&str>> = BTreeMap::new();
    for finding in findings {
        rules_map
            .entry(finding.rule_id.as_str())
            .or_insert(finding.help.as_deref());
    }
    let rules: Vec<Value> = rules_map
        .into_iter()
        .map(|(id, help)| {
            let mut rule = json!({
                "id": id,
                "name": id,
            });
            if let Some(text) = help
                && let Some(obj) = rule.as_object_mut()
            {
                obj.insert("help".to_string(), json!({ "text": text }));
            }
            rule
        })
        .collect();

    let results: Vec<Value> = findings
        .iter()
        .map(|finding| {
            let mut item = json!({
                "ruleId": finding.rule_id,
                "level": finding.level,
                "message": { "text": finding.message },
            });
            if let Some(path) = &finding.path {
                let mut physical = json!({
                    "artifactLocation": { "uri": path }
                });
                if let Some(line) = finding.line
                    && let Some(obj) = physical.as_object_mut()
                {
                    obj.insert("region".to_string(), json!({ "startLine": line.max(1) }));
                }
                if let Some(obj) = item.as_object_mut() {
                    obj.insert(
                        "locations".to_string(),
                        json!([{ "physicalLocation": physical }]),
                    );
                }
            }
            item
        })
        .collect();

    json!({
        "$schema": SARIF_SCHEMA,
        "version": SARIF_VERSION,
        "runs": [
            {
                "tool": {
                    "driver": {
                        "name": "repoctl",
                        "version": env!("CARGO_PKG_VERSION"),
                        "informationUri": "https://github.com/tyrchen/repoctl",
                        "rules": rules,
                    }
                },
                "results": results,
            }
        ]
    })
}
