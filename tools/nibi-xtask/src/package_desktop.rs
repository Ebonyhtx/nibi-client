//! GPUI desktop staging, Windows NSIS / Linux (AppImage, deb, rpm, pacman) packaging,
//! CycloneDX SBOM & update manifest generation, compliance verification, and kernel storage smoke.

use std::collections::BTreeSet;
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::io::{BufRead, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::appimage_stub::{decode_footer, encode_footer, render_appimage_stub_source};
use crate::crypto::{compute_file_hashes, sha256};
use crate::json::{JsonValue, json_escape_string, parse_json};
use crate::policy::resolve_product_version;
use crate::sbom_notices::{
    MIN_SBOM_COMPONENTS, SBOM_FILENAME, build_gpui_third_party_notices,
    extract_changelog_release_notes, generate_gpui_cyclonedx_sbom, normalize_release_body,
    validate_changelog,
};

pub const WINDOWS_INSTALL_MANIFEST_NAME: &str = ".nibi-install-manifest";
pub const SHA256SUMS_FILENAME: &str = "SHA256SUMS.txt";

#[derive(Debug, Clone)]
pub struct ProductIdentity {
    pub flavor: String,
    pub product_name: String,
    pub package_name: String,
    pub aumid: String,
    pub artifact_env_suffix: String,
}

pub fn resolve_product_identity_from_vars(
    nibi_env: Option<&str>,
    preview_identity: Option<&str>,
) -> ProductIdentity {
    let preview = preview_identity.map(str::trim) == Some("1");
    let is_test = nibi_env.is_some_and(|s| s.trim().eq_ignore_ascii_case("test"));
    if preview || is_test {
        ProductIdentity {
            flavor: "preview".to_owned(),
            product_name: "NIBI Preview".to_owned(),
            package_name: "nibi-preview".to_owned(),
            aumid: "dev.nibi.app.gpui.preview".to_owned(),
            artifact_env_suffix: if is_test {
                "_TEST".to_owned()
            } else {
                String::new()
            },
        }
    } else {
        ProductIdentity {
            flavor: "production".to_owned(),
            product_name: "NIBI".to_owned(),
            package_name: "nibi".to_owned(),
            aumid: "dev.nibi.app.gpui".to_owned(),
            artifact_env_suffix: String::new(),
        }
    }
}

pub fn resolve_product_identity() -> ProductIdentity {
    let nibi_env = env::var("NIBI_ENV").ok();
    let preview = env::var("NIBI_PREVIEW_IDENTITY").ok();
    resolve_product_identity_from_vars(nibi_env.as_deref(), preview.as_deref())
}

pub fn set_unix_mode(path: &Path, mode: u32) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = fs::Permissions::from_mode(mode);
        fs::set_permissions(path, perms)
            .map_err(|e| format!("failed to chmod {:o} {}: {e}", mode, path.display()))?;
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
    }
    Ok(())
}

pub fn has_command(cmd: &str) -> bool {
    let Some(path_var) = env::var_os("PATH") else {
        return false;
    };
    for dir in env::split_paths(&path_var) {
        let candidate = dir.join(cmd);
        if candidate.is_file() {
            return true;
        }
        #[cfg(windows)]
        {
            for ext in ["exe", "cmd", "bat"] {
                if dir.join(format!("{cmd}.{ext}")).is_file() {
                    return true;
                }
            }
        }
    }
    false
}

pub fn resolve_gpui_icon_path(repo_root: &Path, ext: &str) -> PathBuf {
    repo_root.join(format!("apps/nibi-desktop-gpui/assets/icon.{ext}"))
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst)
        .map_err(|e| format!("failed to create directory {}: {e}", dst.display()))?;
    let mut entries: Vec<_> = fs::read_dir(src)
        .map_err(|e| format!("failed to read directory {}: {e}", src.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("failed to iterate {}: {e}", src.display()))?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let file_type = entry
            .file_type()
            .map_err(|e| format!("failed to stat {}: {e}", from.display()))?;
        if file_type.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else {
            fs::copy(&from, &to).map_err(|e| {
                format!("failed to copy {} -> {}: {e}", from.display(), to.display())
            })?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(meta) = fs::metadata(&from) {
                    let _ = set_unix_mode(&to, meta.permissions().mode());
                }
            }
        }
    }
    Ok(())
}

fn compute_dir_size_bytes(dir: &Path) -> Result<u64, String> {
    let mut total = 0u64;
    for entry in
        fs::read_dir(dir).map_err(|e| format!("failed to read directory {}: {e}", dir.display()))?
    {
        let entry = entry.map_err(|e| format!("dir entry error in {}: {e}", dir.display()))?;
        let path = entry.path();
        let ft = entry
            .file_type()
            .map_err(|e| format!("stat error for {}: {e}", path.display()))?;
        if ft.is_dir() {
            total += compute_dir_size_bytes(&path)?;
        } else if ft.is_file() {
            let len = fs::metadata(&path)
                .map_err(|e| format!("metadata error for {}: {e}", path.display()))?
                .len();
            total += len;
        }
    }
    Ok(total)
}

fn render_template(path: &Path, replacements: &[(&str, &str)]) -> Result<String, String> {
    let mut text = fs::read_to_string(path)
        .map_err(|e| format!("failed to read template {}: {e}", path.display()))?;
    for (key, value) in replacements {
        let placeholder = format!("{{{{{key}}}}}");
        text = text.replace(&placeholder, value);
    }
    Ok(text)
}

fn create_unix_symlink(target: &str, link: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).map_err(|e| {
            format!(
                "failed to create symlink {} -> {target}: {e}",
                link.display()
            )
        })
    }
    #[cfg(not(unix))]
    {
        let _ = (target, link);
        Err("creating POSIX symlinks requires a Unix host".to_owned())
    }
}

pub fn generate_windows_install_manifest(stage_dir: &Path) -> Result<Vec<String>, String> {
    fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) -> Result<(), String> {
        let mut entries: Vec<_> = fs::read_dir(dir)
            .map_err(|e| format!("read_dir {} failed: {e}", dir.display()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("read_dir entry failed: {e}"))?;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let name = entry.file_name().to_string_lossy().into_owned();
            let rel = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            if rel.eq_ignore_ascii_case(WINDOWS_INSTALL_MANIFEST_NAME) {
                continue;
            }
            let ft = entry
                .file_type()
                .map_err(|e| format!("file_type failed for {rel}: {e}"))?;
            if ft.is_dir() {
                walk(&entry.path(), &rel, out)?;
            } else {
                out.push(rel.replace('/', "\\"));
            }
        }
        Ok(())
    }

    let mut files = Vec::new();
    walk(stage_dir, "", &mut files)?;
    files.sort();
    let mut content = files.join("\r\n");
    content.push_str("\r\n");
    fs::write(stage_dir.join(WINDOWS_INSTALL_MANIFEST_NAME), content).map_err(|e| {
        format!(
            "failed to write {}: {e}",
            stage_dir.join(WINDOWS_INSTALL_MANIFEST_NAME).display()
        )
    })?;
    Ok(files)
}

pub fn find_forbidden_node_artifacts(stage_dir: &Path) -> Vec<String> {
    fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) {
        let Ok(rd) = fs::read_dir(dir) else {
            return;
        };
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let name = entry.file_name().to_string_lossy().into_owned();
            let rel = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            let lower = name.to_ascii_lowercase();
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                if lower.ends_with(".asar") || lower.ends_with(".asar.unpacked") {
                    out.push(rel.clone());
                }
                walk(&entry.path(), &rel, out);
            } else if lower == "node"
                || lower == "node.exe"
                || lower == "electron"
                || lower == "electron.exe"
                || lower.ends_with(".cjs")
                || lower.ends_with(".asar")
            {
                out.push(rel);
            }
        }
    }

    let mut found = Vec::new();
    if stage_dir.is_dir() {
        walk(stage_dir, "", &mut found);
    }
    found
}

pub struct PackageDesktopOpts {
    pub repo_root: PathBuf,
    pub os: String,
    pub arch: String,
    pub formats: Option<Vec<String>>,
    pub output_dir: PathBuf,
    pub binary_path: Option<PathBuf>,
    pub kernel_path: Option<PathBuf>,
    pub cdn_base_url: String,
    pub stage_only: bool,
}

pub fn stage_gpui_bundle(
    repo_root: &Path,
    os: &str,
    version: &str,
    binary_path: &Path,
    kernel_path: &Path,
    stage_dir: &Path,
) -> Result<(PathBuf, PathBuf), String> {
    let is_win = os == "windows" || os == "win32";
    let exe_ext = if is_win { ".exe" } else { "" };
    if !binary_path.is_file() {
        return Err(format!("GPUI binary not found: {}", binary_path.display()));
    }
    if !kernel_path.is_file() {
        return Err(format!(
            "Rust kernel binary not found: {}",
            kernel_path.display()
        ));
    }

    let _ = fs::remove_dir_all(stage_dir);
    let kernel_dir = stage_dir.join("resources/rust-kernel");
    fs::create_dir_all(&kernel_dir)
        .map_err(|e| format!("failed to create {}: {e}", kernel_dir.display()))?;

    let staged_bin = stage_dir.join(format!("nibi-desktop-gpui{exe_ext}"));
    fs::copy(binary_path, &staged_bin).map_err(|e| format!("failed to copy GPUI binary: {e}"))?;
    if !is_win {
        set_unix_mode(&staged_bin, 0o755)?;
    }

    let staged_kernel = kernel_dir.join(format!("nibi-rs{exe_ext}"));
    fs::copy(kernel_path, &staged_kernel)
        .map_err(|e| format!("failed to copy Rust kernel binary: {e}"))?;
    if !is_win {
        set_unix_mode(&staged_kernel, 0o755)?;
    }

    let kernel_license = repo_root.join("kernel/LICENSE");
    let root_license = repo_root.join("LICENSE");
    let kernel_notices = repo_root.join("kernel/vendor/THIRD-PARTY-NOTICES.txt");
    if !kernel_license.is_file() {
        return Err(format!(
            "Kernel LICENSE missing: {}",
            kernel_license.display()
        ));
    }
    if !kernel_notices.is_file() {
        return Err(format!(
            "Kernel THIRD-PARTY-NOTICES.txt missing: {}",
            kernel_notices.display()
        ));
    }
    fs::copy(&kernel_license, kernel_dir.join("LICENSE"))
        .map_err(|e| format!("copy kernel LICENSE failed: {e}"))?;
    fs::copy(&kernel_notices, kernel_dir.join("THIRD-PARTY-NOTICES.txt"))
        .map_err(|e| format!("copy kernel notices failed: {e}"))?;

    let top_license_src = if root_license.is_file() {
        &root_license
    } else {
        &kernel_license
    };
    fs::copy(top_license_src, stage_dir.join("LICENSE"))
        .map_err(|e| format!("copy top-level LICENSE failed: {e}"))?;
    let unified_notices = build_gpui_third_party_notices(repo_root, version)?;
    fs::write(stage_dir.join("THIRD-PARTY-NOTICES.txt"), unified_notices)
        .map_err(|e| format!("write top-level THIRD-PARTY-NOTICES.txt failed: {e}"))?;

    if is_win {
        generate_windows_install_manifest(stage_dir)?;
    }

    Ok((staged_bin, staged_kernel))
}

fn resolve_makensis_path() -> Option<PathBuf> {
    if let Ok(explicit) = env::var("MAKENSIS") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() && Path::new(trimmed).is_file() {
            return Some(PathBuf::from(trimmed));
        }
    }
    if has_command("makensis") {
        return Some(PathBuf::from("makensis"));
    }
    #[cfg(windows)]
    {
        let mut candidates = vec![
            PathBuf::from(r"C:\Program Files (x86)\NSIS\makensis.exe"),
            PathBuf::from(r"C:\Program Files\NSIS\makensis.exe"),
            PathBuf::from(r"C:\ProgramData\chocolatey\bin\makensis.exe"),
        ];
        if let Ok(pf86) = env::var("ProgramFiles(x86)") {
            candidates.insert(0, PathBuf::from(pf86).join("NSIS/makensis.exe"));
        }
        if let Ok(pf) = env::var("ProgramFiles") {
            candidates.insert(0, PathBuf::from(pf).join("NSIS/makensis.exe"));
        }
        for c in candidates {
            if c.is_file() {
                return Some(c);
            }
        }
    }
    None
}

fn run_optional_sign_hook(script: &str, label: &str, target: &Path) -> Result<(), String> {
    let output = Command::new(script)
        .arg(target)
        .output()
        .map_err(|e| format!("{label} failed to spawn ({script}): {e}"))?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        let fallback = String::from_utf8_lossy(&output.stdout);
        return Err(format!(
            "{label} failed: {}",
            if detail.trim().is_empty() {
                fallback.trim()
            } else {
                detail.trim()
            }
        ));
    }
    Ok(())
}

fn build_windows_nsis(
    repo_root: &Path,
    stage_dir: &Path,
    output_dir: &Path,
    version: &str,
    arch: &str,
    identity: &ProductIdentity,
) -> Result<Option<PathBuf>, String> {
    let nsi_path = repo_root.join("apps/nibi-desktop-gpui/packaging/windows/installer.nsi");
    let icon_path = resolve_gpui_icon_path(repo_root, "ico");
    let product_slug = identity.product_name.replace(' ', "-");
    let out_file = output_dir.join(format!(
        "{product_slug}-{version}-windows-{arch}{}-setup.exe",
        identity.artifact_env_suffix
    ));

    let sign_script = env::var("NIBI_WINDOWS_SIGN_SCRIPT")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty() && Path::new(s).is_file());
    let verify_script = env::var("NIBI_WINDOWS_SIGN_VERIFY_SCRIPT")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty() && Path::new(s).is_file());

    let sign_and_verify = |label: &str, target: &Path| -> Result<(), String> {
        if let Some(ref s) = sign_script {
            run_optional_sign_hook(s, &format!("{label} signing"), target)?;
        }
        if let Some(ref v) = verify_script {
            run_optional_sign_hook(v, &format!("{label} signature verification"), target)?;
        }
        Ok(())
    };

    sign_and_verify(
        "Windows app binary",
        &stage_dir.join("nibi-desktop-gpui.exe"),
    )?;
    sign_and_verify(
        "Windows kernel binary",
        &stage_dir.join("resources/rust-kernel/nibi-rs.exe"),
    )?;

    let Some(makensis) = resolve_makensis_path() else {
        println!("[nibi-xtask] NSIS skipped: makensis not installed (stage + manifest ready)");
        return Ok(None);
    };

    let format_nsis_path = |path: &Path| -> String {
        let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let raw = resolved.to_string_lossy();
        let stripped = raw
            .strip_prefix(r"\\?\")
            .or_else(|| raw.strip_prefix("//?/"))
            .unwrap_or(&raw);
        if cfg!(windows) {
            stripped.replace('/', "\\")
        } else {
            stripped.to_owned()
        }
    };

    let out_file_dir = fs::canonicalize(output_dir).unwrap_or_else(|_| output_dir.to_path_buf());
    let out_file_clean = out_file_dir.join(
        out_file
            .file_name()
            .unwrap_or_else(|| std::ffi::OsStr::new("setup.exe")),
    );

    let def = if cfg!(windows) { "/D" } else { "-D" };
    let mut cmd = Command::new(&makensis);
    cmd.arg(format!(
        "{def}NIBI_STAGE_DIR={}",
        format_nsis_path(stage_dir)
    ))
    .arg(format!(
        "{def}NIBI_OUT_FILE={}",
        format_nsis_path(&out_file_clean)
    ))
    .arg(format!("{def}NIBI_VERSION={version}"))
    .arg(format!("{def}NIBI_PRODUCT_NAME={}", identity.product_name))
    .arg(format!("{def}NIBI_AUMID={}", identity.aumid));
    if icon_path.is_file() {
        cmd.arg(format!(
            "{def}NIBI_ICON_PATH={}",
            format_nsis_path(&icon_path)
        ));
    }
    cmd.arg(format_nsis_path(&nsi_path));

    let output = cmd
        .output()
        .map_err(|e| format!("failed to run makensis: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "makensis failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ));
    }

    sign_and_verify("Windows installer", &out_file)?;
    println!("[nibi-xtask] NSIS built -> {}", out_file.display());
    Ok(Some(out_file))
}

fn build_linux_deb(
    repo_root: &Path,
    stage_dir: &Path,
    output_dir: &Path,
    version: &str,
    arch: &str,
    identity: &ProductIdentity,
) -> Result<Option<PathBuf>, String> {
    if !has_command("dpkg-deb") {
        println!("[nibi-xtask] deb skipped: dpkg-deb not installed");
        return Ok(None);
    }
    let deb_arch = if arch == "aarch64" || arch == "arm64" {
        "arm64"
    } else {
        "amd64"
    };
    let work_dir = output_dir.join(format!(".deb-work-{arch}"));
    let _ = fs::remove_dir_all(&work_dir);
    let debian_dir = work_dir.join("DEBIAN");
    let opt_dir = work_dir.join("opt").join(&identity.package_name);
    let bin_dir = work_dir.join("usr/bin");
    let apps_dir = work_dir.join("usr/share/applications");
    let icons_dir = work_dir.join("usr/share/icons/hicolor/512x512/apps");
    for d in [&debian_dir, &bin_dir, &apps_dir, &icons_dir] {
        fs::create_dir_all(d).map_err(|e| format!("mkdir {} failed: {e}", d.display()))?;
    }

    copy_dir_recursive(stage_dir, &opt_dir)?;
    fs::write(opt_dir.join("resources/package-type"), "deb\n")
        .map_err(|e| format!("write package-type failed: {e}"))?;
    create_unix_symlink(
        &format!("/opt/{}/nibi-desktop-gpui", identity.package_name),
        &bin_dir.join(&identity.package_name),
    )?;

    let templates_dir = repo_root.join("apps/nibi-desktop-gpui/packaging/linux");
    let control = render_template(
        &templates_dir.join("deb/control.in"),
        &[
            ("PACKAGE_NAME", &identity.package_name),
            ("VERSION", version),
            ("DEB_ARCH", deb_arch),
        ],
    )?;
    fs::write(debian_dir.join("control"), control)
        .map_err(|e| format!("write DEBIAN/control failed: {e}"))?;
    for script in ["postinst", "postrm"] {
        let dst = debian_dir.join(script);
        fs::copy(templates_dir.join("deb").join(script), &dst)
            .map_err(|e| format!("copy {script} failed: {e}"))?;
        set_unix_mode(&dst, 0o755)?;
    }

    let exec_path = format!("/usr/bin/{}", identity.package_name);
    let desktop = render_template(
        &templates_dir.join("nibi.desktop.in"),
        &[
            ("PRODUCT_NAME", &identity.product_name),
            ("EXEC_PATH", &exec_path),
            ("ICON_NAME", &identity.package_name),
        ],
    )?;
    fs::write(
        apps_dir.join(format!("{}.desktop", identity.package_name)),
        desktop,
    )
    .map_err(|e| format!("write desktop file failed: {e}"))?;

    let icon_src = resolve_gpui_icon_path(repo_root, "png");
    if icon_src.is_file() {
        fs::copy(
            &icon_src,
            icons_dir.join(format!("{}.png", identity.package_name)),
        )
        .map_err(|e| format!("copy icon.png failed: {e}"))?;
    }

    let product_slug = identity.product_name.replace(' ', "-");
    let out_file = output_dir.join(format!(
        "{product_slug}-{version}-linux-{arch}{}.deb",
        identity.artifact_env_suffix
    ));
    let output = Command::new("dpkg-deb")
        .args(["--root-owner-group", "--build"])
        .arg(&work_dir)
        .arg(&out_file)
        .output()
        .map_err(|e| format!("failed to run dpkg-deb: {e}"))?;
    let _ = fs::remove_dir_all(&work_dir);
    if !output.status.success() {
        return Err(format!(
            "dpkg-deb failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    println!("[nibi-xtask] deb built -> {}", out_file.display());
    Ok(Some(out_file))
}

fn build_linux_pacman(
    repo_root: &Path,
    stage_dir: &Path,
    output_dir: &Path,
    version: &str,
    arch: &str,
    identity: &ProductIdentity,
) -> Result<Option<PathBuf>, String> {
    let has_bsdtar = has_command("bsdtar");
    let has_zstd = has_command("zstd");
    if !has_bsdtar && !has_zstd {
        println!("[nibi-xtask] pacman skipped: neither bsdtar nor zstd installed");
        return Ok(None);
    }
    let pacman_arch = if arch == "aarch64" || arch == "arm64" {
        "aarch64"
    } else {
        "x86_64"
    };
    let work_dir = output_dir.join(format!(".pacman-work-{arch}"));
    let _ = fs::remove_dir_all(&work_dir);
    let opt_dir = work_dir.join("opt").join(&identity.package_name);
    let bin_dir = work_dir.join("usr/bin");
    let apps_dir = work_dir.join("usr/share/applications");
    let icons_dir = work_dir.join("usr/share/icons/hicolor/512x512/apps");
    for d in [&bin_dir, &apps_dir, &icons_dir] {
        fs::create_dir_all(d).map_err(|e| format!("mkdir {} failed: {e}", d.display()))?;
    }

    copy_dir_recursive(stage_dir, &opt_dir)?;
    fs::write(opt_dir.join("resources/package-type"), "pacman\n")
        .map_err(|e| format!("write package-type failed: {e}"))?;
    create_unix_symlink(
        &format!("/opt/{}/nibi-desktop-gpui", identity.package_name),
        &bin_dir.join(&identity.package_name),
    )?;

    let templates_dir = repo_root.join("apps/nibi-desktop-gpui/packaging/linux");
    let exec_path = format!("/usr/bin/{}", identity.package_name);
    let desktop = render_template(
        &templates_dir.join("nibi.desktop.in"),
        &[
            ("PRODUCT_NAME", &identity.product_name),
            ("EXEC_PATH", &exec_path),
            ("ICON_NAME", &identity.package_name),
        ],
    )?;
    fs::write(
        apps_dir.join(format!("{}.desktop", identity.package_name)),
        desktop,
    )
    .map_err(|e| format!("write desktop file failed: {e}"))?;

    let icon_src = resolve_gpui_icon_path(repo_root, "png");
    if icon_src.is_file() {
        fs::copy(
            &icon_src,
            icons_dir.join(format!("{}.png", identity.package_name)),
        )
        .map_err(|e| format!("copy icon.png failed: {e}"))?;
    }

    let installed_size = compute_dir_size_bytes(&work_dir)?.to_string();
    let pacman_version = version.replace('-', ".");
    let build_date = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
        .to_string();
    let pkginfo = render_template(
        &templates_dir.join("pacman/PKGINFO.in"),
        &[
            ("PACKAGE_NAME", &identity.package_name),
            ("PACMAN_VERSION", &pacman_version),
            ("BUILD_DATE", &build_date),
            ("INSTALLED_SIZE", &installed_size),
            ("PACMAN_ARCH", pacman_arch),
        ],
    )?;
    fs::write(work_dir.join(".PKGINFO"), pkginfo)
        .map_err(|e| format!("write .PKGINFO failed: {e}"))?;

    let mut members = vec![".PKGINFO"];
    let install_hook = templates_dir.join("pacman/INSTALL");
    if install_hook.is_file() {
        let dst = work_dir.join(".INSTALL");
        fs::copy(&install_hook, &dst).map_err(|e| format!("copy .INSTALL failed: {e}"))?;
        set_unix_mode(&dst, 0o644)?;
        members.push(".INSTALL");
    }
    members.push("opt");
    members.push("usr");

    let product_slug = identity.product_name.replace(' ', "-");
    let out_file = output_dir.join(format!(
        "{product_slug}-{version}-linux-{arch}{}.pkg.tar.zst",
        identity.artifact_env_suffix
    ));

    let output = if has_bsdtar {
        Command::new("bsdtar")
            .args([
                "--zstd", "--uid", "0", "--gid", "0", "--uname", "root", "--gname", "root", "-cf",
            ])
            .arg(&out_file)
            .arg("-C")
            .arg(&work_dir)
            .args(&members)
            .output()
            .map_err(|e| format!("failed to run bsdtar: {e}"))?
    } else {
        Command::new("tar")
            .args(["--zstd", "--owner=0", "--group=0", "-cf"])
            .arg(&out_file)
            .arg("-C")
            .arg(&work_dir)
            .args(&members)
            .output()
            .map_err(|e| format!("failed to run tar --zstd: {e}"))?
    };
    let _ = fs::remove_dir_all(&work_dir);
    if !output.status.success() {
        return Err(format!(
            "pacman packaging failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    println!("[nibi-xtask] pacman built -> {}", out_file.display());
    Ok(Some(out_file))
}

fn build_linux_rpm(
    repo_root: &Path,
    stage_dir: &Path,
    output_dir: &Path,
    version: &str,
    arch: &str,
    identity: &ProductIdentity,
) -> Result<Option<PathBuf>, String> {
    let templates_dir = repo_root.join("apps/nibi-desktop-gpui/packaging/linux");
    let rpm_root = output_dir.join(format!(".rpm-work-{arch}"));
    let _ = fs::remove_dir_all(&rpm_root);
    for sub in ["BUILD", "RPMS", "SOURCES", "SPECS", "SRPMS"] {
        fs::create_dir_all(rpm_root.join(sub))
            .map_err(|e| format!("mkdir rpm {sub} failed: {e}"))?;
    }

    let exec_path = format!("/usr/bin/{}", identity.package_name);
    let desktop_file = rpm_root
        .join("SOURCES")
        .join(format!("{}.desktop", identity.package_name));
    let desktop = render_template(
        &templates_dir.join("nibi.desktop.in"),
        &[
            ("PRODUCT_NAME", &identity.product_name),
            ("EXEC_PATH", &exec_path),
            ("ICON_NAME", &identity.package_name),
        ],
    )?;
    fs::write(&desktop_file, desktop).map_err(|e| format!("write rpm desktop failed: {e}"))?;

    let icon_src = resolve_gpui_icon_path(repo_root, "png");
    let icon_file = rpm_root
        .join("SOURCES")
        .join(format!("{}.png", identity.package_name));
    if icon_src.is_file() {
        fs::copy(&icon_src, &icon_file).map_err(|e| format!("copy rpm icon failed: {e}"))?;
    }

    let rpm_version = version.replace('-', "~");
    let rpm_root_abs = fs::canonicalize(&rpm_root).unwrap_or_else(|_| rpm_root.clone());
    let spec_file = rpm_root_abs
        .join("SPECS")
        .join(format!("{}.spec", identity.package_name));
    let stage_str = fs::canonicalize(stage_dir)
        .unwrap_or_else(|_| stage_dir.to_path_buf())
        .to_string_lossy()
        .into_owned();
    let desktop_str = fs::canonicalize(&desktop_file)
        .unwrap_or_else(|_| desktop_file.clone())
        .to_string_lossy()
        .into_owned();
    let icon_str = fs::canonicalize(&icon_file)
        .unwrap_or_else(|_| icon_file.clone())
        .to_string_lossy()
        .into_owned();
    let spec = render_template(
        &templates_dir.join("rpm/nibi-desktop-gpui.spec.in"),
        &[
            ("PACKAGE_NAME", &identity.package_name),
            ("RPM_VERSION", &rpm_version),
            ("STAGE_DIR", &stage_str),
            ("DESKTOP_FILE", &desktop_str),
            ("ICON_FILE", &icon_str),
        ],
    )?;
    fs::write(&spec_file, spec).map_err(|e| format!("write rpm spec failed: {e}"))?;

    if !has_command("rpmbuild") {
        println!("[nibi-xtask] rpm skipped: rpmbuild not installed (spec rendered)");
        return Ok(None);
    }

    let output = Command::new("rpmbuild")
        .args(["-bb", "--define"])
        .arg(format!("_topdir {}", rpm_root_abs.display()))
        .arg(&spec_file)
        .output()
        .map_err(|e| format!("failed to run rpmbuild: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "rpmbuild failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ));
    }

    let rpm_arch = if arch == "aarch64" || arch == "arm64" {
        "aarch64"
    } else {
        "x86_64"
    };
    let rpm_arch_dir = rpm_root.join("RPMS").join(rpm_arch);
    let built = fs::read_dir(&rpm_arch_dir)
        .ok()
        .and_then(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .find(|p| p.extension().and_then(|e| e.to_str()) == Some("rpm"))
        })
        .ok_or_else(|| {
            format!(
                "rpmbuild succeeded but no .rpm found under {}",
                rpm_arch_dir.display()
            )
        })?;

    let product_slug = identity.product_name.replace(' ', "-");
    let out_file = output_dir.join(format!(
        "{product_slug}-{version}-linux-{arch}{}.rpm",
        identity.artifact_env_suffix
    ));
    fs::copy(&built, &out_file).map_err(|e| format!("copy built rpm failed: {e}"))?;
    let _ = fs::remove_dir_all(&rpm_root);
    println!("[nibi-xtask] rpm built -> {}", out_file.display());
    Ok(Some(out_file))
}

/// Build a real, zero-FUSE pure-Rust self-extracting `.AppImage` from staged `AppDir`.
fn build_linux_appimage(
    repo_root: &Path,
    stage_dir: &Path,
    output_dir: &Path,
    version: &str,
    arch: &str,
    identity: &ProductIdentity,
) -> Result<Option<PathBuf>, String> {
    let product_slug = identity.product_name.replace(' ', "-");
    let app_dir = output_dir.join(format!("{product_slug}-{arch}.AppDir"));
    let _ = fs::remove_dir_all(&app_dir);
    let usr_bin = app_dir.join("usr/bin");
    copy_dir_recursive(stage_dir, &usr_bin)?;
    fs::write(usr_bin.join("resources/package-type"), "appimage\n")
        .map_err(|e| format!("write appimage package-type failed: {e}"))?;

    let templates_dir = repo_root.join("apps/nibi-desktop-gpui/packaging/linux");
    let apprun_dst = app_dir.join("AppRun");
    fs::copy(templates_dir.join("AppImage/AppRun"), &apprun_dst)
        .map_err(|e| format!("copy AppRun failed: {e}"))?;
    set_unix_mode(&apprun_dst, 0o755)?;

    let desktop = render_template(
        &templates_dir.join("nibi.desktop.in"),
        &[
            ("PRODUCT_NAME", &identity.product_name),
            ("EXEC_PATH", "nibi-desktop-gpui"),
            ("ICON_NAME", &identity.package_name),
        ],
    )?;
    fs::write(
        app_dir.join(format!("{}.desktop", identity.package_name)),
        desktop,
    )
    .map_err(|e| format!("write AppDir desktop failed: {e}"))?;

    let icon_src = resolve_gpui_icon_path(repo_root, "png");
    if icon_src.is_file() {
        fs::copy(
            &icon_src,
            app_dir.join(format!("{}.png", identity.package_name)),
        )
        .map_err(|e| format!("copy AppDir icon failed: {e}"))?;
    }

    if !cfg!(target_os = "linux") || !has_command("rustc") || !has_command("tar") {
        println!(
            "[nibi-xtask] appimage skipped: requires Linux host with rustc and tar (AppDir staged)"
        );
        return Ok(None);
    }

    let work_dir = output_dir.join(format!(".appimage-work-{arch}"));
    let _ = fs::remove_dir_all(&work_dir);
    fs::create_dir_all(&work_dir)
        .map_err(|e| format!("mkdir {} failed: {e}", work_dir.display()))?;

    let stub_src_path = work_dir.join("appimage_stub.rs");
    let stub_bin_path = work_dir.join("appimage_stub");
    let payload_path = work_dir.join("appdir.tar.gz");

    fs::write(&stub_src_path, render_appimage_stub_source(version))
        .map_err(|e| format!("write appimage_stub.rs failed: {e}"))?;

    let rustc_out = Command::new("rustc")
        .args(["--edition=2024", "-C", "opt-level=s", "-C", "strip=symbols"])
        .arg(&stub_src_path)
        .arg("-o")
        .arg(&stub_bin_path)
        .output()
        .map_err(|e| format!("failed to run rustc for AppImage stub: {e}"))?;
    if !rustc_out.status.success() {
        let _ = fs::remove_dir_all(&work_dir);
        return Err(format!(
            "rustc AppImage stub compilation failed:\n{}",
            String::from_utf8_lossy(&rustc_out.stderr)
        ));
    }

    let tar_out = Command::new("tar")
        .args(["--owner=0", "--group=0", "-czf"])
        .arg(&payload_path)
        .arg("-C")
        .arg(&app_dir)
        .arg(".")
        .output()
        .map_err(|e| format!("failed to run tar for AppImage payload: {e}"))?;
    if !tar_out.status.success() {
        let _ = fs::remove_dir_all(&work_dir);
        return Err(format!(
            "tar AppDir compression failed:\n{}",
            String::from_utf8_lossy(&tar_out.stderr)
        ));
    }

    let stub_bytes =
        fs::read(&stub_bin_path).map_err(|e| format!("read stub binary failed: {e}"))?;
    let payload_bytes =
        fs::read(&payload_path).map_err(|e| format!("read AppDir payload failed: {e}"))?;
    let digest = sha256(&payload_bytes);
    let footer = encode_footer(stub_bytes.len() as u64, payload_bytes.len() as u64, digest);

    let out_file = output_dir.join(format!(
        "{product_slug}-{version}-linux-{arch}{}.AppImage",
        identity.artifact_env_suffix
    ));
    let mut combined = Vec::with_capacity(stub_bytes.len() + payload_bytes.len() + footer.len());
    combined.extend_from_slice(&stub_bytes);
    combined.extend_from_slice(&payload_bytes);
    combined.extend_from_slice(&footer);

    // Verify our own footer before persisting.
    let decoded = decode_footer(&combined)?;
    if decoded.offset != stub_bytes.len() as u64
        || decoded.len != payload_bytes.len() as u64
        || decoded.sha256 != digest
    {
        return Err("AppImage footer verification mismatch".to_owned());
    }

    fs::write(&out_file, &combined)
        .map_err(|e| format!("write AppImage {} failed: {e}", out_file.display()))?;
    set_unix_mode(&out_file, 0o755)?;
    let _ = fs::remove_dir_all(&work_dir);

    println!(
        "[nibi-xtask] appimage built -> {} ({} bytes, zero-FUSE)",
        out_file.display(),
        combined.len()
    );
    Ok(Some(out_file))
}

#[derive(Debug, Clone)]
pub struct ManifestFileEntry {
    pub url: String,
    pub sha512: String,
    pub size: u64,
}

fn indent_yaml_block(text: &str, spaces: usize) -> String {
    let prefix = " ".repeat(spaces);
    text.replace("\r\n", "\n")
        .split('\n')
        .map(|line| {
            if line.is_empty() {
                String::new()
            } else {
                format!("{prefix}{line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn render_update_manifest_yaml(
    version: &str,
    files: &[ManifestFileEntry],
    release_date: &str,
    release_name: &str,
    release_notes_zh: Option<&str>,
    release_notes_en: Option<&str>,
) -> Result<String, String> {
    if files.is_empty() {
        return Err("render_update_manifest_yaml requires at least one file".to_owned());
    }
    let primary = &files[0];
    let mut out = String::new();
    let _ = writeln!(out, "version: {version}");
    let _ = writeln!(out, "files:");
    for f in files {
        let _ = writeln!(out, "  - url: {}", f.url);
        let _ = writeln!(out, "    sha512: {}", f.sha512);
        let _ = writeln!(out, "    size: {}", f.size);
    }
    let _ = writeln!(out, "path: {}", primary.url);
    let _ = writeln!(out, "sha512: {}", primary.sha512);
    let _ = writeln!(out, "releaseDate: {}", json_escape_string(release_date));
    let _ = writeln!(out, "releaseName: {}", json_escape_string(release_name));
    if let Some(default_notes) = release_notes_zh.or(release_notes_en) {
        let _ = writeln!(out, "releaseNotes: |-");
        let _ = writeln!(out, "{}", indent_yaml_block(default_notes, 2));
    }
    if release_notes_zh.is_some() || release_notes_en.is_some() {
        let _ = writeln!(out, "releaseNotesByLocale:");
        let title = json_escape_string(&format!("NIBI v{version}"));
        if let Some(zh) = release_notes_zh {
            let _ = writeln!(out, "  zh-CN:");
            let _ = writeln!(out, "    title: {title}");
            let _ = writeln!(out, "    markdown: |-");
            let _ = writeln!(out, "{}", indent_yaml_block(zh, 6));
        }
        if let Some(en) = release_notes_en {
            let _ = writeln!(out, "  en-US:");
            let _ = writeln!(out, "    title: {title}");
            let _ = writeln!(out, "    markdown: |-");
            let _ = writeln!(out, "{}", indent_yaml_block(en, 6));
        }
    }
    Ok(out)
}

pub fn write_release_manifests_and_checksums(
    repo_root: &Path,
    output_dir: &Path,
    version: &str,
    os: &str,
    artifact_paths: &[PathBuf],
    extra_checksum_paths: &[PathBuf],
    cdn_base_url: &str,
) -> Result<(PathBuf, Option<PathBuf>), String> {
    let mut checksum_lines = Vec::new();
    let mut seen = BTreeSet::new();
    let mut manifest_files = Vec::new();
    let base = cdn_base_url.trim_end_matches('/');

    for artifact in artifact_paths {
        let file_name = artifact
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| format!("invalid artifact path: {}", artifact.display()))?;
        let hashes = compute_file_hashes(artifact)?;
        if seen.insert(file_name.to_owned()) {
            checksum_lines.push(format!("{}  {file_name}", hashes.sha256_hex));
        }
        let url = if base.is_empty() {
            file_name.to_owned()
        } else {
            format!("{base}/{file_name}")
        };
        manifest_files.push(ManifestFileEntry {
            url,
            sha512: hashes.sha512_base64,
            size: hashes.size,
        });
    }

    for extra in extra_checksum_paths {
        let file_name = extra
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| format!("invalid checksum path: {}", extra.display()))?;
        let hashes = compute_file_hashes(extra)?;
        if seen.insert(file_name.to_owned()) {
            checksum_lines.push(format!("{}  {file_name}", hashes.sha256_hex));
        }
    }

    let sums_path = output_dir.join(SHA256SUMS_FILENAME);
    let sums_content = if checksum_lines.is_empty() {
        String::new()
    } else {
        format!("{}\n", checksum_lines.join("\n"))
    };
    fs::write(&sums_path, sums_content)
        .map_err(|e| format!("write {} failed: {e}", sums_path.display()))?;

    let mut manifest_path = None;
    if !manifest_files.is_empty() {
        let zh_notes = fs::read_to_string(repo_root.join("CHANGELOG.md"))
            .ok()
            .and_then(|t| extract_changelog_release_notes(&t, version));
        let en_notes = fs::read_to_string(repo_root.join("CHANGELOG.en.md"))
            .ok()
            .and_then(|t| extract_changelog_release_notes(&t, version));
        let release_date = zh_notes
            .as_ref()
            .map(|(d, _)| d.as_str())
            .or_else(|| en_notes.as_ref().map(|(d, _)| d.as_str()))
            .unwrap_or("2026-12-30T00:00:00.000Z");
        let yaml = render_update_manifest_yaml(
            version,
            &manifest_files,
            release_date,
            &format!("NIBI v{version}"),
            zh_notes.as_ref().map(|(_, md)| md.as_str()),
            en_notes.as_ref().map(|(_, md)| md.as_str()),
        )?;
        let latest = output_dir.join("latest.yml");
        fs::write(&latest, &yaml).map_err(|e| format!("write latest.yml failed: {e}"))?;
        if os == "linux" {
            fs::write(output_dir.join("latest-linux.yml"), &yaml)
                .map_err(|e| format!("write latest-linux.yml failed: {e}"))?;
        }
        manifest_path = Some(latest);
    }

    Ok((sums_path, manifest_path))
}

// ── Compliance verification + kernel storage handshake smoke ────────────────

#[derive(Debug, Clone)]
pub struct ParsedManifestFile {
    pub url: String,
    pub sha512: Option<String>,
    pub size: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct ParsedUpdateManifest {
    pub version: Option<String>,
    pub files: Vec<ParsedManifestFile>,
    pub release_notes: Option<String>,
}

pub fn parse_update_manifest_yaml(yaml_text: &str) -> ParsedUpdateManifest {
    let normalized = yaml_text.replace("\r\n", "\n").replace('\r', "\n");
    let mut version = None;
    let mut files = Vec::new();
    let mut current: Option<ParsedManifestFile> = None;
    let mut in_files = false;
    let mut in_notes = false;
    let mut note_lines = Vec::new();

    for line in normalized.split('\n') {
        if in_notes {
            if !line.is_empty() && !line.starts_with(' ') {
                in_notes = false;
            } else {
                note_lines.push(line.strip_prefix("  ").unwrap_or(line).to_owned());
                continue;
            }
        }
        if in_files {
            if !line.is_empty() && !line.starts_with(' ') {
                if let Some(f) = current.take() {
                    files.push(f);
                }
                in_files = false;
            } else {
                if let Some(rest) = line.strip_prefix("  - url:") {
                    if let Some(f) = current.take() {
                        files.push(f);
                    }
                    current = Some(ParsedManifestFile {
                        url: rest.trim().to_owned(),
                        sha512: None,
                        size: None,
                    });
                } else if let Some(cur) = current.as_mut() {
                    if let Some(rest) = line.strip_prefix("    sha512:") {
                        cur.sha512 = Some(rest.trim().to_owned());
                    } else if let Some(rest) = line.strip_prefix("    size:") {
                        cur.size = rest.trim().parse::<u64>().ok();
                    }
                }
                continue;
            }
        }
        if let Some(rest) = line.strip_prefix("version:") {
            version = Some(rest.trim().trim_matches(['"', '\'']).to_owned());
        } else if line.trim() == "files:" {
            in_files = true;
        } else if let Some(rest) = line.strip_prefix("releaseNotes:")
            && matches!(rest.trim(), "|" | "|-")
        {
            in_notes = true;
        }
    }
    if let Some(f) = current.take() {
        files.push(f);
    }
    let release_notes = if note_lines.is_empty() {
        None
    } else {
        Some(note_lines.join("\n"))
    };
    ParsedUpdateManifest {
        version,
        files,
        release_notes,
    }
}

fn is_safe_flat_filename(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains('/') && !name.contains('\\')
}

fn resolve_manifest_filename(raw_url: &str) -> Result<String, String> {
    if raw_url.starts_with("http://") || raw_url.starts_with("https://") {
        let without_scheme = raw_url.split_once("://").map(|(_, r)| r).unwrap_or(raw_url);
        let path_part = without_scheme.split_once('/').map(|(_, p)| p).unwrap_or("");
        let clean = path_part.split(['?', '#']).next().unwrap_or(path_part);
        let name = clean.rsplit('/').next().unwrap_or("");
        return Ok(name.to_owned());
    }
    if raw_url.contains("..")
        || raw_url.starts_with('/')
        || raw_url.starts_with('\\')
        || (raw_url.len() >= 2 && raw_url.as_bytes()[1] == b':')
    {
        return Err(format!("unsafe manifest artifact URL: {raw_url}"));
    }
    Ok(raw_url.rsplit(['/', '\\']).next().unwrap_or("").to_owned())
}

pub struct ComplianceOpts {
    pub repo_root: PathBuf,
    pub stage_dir: Option<PathBuf>,
    pub dist_dir: Option<PathBuf>,
    pub os: String,
    pub version: Option<String>,
    pub require_artifacts: bool,
    pub allow_legacy_node_bundle: bool,
    pub smoke_kernel: bool,
}

pub fn verify_gpui_release_compliance(opts: &ComplianceOpts) -> Result<String, Vec<String>> {
    let is_win = opts.os == "windows" || opts.os == "win32";
    let mut violations = Vec::new();

    let pkg_version = match resolve_product_version(&opts.repo_root) {
        Ok(v) => v,
        Err(e) => {
            violations.push(format!("VERSION: {e}"));
            return Err(violations);
        }
    };
    let target_version = opts.version.clone().unwrap_or_else(|| pkg_version.clone());
    if target_version != pkg_version {
        violations.push(format!(
            "Version mismatch: requested {target_version}, VERSION is {pkg_version}"
        ));
    }

    let mut expected_notes = None;
    let changelog_path = opts.repo_root.join("CHANGELOG.md");
    match fs::read_to_string(&changelog_path) {
        Err(_) => violations.push(format!(
            "Missing CHANGELOG.md: {}",
            changelog_path.display()
        )),
        Ok(text) => {
            for v in validate_changelog(&text, Some(&target_version)) {
                violations.push(format!("CHANGELOG.md: {v}"));
            }
            match extract_changelog_release_notes(&text, &target_version) {
                None => violations.push(format!(
                    "CHANGELOG.md missing release notes section for {target_version}"
                )),
                Some((_, md)) => expected_notes = Some(md),
            }
        }
    }

    if let Some(ref stage_dir) = opts.stage_dir {
        let required = [
            "LICENSE",
            "THIRD-PARTY-NOTICES.txt",
            "resources/rust-kernel/LICENSE",
            "resources/rust-kernel/THIRD-PARTY-NOTICES.txt",
        ];
        for rel in required {
            let full = stage_dir.join(rel);
            let ok = fs::metadata(&full).is_ok_and(|m| m.len() > 0);
            if !ok {
                violations.push(format!("Missing or empty staged notice file: {rel}"));
            }
        }
        if is_win {
            let mpath = stage_dir.join(WINDOWS_INSTALL_MANIFEST_NAME);
            match fs::read_to_string(&mpath) {
                Err(_) => violations.push(format!(
                    "Missing Windows ownership manifest: {WINDOWS_INSTALL_MANIFEST_NAME}"
                )),
                Ok(text) => {
                    let lines: Vec<&str> =
                        text.split(['\r', '\n']).filter(|l| !l.is_empty()).collect();
                    for req in ["LICENSE", "THIRD-PARTY-NOTICES.txt"] {
                        if !lines.contains(&req) {
                            violations
                                .push(format!("{WINDOWS_INSTALL_MANIFEST_NAME} missing {req}"));
                        }
                    }
                    if lines.contains(&WINDOWS_INSTALL_MANIFEST_NAME) {
                        violations.push(format!(
                            "{WINDOWS_INSTALL_MANIFEST_NAME} must not list itself"
                        ));
                    }
                }
            }
        }
        if !opts.allow_legacy_node_bundle {
            for bad in find_forbidden_node_artifacts(stage_dir) {
                violations.push(format!(
                    "Stage directory contains forbidden Node/Electron/CJS/ASAR artifact (zero-Node/Electron gate): {bad}"
                ));
            }
        }
    }

    if let Some(ref dist_dir) = opts.dist_dir {
        // SBOM verification
        let sbom_path = dist_dir.join(SBOM_FILENAME);
        match fs::read_to_string(&sbom_path) {
            Err(_) => violations.push(format!("Missing SBOM: {SBOM_FILENAME}")),
            Ok(raw) => match parse_json(&raw) {
                Err(e) => violations.push(format!("Invalid SBOM JSON: {e}")),
                Ok(sbom) => {
                    if sbom.get("bomFormat").and_then(JsonValue::as_str) != Some("CycloneDX") {
                        violations.push("SBOM bomFormat must be CycloneDX".to_owned());
                    }
                    if sbom.get("specVersion").and_then(JsonValue::as_str) != Some("1.5") {
                        violations.push("SBOM specVersion must be 1.5".to_owned());
                    }
                    let sbom_ver = sbom
                        .get("metadata")
                        .and_then(|m| m.get("component"))
                        .and_then(|c| c.get("version"))
                        .and_then(JsonValue::as_str);
                    if sbom_ver != Some(target_version.as_str()) {
                        violations.push(format!(
                            "SBOM version mismatch: expected {target_version}, got {sbom_ver:?}"
                        ));
                    }
                    let count = sbom
                        .get("components")
                        .and_then(JsonValue::as_array)
                        .map(|a| a.len())
                        .unwrap_or(0);
                    if count < MIN_SBOM_COMPONENTS {
                        violations.push(format!(
                            "SBOM components below minimum {MIN_SBOM_COMPONENTS}: {count}"
                        ));
                    }
                }
            },
        }

        // SHA256SUMS.txt verification
        let sums_path = dist_dir.join(SHA256SUMS_FILENAME);
        match fs::read_to_string(&sums_path) {
            Err(_) => violations.push(format!("Missing checksums file: {SHA256SUMS_FILENAME}")),
            Ok(raw) => {
                let mut seen = BTreeSet::new();
                for line in raw.lines() {
                    if line.trim().is_empty() {
                        continue;
                    }
                    let Some((sha, name)) = line.split_once("  ") else {
                        violations.push(format!("Malformed {SHA256SUMS_FILENAME} line: {line}"));
                        continue;
                    };
                    if sha.len() != 64
                        || !sha
                            .bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                    {
                        violations.push(format!(
                            "Malformed SHA-256 in {SHA256SUMS_FILENAME}: {line}"
                        ));
                        continue;
                    }
                    if !is_safe_flat_filename(name) {
                        violations
                            .push(format!("Unsafe filename in {SHA256SUMS_FILENAME}: {name}"));
                        continue;
                    }
                    seen.insert(name.to_owned());
                    let target = dist_dir.join(name);
                    if !target.is_file() {
                        violations.push(format!("Checksum target missing in distDir: {name}"));
                        continue;
                    }
                    match compute_file_hashes(&target) {
                        Err(e) => violations.push(e),
                        Ok(h) if h.sha256_hex != sha => {
                            violations.push(format!(
                                "SHA-256 mismatch for {name}: expected {sha}, got {}",
                                h.sha256_hex
                            ));
                        }
                        Ok(_) => {}
                    }
                }
                if !seen.contains(SBOM_FILENAME) {
                    violations.push(format!(
                        "{SHA256SUMS_FILENAME} must include {SBOM_FILENAME}"
                    ));
                }
                if opts.require_artifacts && seen.len() < 2 {
                    violations.push(format!(
                        "{SHA256SUMS_FILENAME} has no installer artifact entries"
                    ));
                }
            }
        }

        // latest.yml / latest-linux.yml verification
        let manifest_names: &[&str] = if opts.os == "linux" {
            &["latest.yml", "latest-linux.yml"]
        } else {
            &["latest.yml"]
        };
        for name in manifest_names {
            let mpath = dist_dir.join(name);
            let Ok(raw) = fs::read_to_string(&mpath) else {
                if opts.require_artifacts {
                    violations.push(format!("Missing update manifest: {name}"));
                }
                continue;
            };
            let parsed = parse_update_manifest_yaml(&raw);
            if parsed.version.as_deref() != Some(target_version.as_str()) {
                violations.push(format!(
                    "{name} version mismatch: expected {target_version}, got {:?}",
                    parsed.version
                ));
            }
            if let Some(ref exp_notes) = expected_notes
                && normalize_release_body(parsed.release_notes.as_deref().unwrap_or(""))
                    != normalize_release_body(exp_notes)
            {
                violations.push(format!(
                    "{name} releaseNotes does not match CHANGELOG.md for v{target_version}"
                ));
            }
            if opts.require_artifacts && parsed.files.is_empty() {
                violations.push(format!("{name} files[] must not be empty"));
            }
            for entry in &parsed.files {
                let fname = match resolve_manifest_filename(&entry.url) {
                    Ok(f) => f,
                    Err(e) => {
                        violations.push(format!("{name}: {e}"));
                        continue;
                    }
                };
                if !is_safe_flat_filename(&fname) {
                    violations.push(format!("{name} contains unsafe artifact name: {fname}"));
                    continue;
                }
                if fname == SBOM_FILENAME {
                    violations.push(format!("{name} must not list {SBOM_FILENAME} in files[]"));
                    continue;
                }
                let target = dist_dir.join(&fname);
                if !target.is_file() {
                    if opts.require_artifacts {
                        violations.push(format!("{name} artifact missing on disk: {fname}"));
                    }
                    continue;
                }
                match compute_file_hashes(&target) {
                    Err(e) => violations.push(e),
                    Ok(h) => {
                        if entry.size != Some(h.size) {
                            violations.push(format!(
                                "{name} size mismatch for {fname}: expected {:?}, got {}",
                                entry.size, h.size
                            ));
                        }
                        if entry.sha512.as_deref() != Some(h.sha512_base64.as_str()) {
                            violations.push(format!("{name} sha512 mismatch for {fname}"));
                        }
                    }
                }
            }
        }
    }

    if opts.smoke_kernel {
        let exe_ext = if is_win { ".exe" } else { "" };
        match &opts.stage_dir {
            None => violations.push("--smoke-kernel requires --stage <stageDir>".to_owned()),
            Some(stage) => {
                let kernel_bin = stage.join(format!("resources/rust-kernel/nibi-rs{exe_ext}"));
                if let Err(err) = smoke_kernel_prepare_storage(&kernel_bin) {
                    violations.push(format!("kernel storage smoke failed: {err}"));
                }
            }
        }
    }

    if violations.is_empty() {
        Ok(target_version)
    } else {
        Err(violations)
    }
}

pub fn resolve_abs_executable(path: &Path) -> PathBuf {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| {
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            env::current_dir()
                .map(|cwd| cwd.join(path))
                .unwrap_or_else(|_| path.to_path_buf())
        }
    });
    if cfg!(windows) {
        let raw = resolved.to_string_lossy();
        if let Some(stripped) = raw
            .strip_prefix(r"\\?\")
            .or_else(|| raw.strip_prefix("//?/"))
        {
            return PathBuf::from(stripped);
        }
    }
    resolved
}

/// Spawn `<nibi-rs> app-server --stdio --prepare-storage` in an isolated temp home
/// and complete the storage preparation NDJSON handshake within 30s.
pub fn smoke_kernel_prepare_storage(kernel_bin: &Path) -> Result<(), String> {
    if !kernel_bin.is_file() {
        return Err(format!("kernel binary not found: {}", kernel_bin.display()));
    }
    let abs_kernel = resolve_abs_executable(kernel_bin);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let home = env::temp_dir().join(format!("nibi-kernel-smoke-{}-{nanos}", std::process::id()));
    let storage_dir = home.join(".nibi");
    let data_v2 = storage_dir.join("v2");
    let workspace = home.join("workspace");
    fs::create_dir_all(&workspace).map_err(|e| format!("failed to create smoke workspace: {e}"))?;

    let mut child = Command::new(&abs_kernel)
        .args(["app-server", "--stdio", "--prepare-storage"])
        .current_dir(&workspace)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("NIBI_DATA_BASE_DIR", &home)
        .env("NIBI_STORAGE_DIR", &storage_dir)
        .env("NIBI_SETTINGS_DIR", &data_v2)
        .env(
            "NIBI_CREDENTIAL_SECRET",
            "kernel-package-smoke-fixture-only",
        )
        .spawn()
        .map_err(|e| {
            let _ = fs::remove_dir_all(&home);
            format!("failed to spawn {}: {e}", abs_kernel.display())
        })?;

    let mut stdin = child.stdin.take();
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "missing kernel stdout".to_owned())?;
    let stderr = child.stderr.take();

    let stderr_handle = thread::spawn(move || {
        let mut buf = String::new();
        if let Some(s) = stderr {
            let mut reader = BufReader::new(s);
            let _ = std::io::Read::read_to_string(&mut reader, &mut buf);
        }
        buf
    });

    let (tx, rx) = mpsc::channel::<Result<String, String>>();
    let _stdout_handle = thread::spawn(move || {
        let reader = BufReader::new(stdout);
        for line_res in reader.lines() {
            match line_res {
                Ok(line) => {
                    if tx.send(Ok(line)).is_err() {
                        break;
                    }
                }
                Err(e) => {
                    let _ = tx.send(Err(e.to_string()));
                    break;
                }
            }
        }
    });

    let deadline = Instant::now() + Duration::from_secs(30);
    let mut path_received = false;
    let outcome: Result<(), String> = loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break Err("storage handshake timed out after 30s".to_owned());
        }
        match rx.recv_timeout(remaining) {
            Err(mpsc::RecvTimeoutError::Timeout) => {
                break Err("storage handshake timed out after 30s".to_owned());
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                break Err("kernel closed stdout before startup/storagePrepared".to_owned());
            }
            Ok(Err(e)) => break Err(format!("stdout read error: {e}")),
            Ok(Ok(line)) => {
                if line.len() > 65_536 {
                    break Err("oversized control frame (>64 KiB)".to_owned());
                }
                let Ok(frame) = parse_json(&line) else {
                    continue; // Ignore non-JSON log lines.
                };
                let method = frame.get("method").and_then(JsonValue::as_str);
                if method == Some("startup/storagePath") {
                    if path_received {
                        break Err("duplicate startup/storagePath frame".to_owned());
                    }
                    path_received = true;
                    if let Some(ref mut writer) = stdin {
                        let reply = "{\"method\":\"startup/storagePathReady\",\"reuse\":false}\n";
                        if let Err(e) = writer
                            .write_all(reply.as_bytes())
                            .and_then(|()| writer.flush())
                        {
                            break Err(format!("failed to write storagePathReady: {e}"));
                        }
                    } else {
                        break Err("kernel stdin unavailable".to_owned());
                    }
                    continue;
                }
                if method == Some("startup/storagePrepared") {
                    if !path_received {
                        break Err(
                            "startup/storagePrepared received before startup/storagePath"
                                .to_owned(),
                        );
                    }
                    println!("[nibi-xtask] kernel storage handshake OK");
                    break Ok(());
                }
                if let Some(params) = frame.get("params")
                    && let Some(phase) = params.get("phase").and_then(JsonValue::as_str)
                {
                    if phase == "failed" {
                        let code = params
                            .get("errorCode")
                            .and_then(JsonValue::as_str)
                            .unwrap_or("sql_failed");
                        break Err(format!("kernel reported phase=failed ({code})"));
                    }
                    let db = params
                        .get("databaseId")
                        .and_then(JsonValue::as_str)
                        .unwrap_or("?");
                    println!("[nibi-xtask] kernel storage smoke phase={phase} db={db}");
                }
            }
        }
    };

    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
    let stderr_text = stderr_handle.join().unwrap_or_default();
    let _ = fs::remove_dir_all(&home);

    outcome.map_err(|err| {
        if stderr_text.trim().is_empty() {
            err
        } else {
            format!("{err}\nkernel stderr:\n{}", stderr_text.trim())
        }
    })
}

pub fn cmd_package_desktop(opts: PackageDesktopOpts) -> Result<(), String> {
    let version = resolve_product_version(&opts.repo_root)?;
    let identity = resolve_product_identity();
    let is_win = opts.os == "windows" || opts.os == "win32";
    let exe_ext = if is_win { ".exe" } else { "" };

    let binary_path = opts.binary_path.unwrap_or_else(|| {
        opts.repo_root.join(format!(
            "apps/nibi-desktop-gpui/target/release/nibi-desktop-gpui{exe_ext}"
        ))
    });
    let kernel_path = opts.kernel_path.unwrap_or_else(|| {
        opts.repo_root
            .join(format!("kernel/target/release/nibi-rs{exe_ext}"))
    });

    fs::create_dir_all(&opts.output_dir)
        .map_err(|e| format!("failed to create {}: {e}", opts.output_dir.display()))?;
    let stage_dir = opts
        .output_dir
        .join(format!("stage-{}-{}", opts.os, opts.arch));

    stage_gpui_bundle(
        &opts.repo_root,
        &opts.os,
        &version,
        &binary_path,
        &kernel_path,
        &stage_dir,
    )?;
    println!(
        "[nibi-xtask] staged v{version} ({}) -> {}",
        identity.flavor,
        stage_dir.display()
    );

    if opts.stage_only {
        return Ok(());
    }

    let mut artifacts = Vec::new();
    if is_win {
        if let Some(path) = build_windows_nsis(
            &opts.repo_root,
            &stage_dir,
            &opts.output_dir,
            &version,
            &opts.arch,
            &identity,
        )? {
            artifacts.push(path);
        }
    } else if opts.os == "linux" {
        let formats = opts.formats.unwrap_or_else(|| {
            vec![
                "appimage".to_owned(),
                "deb".to_owned(),
                "rpm".to_owned(),
                "pacman".to_owned(),
            ]
        });
        for fmt in formats {
            let built = match fmt.as_str() {
                "appimage" => build_linux_appimage(
                    &opts.repo_root,
                    &stage_dir,
                    &opts.output_dir,
                    &version,
                    &opts.arch,
                    &identity,
                )?,
                "deb" => build_linux_deb(
                    &opts.repo_root,
                    &stage_dir,
                    &opts.output_dir,
                    &version,
                    &opts.arch,
                    &identity,
                )?,
                "rpm" => build_linux_rpm(
                    &opts.repo_root,
                    &stage_dir,
                    &opts.output_dir,
                    &version,
                    &opts.arch,
                    &identity,
                )?,
                "pacman" => build_linux_pacman(
                    &opts.repo_root,
                    &stage_dir,
                    &opts.output_dir,
                    &version,
                    &opts.arch,
                    &identity,
                )?,
                other => return Err(format!("Unknown Linux package format: {other}")),
            };
            if let Some(p) = built {
                artifacts.push(p);
            }
        }
    }

    let sbom_path = opts.output_dir.join(SBOM_FILENAME);
    let sbom = generate_gpui_cyclonedx_sbom(&opts.repo_root, &version)?;
    fs::write(&sbom_path, format!("{}\n", sbom.to_pretty_string()))
        .map_err(|e| format!("write SBOM failed: {e}"))?;
    println!("[nibi-xtask] sbom -> {}", sbom_path.display());

    let (sums_path, manifest_path) = write_release_manifests_and_checksums(
        &opts.repo_root,
        &opts.output_dir,
        &version,
        &opts.os,
        &artifacts,
        &[sbom_path],
        &opts.cdn_base_url,
    )?;
    println!("[nibi-xtask] checksums -> {}", sums_path.display());
    if let Some(ref mp) = manifest_path {
        println!("[nibi-xtask] manifest -> {}", mp.display());
    }

    let compliance = verify_gpui_release_compliance(&ComplianceOpts {
        repo_root: opts.repo_root,
        stage_dir: Some(stage_dir),
        dist_dir: Some(opts.output_dir),
        os: opts.os,
        version: Some(version),
        require_artifacts: !artifacts.is_empty(),
        allow_legacy_node_bundle: false,
        smoke_kernel: false,
    });
    match compliance {
        Ok(ver) => {
            println!("[nibi-xtask] compliance verified (v{ver})");
            Ok(())
        }
        Err(violations) => Err(format!(
            "Compliance gate failed:\n- {}",
            violations.join("\n- ")
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_manifest_and_zero_node_detection() {
        let tmp = env::temp_dir().join(format!("nibi-xtask-stage-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("resources/rust-kernel")).expect("mkdir");
        fs::write(tmp.join("nibi-desktop-gpui.exe"), "exe").expect("write");
        fs::write(tmp.join("LICENSE"), "Apache-2.0\n").expect("write");
        fs::write(tmp.join("THIRD-PARTY-NOTICES.txt"), "notices\n").expect("write");
        fs::write(tmp.join("resources/rust-kernel/nibi-rs.exe"), "rs").expect("write");

        let lines = generate_windows_install_manifest(&tmp).expect("manifest");
        assert!(lines.contains(&"nibi-desktop-gpui.exe".to_owned()));
        assert!(lines.contains(&"resources\\rust-kernel\\nibi-rs.exe".to_owned()));
        assert!(!lines.contains(&WINDOWS_INSTALL_MANIFEST_NAME.to_owned()));
        assert!(find_forbidden_node_artifacts(&tmp).is_empty());

        fs::write(tmp.join("resources/legacy.cjs"), "module.exports = {};").expect("write cjs");
        fs::write(tmp.join("resources/app.asar"), "asar").expect("write asar");
        fs::write(tmp.join("node.exe"), "node").expect("write node");
        fs::write(tmp.join("electron.exe"), "electron").expect("write electron");
        assert_eq!(
            find_forbidden_node_artifacts(&tmp),
            vec![
                "electron.exe".to_owned(),
                "node.exe".to_owned(),
                "resources/app.asar".to_owned(),
                "resources/legacy.cjs".to_owned(),
            ]
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn update_manifest_yaml_roundtrip() {
        let yaml = render_update_manifest_yaml(
            "4.3.0",
            &[ManifestFileEntry {
                url: "NIBI-4.3.0-linux-x64.AppImage".to_owned(),
                sha512: "abc123==".to_owned(),
                size: 4096,
            }],
            "2026-12-19T00:00:00.000Z",
            "NIBI v4.3.0",
            Some("一句话概述。\n\n### 新功能\n\n- 条目一。"),
            None,
        )
        .expect("render yaml");
        let parsed = parse_update_manifest_yaml(&yaml);
        assert_eq!(parsed.version.as_deref(), Some("4.3.0"));
        assert_eq!(parsed.files.len(), 1);
        assert_eq!(parsed.files[0].size, Some(4096));
        assert_eq!(parsed.files[0].sha512.as_deref(), Some("abc123=="));
        assert_eq!(
            normalize_release_body(parsed.release_notes.as_deref().unwrap_or("")),
            "一句话概述。\n\n### 新功能\n\n- 条目一。"
        );
    }

    #[test]
    fn product_identity_production_vs_preview() {
        let prod = resolve_product_identity_from_vars(Some("production"), Some("0"));
        assert_eq!(prod.package_name, "nibi");
        assert_eq!(prod.aumid, "dev.nibi.app.gpui");
        let test_env = resolve_product_identity_from_vars(Some("test"), Some("0"));
        assert_eq!(test_env.package_name, "nibi-preview");
        assert_eq!(test_env.artifact_env_suffix, "_TEST");
    }
}
