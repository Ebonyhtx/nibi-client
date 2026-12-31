//! Repository policy gate, pure-Rust cleanliness enforcement, VERSION resolution, and commit-msg lint.

use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::path::Path;
use std::process::Command;

use crate::json::{JsonValue, parse_json};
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

const FORBIDDEN_PREFIXES: &[&str] = &["apps/nibi-cli/", "apps/dev-docs/", ".husky/"];

const FORBIDDEN_EXACT_FILES: &[&str] = &["turbo.json", "Dockerfile.desktop-e2e"];

const ALLOWED_PATCH_FILES: &[&str] = &["patches/@radix-ui__react-collapsible@1.1.12.patch"];

const ALLOWED_FRONTEND_PACKAGE_PREFIXES: &[&str] = &[
    "packages/ui/",
    "packages/client/",
    "packages/rpc/",
    "packages/shared/",
    "packages/provider/",
    "packages/design-runtime/",
    "packages/model-option-map/",
];

const FORBIDDEN_FRONTEND_PACKAGE_EXACT: &[&str] = &[
    "electron",
    "electron-builder",
    "electron-updater",
    "wdio-electron-service",
    "node-pty",
    "@lydell/node-pty",
    "ssh2",
    "undici",
    "@nibi/cua",
    "@nibi/server",
    "@nibi/provider-node",
];

const FORBIDDEN_FRONTEND_PACKAGE_PREFIXES: &[&str] =
    &["@electron/", "@larksuiteoapi/", "@arms/", "@trycua/"];

const FORBIDDEN_PNPM_LOCK_PACKAGE_EXACT: &[&str] = &[
    "electron",
    "electron-builder",
    "electron-updater",
    "wdio-electron-service",
    "node-pty",
    "@lydell/node-pty",
    "ssh2",
    "@nibi/cua",
    "@nibi/server",
    "@nibi/provider-node",
];

const FORBIDDEN_PRIVATE_REPO_NAMES: &[&str] = &[
    "nibi-plugin-catalog",
    "nibi-plugins",
    "nibi-site",
    "nibi-go-site",
    "nibi-client-private",
    "nibi-go-private",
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
    if rel == "tools/nibi-xtask/src/policy.rs"
        || rel.ends_with("Cargo.lock")
        || rel == "pnpm-lock.yaml"
    {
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

fn has_forbidden_private_repo_name(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    FORBIDDEN_PRIVATE_REPO_NAMES
        .iter()
        .any(|name| contains_word_token(&lower, name))
}

pub fn check_route_b_path(rel: &str) -> Option<&'static str> {
    if FORBIDDEN_PREFIXES.iter().any(|p| rel.starts_with(p)) || FORBIDDEN_EXACT_FILES.contains(&rel)
    {
        return Some("Route B gate: legacy Node/Electron/CLI path must not be tracked");
    }

    if rel.starts_with("patches/") {
        return if ALLOWED_PATCH_FILES.contains(&rel) {
            None
        } else {
            Some("Route B gate: non-whitelisted patch file must not be tracked")
        };
    }

    if !rel.starts_with("packages/") {
        return None;
    }

    if ALLOWED_FRONTEND_PACKAGE_PREFIXES
        .iter()
        .any(|p| rel.starts_with(p))
    {
        return None;
    }

    if rel == "packages/services/src/node.ts" {
        return Some("Route B gate: Node-only services entry must not be tracked");
    }
    if rel.starts_with("packages/services/") {
        return None;
    }

    if let Some(sub) = rel.strip_prefix("packages/desktop/") {
        let is_root_tsconfig =
            sub.starts_with("tsconfig") && sub.ends_with(".json") && !sub.contains('/');
        if sub == "package.json"
            || sub == "vite.config.ts"
            || sub == "src/appTelemetryBridge.ts"
            || is_root_tsconfig
            || sub.starts_with("src/renderer/")
            || sub.starts_with("src/shared/")
            || sub.starts_with("test/unit/")
        {
            return None;
        }
        return Some("Route B gate: legacy Electron/desktop path must not be tracked");
    }

    Some("Route B gate: non-whitelisted packages/ path must not be tracked")
}

fn strip_npm_spec_version(spec: &str) -> &str {
    let trimmed = spec.trim();
    if let Some(rest) = trimmed.strip_prefix('@') {
        if let Some(at_pos) = rest.find('@') {
            &trimmed[..at_pos + 1]
        } else {
            trimmed
        }
    } else if let Some(at_pos) = trimmed.find('@') {
        &trimmed[..at_pos]
    } else {
        trimmed
    }
}

fn is_forbidden_frontend_package(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    FORBIDDEN_FRONTEND_PACKAGE_EXACT.contains(&lower.as_str())
        || FORBIDDEN_FRONTEND_PACKAGE_PREFIXES
            .iter()
            .any(|prefix| lower.starts_with(prefix))
}

fn is_forbidden_pnpm_lock_package(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    FORBIDDEN_PNPM_LOCK_PACKAGE_EXACT.contains(&lower.as_str())
        || FORBIDDEN_FRONTEND_PACKAGE_PREFIXES
            .iter()
            .any(|prefix| lower.starts_with(prefix))
}

pub fn scan_package_json_deps(file: &str, content: &str) -> Vec<String> {
    let mut violations = Vec::new();
    let doc = match parse_json(content) {
        Ok(v) => v,
        Err(err) => {
            violations.push(format!("{file} [invalid package.json: {err}]"));
            return violations;
        }
    };
    for section in [
        "dependencies",
        "devDependencies",
        "optionalDependencies",
        "peerDependencies",
    ] {
        if let Some(entries) = doc.get(section).and_then(JsonValue::as_object) {
            for (pkg, _) in entries {
                if is_forbidden_frontend_package(pkg) {
                    violations.push(format!(
                        "{file} [forbidden Electron/Node package in {section}] {pkg}"
                    ));
                }
            }
        }
    }
    if let Some(overrides) = doc
        .get("pnpm")
        .and_then(|p| p.get("overrides"))
        .and_then(JsonValue::as_object)
    {
        for (spec, _) in overrides {
            if spec
                .split('>')
                .any(|part| is_forbidden_frontend_package(strip_npm_spec_version(part)))
            {
                violations.push(format!(
                    "{file} [forbidden Electron/Node package in pnpm.overrides] {spec}"
                ));
            }
        }
    }
    violations
}

pub fn scan_pnpm_lock(file: &str, content: &str) -> Vec<String> {
    let mut violations = Vec::new();
    let mut top_section = "";
    let mut in_peer_section = false;
    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = line.len() - line.trim_start_matches(' ').len();
        if indent == 0 {
            top_section = trimmed.split_once(':').map_or("", |(k, _)| k.trim());
            in_peer_section = false;
            continue;
        }
        if matches!(top_section, "packages" | "snapshots") {
            if indent == 2
                && let Some((raw_key, _)) = trimmed.split_once(':')
            {
                let unquoted = raw_key
                    .trim()
                    .trim_matches(['\'', '"'])
                    .trim_start_matches('/');
                let without_peers = unquoted.split('(').next().unwrap_or(unquoted);
                let pkg = strip_npm_spec_version(without_peers);
                if is_forbidden_pnpm_lock_package(pkg) {
                    violations.push(format!(
                        "{file}:{} [forbidden Electron/Node package in pnpm-lock] {pkg}",
                        idx + 1
                    ));
                }
            }
            continue;
        }
        if top_section == "importers" {
            if indent <= 4 {
                let key = trimmed.split_once(':').map_or("", |(k, _)| k.trim());
                in_peer_section = matches!(key, "peerDependencies" | "peerDependenciesMeta");
            } else if indent == 6
                && !in_peer_section
                && let Some((raw_key, _)) = trimmed.split_once(':')
            {
                let pkg = raw_key.trim().trim_matches(['\'', '"']);
                if is_forbidden_pnpm_lock_package(pkg) {
                    violations.push(format!(
                        "{file}:{} [forbidden Electron/Node importer dependency in pnpm-lock] {pkg}",
                        idx + 1
                    ));
                }
            }
        }
    }
    violations
}

fn scan_text_line(file: &str, line: &str) -> Option<&'static str> {
    if has_retired_centralized_domain(line) {
        return Some("retired centralized domain");
    }
    if has_forbidden_private_repo_name(line) {
        return Some("private repository name leak");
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
        if contains_word_token(&line.to_ascii_lowercase(), "macos-latest") {
            violations.push(format!(
                "{file}:{line_no} [public workflow must not use macos-latest runner] {trimmed}"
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
        if let Some(reason) = check_route_b_path(rel) {
            violations.push(format!("{rel} [{reason}]"));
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

        if rel == "pnpm-lock.yaml"
            && let Ok(content) = fs::read_to_string(repo_root.join(rel))
        {
            violations.extend(scan_pnpm_lock(rel, &content));
        }

        if !is_text_file(rel) {
            continue;
        }
        let Ok(content) = fs::read_to_string(repo_root.join(rel)) else {
            continue;
        };
        scanned += 1;
        if rel == "package.json" || (rel.starts_with("packages/") && rel.ends_with("/package.json"))
        {
            violations.extend(scan_package_json_deps(rel, &content));
        }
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
    strategy:
      matrix:
        os: [ubuntu-latest, macos-latest]
    steps:
      - uses: actions/checkout@v4
      - run: echo ${{ secrets.MY_KEY }}
";
        let errs = scan_workflow_lines(".github/workflows/bad.yml", bad);
        assert!(errs.len() >= 6, "expected >=6 violations, got {errs:?}");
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

    #[test]
    fn route_b_path_whitelist_accepts_frontend_and_rejects_legacy_backend() {
        for allowed in [
            "package.json",
            "pnpm-lock.yaml",
            "pnpm-workspace.yaml",
            "tsconfig.base.json",
            ".npmrc",
            "vitest.config.ts",
            "vitest.setup.ts",
            "vitest.wait-for-defaults.ts",
            "patches/@radix-ui__react-collapsible@1.1.12.patch",
            "packages/ui/src/styles.css",
            "packages/client/src/remoteServiceAccess.ts",
            "packages/rpc/src/index.ts",
            "packages/shared/src/channels.ts",
            "packages/provider/src/index.ts",
            "packages/design-runtime/src/index.ts",
            "packages/model-option-map/src/index.ts",
            "packages/services/src/index.ts",
            "packages/desktop/package.json",
            "packages/desktop/tsconfig.json",
            "packages/desktop/tsconfig.renderer.json",
            "packages/desktop/vite.config.ts",
            "packages/desktop/src/renderer/src/main.tsx",
            "packages/desktop/src/shared/types.ts",
            "packages/desktop/src/appTelemetryBridge.ts",
            "packages/desktop/test/unit/smoke.test.ts",
        ] {
            assert_eq!(
                check_route_b_path(allowed),
                None,
                "expected allowed Route B path: {allowed}"
            );
        }

        for rejected in [
            "packages/services/src/node.ts",
            "packages/server/src/index.ts",
            "packages/nibi-server-cli/src/index.ts",
            "packages/provider-node/src/index.ts",
            "packages/computer-use/src/index.ts",
            "packages/web/index.html",
            "packages/web-share/index.html",
            "packages/e2e-report/index.ts",
            "packages/formal-proof/main.lean",
            "packages/unknown-pkg/index.ts",
            "packages/desktop/src/main/index.ts",
            "packages/desktop/src/host/server.ts",
            "packages/desktop/src/scheduler/index.ts",
            "packages/desktop/src/preload/index.ts",
            "packages/desktop/native/binding.cc",
            "packages/desktop/scripts/build.mjs",
            "packages/desktop/electron-builder.config.js",
            "packages/desktop/test/e2e/app.test.ts",
            "apps/nibi-cli/package.json",
            "apps/dev-docs/index.md",
            "patches/electron@35.0.0.patch",
            ".husky/pre-commit",
            "turbo.json",
            "Dockerfile.desktop-e2e",
        ] {
            assert!(
                check_route_b_path(rejected).is_some(),
                "expected rejected Route B path: {rejected}"
            );
        }
    }

    #[test]
    fn package_json_and_pnpm_lock_scanners_reject_electron_and_node_deps() {
        let good_pkg = r#"{
  "name": "@nibi/desktop",
  "dependencies": {
    "react": "^19.0.0",
    "electron-to-chromium": "^1.5.0"
  },
  "devDependencies": {
    "vite": "^6.0.0",
    "undici-types": "^6.20.0"
  }
}"#;
        assert!(scan_package_json_deps("packages/desktop/package.json", good_pkg).is_empty());

        let bad_pkg = r#"{
  "name": "root",
  "dependencies": {
    "electron": "^35.0.0",
    "electron-builder": "^25.0.0",
    "electron-updater": "^6.0.0",
    "@electron/asar": "^3.4.1",
    "node-pty": "^1.0.0",
    "@lydell/node-pty": "^1.0.0",
    "ssh2": "^1.16.0",
    "undici": "^7.0.0",
    "@larksuiteoapi/node-sdk": "^1.0.0",
    "@arms/rum-browser": "^2.0.0",
    "@trycua/computer": "^0.1.0",
    "@nibi/cua": "workspace:*",
    "@nibi/server": "workspace:*",
    "@nibi/provider-node": "workspace:*"
  },
  "devDependencies": {
    "wdio-electron-service": "^8.0.0"
  },
  "pnpm": {
    "overrides": {
      "foo>electron@^35": "35.0.0"
    }
  }
}"#;
        let pkg_errs = scan_package_json_deps("package.json", bad_pkg);
        assert_eq!(pkg_errs.len(), 16, "got {pkg_errs:?}");

        let good_lock = "\
lockfileVersion: '9.0'
importers:
  .:
    devDependencies:
      vite:
        specifier: ^6.0.0
        version: 6.0.0
    peerDependenciesMeta:
      electron:
        optional: true
packages:
  electron-to-chromium@1.5.70:
    resolution: {integrity: sha512-abc}
  undici-types@6.20.0:
    resolution: {integrity: sha512-def}
";
        assert!(!is_text_file("pnpm-lock.yaml"));
        assert!(scan_pnpm_lock("pnpm-lock.yaml", good_lock).is_empty());

        let bad_lock = "\
lockfileVersion: '9.0'
importers:
  packages/desktop:
    dependencies:
      '@nibi/server':
        specifier: workspace:*
packages:
  electron@35.0.0:
    resolution: {integrity: sha512-abc}
  '@arms/rum-browser@2.1.0(react@19.0.0)':
    resolution: {integrity: sha512-def}
  node-pty@1.0.0:
    resolution: {integrity: sha512-ghi}
";
        let lock_errs = scan_pnpm_lock("pnpm-lock.yaml", bad_lock);
        assert_eq!(lock_errs.len(), 4, "got {lock_errs:?}");
    }

    #[test]
    fn text_scanner_blocks_private_repo_names_case_insensitively() {
        for bad in [
            "https://raw.githubusercontent.com/Ebonyhtx/nibi-plugin-catalog/main/marketplace.json",
            "repo: NIBI-PLUGIN-CATALOG",
            "source = NIBI-Plugins/plugins/",
            "handbook: NIBI-Site/deploy/RUNBOOK.md",
            "mirror = nibi-go-site",
            "path: NIBI-Client-Private/docs/plan.md",
            "repo = NIBI-GO-PRIVATE",
        ] {
            assert_eq!(
                scan_text_line("README.md", bad),
                Some("private repository name leak"),
                "expected private repository name leak violation for {bad}"
            );
        }
        assert_eq!(
            scan_text_line(
                "apps/nibi-desktop-gpui/src/browser.rs",
                "nibi-site-perm-1-2"
            ),
            None
        );
        assert_eq!(
            scan_text_line("README.md", "https://github.com/Ebonyhtx/nibi-client"),
            None
        );
    }
}
