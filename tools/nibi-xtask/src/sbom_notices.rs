//! Cargo.lock parsing, CycloneDX 1.5 SBOM, unified THIRD-PARTY-NOTICES, and CHANGELOG.md validation.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use crate::json::{JsonValue, parse_json};

pub const SBOM_FILENAME: &str = "gpui-desktop-sbom.cdx.json";
pub const MIN_SBOM_COMPONENTS: usize = 100;
const RELEASE_CADENCE_BASELINE: (u64, u64, u64) = (5, 0, 0);
const MIN_NEW_FEATURES: usize = 8;
const MIN_BUG_FIXES: usize = 8;
const MIN_INTERVAL_DAYS: i64 = 14;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockPackage {
    pub name: String,
    pub version: String,
    pub source: Option<String>,
    pub checksum: Option<String>,
}

fn unescape_toml_basic(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\'
            && let Some(next) = chars.next()
        {
            match next {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                other => {
                    out.push('\\');
                    out.push(other);
                }
            }
            continue;
        }
        out.push(ch);
    }
    out
}

fn parse_toml_kv_string(line: &str, key: &str) -> Option<String> {
    let rest = line.strip_prefix(key)?;
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('=')?;
    let rest = rest.trim_start();
    let inner = rest.strip_prefix('"')?.strip_suffix('"')?;
    Some(unescape_toml_basic(inner))
}

/// Parse all `[[package]]` entries from a Cargo.lock file, sorted deterministically.
pub fn parse_cargo_lock_packages(lockfile_path: &Path) -> Result<Vec<LockPackage>, String> {
    if !lockfile_path.is_file() {
        return Err(format!("Cargo.lock not found: {}", lockfile_path.display()));
    }
    let raw = fs::read_to_string(lockfile_path)
        .map_err(|e| format!("failed to read {}: {e}", lockfile_path.display()))?;
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");

    let mut packages = Vec::new();
    let mut current: Option<LockPackage> = None;
    let mut in_array = false;

    let flush = |cur: &mut Option<LockPackage>, pkgs: &mut Vec<LockPackage>| {
        if let Some(pkg) = cur.take()
            && !pkg.name.is_empty()
            && !pkg.version.is_empty()
        {
            pkgs.push(pkg);
        }
    };

    for raw_line in normalized.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if in_array {
            if trimmed.ends_with(']') {
                in_array = false;
            }
            continue;
        }
        if trimmed == "[[package]]" {
            flush(&mut current, &mut packages);
            in_array = false;
            current = Some(LockPackage {
                name: String::new(),
                version: String::new(),
                source: None,
                checksum: None,
            });
            continue;
        }
        if trimmed.starts_with('[') {
            flush(&mut current, &mut packages);
            in_array = false;
            continue;
        }
        let Some(pkg) = current.as_mut() else {
            continue;
        };
        if let Some(eq_idx) = trimmed.find('=') {
            let rhs = trimmed[eq_idx + 1..].trim();
            if rhs.starts_with('[') && !rhs.ends_with(']') {
                in_array = true;
                continue;
            }
        }
        if let Some(v) = parse_toml_kv_string(trimmed, "name") {
            pkg.name = v;
        } else if let Some(v) = parse_toml_kv_string(trimmed, "version") {
            pkg.version = v;
        } else if let Some(v) = parse_toml_kv_string(trimmed, "source") {
            pkg.source = Some(v);
        } else if let Some(v) = parse_toml_kv_string(trimmed, "checksum") {
            pkg.checksum = Some(v);
        }
    }
    flush(&mut current, &mut packages);

    packages.sort_by(|a, b| {
        a.name
            .cmp(&b.name)
            .then_with(|| a.version.cmp(&b.version))
            .then_with(|| {
                a.source
                    .as_deref()
                    .unwrap_or("")
                    .cmp(b.source.as_deref().unwrap_or(""))
            })
    });
    Ok(packages)
}

pub fn parse_deny_license_allowlist(deny_toml_path: &Path) -> Vec<String> {
    let Ok(raw) = fs::read_to_string(deny_toml_path) else {
        return Vec::new();
    };
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut in_licenses = false;
    let mut in_allow = false;
    let mut allowed = Vec::new();

    for raw_line in normalized.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') {
            in_licenses = trimmed == "[licenses]";
            in_allow = false;
            continue;
        }
        if !in_licenses {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("allow")
            && let Some(after_eq) = rest.trim_start().strip_prefix('=')
            && after_eq.trim_start().starts_with('[')
        {
            extract_quoted_strings(after_eq, &mut allowed);
            in_allow = !after_eq.contains(']');
            continue;
        }
        if in_allow {
            extract_quoted_strings(trimmed, &mut allowed);
            if trimmed.contains(']') {
                in_allow = false;
            }
        }
    }
    allowed
}

fn extract_quoted_strings(line: &str, out: &mut Vec<String>) {
    let mut rest = line;
    while let Some(start) = rest.find('"') {
        let after_start = &rest[start + 1..];
        let mut end = None;
        let mut escaped = false;
        for (idx, ch) in after_start.char_indices() {
            if escaped {
                escaped = false;
                continue;
            }
            if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                end = Some(idx);
                break;
            }
        }
        let Some(end_idx) = end else {
            break;
        };
        out.push(unescape_toml_basic(&after_start[..end_idx]));
        rest = &after_start[end_idx + 1..];
    }
}

/// Generate a deterministic CycloneDX 1.5 JSON SBOM merging GPUI and kernel Cargo.lock files.
pub fn generate_gpui_cyclonedx_sbom(repo_root: &Path, version: &str) -> Result<JsonValue, String> {
    struct MergedPkg {
        name: String,
        version: String,
        checksum: Option<String>,
        lockfiles: BTreeSet<&'static str>,
    }

    let gpui_pkgs =
        parse_cargo_lock_packages(&repo_root.join("apps/nibi-desktop-gpui/Cargo.lock"))?;
    let kernel_pkgs = parse_cargo_lock_packages(&repo_root.join("kernel/Cargo.lock"))?;

    let mut merged: BTreeMap<(String, String), MergedPkg> = BTreeMap::new();
    for (label, pkgs) in [("gpui", gpui_pkgs), ("kernel", kernel_pkgs)] {
        for pkg in pkgs {
            if pkg.name == "nibi-desktop-gpui" && pkg.source.is_none() {
                continue;
            }
            let key = (pkg.name.clone(), pkg.version.clone());
            if let Some(existing) = merged.get_mut(&key) {
                if let (Some(a), Some(b)) = (&existing.checksum, &pkg.checksum)
                    && a != b
                {
                    return Err(format!(
                        "Conflicting checksums for {}@{}: {a} vs {b}",
                        pkg.name, pkg.version
                    ));
                }
                if existing.checksum.is_none() {
                    existing.checksum = pkg.checksum;
                }
                existing.lockfiles.insert(label);
            } else {
                let mut lockfiles = BTreeSet::new();
                lockfiles.insert(label);
                merged.insert(
                    key,
                    MergedPkg {
                        name: pkg.name,
                        version: pkg.version,
                        checksum: pkg.checksum,
                        lockfiles,
                    },
                );
            }
        }
    }

    let mut components = Vec::with_capacity(merged.len());
    for entry in merged.into_values() {
        let purl = format!("pkg:cargo/{}@{}", entry.name, entry.version);
        let mut fields = vec![
            ("type".to_owned(), JsonValue::Str("library".to_owned())),
            ("bom-ref".to_owned(), JsonValue::Str(purl.clone())),
            ("name".to_owned(), JsonValue::Str(entry.name)),
            ("version".to_owned(), JsonValue::Str(entry.version)),
            ("purl".to_owned(), JsonValue::Str(purl)),
        ];
        if let Some(checksum) = entry.checksum {
            fields.push((
                "hashes".to_owned(),
                JsonValue::Array(vec![JsonValue::obj(vec![
                    ("alg", JsonValue::Str("SHA-256".to_owned())),
                    ("content", JsonValue::Str(checksum)),
                ])]),
            ));
        }
        let lf_joined = entry.lockfiles.into_iter().collect::<Vec<_>>().join(",");
        fields.push((
            "properties".to_owned(),
            JsonValue::Array(vec![JsonValue::obj(vec![
                ("name", JsonValue::Str("nibi:lockfiles".to_owned())),
                ("value", JsonValue::Str(lf_joined)),
            ])]),
        ));
        components.push(JsonValue::Object(fields));
    }

    let root_purl = format!("pkg:cargo/nibi-desktop-gpui@{version}");
    Ok(JsonValue::obj(vec![
        ("bomFormat", JsonValue::Str("CycloneDX".to_owned())),
        ("specVersion", JsonValue::Str("1.5".to_owned())),
        ("version", JsonValue::Int(1)),
        (
            "metadata",
            JsonValue::obj(vec![(
                "component",
                JsonValue::obj(vec![
                    ("type", JsonValue::Str("application".to_owned())),
                    ("bom-ref", JsonValue::Str(root_purl.clone())),
                    ("name", JsonValue::Str("nibi-desktop-gpui".to_owned())),
                    ("version", JsonValue::Str(version.to_owned())),
                    ("purl", JsonValue::Str(root_purl)),
                    (
                        "licenses",
                        JsonValue::Array(vec![JsonValue::obj(vec![(
                            "license",
                            JsonValue::obj(vec![("id", JsonValue::Str("Apache-2.0".to_owned()))]),
                        )])]),
                    ),
                ]),
            )]),
        ),
        ("components", JsonValue::Array(components)),
    ]))
}

fn format_crate_section(title: &str, packages: &[LockPackage]) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{title}");
    let _ = writeln!(out, "{}", "-".repeat(title.len()));
    for pkg in packages {
        let source = pkg.source.as_deref().unwrap_or("workspace/local");
        let _ = writeln!(out, "- {} {} ({source})", pkg.name, pkg.version);
    }
    out.trim_end().to_owned()
}

struct BundledFontMeta {
    family: &'static str,
    ttf_file: &'static str,
    license_file: &'static str,
    source_url: &'static str,
}

const BUNDLED_OFL_FONTS: &[BundledFontMeta] = &[
    BundledFontMeta {
        family: "Inter Variable",
        ttf_file: "Inter-Variable.ttf",
        license_file: "OFL-Inter.txt",
        source_url: "https://github.com/rsms/inter",
    },
    BundledFontMeta {
        family: "Newsreader Variable",
        ttf_file: "Newsreader-Variable.ttf",
        license_file: "OFL-Newsreader.txt",
        source_url: "https://github.com/productiontype/Newsreader",
    },
    BundledFontMeta {
        family: "JetBrains Mono Variable",
        ttf_file: "JetBrainsMono-Variable.ttf",
        license_file: "OFL-JetBrainsMono.txt",
        source_url: "https://github.com/JetBrains/JetBrainsMono",
    },
];

fn format_bundled_ofl_fonts_section(fonts_dir: &Path) -> Result<Option<String>, String> {
    let mut entries = Vec::new();
    let mut shared_ofl_body: Option<String> = None;

    for meta in BUNDLED_OFL_FONTS {
        let license_path = fonts_dir.join(meta.license_file);
        if !license_path.is_file() {
            continue;
        }
        let raw = fs::read_to_string(&license_path)
            .map_err(|e| format!("failed to read {}: {e}", license_path.display()))?
            .replace("\r\n", "\n")
            .replace('\r', "\n");
        let copyright = raw
            .lines()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("Copyright (see bundled OFL license file)")
            .trim()
            .to_owned();
        if shared_ofl_body.is_none()
            && let Some(idx) = raw.find("SIL OPEN FONT LICENSE")
        {
            shared_ofl_body = Some(raw[idx..].trim_end().to_owned());
        }
        entries.push((meta, copyright));
    }

    if entries.is_empty() {
        return Ok(None);
    }

    let title = format!("Bundled OFL Fonts ({})", entries.len());
    let mut lines = vec![title.clone(), "-".repeat(title.len())];
    for (meta, copyright) in entries {
        lines.push(format!(
            "- {} (assets/fonts/{}): SIL Open Font License 1.1 (OFL-1.1)",
            meta.family, meta.ttf_file
        ));
        lines.push(format!("  Copyright: {copyright}"));
        lines.push(format!("  Source: {}", meta.source_url));
        lines.push(format!(
            "  License file: assets/fonts/{}",
            meta.license_file
        ));
    }
    if let Some(body) = shared_ofl_body {
        lines.push(String::new());
        lines.push(body);
    }
    Ok(Some(lines.join("\n")))
}

/// Build deterministic unified Rust THIRD-PARTY-NOTICES text (including bundled OFL fonts).
pub fn build_gpui_third_party_notices(repo_root: &Path, version: &str) -> Result<String, String> {
    let gpui_dir = repo_root.join("apps/nibi-desktop-gpui");
    let kernel_notices_path = repo_root.join("kernel/vendor/THIRD-PARTY-NOTICES.txt");
    if !kernel_notices_path.is_file() {
        return Err(format!(
            "Kernel THIRD-PARTY-NOTICES.txt missing: {}",
            kernel_notices_path.display()
        ));
    }
    let gpui_pkgs = parse_cargo_lock_packages(&gpui_dir.join("Cargo.lock"))?;
    let kernel_pkgs = parse_cargo_lock_packages(&repo_root.join("kernel/Cargo.lock"))?;
    let allowlist = parse_deny_license_allowlist(&gpui_dir.join("deny.toml"));
    let kernel_notices = fs::read_to_string(&kernel_notices_path)
        .map_err(|e| format!("failed to read {}: {e}", kernel_notices_path.display()))?
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let kernel_notices = kernel_notices.trim_end();

    let header = [
        format!("NIBI Desktop (GPUI) v{version} - Third-Party Notices"),
        "=".repeat(64),
        "Licensed under the Apache License, Version 2.0 (see LICENSE).".to_owned(),
        "Rust dependency license allowlist (apps/nibi-desktop-gpui/deny.toml):".to_owned(),
        if allowlist.is_empty() {
            "(deny.toml not present)".to_owned()
        } else {
            allowlist.join(", ")
        },
    ]
    .join("\n");

    let mut sections = vec![
        header,
        format_crate_section(
            &format!(
                "Locked Rust Crates: nibi-desktop-gpui ({})",
                gpui_pkgs.len()
            ),
            &gpui_pkgs,
        ),
        format_crate_section(
            &format!("Locked Rust Crates: nibi-rs kernel ({})", kernel_pkgs.len()),
            &kernel_pkgs,
        ),
    ];

    let tools_path = gpui_dir.join("assets/preinstalled_tools_licenses.json");
    if tools_path.is_file() {
        let raw_tools = fs::read_to_string(&tools_path)
            .map_err(|e| format!("failed to read {}: {e}", tools_path.display()))?;
        let parsed =
            parse_json(&raw_tools).map_err(|e| format!("invalid {}: {e}", tools_path.display()))?;
        if let Some(items) = parsed.as_array()
            && !items.is_empty()
        {
            let mut lines = vec![
                format!("Preinstalled Tools License Summary ({})", items.len()),
                "-".repeat(38),
            ];
            for item in items {
                let tool_id = item
                    .get("toolId")
                    .and_then(JsonValue::as_str)
                    .unwrap_or("unknown");
                let display = item
                    .get("displayName")
                    .and_then(JsonValue::as_str)
                    .unwrap_or(tool_id);
                let license = item
                    .get("license")
                    .and_then(JsonValue::as_str)
                    .unwrap_or("unknown");
                lines.push(format!("- {display} [{tool_id}]: {license}"));
                if let Some(url) = item.get("sourceUrl").and_then(JsonValue::as_str) {
                    lines.push(format!("  Source: {url}"));
                }
                if let Some(obligations) = item.get("obligations").and_then(JsonValue::as_str) {
                    lines.push(format!("  Obligations: {obligations}"));
                }
            }
            sections.push(lines.join("\n"));
        }
    }

    if let Some(fonts_section) = format_bundled_ofl_fonts_section(&gpui_dir.join("assets/fonts"))? {
        sections.push(fonts_section);
    }

    sections.push(
        [
            "Embedded Kernel Vendor Notices (kernel/vendor/THIRD-PARTY-NOTICES.txt)".to_owned(),
            "=".repeat(70),
            kernel_notices.to_owned(),
        ]
        .join("\n"),
    );

    Ok(format!("{}\n", sections.join("\n\n")))
}

pub fn cmd_generate_notices(
    repo_root: &Path,
    version: &str,
    write_path: &Path,
) -> Result<(), String> {
    let text = build_gpui_third_party_notices(repo_root, version)?;
    if let Some(parent) = write_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create directory {}: {e}", parent.display()))?;
    }
    fs::write(write_path, &text)
        .map_err(|e| format!("failed to write {}: {e}", write_path.display()))?;
    println!(
        "[nibi-xtask] wrote THIRD-PARTY-NOTICES ({} bytes) -> {}",
        text.len(),
        write_path.display()
    );
    Ok(())
}

// ── CHANGELOG.md parsing & cadence validation ───────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangelogSection {
    pub name: String,
    pub bullets: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangelogEntry {
    pub version: String,
    pub date: String,
    pub summary: String,
    pub sections: Vec<ChangelogSection>,
    pub raw_markdown: String,
}

pub fn parse_semver_triple(version: &str) -> Option<(u64, u64, u64)> {
    let core = version.trim().split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

fn parse_version_heading(line: &str) -> Option<(String, String)> {
    let rest = line.strip_prefix("## ")?;
    let (ver_part, date_part) = rest.split_once(" - ")?;
    let ver = ver_part
        .trim()
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(ver_part.trim());
    parse_semver_triple(ver)?;
    let date = date_part.trim();
    parse_iso_date_days(date)?;
    Some((ver.to_owned(), date.to_owned()))
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn parse_iso_date_days(date: &str) -> Option<i64> {
    let bytes = date.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let y: i64 = date[0..4].parse().ok()?;
    let m: i64 = date[5..7].parse().ok()?;
    let d: i64 = date[8..10].parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some(days_from_civil(y, m, d))
}

pub fn parse_changelog(text: &str) -> Vec<ChangelogEntry> {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut entries = Vec::new();
    let mut cur_ver: Option<(String, String)> = None;
    let mut summary_lines: Vec<String> = Vec::new();
    let mut raw_lines: Vec<String> = Vec::new();
    let mut sections: Vec<ChangelogSection> = Vec::new();
    let mut cur_section: Option<ChangelogSection> = None;

    let flush_section = |sec: &mut Option<ChangelogSection>, list: &mut Vec<ChangelogSection>| {
        if let Some(s) = sec.take() {
            list.push(s);
        }
    };

    let flush_entry = |ver: &mut Option<(String, String)>,
                       sum: &mut Vec<String>,
                       raw: &mut Vec<String>,
                       secs: &mut Vec<ChangelogSection>,
                       sec: &mut Option<ChangelogSection>,
                       out: &mut Vec<ChangelogEntry>| {
        flush_section(sec, secs);
        if let Some((version, date)) = ver.take() {
            out.push(ChangelogEntry {
                version,
                date,
                summary: sum.join("\n").trim().to_owned(),
                sections: std::mem::take(secs),
                raw_markdown: raw.join("\n").trim().to_owned(),
            });
            sum.clear();
            raw.clear();
        }
    };

    for line in normalized.lines() {
        if let Some((ver, date)) = parse_version_heading(line) {
            flush_entry(
                &mut cur_ver,
                &mut summary_lines,
                &mut raw_lines,
                &mut sections,
                &mut cur_section,
                &mut entries,
            );
            cur_ver = Some((ver, date));
            continue;
        }
        if cur_ver.is_none() {
            continue;
        }
        if line.starts_with("## ") {
            flush_entry(
                &mut cur_ver,
                &mut summary_lines,
                &mut raw_lines,
                &mut sections,
                &mut cur_section,
                &mut entries,
            );
            continue;
        }
        raw_lines.push(line.to_owned());
        if let Some(sec_name) = line.strip_prefix("### ") {
            flush_section(&mut cur_section, &mut sections);
            cur_section = Some(ChangelogSection {
                name: sec_name.trim().to_owned(),
                bullets: Vec::new(),
            });
            continue;
        }
        if let Some(sec) = cur_section.as_mut() {
            if let Some(rest) = line.strip_prefix('-')
                && rest.starts_with(|c: char| c.is_whitespace())
            {
                sec.bullets.push(rest.trim().to_owned());
            } else if !line.trim().is_empty() && !line.starts_with("  ") {
                sec.bullets.push(format!("__invalid__:{}", line.trim()));
            }
        } else if !line.trim().is_empty() {
            summary_lines.push(line.trim().to_owned());
        }
    }

    flush_entry(
        &mut cur_ver,
        &mut summary_lines,
        &mut raw_lines,
        &mut sections,
        &mut cur_section,
        &mut entries,
    );
    entries
}

pub fn extract_changelog_release_notes(text: &str, version: &str) -> Option<(String, String)> {
    let entries = parse_changelog(text);
    let entry = entries.into_iter().find(|e| e.version == version.trim())?;
    if entry.raw_markdown.is_empty() {
        return None;
    }
    Some((format!("{}T00:00:00.000Z", entry.date), entry.raw_markdown))
}

pub fn normalize_release_body(text: &str) -> String {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let joined = normalized
        .split('\n')
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n");
    joined.trim_matches('\n').to_owned()
}

pub fn validate_changelog(text: &str, current_version: Option<&str>) -> Vec<String> {
    let entries = parse_changelog(text);
    let mut violations = Vec::new();
    if entries.is_empty() {
        violations.push("CHANGELOG.md has no version entries".to_owned());
        return violations;
    }

    let mut seen = BTreeSet::new();
    let mut prev_ver: Option<(u64, u64, u64)> = None;
    for entry in &entries {
        if !seen.insert(entry.version.clone()) {
            violations.push(format!("{}: duplicate version entry", entry.version));
        }
        if let Some(triple) = parse_semver_triple(&entry.version) {
            if let Some(prev) = prev_ver
                && triple >= prev
            {
                violations.push(format!(
                    "{}: entries must be ordered newest-to-oldest",
                    entry.version
                ));
            }
            prev_ver = Some(triple);
        }
        if entry.version == "4.0.2" {
            if entry.summary.is_empty() {
                violations.push("4.0.2: missing summary".to_owned());
            }
            continue;
        }
        if entry.summary.is_empty() {
            violations.push(format!("{}: missing one-line summary", entry.version));
        }
        if entry.sections.is_empty() {
            violations.push(format!("{}: requires at least one section", entry.version));
        }
        let mut last_order: i32 = -1;
        for sec in &entry.sections {
            let order = match sec.name.as_str() {
                "新功能" => 0,
                "问题修复" => 1,
                "变更" => 2,
                other => {
                    violations.push(format!(
                        "{}: disallowed section heading '{other}'",
                        entry.version
                    ));
                    continue;
                }
            };
            if order <= last_order {
                violations.push(format!(
                    "{}: sections must be ordered 新功能 -> 问题修复 -> 变更",
                    entry.version
                ));
            }
            last_order = order;
            if sec.bullets.is_empty() {
                violations.push(format!("{}: empty section '{}'", entry.version, sec.name));
            }
            for b in &sec.bullets {
                if b.starts_with("__invalid__:") {
                    violations.push(format!(
                        "{}: non-bullet prose inside section '{}'",
                        entry.version, sec.name
                    ));
                }
            }
        }
    }

    if let Some(expected) = current_version
        && entries[0].version != expected
    {
        violations.push(format!(
            "top CHANGELOG.md entry is {}, but VERSION is {expected}",
            entries[0].version
        ));
    }

    // Cadence gate for versions strictly newer than 5.0.0.
    for (idx, entry) in entries.iter().enumerate() {
        let Some(triple) = parse_semver_triple(&entry.version) else {
            continue;
        };
        if triple <= RELEASE_CADENCE_BASELINE {
            continue;
        }
        let feat_count = entry
            .sections
            .iter()
            .find(|s| s.name == "新功能")
            .map(|s| {
                s.bullets
                    .iter()
                    .filter(|b| !b.starts_with("__invalid__:"))
                    .count()
            })
            .unwrap_or(0);
        let fix_count = entry
            .sections
            .iter()
            .find(|s| s.name == "问题修复")
            .map(|s| {
                s.bullets
                    .iter()
                    .filter(|b| !b.starts_with("__invalid__:"))
                    .count()
            })
            .unwrap_or(0);
        if feat_count < MIN_NEW_FEATURES || fix_count < MIN_BUG_FIXES {
            violations.push(format!(
                "{}: release cadence gate requires >= {MIN_NEW_FEATURES} 新功能 (got {feat_count}) and >= {MIN_BUG_FIXES} 问题修复 (got {fix_count})",
                entry.version
            ));
        }
        if let Some(prev) = entries.get(idx + 1)
            && let (Some(cur_days), Some(prev_days)) = (
                parse_iso_date_days(&entry.date),
                parse_iso_date_days(&prev.date),
            )
        {
            let diff = cur_days - prev_days;
            if diff < MIN_INTERVAL_DAYS {
                violations.push(format!(
                    "{}: release interval since {} ({}) is {diff} days; minimum is {MIN_INTERVAL_DAYS} days",
                    entry.version, prev.version, prev.date
                ));
            }
        }
    }

    violations
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changelog_validation_and_cadence_gate() {
        let ok_430 = "\
# 更新日志

## [4.3.0] - 2026-12-19

一句话概述。

### 新功能

- 新建任务后侧栏自动定位。

### 问题修复

- 修复关闭项目后偶发报错。
";
        assert!(validate_changelog(ok_430, Some("4.3.0")).is_empty());
        let (date, md) = extract_changelog_release_notes(ok_430, "4.3.0").expect("extract 4.3.0");
        assert_eq!(date, "2026-12-19T00:00:00.000Z");
        assert!(md.contains("新建任务后侧栏自动定位"));

        let bad_510 = "\
# 更新日志

## [5.1.0] - 2027-01-05

小改动。

### 新功能

- 只有一条新功能说明。

### 问题修复

- 只有一条修复说明。

## [5.0.0] - 2026-12-31

上一版。

### 新功能

- 上一版新功能说明。
";
        let errs = validate_changelog(bad_510, Some("5.1.0"));
        assert!(errs.iter().any(|e| e.contains("release cadence gate")));
        assert!(errs.iter().any(|e| e.contains("release interval")));
    }

    #[test]
    fn cargo_lock_and_sbom_conflict_detection() {
        let tmp = std::env::temp_dir().join(format!("nibi-xtask-sbom-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("apps/nibi-desktop-gpui/assets")).expect("mkdir gpui");
        fs::create_dir_all(tmp.join("kernel/vendor")).expect("mkdir kernel");
        fs::write(
            tmp.join("apps/nibi-desktop-gpui/Cargo.lock"),
            "[[package]]\nname = \"shared\"\nversion = \"1.0.0\"\nsource = \"registry+https://crates.io\"\nchecksum = \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"\n",
        )
        .expect("write gpui lock");
        fs::write(
            tmp.join("kernel/Cargo.lock"),
            "[[package]]\nname = \"shared\"\nversion = \"1.0.0\"\nsource = \"registry+https://crates.io\"\nchecksum = \"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\"\n",
        )
        .expect("write kernel lock");

        let err = generate_gpui_cyclonedx_sbom(&tmp, "4.3.0").unwrap_err();
        assert!(err.contains("Conflicting checksums"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn third_party_notices_includes_bundled_ofl_fonts_when_present() {
        let tmp =
            std::env::temp_dir().join(format!("nibi-xtask-ofl-notices-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("apps/nibi-desktop-gpui/assets/fonts"))
            .expect("mkdir fonts dir");
        fs::create_dir_all(tmp.join("kernel/vendor")).expect("mkdir kernel vendor");
        fs::write(
            tmp.join("apps/nibi-desktop-gpui/Cargo.lock"),
            "[[package]]\nname = \"demo\"\nversion = \"1.0.0\"\nsource = \"registry+https://crates.io\"\n",
        )
        .expect("write gpui lock");
        fs::write(
            tmp.join("kernel/Cargo.lock"),
            "[[package]]\nname = \"kdemo\"\nversion = \"1.0.0\"\nsource = \"registry+https://crates.io\"\n",
        )
        .expect("write kernel lock");
        fs::write(
            tmp.join("kernel/vendor/THIRD-PARTY-NOTICES.txt"),
            "Kernel vendor notice\n",
        )
        .expect("write kernel notices");
        for (file, author) in [
            ("OFL-Inter.txt", "Copyright 2020 The Inter Project Authors"),
            (
                "OFL-Newsreader.txt",
                "Copyright 2020 The Newsreader Project Authors",
            ),
            (
                "OFL-JetBrainsMono.txt",
                "Copyright 2020 The JetBrains Mono Project Authors",
            ),
        ] {
            fs::write(
                tmp.join("apps/nibi-desktop-gpui/assets/fonts").join(file),
                format!("{author}\n\nSIL OPEN FONT LICENSE Version 1.1\n"),
            )
            .expect("write ofl");
        }

        let notices = build_gpui_third_party_notices(&tmp, "4.3.0").expect("build notices");
        assert!(notices.contains("Bundled OFL Fonts (3)"));
        assert!(notices.contains("Inter Variable (assets/fonts/Inter-Variable.ttf)"));
        assert!(notices.contains("Newsreader Variable (assets/fonts/Newsreader-Variable.ttf)"));
        assert!(
            notices.contains("JetBrains Mono Variable (assets/fonts/JetBrainsMono-Variable.ttf)")
        );
        assert!(notices.contains("SIL OPEN FONT LICENSE Version 1.1"));
        let _ = fs::remove_dir_all(&tmp);
    }
}
