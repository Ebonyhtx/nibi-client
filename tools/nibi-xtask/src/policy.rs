//! Repository policy gate, pure-Rust cleanliness enforcement, VERSION resolution, and commit-msg lint.

use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::path::Path;
use std::process::Command;

use crate::sbom_notices::{parse_cargo_lock_packages, parse_semver_triple, validate_changelog};

const REQUIRED_PUBLIC_FILES: &[&str] = &[
    "VERSION",
    "LICENSE",
    "LICENSING.md",
    "NOTICE.md",
    "THIRD-PARTY-NOTICES.md",
    "TRADEMARKS.md",
    "README.md",
    "README.en.md",
    "CONTRIBUTING.md",
    "SECURITY.md",
    "CODE_OF_CONDUCT.md",
    "CHANGELOG.md",
    "docs/README.md",
];

const FORBIDDEN_PREFIXES: &[&str] = &[
    "packages/",
    "apps/nibi-cli/",
    "apps/dev-docs/",
    "patches/",
    ".husky/",
];

const FORBIDDEN_EXACT_FILES: &[&str] = &[
    "pnpm-lock.yaml",
    "pnpm-workspace.yaml",
    "package.json",
    "vitest.config.ts",
    "turbo.json",
    "Dockerfile.desktop-e2e",
];

const TEXT_EXTENSIONS: &[&str] = &[
    "md",
    "mdx",
    "ts",
    "tsx",
    "js",
    "jsx",
    "mjs",
    "cjs",
    "json",
    "jsonc",
    "yml",
    "yaml",
    "sh",
    "bash",
    "ps1",
    "cmd",
    "bat",
    "py",
    "toml",
    "txt",
    "css",
    "html",
    "mmd",
    "nsh",
    "iss",
    "cs",
    "go",
    "rs",
    "java",
    "kt",
    "swift",
    "c",
    "h",
    "cpp",
    "hpp",
    "xml",
    "plist",
    "gradle",
    "properties",
];

const BINARY_KEY_EXTENSIONS: &[&str] = &["key", "p12", "pfx", "jks", "keystore"];

const ALLOWED_SNIPPETS: &[&str] = &[
    "sk-1234567890abcdefghijklmnopqrstuv",
    "sk-abcdefghijklmnopqrstuv0123456789",
    "sk-abcdefghijklmnopqrstuvwx",
    "ghp_123456789012345678901234567890",
    "AKIAIOSFODNN7EXAMPLE",
    "/Users/alice/repo",
    "/Users/alice/",
    "169.254.169.254",
    "pem-canary",
    "FAKE_SECRET",
    "/Users/example",
    "/Users/test",
    "/Users/xxxxx",
    "/Users/FAKE_USER",
    "/home/test",
    "/home/u",
    "8.8.8.8",
    "1.1.1.1",
    "172.32.2.3",
];

const INTERNAL_DOC_DIRS: &[&str] = &[
    "docs/working-memory/",
    "docs/superpowers/",
    "docs/monitoring/",
    "docs/analysis/",
    "docs/ci/",
    "docs/issues/",
    "docs/plan/",
    "docs/plans/",
    "docs/trace/",
    "docs/upstream/",
    "docs/v4-refactor/",
];

const PRIVATE_SCRIPTS: &[&str] = &[
    "real-model-nightly",
    "sign-windows-hook",
    "smoke-real-model",
    "doctor-macos-release-app",
];

const PRIVATE_DEPLOY_PATHS: &[&str] = &[
    "/srv/nibi-site",
    "/opt/nibi-site",
    "/opt/nibi-private",
    "/opt/nibi-content",
];

const INTERNAL_REGISTRIES: &[&str] = &[".cr.aliyuncs.com", ".tencentcloudcr.com"];

const PRIVATE_KEY_HEADERS: &[&str] = &[
    "-----BEGIN PRIVATE KEY-----",
    "-----BEGIN RSA PRIVATE KEY-----",
    "-----BEGIN EC PRIVATE KEY-----",
    "-----BEGIN OPENSSH PRIVATE KEY-----",
    "-----BEGIN PGP PRIVATE KEY-----",
];

const ALLOWED_COMMIT_TYPES: &[&str] = &[
    "feat", "fix", "docs", "chore", "ci", "test", "refactor", "perf", "build", "revert", "style",
];

const COMMIT_BYPASS_PREFIXES: &[&str] = &["Merge ", "revert:", "fixup!", "squash!"];

pub fn validate_semver(version: &str) -> Result<(), String> {
    let trimmed = version.trim();
    if trimmed.is_empty() {
        return Err("version must not be empty".to_owned());
    }
    let core = trimmed.split(['-', '+']).next().unwrap_or("");
    let parts: Vec<&str> = core.split('.').collect();
    if parts.len() != 3
        || parts
            .iter()
            .any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err(format!("invalid semver version: '{trimmed}'"));
    }
    Ok(())
}

pub fn resolve_product_version_with_env(
    repo_root: &Path,
    explicit_env: Option<&str>,
) -> Result<String, String> {
    if let Some(raw) = explicit_env {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            validate_semver(trimmed)?;
            return Ok(trimmed.to_owned());
        }
    }
    let version_path = repo_root.join("VERSION");
    let raw = fs::read_to_string(&version_path)
        .map_err(|e| format!("failed to read {}: {e}", version_path.display()))?;
    let trimmed = raw.trim();
    validate_semver(trimmed)?;
    Ok(trimmed.to_owned())
}

pub fn resolve_product_version(repo_root: &Path) -> Result<String, String> {
    let env_val = env::var("NIBI_RELEASE_VERSION").ok();
    resolve_product_version_with_env(repo_root, env_val.as_deref())
}

fn list_tracked_files(repo_root: &Path) -> Result<Vec<String>, String> {
    let output = Command::new("git")
        .args(["ls-files", "-z"])
        .current_dir(repo_root)
        .output()
        .map_err(|e| format!("failed to run git ls-files -z: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "git ls-files -z failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let mut files = Vec::new();
    for chunk in output.stdout.split(|&b| b == 0) {
        if chunk.is_empty() {
            continue;
        }
        let s = String::from_utf8_lossy(chunk).replace('\\', "/");
        files.push(s);
    }
    Ok(files)
}

fn file_extension_lower(path: &str) -> Option<String> {
    let name = path.rsplit('/').next()?;
    let (_, ext) = name.rsplit_once('.')?;
    Some(ext.to_ascii_lowercase())
}

fn is_text_file(rel: &str) -> bool {
    if rel == "tools/nibi-xtask/src/policy.rs" || rel.ends_with("Cargo.lock") {
        return false;
    }
    if rel
        .split('/')
        .any(|part| matches!(part, "node_modules" | "dist" | "out" | "target"))
    {
        return false;
    }
    let file_name = rel.rsplit('/').next().unwrap_or(rel);
    if file_name == ".env" || file_name.starts_with(".env.") {
        return true;
    }
    file_extension_lower(rel).is_some_and(|ext| TEXT_EXTENSIONS.contains(&ext.as_str()))
}

fn is_word_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_'
}

fn contains_word_token(line: &str, needle: &str) -> bool {
    let bytes = line.as_bytes();
    let mut start = 0;
    while let Some(pos) = line[start..].find(needle) {
        let abs = start + pos;
        let end = abs + needle.len();
        let left_ok = abs == 0 || !is_ident_char(bytes[abs - 1]);
        let right_ok = end == bytes.len() || !is_ident_char(bytes[end]);
        if left_ok && right_ok {
            return true;
        }
        start = end;
    }
    false
}

fn has_public_ipv4_url(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut pos = 0;
    while pos < bytes.len() {
        let found = lower[pos..]
            .find("http://")
            .map(|i| (pos + i, 7usize))
            .into_iter()
            .chain(lower[pos..].find("https://").map(|i| (pos + i, 8usize)))
            .min_by_key(|(idx, _)| *idx);
        let Some((idx, scheme_len)) = found else {
            break;
        };
        let host_start = idx + scheme_len;
        if let Some(octets) = parse_leading_ipv4(&lower[host_start..])
            && !is_allowed_ipv4(octets)
        {
            return true;
        }
        pos = host_start;
    }
    false
}

fn parse_leading_ipv4(s: &str) -> Option<[u8; 4]> {
    let bytes = s.as_bytes();
    let mut idx = 0;
    let mut octets = [0u8; 4];
    for (part_idx, slot) in octets.iter_mut().enumerate() {
        let start = idx;
        while idx < bytes.len() && bytes[idx].is_ascii_digit() && idx - start < 3 {
            idx += 1;
        }
        if idx == start {
            return None;
        }
        *slot = s[start..idx].parse::<u8>().ok()?;
        if part_idx < 3 {
            if bytes.get(idx) != Some(&b'.') {
                return None;
            }
            idx += 1;
        }
    }
    if let Some(&next) = bytes.get(idx)
        && (next.is_ascii_alphanumeric() || next == b'.' || next == b'-')
    {
        return None;
    }
    Some(octets)
}

fn is_allowed_ipv4([a, b, c, d]: [u8; 4]) -> bool {
    // Loopback, unspecified, RFC1918, RFC 6598 CGNAT/Tailscale, link-local, RFC 5737 test nets, and standard test DNS literals.
    a == 127
        || (a == 0 && b == 0 && c == 0 && d == 0)
        || a == 10
        || (a == 192 && b == 168)
        || (a == 172 && (16..=31).contains(&b))
        || (a == 100 && (64..=127).contains(&b))
        || (a == 169 && b == 254)
        || (a == 192 && b == 0 && c == 2)
        || (a == 198 && b == 51 && c == 100)
        || (a == 203 && b == 0 && c == 113)
        || (a == 8 && b == 8 && c == 8 && d == 8)
        || (a == 1 && b == 1 && c == 1 && d == 1)
        || (a == 172 && b == 32 && c == 2 && d == 3)
}

fn has_workspace_abs_path(line: &str) -> bool {
    let bytes = line.as_bytes();
    for i in 0..bytes.len() {
        // Windows form: <Drive>:\NIBI... or <Drive>:/NIBI... (pure byte checks, UTF-8 safe)
        if bytes[i].is_ascii_alphabetic()
            && bytes.get(i + 1) == Some(&b':')
            && matches!(bytes.get(i + 2), Some(b'\\' | b'/'))
        {
            let mut j = i + 3;
            if matches!(bytes.get(j), Some(b'\\' | b'/')) {
                j += 1;
            }
            if let Some(after) = bytes.get(j..).and_then(|s| s.strip_prefix(b"NIBI")) {
                let rest = after
                    .strip_prefix(b"-GO")
                    .or_else(|| after.strip_prefix(b"-Client"))
                    .unwrap_or(after);
                if rest.starts_with(b"\\") || rest.starts_with(b"/") {
                    return true;
                }
            }
        }
        // Git-bash / MSYS drive-letter prefix form
        if let Some(after) = bytes
            .get(i..)
            .and_then(|s| s.strip_prefix(b"/d/"))
            .and_then(|s| s.strip_prefix(b"NIBI"))
        {
            let rest = after
                .strip_prefix(b"-GO")
                .or_else(|| after.strip_prefix(b"-Client"))
                .unwrap_or(after);
            if rest.starts_with(b"/") {
                return true;
            }
        }
    }
    false
}

fn has_forbidden_secret_token(line: &str) -> Option<&'static str> {
    let bytes = line.as_bytes();
    for i in 0..bytes.len() {
        let left_ok = i == 0 || !is_word_char(bytes[i - 1]);
        if !left_ok {
            continue;
        }
        let rest = &bytes[i..];
        if rest.len() >= 40
            && rest.starts_with(b"gh")
            && matches!(rest[2], b'p' | b'o' | b'u' | b's' | b'r')
            && rest[3] == b'_'
        {
            let tail = &rest[4..40];
            let right_ok = rest.len() == 40 || !is_word_char(rest[40]);
            if tail.iter().all(u8::is_ascii_alphanumeric) && right_ok {
                return Some("GitHub token");
            }
        }
        if let Some(after) = rest.strip_prefix(b"github_pat_") {
            let run = after
                .iter()
                .take_while(|b| b.is_ascii_alphanumeric() || **b == b'_')
                .count();
            if run >= 40 {
                return Some("fine-grained GitHub token");
            }
        }
        if let Some(after) = rest.strip_prefix(b"sk-") {
            let run = after
                .iter()
                .take_while(|b| b.is_ascii_alphanumeric())
                .count();
            if run >= 32 {
                return Some("openai-style key");
            }
        }
        if rest.len() >= 20 && rest.starts_with(b"AKIA") {
            let tail = &rest[4..20];
            let right_ok = rest.len() == 20 || !is_word_char(rest[20]);
            if tail
                .iter()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
                && right_ok
            {
                return Some("AWS access key");
            }
        }
    }
    None
}

const RETIRED_CENTRALIZED_DOMAINS: &[&str] = &["nibistudio.cn", "nibistudio.top"];

fn has_retired_centralized_domain(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    for domain in RETIRED_CENTRALIZED_DOMAINS {
        let mut start = 0;
        while let Some(pos) = lower[start..].find(domain) {
            let abs = start + pos;
            let end = abs + domain.len();
            let left_ok = abs == 0 || !is_word_char(bytes[abs - 1]);
            let right_ok = end == bytes.len() || !is_word_char(bytes[end]);
            if left_ok && right_ok {
                return true;
            }
            start = end;
        }
    }
    false
}

fn scan_text_line(file: &str, line: &str) -> Option<&'static str> {
    if has_retired_centralized_domain(line) {
        return Some("retired centralized domain");
    }
    if ALLOWED_SNIPPETS.iter().any(|s| line.contains(s)) {
        return None;
    }
    if has_public_ipv4_url(line) {
        return Some("raw public IPv4 URL");
    }
    if has_workspace_abs_path(line) {
        return Some("workspace absolute path");
    }
    if INTERNAL_REGISTRIES.iter().any(|r| line.contains(r)) {
        return Some("internal container registry");
    }
    for deploy in PRIVATE_DEPLOY_PATHS {
        if let Some(idx) = line.find(deploy) {
            let end = idx + deploy.len();
            let boundary = line.as_bytes().get(end).copied();
            if boundary.is_none() || matches!(boundary, Some(b'/' | b' ' | b'\t' | b'"' | b'\'')) {
                return Some("private deployment path");
            }
        }
    }
    if PRIVATE_KEY_HEADERS.iter().any(|h| line.contains(h)) {
        return Some("private key material");
    }
    if let Some(rule) = has_forbidden_secret_token(line) {
        return Some(rule);
    }
    if file.ends_with(".md") && INTERNAL_DOC_DIRS.iter().any(|d| line.contains(d)) {
        return Some("internal document directory");
    }
    if PRIVATE_SCRIPTS.iter().any(|s| contains_word_token(line, s)) {
        return Some("private workflow or script");
    }
    None
}

pub fn scan_workflow_lines(file: &str, content: &str) -> Vec<String> {
    let mut violations = Vec::new();
    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') {
            continue;
        }
        let line_no = idx + 1;
        let maybe_uses = trimmed
            .strip_prefix("- uses:")
            .or_else(|| trimmed.strip_prefix("uses:"));
        if let Some(after_uses) = maybe_uses {
            let spec = after_uses
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_matches(['"', '\'']);
            let is_local = spec.starts_with("./") || spec.starts_with("docker://");
            let is_pinned = spec.rsplit_once('@').is_some_and(|(_, sha)| {
                sha.len() == 40
                    && sha
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            });
            if !is_local && !is_pinned {
                violations.push(format!(
                    "{file}:{line_no} [action not pinned to 40-char commit SHA] {trimmed}"
                ));
            }
        }
        if line.contains("secrets.") {
            violations.push(format!(
                "{file}:{line_no} [public workflow references secrets] {trimmed}"
            ));
        }
        if contains_word_token(line, "self-hosted") {
            violations.push(format!(
                "{file}:{line_no} [public workflow uses self-hosted runner] {trimmed}"
            ));
        }
        if contains_word_token(line, "pull_request_target") {
            violations.push(format!(
                "{file}:{line_no} [public workflow uses pull_request_target] {trimmed}"
            ));
        }
        if let Some(after_perm) = trimmed.strip_prefix("permissions")
            && let Some(rhs) = after_perm.trim_start().strip_prefix(':')
            && rhs.trim() == "write-all"
        {
            violations.push(format!(
                "{file}:{line_no} [public workflow requests write-all permissions] {trimmed}"
            ));
        }
    }
    violations
}

fn check_kernel_invariants(repo_root: &Path, violations: &mut Vec<String>) {
    let lock_path = repo_root.join("kernel/Cargo.lock");
    match parse_cargo_lock_packages(&lock_path) {
        Err(err) => violations.push(format!("kernel/Cargo.lock: {err}")),
        Ok(pkgs) => {
            let mut saw_rusqlite = false;
            let mut saw_webpki = false;
            for pkg in pkgs {
                if pkg.name == "rusqlite" {
                    saw_rusqlite = true;
                    match parse_semver_triple(&pkg.version) {
                        Some(v) if v >= (0, 41, 0) => {}
                        _ => violations.push(format!(
                            "kernel/Cargo.lock: rusqlite {} is below security floor 0.41.0",
                            pkg.version
                        )),
                    }
                } else if pkg.name == "webpki-root-certs" {
                    saw_webpki = true;
                    match parse_semver_triple(&pkg.version) {
                        Some(v) if v >= (1, 0, 11) => {}
                        _ => violations.push(format!(
                            "kernel/Cargo.lock: webpki-root-certs {} is below security floor 1.0.11",
                            pkg.version
                        )),
                    }
                }
            }
            if !saw_rusqlite {
                violations.push("kernel/Cargo.lock: missing required rusqlite package".to_owned());
            }
            if !saw_webpki {
                violations.push(
                    "kernel/Cargo.lock: missing required webpki-root-certs package".to_owned(),
                );
            }
        }
    }

    let node_store_dir = repo_root.join("kernel/crates/node-store/src");
    let mut found_prefix = false;
    if let Ok(entries) = fs::read_dir(&node_store_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("rs")
                && let Ok(text) = fs::read_to_string(&path)
                && text.contains("\"nibi-kernel/")
            {
                found_prefix = true;
                break;
            }
        }
    }
    if !found_prefix {
        violations.push(
            "kernel/crates/node-store/src: expected \"nibi-kernel/\" entry prefix not found"
                .to_owned(),
        );
    }
}

pub fn check_policy(repo_root: &Path) -> Result<usize, Vec<String>> {
    let mut violations = Vec::new();

    for req in REQUIRED_PUBLIC_FILES {
        if !repo_root.join(req).is_file() {
            violations.push(format!("{req} [required public file is missing]"));
        }
    }

    let tracked = match list_tracked_files(repo_root) {
        Ok(list) => list,
        Err(e) => {
            violations.push(e);
            return Err(violations);
        }
    };

    let mut scanned = 0usize;
    for rel in &tracked {
        if FORBIDDEN_PREFIXES.iter().any(|p| rel.starts_with(p))
            || FORBIDDEN_EXACT_FILES.contains(&rel.as_str())
        {
            violations.push(format!(
                "{rel} [pure-Rust cleanliness gate: legacy Node/TS/Electron file must not be tracked]"
            ));
        }

        if let Some(ext) = file_extension_lower(rel) {
            if BINARY_KEY_EXTENSIONS.contains(&ext.as_str()) {
                violations.push(format!("{rel} [key material must not be committed]"));
            } else if matches!(ext.as_str(), "pem" | "crt" | "cer")
                && let Ok(raw) = fs::read_to_string(repo_root.join(rel))
                && PRIVATE_KEY_HEADERS.iter().any(|h| raw.contains(h))
            {
                violations.push(format!("{rel} [private key PEM must not be committed]"));
            }
        }

        if !is_text_file(rel) {
            continue;
        }
        let Ok(content) = fs::read_to_string(repo_root.join(rel)) else {
            continue;
        };
        scanned += 1;
        for (idx, line) in content.lines().enumerate() {
            if let Some(rule) = scan_text_line(rel, line) {
                let preview: String = line.trim().chars().take(180).collect();
                violations.push(format!("{rel}:{} [{rule}] {preview}", idx + 1));
            }
        }
        if rel.starts_with(".github/workflows/")
            && (rel.ends_with(".yml") || rel.ends_with(".yaml"))
        {
            violations.extend(scan_workflow_lines(rel, &content));
        }
    }

    match resolve_product_version_with_env(repo_root, None) {
        Err(e) => violations.push(format!("VERSION: {e}")),
        Ok(ver) => {
            let changelog_path = repo_root.join("CHANGELOG.md");
            match fs::read_to_string(&changelog_path) {
                Err(e) => violations.push(format!("CHANGELOG.md: {e}")),
                Ok(text) => {
                    for v in validate_changelog(&text, Some(&ver)) {
                        violations.push(format!("CHANGELOG.md: {v}"));
                    }
                }
            }
        }
    }

    check_kernel_invariants(repo_root, &mut violations);

    let unique: Vec<String> = violations
        .into_iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if unique.is_empty() {
        Ok(scanned)
    } else {
        Err(unique)
    }
}

pub fn check_commit_msg(text_or_file: &str) -> Result<(), String> {
    let raw = if Path::new(text_or_file).is_file() {
        fs::read_to_string(text_or_file)
            .map_err(|e| format!("failed to read commit message file {text_or_file}: {e}"))?
    } else {
        text_or_file.to_owned()
    };

    let first_line = raw
        .replace("\r\n", "\n")
        .lines()
        .next()
        .unwrap_or("")
        .trim_end()
        .to_owned();

    if COMMIT_BYPASS_PREFIXES
        .iter()
        .any(|prefix| first_line.starts_with(prefix))
    {
        return Ok(());
    }

    let Some((header, summary)) = first_line.split_once(": ") else {
        return Err("commit subject must match '<type>[(scope)][!]: <summary>'".to_owned());
    };
    let header_no_bang = header.strip_suffix('!').unwrap_or(header);
    let (commit_type, scope_opt) = if let Some(open) = header_no_bang.find('(') {
        let Some(rest) = header_no_bang[open + 1..].strip_suffix(')') else {
            return Err(format!("malformed commit scope in '{header}'"));
        };
        if rest.is_empty()
            || rest
                .chars()
                .any(|c| c.is_whitespace() || c == '(' || c == ')')
        {
            return Err(format!("invalid commit scope '({rest})'"));
        }
        (&header_no_bang[..open], Some(rest))
    } else {
        (header_no_bang, None)
    };
    let _ = scope_opt;

    if !ALLOWED_COMMIT_TYPES.contains(&commit_type) {
        return Err(format!(
            "unsupported commit type '{commit_type}' (allowed: {})",
            ALLOWED_COMMIT_TYPES.join("|")
        ));
    }
    let summary = summary.trim();
    if summary.is_empty() {
        return Err("commit summary must not be empty".to_owned());
    }
    let char_len = summary.chars().count();
    if char_len > 72 {
        return Err(format!(
            "commit summary is {char_len} chars, exceeding 72-char limit"
        ));
    }

    let banned = ["收口", "去品牌", "未发布", "台账", "临时", "占位"];
    for marker in banned {
        if summary.contains(marker) {
            return Err(format!(
                "commit summary contains internal marker '{marker}'"
            ));
        }
    }
    if contains_word_token(&summary.to_ascii_uppercase(), "WIP") {
        return Err("commit summary contains internal marker 'WIP'".to_owned());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commit_message_validation_accepts_and_rejects_correctly() {
        assert!(check_commit_msg("feat(xtask): add pure-Rust packaging CLI").is_ok());
        assert!(check_commit_msg("ci!: drop legacy Node workflows").is_ok());
        assert!(check_commit_msg("Merge branch 'dev' into feat/gpui-desktop").is_ok());
        assert!(check_commit_msg("bad commit without prefix").is_err());
        assert!(check_commit_msg("unknown(scope): invalid type").is_err());
        assert!(check_commit_msg(&format!("feat: {}", "a".repeat(73))).is_err());
        assert!(check_commit_msg("fix: WIP temporary hack").is_err());
    }

    #[test]
    fn workflow_scanner_enforces_sha_pinning_and_public_rules() {
        let good = "\
steps:
  - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1
  - uses: ./local-action
";
        assert!(scan_workflow_lines(".github/workflows/test.yml", good).is_empty());

        let bad = "\
permissions: write-all
on: pull_request_target
jobs:
  j:
    runs-on: self-hosted
    steps:
      - uses: actions/checkout@v4
      - run: echo ${{ secrets.MY_KEY }}
";
        let errs = scan_workflow_lines(".github/workflows/bad.yml", bad);
        assert!(errs.len() >= 5, "expected >=5 violations, got {errs:?}");
    }

    #[test]
    fn text_scanner_detects_ipv4_workspace_path_and_tokens() {
        assert_eq!(
            scan_text_line("a.rs", "url = \"https://93.184.216.34/api\""),
            Some("raw public IPv4 URL")
        );
        assert_eq!(
            scan_text_line("a.rs", "url = \"http://127.0.0.1:3030\""),
            None
        );
        assert_eq!(
            scan_text_line("a.rs", "url = \"http://192.168.1.5:8080\""),
            None
        );
        assert_eq!(
            scan_text_line("a.rs", "dns = \"https://8.8.8.8/dns\""),
            None
        );

        let fake_ws = format!("path = \"{}:\\{}\\file\"", "D", "NIBI-Client");
        assert_eq!(
            scan_text_line("a.rs", &fake_ws),
            Some("workspace absolute path")
        );

        let fake_gh = format!("token = \"ghp_{}\"", "a".repeat(36));
        assert_eq!(scan_text_line("a.rs", &fake_gh), Some("GitHub token"));
        assert_eq!(
            scan_text_line("a.rs", "key = \"sk-1234567890abcdefghijklmnopqrstuv\""),
            None
        );
        assert_eq!(
            scan_text_line("README.md", "中文路径测试 docs/working-memory/foo.md"),
            Some("internal document directory")
        );
        assert_eq!(
            scan_text_line("README.md", "纯中文安全文本，不应触发任何规则"),
            None
        );
    }

    #[test]
    fn text_scanner_blocks_retired_centralized_domains_case_insensitively() {
        for bad in [
            "url = \"https://nibistudio.cn\"",
            "url = \"https://api.nibistudio.cn/v1\"",
            "url = \"https://dl.nibistudio.cn/releases\"",
            "url = \"https://AUTH.NIBISTUDIO.CN/oauth\"",
            "Maintainer: NIBI <contact@nibistudio.top>",
            "HOST=NIBISTUDIO.TOP",
        ] {
            assert_eq!(
                scan_text_line("a.rs", bad),
                Some("retired centralized domain"),
                "expected retired centralized domain violation for {bad}"
            );
        }
        assert!(is_text_file(".env"));
        assert!(is_text_file(".env.example"));
        assert!(is_text_file(".env.development"));
        assert!(is_text_file(".env.production"));
        assert!(is_text_file("nested/.env.sample"));
        assert_eq!(
            scan_text_line(
                ".env.production",
                "NIBI_PRODUCTION_BASE_URL=https://api.nibistudio.cn"
            ),
            Some("retired centralized domain")
        );
        assert_eq!(
            scan_text_line("SELF_HOSTING.md", "http://100.64.10.20:8787"),
            None
        );
        assert_eq!(
            scan_text_line("a.rs", "https://github.com/Ebonyhtx/nibi-client"),
            None
        );
        assert_eq!(scan_text_line("a.rs", "extensions[\"dev.nibi.ext\"]"), None);
        assert_eq!(
            scan_text_line("a.rs", "extensions[\"com.nibistudio.nibi\"]"),
            None
        );
    }

    #[test]
    fn version_resolver_validates_semver() {
        let tmp = env::temp_dir().join(format!("nibi-xtask-ver-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).expect("mkdir");
        fs::write(tmp.join("VERSION"), "4.3.0\n").expect("write VERSION");
        assert_eq!(
            resolve_product_version_with_env(&tmp, None).expect("from file"),
            "4.3.0"
        );
        assert_eq!(
            resolve_product_version_with_env(&tmp, Some("4.4.0-rc.1")).expect("from env"),
            "4.4.0-rc.1"
        );
        assert!(resolve_product_version_with_env(&tmp, Some("not-semver")).is_err());
        let _ = fs::remove_dir_all(&tmp);
    }
}
