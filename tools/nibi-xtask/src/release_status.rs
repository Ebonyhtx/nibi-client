//! Read-only release status renderer (`release-status [--json|--markdown]`) for GitHub Actions.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::process::Command;

use crate::json::{JsonValue, parse_json};
use crate::policy::resolve_product_version;

#[derive(Debug, Clone)]
struct ManifestArtifact {
    id: String,
    label: String,
    paths: Vec<String>,
    verify_always: bool,
}

#[derive(Debug, Clone)]
pub struct ArtifactStatus {
    pub id: String,
    pub label: String,
    pub status: String,
    pub changed_files: usize,
    pub published: bool,
    pub verified: bool,
}

#[derive(Debug, Clone)]
pub struct ReleaseStatus {
    pub ok: bool,
    pub version: String,
    pub current_tag: String,
    pub tagged: bool,
    pub last_tag: Option<String>,
    pub release_baseline_tag: Option<String>,
    pub changed_files_count: usize,
    pub changed_after_tag_count: usize,
    pub artifacts: Vec<ArtifactStatus>,
}

fn git_lines(repo_root: &Path, args: &[&str]) -> Vec<String> {
    let Ok(output) = Command::new("git")
        .args(args)
        .current_dir(repo_root)
        .output()
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn path_matches_pattern(path: &str, pattern: &str) -> bool {
    let norm = path.replace('\\', "/");
    if let Some(prefix) = pattern.strip_suffix("/**") {
        norm == prefix || norm.starts_with(&format!("{prefix}/"))
    } else if let Some(prefix) = pattern.strip_suffix('*') {
        norm.starts_with(prefix)
    } else {
        norm == pattern
    }
}

fn load_manifest(repo_root: &Path) -> Result<(String, Vec<ManifestArtifact>), String> {
    let path = repo_root.join("release-manifest.json");
    let raw =
        fs::read_to_string(&path).map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    let doc = parse_json(&raw).map_err(|e| format!("invalid release-manifest.json: {e}"))?;
    let tag_prefix = doc
        .get("tagPrefix")
        .and_then(JsonValue::as_str)
        .unwrap_or("v")
        .to_owned();
    let mut artifacts = Vec::new();
    if let Some(arr) = doc.get("artifacts").and_then(JsonValue::as_array) {
        for item in arr {
            let id = item
                .get("id")
                .and_then(JsonValue::as_str)
                .unwrap_or("unknown")
                .to_owned();
            let label = item
                .get("label")
                .and_then(JsonValue::as_str)
                .unwrap_or(&id)
                .to_owned();
            let paths = item
                .get("paths")
                .and_then(JsonValue::as_array)
                .map(|list| {
                    list.iter()
                        .filter_map(JsonValue::as_str)
                        .map(ToOwned::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            let verify_always = item
                .get("verifyAlways")
                .and_then(JsonValue::as_bool)
                .unwrap_or(false);
            artifacts.push(ManifestArtifact {
                id,
                label,
                paths,
                verify_always,
            });
        }
    }
    Ok((tag_prefix, artifacts))
}

fn ledger_flags(ledger: Option<&JsonValue>, version: &str, artifact_id: &str) -> (bool, bool) {
    let Some(entry) = ledger
        .and_then(|root| root.get("releases"))
        .and_then(|r| r.get(version))
        .and_then(|v| v.get("artifacts"))
        .and_then(|a| a.get(artifact_id))
    else {
        return (false, false);
    };
    (
        entry.get("published").is_some(),
        entry.get("verified").is_some(),
    )
}

pub fn compute_release_status(repo_root: &Path) -> Result<ReleaseStatus, String> {
    let version = resolve_product_version(repo_root)?;
    let (tag_prefix, manifest_artifacts) = load_manifest(repo_root)?;
    let current_tag = format!("{tag_prefix}{version}");

    let tag_pattern = format!("{tag_prefix}*");
    let tags = git_lines(
        repo_root,
        &["tag", "--list", &tag_pattern, "--sort=-version:refname"],
    );
    let last_tag = tags.first().cloned();
    let tagged = tags.iter().any(|t| t == &current_tag);
    let release_baseline_tag = if tagged {
        tags.iter()
            .find(|t| t.as_str() != current_tag.as_str())
            .cloned()
    } else {
        last_tag.clone()
    };

    let changed_files = match &release_baseline_tag {
        Some(base) => {
            let range = format!("{base}..HEAD");
            git_lines(repo_root, &["diff", "--name-only", &range])
        }
        None => Vec::new(),
    };
    let changed_after_tag = if tagged {
        let range = format!("{current_tag}..HEAD");
        git_lines(repo_root, &["diff", "--name-only", &range])
    } else {
        Vec::new()
    };

    let ledger = fs::read_to_string(repo_root.join("release/ledger.json"))
        .ok()
        .and_then(|raw| parse_json(&raw).ok());

    let mut artifacts = Vec::with_capacity(manifest_artifacts.len());
    for art in manifest_artifacts {
        let changed = changed_files
            .iter()
            .filter(|f| art.paths.iter().any(|p| path_matches_pattern(f, p)))
            .count();
        let (published, verified) = ledger_flags(ledger.as_ref(), &version, &art.id);
        let status = if published && verified && changed_after_tag.is_empty() {
            "ready"
        } else if !tagged || changed > 0 || art.verify_always || !changed_after_tag.is_empty() {
            "pending"
        } else {
            "ready"
        };
        artifacts.push(ArtifactStatus {
            id: art.id,
            label: art.label,
            status: status.to_owned(),
            changed_files: changed,
            published,
            verified,
        });
    }

    let ok =
        tagged && changed_after_tag.is_empty() && artifacts.iter().all(|a| a.status == "ready");

    Ok(ReleaseStatus {
        ok,
        version,
        current_tag,
        tagged,
        last_tag,
        release_baseline_tag,
        changed_files_count: changed_files.len(),
        changed_after_tag_count: changed_after_tag.len(),
        artifacts,
    })
}

pub fn render_status_json(status: &ReleaseStatus) -> String {
    let artifact_values: Vec<JsonValue> = status
        .artifacts
        .iter()
        .map(|a| {
            JsonValue::obj(vec![
                ("id", JsonValue::Str(a.id.clone())),
                ("label", JsonValue::Str(a.label.clone())),
                ("status", JsonValue::Str(a.status.clone())),
                ("changedFiles", JsonValue::Int(a.changed_files as i64)),
                ("published", JsonValue::Bool(a.published)),
                ("verified", JsonValue::Bool(a.verified)),
            ])
        })
        .collect();
    let doc = JsonValue::obj(vec![
        ("ok", JsonValue::Bool(status.ok)),
        ("version", JsonValue::Str(status.version.clone())),
        ("currentTag", JsonValue::Str(status.current_tag.clone())),
        ("tagged", JsonValue::Bool(status.tagged)),
        (
            "lastTag",
            status
                .last_tag
                .as_ref()
                .map(|s| JsonValue::Str(s.clone()))
                .unwrap_or(JsonValue::Null),
        ),
        (
            "releaseBaselineTag",
            status
                .release_baseline_tag
                .as_ref()
                .map(|s| JsonValue::Str(s.clone()))
                .unwrap_or(JsonValue::Null),
        ),
        (
            "changedFilesCount",
            JsonValue::Int(status.changed_files_count as i64),
        ),
        (
            "changedAfterTagCount",
            JsonValue::Int(status.changed_after_tag_count as i64),
        ),
        ("artifacts", JsonValue::Array(artifact_values)),
    ]);
    format!("{}\n", doc.to_pretty_string())
}

pub fn render_status_markdown(status: &ReleaseStatus) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# NIBI 发布状态\n");
    let _ = writeln!(out, "- **当前版本 (`VERSION`)**: `{}`", status.version);
    let _ = writeln!(
        out,
        "- **当前版本标签**: `{}`（{}）",
        status.current_tag,
        if status.tagged {
            "已打标签"
        } else {
            "未打标签"
        }
    );
    let _ = writeln!(
        out,
        "- **上一发布基线标签**: `{}`",
        status.release_baseline_tag.as_deref().unwrap_or("(无)")
    );
    let _ = writeln!(
        out,
        "- **相对基线改动文件数**: {}",
        status.changed_files_count
    );
    let _ = writeln!(
        out,
        "- **标签之后新增改动文件数**: {}",
        status.changed_after_tag_count
    );
    let _ = writeln!(
        out,
        "- **总状态**: {}\n",
        if status.ok { "ready" } else { "pending" }
    );
    let _ = writeln!(out, "| 产物 | 说明 | 状态 | 改动文件数 | 已发布 | 已校验 |");
    let _ = writeln!(out, "| --- | --- | --- | ---: | --- | --- |");
    for art in &status.artifacts {
        let _ = writeln!(
            out,
            "| `{}` | {} | `{}` | {} | {} | {} |",
            art.id,
            art.label,
            art.status,
            art.changed_files,
            if art.published { "yes" } else { "no" },
            if art.verified { "yes" } else { "no" }
        );
    }
    out
}

pub fn render_status_text(status: &ReleaseStatus) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "NIBI v{} (tag={}, tagged={}, ok={})",
        status.version, status.current_tag, status.tagged, status.ok
    );
    for art in &status.artifacts {
        let _ = writeln!(
            out,
            "  - {:14} {:8} changed={} published={} verified={}",
            art.id, art.status, art.changed_files, art.published, art.verified
        );
    }
    out
}

pub fn cmd_release_status(repo_root: &Path, json: bool, markdown: bool) -> Result<(), String> {
    if json && markdown {
        return Err("--json and --markdown cannot be used together".to_owned());
    }
    let status = compute_release_status(repo_root)?;
    if json {
        print!("{}", render_status_json(&status));
    } else if markdown {
        print!("{}", render_status_markdown(&status));
    } else {
        print!("{}", render_status_text(&status));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_matching_and_json_rendering() {
        assert!(path_matches_pattern("kernel/Cargo.toml", "kernel/**"));
        assert!(path_matches_pattern("LICENSE", "LICENSE"));
        assert!(!path_matches_pattern("docs/README.md", "kernel/**"));

        let sample = ReleaseStatus {
            ok: false,
            version: "4.3.0".to_owned(),
            current_tag: "v4.3.0".to_owned(),
            tagged: false,
            last_tag: Some("v4.2.0".to_owned()),
            release_baseline_tag: Some("v4.2.0".to_owned()),
            changed_files_count: 12,
            changed_after_tag_count: 0,
            artifacts: vec![ArtifactStatus {
                id: "desktop".to_owned(),
                label: "GPUI Desktop".to_owned(),
                status: "pending".to_owned(),
                changed_files: 5,
                published: false,
                verified: false,
            }],
        };
        let raw_json = render_status_json(&sample);
        let parsed = parse_json(&raw_json).expect("valid status json");
        assert_eq!(parsed.get("ok").and_then(JsonValue::as_bool), Some(false));
        assert_eq!(
            parsed.get("version").and_then(JsonValue::as_str),
            Some("4.3.0")
        );
        assert!(render_status_markdown(&sample).contains("| `desktop` |"));
        assert!(render_status_text(&sample).contains("NIBI v4.3.0"));
    }
}
