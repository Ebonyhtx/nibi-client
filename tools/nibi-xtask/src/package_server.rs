//! Pure-Rust Source Server (`nibi-rs serve`) POSIX USTAR `.tar.gz` packager and descriptor assembler.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::crypto::{compute_file_hashes, write_gzip_file};
use crate::json::{JsonValue, parse_json};
use crate::package_desktop::resolve_abs_executable;
use crate::policy::resolve_product_version;

pub const SOURCE_SERVER_DESCRIPTOR_FILENAME: &str = "source-server-release.json";
const TAR_BLOCK_SIZE: usize = 512;

const ALLOWED_TARGETS: &[&str] = &[
    "linux-x64",
    "linux-arm64",
    "windows-x64",
    "macos-x64",
    "macos-arm64",
];

#[derive(Debug, Clone)]
pub struct TarEntry<'a> {
    pub name: &'a str,
    pub mode: u32,
    pub typeflag: u8,
    pub data: &'a [u8],
    pub mtime: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedTarEntry {
    pub name: String,
    pub mode: u32,
    pub size: usize,
    pub typeflag: u8,
    pub data: Vec<u8>,
}

fn write_ascii_field(buf: &mut [u8], offset: usize, len: usize, value: &str) -> Result<(), String> {
    let bytes = value.as_bytes();
    if bytes.len() > len {
        return Err(format!("USTAR field exceeds {len} bytes: {value}"));
    }
    buf[offset..offset + bytes.len()].copy_from_slice(bytes);
    Ok(())
}

fn write_octal_field(buf: &mut [u8], offset: usize, len: usize, value: u64) -> Result<(), String> {
    let max_digits = len - 1;
    let octal = format!("{value:o}");
    if octal.len() > max_digits {
        return Err(format!(
            "USTAR octal overflows {max_digits} digits: {value}"
        ));
    }
    let padded = format!("{octal:0>max_digits$}\0");
    buf[offset..offset + len].copy_from_slice(padded.as_bytes());
    Ok(())
}

/// Build a deterministic POSIX USTAR `.tar` byte buffer with exact mode bits (`0755`/`0644`).
pub fn build_ustar_tar(entries: &[TarEntry<'_>]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    for entry in entries {
        let is_dir = entry.typeflag == b'5';
        let data: &[u8] = if is_dir { &[] } else { entry.data };
        let mut header = [0u8; TAR_BLOCK_SIZE];
        write_ascii_field(&mut header, 0, 100, entry.name)?;
        write_octal_field(&mut header, 100, 8, u64::from(entry.mode & 0o7777))?;
        write_octal_field(&mut header, 108, 8, 0)?;
        write_octal_field(&mut header, 116, 8, 0)?;
        write_octal_field(&mut header, 124, 12, data.len() as u64)?;
        write_octal_field(&mut header, 136, 12, entry.mtime)?;
        header[148..156].fill(b' ');
        header[156] = entry.typeflag;
        write_ascii_field(&mut header, 257, 6, "ustar\0")?;
        write_ascii_field(&mut header, 263, 2, "00")?;
        write_ascii_field(&mut header, 265, 32, "root")?;
        write_ascii_field(&mut header, 297, 32, "root")?;
        write_octal_field(&mut header, 329, 8, 0)?;
        write_octal_field(&mut header, 337, 8, 0)?;

        let checksum: u32 = header.iter().map(|&b| u32::from(b)).sum();
        let chk_str = format!("{checksum:06o}\0 ");
        header[148..156].copy_from_slice(chk_str.as_bytes());

        out.extend_from_slice(&header);
        if !data.is_empty() {
            out.extend_from_slice(data);
            let rem = data.len() % TAR_BLOCK_SIZE;
            if rem != 0 {
                out.resize(out.len() + (TAR_BLOCK_SIZE - rem), 0);
            }
        }
    }
    out.resize(out.len() + TAR_BLOCK_SIZE * 2, 0);
    Ok(out)
}

fn read_cstring(slice: &[u8]) -> String {
    let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
    String::from_utf8_lossy(&slice[..end]).into_owned()
}

fn read_octal(slice: &[u8]) -> usize {
    let raw = read_cstring(slice);
    usize::from_str_radix(raw.trim(), 8).unwrap_or(0)
}

pub fn parse_ustar_tar(buf: &[u8]) -> Vec<ParsedTarEntry> {
    let mut entries = Vec::new();
    let mut offset = 0;
    while offset + TAR_BLOCK_SIZE <= buf.len() {
        let header = &buf[offset..offset + TAR_BLOCK_SIZE];
        if header.iter().all(|&b| b == 0) {
            break;
        }
        let prefix = read_cstring(&header[345..500]);
        let base = read_cstring(&header[0..100]);
        let name = if prefix.is_empty() {
            base
        } else {
            format!("{prefix}/{base}")
        };
        let mode = read_octal(&header[100..108]) as u32;
        let size = read_octal(&header[124..136]);
        let typeflag = if header[156] == 0 { b'0' } else { header[156] };
        offset += TAR_BLOCK_SIZE;
        let data_end = (offset + size).min(buf.len());
        let data = buf[offset..data_end].to_vec();
        let padded = size.div_ceil(TAR_BLOCK_SIZE) * TAR_BLOCK_SIZE;
        offset = offset.saturating_add(padded);
        entries.push(ParsedTarEntry {
            name,
            mode,
            size,
            typeflag,
            data,
        });
    }
    entries
}

pub fn validate_target(target: &str) -> Result<String, String> {
    let normalized = target.trim().to_ascii_lowercase();
    if ALLOWED_TARGETS.contains(&normalized.as_str()) {
        Ok(normalized)
    } else {
        Err(format!(
            "unsupported source-server target '{target}' (allowed: {})",
            ALLOWED_TARGETS.join("|")
        ))
    }
}

pub fn validate_source_server_manifest(manifest: &JsonValue) -> Result<(), String> {
    if manifest.as_object().is_none() {
        return Err("nibi-rs serve manifest must output a JSON object".to_owned());
    }
    if manifest.get("schemaVersion").and_then(JsonValue::as_i64) != Some(1) {
        return Err("nibi-rs serve manifest schemaVersion must be 1".to_owned());
    }
    if manifest.get("engine").and_then(JsonValue::as_str) != Some("nibi-rs") {
        return Err("nibi-rs serve manifest engine must be \"nibi-rs\"".to_owned());
    }
    if manifest.get("nodeRequired").and_then(JsonValue::as_bool) != Some(false) {
        return Err("nibi-rs serve manifest must declare nodeRequired=false".to_owned());
    }
    let prod_ver = manifest
        .get("productVersion")
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .unwrap_or("");
    if prod_ver.is_empty() {
        return Err("nibi-rs serve manifest missing non-empty productVersion".to_owned());
    }
    let has_ws_profile = manifest
        .get("wsProfiles")
        .and_then(JsonValue::as_array)
        .is_some_and(|arr| {
            arr.iter()
                .any(|v| v.as_str() == Some("web-remote-replayable"))
        });
    if !has_ws_profile {
        return Err(
            "nibi-rs serve manifest wsProfiles must include \"web-remote-replayable\"".to_owned(),
        );
    }
    Ok(())
}

pub fn smoke_source_server_binary(kernel_path: &Path) -> Result<JsonValue, String> {
    if !kernel_path.is_file() {
        return Err(format!(
            "kernel binary not found for smoke test: {}",
            kernel_path.display()
        ));
    }
    let abs_kernel = resolve_abs_executable(kernel_path);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let home = env::temp_dir().join(format!(
        "nibi-source-server-smoke-{}-{nanos}",
        std::process::id()
    ));
    let workspace = home.join("workspace");
    fs::create_dir_all(&workspace).map_err(|e| format!("failed to create smoke workspace: {e}"))?;

    let output = Command::new(&abs_kernel)
        .args(["serve", "manifest"])
        .current_dir(&workspace)
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("NIBI_DATA_BASE_DIR", &home)
        .env("NIBI_STORAGE_DIR", home.join(".nibi"))
        .env("NIBI_SETTINGS_DIR", home.join(".nibi/v2"))
        .output();
    let _ = fs::remove_dir_all(&home);

    let output = output.map_err(|e| {
        format!(
            "failed to execute {} serve manifest: {e}",
            abs_kernel.display()
        )
    })?;
    if !output.status.success() {
        return Err(format!(
            "nibi-rs serve manifest exited with status {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let raw = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if raw.is_empty() {
        return Err("nibi-rs serve manifest produced empty stdout".to_owned());
    }
    let parsed = parse_json(&raw)
        .map_err(|e| format!("nibi-rs serve manifest output is not valid JSON: {e}"))?;
    validate_source_server_manifest(&parsed)?;
    Ok(parsed)
}

#[derive(Debug, Clone)]
pub struct ArchiveDescriptor {
    pub target: String,
    pub version: String,
    pub file_name: String,
    pub size_bytes: u64,
    pub sha256: String,
}

impl ArchiveDescriptor {
    fn to_json(&self) -> JsonValue {
        JsonValue::obj(vec![
            ("target", JsonValue::Str(self.target.clone())),
            ("version", JsonValue::Str(self.version.clone())),
            ("fileName", JsonValue::Str(self.file_name.clone())),
            ("sizeBytes", JsonValue::Int(self.size_bytes as i64)),
            ("sha256", JsonValue::Str(self.sha256.clone())),
        ])
    }
}

fn read_existing_archives(descriptor_path: &Path, version: &str) -> Vec<ArchiveDescriptor> {
    let Ok(raw) = fs::read_to_string(descriptor_path) else {
        return Vec::new();
    };
    let Ok(parsed) = parse_json(&raw) else {
        return Vec::new();
    };
    if parsed.get("schemaVersion").and_then(JsonValue::as_i64) != Some(1)
        || parsed.get("engine").and_then(JsonValue::as_str) != Some("nibi-rs")
        || parsed.get("version").and_then(JsonValue::as_str) != Some(version)
    {
        return Vec::new();
    }
    let Some(items) = parsed.get("archives").and_then(JsonValue::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        if let (Some(target), Some(file_name), Some(size_bytes), Some(sha256)) = (
            item.get("target").and_then(JsonValue::as_str),
            item.get("fileName").and_then(JsonValue::as_str),
            item.get("sizeBytes").and_then(JsonValue::as_u64),
            item.get("sha256").and_then(JsonValue::as_str),
        ) {
            out.push(ArchiveDescriptor {
                target: target.to_owned(),
                version: item
                    .get("version")
                    .and_then(JsonValue::as_str)
                    .unwrap_or(version)
                    .to_owned(),
                file_name: file_name.to_owned(),
                size_bytes,
                sha256: sha256.to_owned(),
            });
        }
    }
    out
}

fn write_descriptor_json(
    out_dir: &Path,
    version: &str,
    archives: &[ArchiveDescriptor],
) -> Result<PathBuf, String> {
    let doc = JsonValue::obj(vec![
        ("schemaVersion", JsonValue::Int(1)),
        ("engine", JsonValue::Str("nibi-rs".to_owned())),
        ("zeroNode", JsonValue::Bool(true)),
        ("version", JsonValue::Str(version.to_owned())),
        (
            "archives",
            JsonValue::Array(archives.iter().map(ArchiveDescriptor::to_json).collect()),
        ),
    ]);
    let path = out_dir.join(SOURCE_SERVER_DESCRIPTOR_FILENAME);
    fs::write(&path, format!("{}\n", doc.to_pretty_string()))
        .map_err(|e| format!("failed to write {}: {e}", path.display()))?;
    Ok(path)
}

pub struct PackageServerOpts {
    pub repo_root: PathBuf,
    pub target: String,
    pub kernel_path: PathBuf,
    pub out_dir: PathBuf,
    pub version: Option<String>,
    pub smoke: bool,
}

pub fn cmd_package_server(opts: PackageServerOpts) -> Result<(), String> {
    let target = validate_target(&opts.target)?;
    let is_win = target.starts_with("windows-");
    let version = match opts.version {
        Some(v) => v,
        None => resolve_product_version(&opts.repo_root)?,
    };

    if !opts.kernel_path.is_file() {
        return Err(format!(
            "Rust kernel binary not found: {}",
            opts.kernel_path.display()
        ));
    }

    let license_path = if opts.repo_root.join("kernel/LICENSE").is_file() {
        opts.repo_root.join("kernel/LICENSE")
    } else {
        opts.repo_root.join("LICENSE")
    };
    let notices_path = opts.repo_root.join("kernel/vendor/THIRD-PARTY-NOTICES.txt");
    if !license_path.is_file() {
        return Err(format!("LICENSE not found: {}", license_path.display()));
    }
    if !notices_path.is_file() {
        return Err(format!(
            "THIRD-PARTY-NOTICES.txt not found: {}",
            notices_path.display()
        ));
    }

    if opts.smoke {
        let manifest = smoke_source_server_binary(&opts.kernel_path)?;
        let prod_ver = manifest
            .get("productVersion")
            .and_then(JsonValue::as_str)
            .unwrap_or("?");
        println!(
            "[nibi-xtask] source-server smoke OK (engine=nibi-rs, version={prod_ver}, nodeRequired=false)"
        );
    }

    let kernel_bytes = fs::read(&opts.kernel_path)
        .map_err(|e| format!("failed to read {}: {e}", opts.kernel_path.display()))?;
    if kernel_bytes.is_empty() {
        return Err(format!(
            "Rust kernel binary is empty: {}",
            opts.kernel_path.display()
        ));
    }
    let license_bytes = fs::read(&license_path)
        .map_err(|e| format!("failed to read {}: {e}", license_path.display()))?;
    let notices_bytes = fs::read(&notices_path)
        .map_err(|e| format!("failed to read {}: {e}", notices_path.display()))?;
    if license_bytes.is_empty() || notices_bytes.is_empty() {
        return Err("LICENSE or THIRD-PARTY-NOTICES.txt is empty".to_owned());
    }

    let mtime = fs::metadata(&opts.kernel_path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let kernel_entry_name = if is_win {
        "bin/nibi-rs.exe"
    } else {
        "bin/nibi-rs"
    };
    let wrapper_sh = if is_win {
        "#!/bin/sh\nexec \"$(dirname \"$0\")/nibi-rs.exe\" \"$@\"\n"
    } else {
        "#!/bin/sh\nexec \"$(dirname \"$0\")/nibi-rs\" \"$@\"\n"
    };
    let wrapper_cmd = "@echo off\r\n\"%~dp0nibi-rs.exe\" %*\r\n";

    let mut entries = vec![
        TarEntry {
            name: "bin/",
            mode: 0o755,
            typeflag: b'5',
            data: &[],
            mtime,
        },
        TarEntry {
            name: kernel_entry_name,
            mode: 0o755,
            typeflag: b'0',
            data: &kernel_bytes,
            mtime,
        },
        TarEntry {
            name: "bin/nibi",
            mode: 0o755,
            typeflag: b'0',
            data: wrapper_sh.as_bytes(),
            mtime,
        },
    ];
    if is_win {
        entries.push(TarEntry {
            name: "bin/nibi.cmd",
            mode: 0o755,
            typeflag: b'0',
            data: wrapper_cmd.as_bytes(),
            mtime,
        });
    }
    entries.push(TarEntry {
        name: "LICENSE",
        mode: 0o644,
        typeflag: b'0',
        data: &license_bytes,
        mtime,
    });
    entries.push(TarEntry {
        name: "THIRD-PARTY-NOTICES.txt",
        mode: 0o644,
        typeflag: b'0',
        data: &notices_bytes,
        mtime,
    });

    let tar_bytes = build_ustar_tar(&entries)?;
    // Fail-closed verification of POSIX modes and zero-Node cleanliness in the USTAR archive.
    let parsed = parse_ustar_tar(&tar_bytes);
    for item in &parsed {
        let leaf = item
            .name
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if leaf == "node" || leaf == "node.exe" || leaf.ends_with(".cjs") {
            return Err(format!(
                "source-server archive contains forbidden Node/CJS entry: {}",
                item.name
            ));
        }
    }
    for exec_name in [kernel_entry_name, "bin/nibi"] {
        let found = parsed
            .iter()
            .find(|e| e.name == exec_name)
            .ok_or_else(|| format!("missing expected tar entry {exec_name}"))?;
        if found.typeflag != b'0' || found.size == 0 || found.data.is_empty() {
            return Err(format!(
                "tar entry {exec_name} must be a non-empty regular file"
            ));
        }
        if (found.mode & 0o777) != 0o755 {
            return Err(format!(
                "tar entry {exec_name} must have mode 0755, got {:o}",
                found.mode & 0o777
            ));
        }
    }
    for notice_name in ["LICENSE", "THIRD-PARTY-NOTICES.txt"] {
        let found = parsed
            .iter()
            .find(|e| e.name == notice_name)
            .ok_or_else(|| format!("missing expected tar entry {notice_name}"))?;
        if found.typeflag != b'0' || found.size == 0 || found.data.is_empty() {
            return Err(format!("tar entry {notice_name} must be non-empty"));
        }
        if (found.mode & 0o777) != 0o644 {
            return Err(format!(
                "tar entry {notice_name} must have mode 0644, got {:o}",
                found.mode & 0o777
            ));
        }
    }

    fs::create_dir_all(&opts.out_dir)
        .map_err(|e| format!("failed to create {}: {e}", opts.out_dir.display()))?;
    let file_name = format!("nibi-server-{target}.tar.gz");
    let archive_path = opts.out_dir.join(&file_name);
    write_gzip_file(&tar_bytes, &archive_path)?;

    let hashes = compute_file_hashes(&archive_path)?;
    let entry = ArchiveDescriptor {
        target: target.clone(),
        version: version.clone(),
        file_name: file_name.clone(),
        size_bytes: hashes.size,
        sha256: hashes.sha256_hex.clone(),
    };

    let descriptor_path = opts.out_dir.join(SOURCE_SERVER_DESCRIPTOR_FILENAME);
    let mut by_target: BTreeMap<String, ArchiveDescriptor> =
        read_existing_archives(&descriptor_path, &version)
            .into_iter()
            .map(|a| (a.target.clone(), a))
            .collect();
    by_target.insert(target, entry);
    let sorted: Vec<ArchiveDescriptor> = by_target.into_values().collect();
    let written = write_descriptor_json(&opts.out_dir, &version, &sorted)?;

    println!(
        "[nibi-xtask] built {file_name} ({} bytes, sha256={})",
        hashes.size, hashes.sha256_hex
    );
    println!("[nibi-xtask] descriptor -> {}", written.display());
    Ok(())
}

/// Scan `dir` for `nibi-server-*.tar.gz` archives and write a unified sorted `source-server-release.json`.
pub fn cmd_assemble_server_descriptor(
    repo_root: &Path,
    dir: &Path,
    version_override: Option<String>,
) -> Result<(), String> {
    if !dir.is_dir() {
        return Err(format!("descriptor directory not found: {}", dir.display()));
    }
    let version = match version_override {
        Some(v) => v,
        None => resolve_product_version(repo_root)?,
    };

    let mut by_target: BTreeMap<String, ArchiveDescriptor> = BTreeMap::new();
    for entry in
        fs::read_dir(dir).map_err(|e| format!("failed to read directory {}: {e}", dir.display()))?
    {
        let entry = entry.map_err(|e| format!("read_dir error: {e}"))?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(target_part) = name
            .strip_prefix("nibi-server-")
            .and_then(|s| s.strip_suffix(".tar.gz"))
        else {
            continue;
        };
        let target = validate_target(target_part)?;
        let hashes = compute_file_hashes(&path)?;
        by_target.insert(
            target.clone(),
            ArchiveDescriptor {
                target,
                version: version.clone(),
                file_name: name.to_owned(),
                size_bytes: hashes.size,
                sha256: hashes.sha256_hex,
            },
        );
    }

    if by_target.is_empty() {
        return Err(format!(
            "no nibi-server-*.tar.gz archives found in {}",
            dir.display()
        ));
    }

    let archives: Vec<ArchiveDescriptor> = by_target.into_values().collect();
    let written = write_descriptor_json(dir, &version, &archives)?;
    println!(
        "[nibi-xtask] assembled {} ({} target(s)) -> {}",
        SOURCE_SERVER_DESCRIPTOR_FILENAME,
        archives.len(),
        written.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ustar_tar_roundtrips_posix_modes_and_wrapper() {
        let tar = build_ustar_tar(&[
            TarEntry {
                name: "bin/",
                mode: 0o755,
                typeflag: b'5',
                data: &[],
                mtime: 1_700_000_000,
            },
            TarEntry {
                name: "bin/nibi-rs",
                mode: 0o755,
                typeflag: b'0',
                data: b"ELF-kernel",
                mtime: 1_700_000_000,
            },
            TarEntry {
                name: "bin/nibi",
                mode: 0o755,
                typeflag: b'0',
                data: b"#!/bin/sh\nexec \"$(dirname \"$0\")/nibi-rs\" \"$@\"\n",
                mtime: 1_700_000_000,
            },
            TarEntry {
                name: "LICENSE",
                mode: 0o644,
                typeflag: b'0',
                data: b"Apache-2.0\n",
                mtime: 1_700_000_000,
            },
        ])
        .expect("build tar");

        assert!(tar.len().is_multiple_of(TAR_BLOCK_SIZE));
        let parsed = parse_ustar_tar(&tar);
        assert_eq!(parsed.len(), 4);
        assert_eq!(parsed[1].name, "bin/nibi-rs");
        assert_eq!(parsed[1].mode, 0o755);
        assert_eq!(parsed[2].name, "bin/nibi");
        assert_eq!(parsed[2].mode, 0o755);
        assert_eq!(parsed[3].mode, 0o644);
    }

    #[test]
    fn assemble_descriptor_sorts_targets_and_validates_manifest() {
        let valid = parse_json(
            r#"{"schemaVersion":1,"productVersion":"4.3.0","engine":"nibi-rs","nodeRequired":false,"wsProfiles":["web-remote-replayable"]}"#,
        )
        .expect("json");
        assert!(validate_source_server_manifest(&valid).is_ok());

        let invalid = parse_json(
            r#"{"schemaVersion":1,"productVersion":"4.3.0","engine":"nibi-rs","nodeRequired":true,"wsProfiles":["web-remote-replayable"]}"#,
        )
        .expect("json");
        assert!(validate_source_server_manifest(&invalid).is_err());

        let tmp = env::temp_dir().join(format!("nibi-xtask-assemble-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).expect("mkdir");
        fs::write(tmp.join("VERSION"), "4.3.0\n").expect("write VERSION");
        let dist = tmp.join("dist");
        fs::create_dir_all(&dist).expect("mkdir dist");
        fs::write(dist.join("nibi-server-linux-x64.tar.gz"), b"x64-gz").expect("write x64");
        fs::write(dist.join("nibi-server-linux-arm64.tar.gz"), b"arm64-gz").expect("write arm64");

        cmd_assemble_server_descriptor(&tmp, &dist, None).expect("assemble");
        let desc = parse_json(
            &fs::read_to_string(dist.join(SOURCE_SERVER_DESCRIPTOR_FILENAME)).expect("read"),
        )
        .expect("parse desc");
        assert_eq!(
            desc.get("zeroNode").and_then(JsonValue::as_bool),
            Some(true)
        );
        let targets: Vec<&str> = desc
            .get("archives")
            .and_then(JsonValue::as_array)
            .expect("archives")
            .iter()
            .filter_map(|a| a.get("target").and_then(JsonValue::as_str))
            .collect();
        assert_eq!(targets, vec!["linux-arm64", "linux-x64"]);
        let _ = fs::remove_dir_all(&tmp);
    }
}
