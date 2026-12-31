//! W4-03 automated installer end-to-end verification (Windows NSIS + Linux deb/rpm/pacman/AppImage/dpkg).

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::package_desktop::{WINDOWS_INSTALL_MANIFEST_NAME, resolve_product_identity};

pub fn normalize_windows_nsis_dir(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("NSIS directory path must not be empty".to_owned());
    }
    if trimmed.contains('"') {
        return Err(format!(
            "NSIS directory path must not contain double quotes: {trimmed}"
        ));
    }
    let stripped = trimmed
        .strip_prefix(r"\\?\")
        .or_else(|| trimmed.strip_prefix("//?/"))
        .unwrap_or(trimmed);
    let normalized = stripped.replace('/', "\\");
    let bytes = normalized.as_bytes();
    if bytes.len() < 3 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' || bytes[2] != b'\\' {
        return Err(format!(
            "NSIS directory path must be an absolute Windows drive path: {trimmed}"
        ));
    }
    if normalized.len() > 3 {
        Ok(normalized.trim_end_matches('\\').to_owned())
    } else {
        Ok(normalized)
    }
}

pub fn build_nsis_install_args(inst_dir: &str) -> Result<Vec<String>, String> {
    let clean = normalize_windows_nsis_dir(inst_dir)?;
    Ok(vec!["/S".to_owned(), format!("/D={clean}")])
}

pub fn build_nsis_uninstall_args(inst_dir: &str) -> Result<Vec<String>, String> {
    let clean = normalize_windows_nsis_dir(inst_dir)?;
    Ok(vec!["/S".to_owned(), format!("_?={clean}")])
}

pub fn assert_no_curl_in_deb_depends(depends: &str) -> Result<(), String> {
    for token in depends.split([',', ' ', '\t', '\r', '\n']) {
        let base = token.split('(').next().unwrap_or("").trim();
        if base.eq_ignore_ascii_case("curl") {
            return Err(format!(
                ".deb Depends must not include curl: {}",
                depends.trim()
            ));
        }
    }
    Ok(())
}

pub fn assert_no_curl_in_rpm_requires(requires: &str) -> Result<(), String> {
    for line in requires.lines() {
        let first = line.split_whitespace().next().unwrap_or("");
        let name = first.split(['<', '>', '=']).next().unwrap_or("");
        if name.eq_ignore_ascii_case("curl") {
            return Err(format!(
                ".rpm Requires must not include curl:\n{}",
                requires.trim()
            ));
        }
    }
    Ok(())
}

pub fn assert_no_curl_in_pacman_pkginfo(pkginfo: &str) -> Result<(), String> {
    for line in pkginfo.lines() {
        if let Some((k, v)) = line.split_once('=')
            && k.trim().eq_ignore_ascii_case("depend")
        {
            let dep_name = v
                .trim()
                .split(['<', '>', '=', ' ', '\t'])
                .next()
                .unwrap_or("");
            if dep_name.eq_ignore_ascii_case("curl") {
                return Err(".PKGINFO must not include depend = curl".to_owned());
            }
        }
    }
    Ok(())
}

pub fn assert_no_forbidden_node_in_listing(listing: &str, label: &str) -> Result<(), String> {
    for line in listing.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let before_arrow = trimmed.split(" -> ").next().unwrap_or(trimmed);
        let path_part = before_arrow.split_whitespace().last().unwrap_or("");
        let leaf = path_part
            .trim_end_matches('/')
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if leaf == "node"
            || leaf == "node.exe"
            || leaf == "electron"
            || leaf == "electron.exe"
            || leaf.ends_with(".cjs")
            || leaf.ends_with(".asar")
            || leaf.ends_with(".asar.unpacked")
        {
            return Err(format!(
                "{label} listing contains forbidden Node/Electron/CJS/ASAR file: {path_part}"
            ));
        }
    }
    Ok(())
}

pub fn assert_linux_package_listing(
    listing: &str,
    package_name: &str,
    format_label: &str,
) -> Result<(), String> {
    let required = [
        format!("opt/{package_name}/nibi-desktop-gpui"),
        format!("opt/{package_name}/resources/rust-kernel/nibi-rs"),
        format!("opt/{package_name}/LICENSE"),
        format!("opt/{package_name}/THIRD-PARTY-NOTICES.txt"),
        format!("usr/bin/{package_name}"),
        format!("usr/share/applications/{package_name}.desktop"),
        format!("usr/share/icons/hicolor/512x512/apps/{package_name}.png"),
    ];
    for req in &required {
        if !listing.contains(req.as_str()) {
            return Err(format!(
                "{format_label} package listing missing required path: {req}"
            ));
        }
    }
    assert_no_forbidden_node_in_listing(listing, format_label)
}

pub fn assert_windows_install_manifest(manifest_text: &str) -> Result<(), String> {
    let lines: Vec<&str> = manifest_text
        .split(['\r', '\n'])
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let required = [
        "nibi-desktop-gpui.exe",
        r"resources\rust-kernel\nibi-rs.exe",
        r"resources\rust-kernel\LICENSE",
        r"resources\rust-kernel\THIRD-PARTY-NOTICES.txt",
        "LICENSE",
        "THIRD-PARTY-NOTICES.txt",
    ];
    for req in required {
        if !lines.contains(&req) {
            return Err(format!(
                "{WINDOWS_INSTALL_MANIFEST_NAME} missing required entry: {req}"
            ));
        }
    }
    if lines.contains(&WINDOWS_INSTALL_MANIFEST_NAME) {
        return Err(format!(
            "{WINDOWS_INSTALL_MANIFEST_NAME} must not list itself"
        ));
    }
    for entry in &lines {
        if entry.contains('/') || entry.contains("..") || entry.contains(':') {
            return Err(format!(
                "{WINDOWS_INSTALL_MANIFEST_NAME} contains unsafe path: {entry}"
            ));
        }
        let leaf = entry.rsplit('\\').next().unwrap_or("").to_ascii_lowercase();
        if leaf == "node" || leaf == "node.exe" || leaf.ends_with(".cjs") {
            return Err(format!(
                "{WINDOWS_INSTALL_MANIFEST_NAME} contains forbidden Node/CJS entry: {entry}"
            ));
        }
    }
    Ok(())
}

fn find_single_by_suffix(dir: &Path, suffix: &str) -> Result<PathBuf, String> {
    if !dir.is_dir() {
        return Err(format!("dist directory not found: {}", dir.display()));
    }
    let mut matches: Vec<PathBuf> = fs::read_dir(dir)
        .map_err(|e| format!("failed to read {}: {e}", dir.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                    n.to_ascii_lowercase()
                        .ends_with(&suffix.to_ascii_lowercase())
                })
        })
        .collect();
    matches.sort();
    match matches.len() {
        0 => Err(format!(
            "missing required artifact (*{suffix}) in {}",
            dir.display()
        )),
        1 => Ok(matches.remove(0)),
        _ => Err(format!(
            "ambiguous artifacts (*{suffix}) in {}: {matches:?}",
            dir.display()
        )),
    }
}

fn run_capture(cmd: &str, args: &[&str]) -> Result<String, String> {
    let output = Command::new(cmd)
        .args(args)
        .output()
        .map_err(|e| format!("failed to spawn {cmd}: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "{cmd} {} failed (status {}):\n{}\n{}",
            args.join(" "),
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn assert_file_non_empty(path: &Path, label: &str) -> Result<(), String> {
    let meta =
        fs::metadata(path).map_err(|_| format!("expected {label} to exist: {}", path.display()))?;
    if meta.len() == 0 {
        return Err(format!(
            "expected {label} to be non-empty: {}",
            path.display()
        ));
    }
    Ok(())
}

fn path_exists_no_follow(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn run_nsis_command(exe: &Path, args: &[String]) -> Result<(), String> {
    let mut cmd = Command::new(exe);
    if let Some((last, head)) = args.split_last() {
        cmd.args(head);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.raw_arg(last);
        }
        #[cfg(not(windows))]
        {
            cmd.arg(last);
        }
    }
    let output = cmd
        .output()
        .map_err(|e| format!("failed to spawn {}: {e}", exe.display()))?;
    if !output.status.success() {
        return Err(format!(
            "{} {} failed with status {}: {}",
            exe.display(),
            args.join(" "),
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(())
}

fn resolve_windows_shell_folders() -> (PathBuf, PathBuf, PathBuf) {
    let user_home = env::var("USERPROFILE")
        .or_else(|_| env::var("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| env::temp_dir());
    let fallback_desktop = user_home.join("Desktop");
    let fallback_sm = env::var("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| user_home.join("AppData/Roaming"))
        .join("Microsoft/Windows/Start Menu/Programs");

    if let Ok(output) = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "[Console]::WriteLine([Environment]::GetFolderPath('DesktopDirectory')); [Console]::WriteLine([Environment]::GetFolderPath('Programs'))",
        ])
        .output()
        && output.status.success()
    {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let lines: Vec<&str> = stdout
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        if lines.len() >= 2 {
            return (
                PathBuf::from(lines[0]),
                PathBuf::from(lines[1]),
                user_home,
            );
        }
    }
    (fallback_desktop, fallback_sm, user_home)
}

fn reg_query(key: &str) -> Result<Option<String>, String> {
    let output = Command::new("reg.exe")
        .args(["query", key])
        .output()
        .map_err(|e| format!("failed to spawn reg.exe query {key}: {e}"))?;
    if output.status.success() {
        Ok(Some(String::from_utf8_lossy(&output.stdout).into_owned()))
    } else {
        Ok(None)
    }
}

struct WindowsE2eCleanup {
    work_root: PathBuf,
    inst_dir_str: String,
    runner_dir: PathBuf,
    canary_path: PathBuf,
    nibi_v2: PathBuf,
    nibi_root: PathBuf,
    had_v2: bool,
    had_root: bool,
    uninstall_done: bool,
}

impl Drop for WindowsE2eCleanup {
    fn drop(&mut self) {
        if !self.uninstall_done {
            let uninst = PathBuf::from(&self.inst_dir_str).join("Uninstall.exe");
            if uninst.is_file() {
                let fallback = self.runner_dir.join("Uninstall-cleanup.exe");
                if fs::copy(&uninst, &fallback).is_ok()
                    && let Ok(args) = build_nsis_uninstall_args(&self.inst_dir_str)
                {
                    let _ = run_nsis_command(&fallback, &args);
                }
            }
        }
        let _ = fs::remove_dir_all(&self.work_root);
        let _ = fs::remove_file(&self.canary_path);
        if !self.had_v2 {
            let _ = fs::remove_dir(&self.nibi_v2);
        }
        if !self.had_root {
            let _ = fs::remove_dir(&self.nibi_root);
        }
    }
}

fn run_windows_e2e(
    installer_path: &Path,
    product_override: Option<&str>,
    aumid_override: Option<&str>,
) -> Result<(), String> {
    if !installer_path.is_file() {
        return Err(format!(
            "Windows installer not found: {}",
            installer_path.display()
        ));
    }
    let identity = resolve_product_identity();
    let product = product_override.unwrap_or(&identity.product_name);
    let aumid = aumid_override.unwrap_or(&identity.aumid);
    let (desktop_dir, start_menu_dir, user_home) = resolve_windows_shell_folders();
    let desktop_lnk = desktop_dir.join(format!("{product}.lnk"));
    let start_menu_lnk = start_menu_dir.join(format!("{product}.lnk"));

    let base_tmp = fs::canonicalize(env::temp_dir()).unwrap_or_else(|_| env::temp_dir());
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let work_root = base_tmp.join(format!("nibi-e2e-{}-{nanos}", std::process::id()));
    let runner_dir = work_root.join("uninst-runner");
    fs::create_dir_all(&runner_dir).map_err(|e| format!("failed to create runner dir: {e}"))?;
    let inst_dir_str = normalize_windows_nsis_dir(&work_root.join("inst").to_string_lossy())?;
    let inst_dir = PathBuf::from(&inst_dir_str);

    let nibi_root = user_home.join(".nibi");
    let nibi_v2 = nibi_root.join("v2");
    let had_root = nibi_root.exists();
    let had_v2 = nibi_v2.exists();
    fs::create_dir_all(&nibi_v2).map_err(|e| format!("failed to create .nibi/v2: {e}"))?;
    let canary_path = nibi_v2.join(format!(
        "installer-e2e-canary-{}-{nanos}.txt",
        std::process::id()
    ));
    let canary_content = "nibi-installer-e2e-user-data-preserve\n";
    fs::write(&canary_path, canary_content).map_err(|e| format!("write canary failed: {e}"))?;

    let mut guard = WindowsE2eCleanup {
        work_root,
        inst_dir_str: inst_dir_str.clone(),
        runner_dir: runner_dir.clone(),
        canary_path: canary_path.clone(),
        nibi_v2,
        nibi_root,
        had_v2,
        had_root,
        uninstall_done: false,
    };

    let reg_software = format!("HKCU\\Software\\{product}");
    let reg_protocol = "HKCU\\Software\\Classes\\nibi";
    let reg_uninstall =
        format!("HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{aumid}");
    let reg_dir_shell = "HKCU\\Software\\Classes\\Directory\\shell\\NIBI.OpenInNIBI";
    let reg_drive_shell = "HKCU\\Software\\Classes\\Drive\\shell\\NIBI.OpenInNIBI";

    // Phase 1: fresh silent install
    let install_args = build_nsis_install_args(&inst_dir_str)?;
    run_nsis_command(installer_path, &install_args)?;

    let owned_files = [
        inst_dir.join("nibi-desktop-gpui.exe"),
        inst_dir.join("resources/rust-kernel/nibi-rs.exe"),
        inst_dir.join("resources/rust-kernel/LICENSE"),
        inst_dir.join("resources/rust-kernel/THIRD-PARTY-NOTICES.txt"),
        inst_dir.join("LICENSE"),
        inst_dir.join("THIRD-PARTY-NOTICES.txt"),
        inst_dir.join(WINDOWS_INSTALL_MANIFEST_NAME),
        inst_dir.join("Uninstall.exe"),
    ];
    for file in &owned_files {
        assert_file_non_empty(file, "installed file")?;
    }
    let manifest_raw = fs::read_to_string(inst_dir.join(WINDOWS_INSTALL_MANIFEST_NAME))
        .map_err(|e| format!("read manifest failed: {e}"))?;
    assert_windows_install_manifest(&manifest_raw)?;
    assert_file_non_empty(&start_menu_lnk, "Start Menu shortcut")?;
    assert_file_non_empty(&desktop_lnk, "Desktop shortcut")?;

    let software_reg = reg_query(&reg_software)?
        .ok_or_else(|| format!("expected HKCU registry key {reg_software}"))?;
    if !software_reg
        .to_ascii_lowercase()
        .contains(&inst_dir_str.to_ascii_lowercase())
    {
        return Err(format!(
            "{reg_software} InstallDir did not match {inst_dir_str}:\n{software_reg}"
        ));
    }
    for key in [reg_protocol, &reg_uninstall, reg_dir_shell, reg_drive_shell] {
        if reg_query(key)?.is_none() {
            return Err(format!("expected HKCU registry key {key}"));
        }
    }
    if fs::read_to_string(&canary_path).ok().as_deref() != Some(canary_content) {
        return Err("~/.nibi/v2 canary changed during install".to_owned());
    }
    println!("[nibi-xtask] Windows fresh silent install verified -> {inst_dir_str}");

    // Phase 2: silent upgrade respecting deleted Desktop shortcut and user-preserve.txt
    fs::remove_file(&desktop_lnk).map_err(|e| format!("failed to delete Desktop shortcut: {e}"))?;
    let preserve_path = inst_dir.join("user-preserve.txt");
    let preserve_content = "keep-user-file-across-upgrade-and-uninstall\n";
    fs::write(&preserve_path, preserve_content)
        .map_err(|e| format!("failed to write user-preserve.txt: {e}"))?;

    run_nsis_command(installer_path, &install_args)?;

    if desktop_lnk.exists() {
        return Err(format!(
            "silent upgrade recreated deleted Desktop shortcut: {}",
            desktop_lnk.display()
        ));
    }
    assert_file_non_empty(&start_menu_lnk, "Start Menu shortcut after upgrade")?;
    if fs::read_to_string(&preserve_path).ok().as_deref() != Some(preserve_content) {
        return Err("silent upgrade clobbered user-preserve.txt".to_owned());
    }
    assert_file_non_empty(&inst_dir.join("nibi-desktop-gpui.exe"), "upgraded gpui exe")?;
    assert_file_non_empty(
        &inst_dir.join("resources/rust-kernel/nibi-rs.exe"),
        "upgraded kernel exe",
    )?;
    println!("[nibi-xtask] Windows silent upgrade verified");

    // Phase 3: synchronous silent uninstall via copied runner so NSIS deletes <instDir>\Uninstall.exe
    let copied_uninst = runner_dir.join("Uninstall.exe");
    fs::copy(inst_dir.join("Uninstall.exe"), &copied_uninst)
        .map_err(|e| format!("failed to copy Uninstall.exe: {e}"))?;
    let uninstall_args = build_nsis_uninstall_args(&inst_dir_str)?;
    run_nsis_command(&copied_uninst, &uninstall_args)?;
    guard.uninstall_done = true;

    for file in &owned_files {
        if file.exists() {
            return Err(format!("owned file survived uninstall: {}", file.display()));
        }
    }
    if inst_dir.join("resources").exists() {
        return Err("owned resources directory survived uninstall".to_owned());
    }
    if start_menu_lnk.exists() || desktop_lnk.exists() {
        return Err("shortcuts survived uninstall".to_owned());
    }
    for key in [
        reg_software.as_str(),
        reg_protocol,
        &reg_uninstall,
        reg_dir_shell,
        reg_drive_shell,
    ] {
        if reg_query(key)?.is_some() {
            return Err(format!("HKCU registry key survived uninstall: {key}"));
        }
    }
    if fs::read_to_string(&preserve_path).ok().as_deref() != Some(preserve_content) {
        return Err("uninstall deleted or modified user-preserve.txt".to_owned());
    }
    if fs::read_to_string(&canary_path).ok().as_deref() != Some(canary_content) {
        return Err("uninstall deleted or modified ~/.nibi/v2 canary".to_owned());
    }
    println!("[nibi-xtask] Windows silent uninstall verified");
    Ok(())
}

struct DpkgCleanup {
    package_name: String,
    active: bool,
}

impl Drop for DpkgCleanup {
    fn drop(&mut self) {
        if self.active {
            let _ = Command::new("sudo")
                .args(["dpkg", "-r", &self.package_name])
                .status();
        }
    }
}

fn verify_linux_appimage(appimage_path: &Path) -> Result<(), String> {
    let appimage_str = appimage_path.to_string_lossy().into_owned();
    let ver_out = run_capture(&appimage_str, &["--appimage-version"])?;
    if !ver_out.trim().starts_with("NIBI AppImage ") {
        return Err(format!(
            "unexpected --appimage-version output from {}: '{}'",
            appimage_path.display(),
            ver_out.trim()
        ));
    }
    println!(
        "[nibi-xtask] AppImage version verified -> {}",
        ver_out.trim()
    );

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let extract_work = env::temp_dir().join(format!(
        "nibi-appimage-extract-e2e-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&extract_work)
        .map_err(|e| format!("failed to create AppImage extract work dir: {e}"))?;

    let abs_appimage =
        fs::canonicalize(appimage_path).unwrap_or_else(|_| appimage_path.to_path_buf());
    let extract_res = Command::new(&abs_appimage)
        .arg("--appimage-extract")
        .current_dir(&extract_work)
        .output();

    let check: Result<(), String> = (|| {
        let output = extract_res.map_err(|e| format!("failed to run --appimage-extract: {e}"))?;
        if !output.status.success() {
            return Err(format!(
                "--appimage-extract failed (status {}): {}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            ));
        }
        let sq = extract_work.join("squashfs-root");
        assert_file_non_empty(&sq.join("AppRun"), "AppImage AppRun")?;
        assert_file_non_empty(
            &sq.join("usr/bin/nibi-desktop-gpui"),
            "AppImage GPUI binary",
        )?;
        let kernel = sq.join("usr/bin/resources/rust-kernel/nibi-rs");
        assert_file_non_empty(&kernel, "AppImage bundled nibi-rs")?;

        let kernel_ver = run_capture(&kernel.to_string_lossy(), &["--version"])?;
        if kernel_ver.trim().is_empty() {
            return Err("extracted AppImage nibi-rs --version produced empty output".to_owned());
        }
        println!(
            "[nibi-xtask] AppImage extract + bundled kernel verified -> {}",
            kernel_ver.trim()
        );
        Ok(())
    })();

    let _ = fs::remove_dir_all(&extract_work);
    check
}

fn run_linux_e2e(
    dist_dir: &Path,
    dpkg_e2e: bool,
    package_override: Option<&str>,
) -> Result<(), String> {
    let deb = find_single_by_suffix(dist_dir, ".deb")?;
    let rpm = find_single_by_suffix(dist_dir, ".rpm")?;
    let pacman = find_single_by_suffix(dist_dir, ".pkg.tar.zst")?;
    let appimage = find_single_by_suffix(dist_dir, ".AppImage")?;

    let deb_str = deb.to_string_lossy().into_owned();
    let rpm_str = rpm.to_string_lossy().into_owned();
    let pac_str = pacman.to_string_lossy().into_owned();

    // 1. .deb metadata & listing
    let deb_pkg = run_capture("dpkg-deb", &["-f", &deb_str, "Package"])?
        .trim()
        .to_owned();
    if deb_pkg.is_empty() {
        return Err(format!("dpkg-deb returned empty Package for {deb_str}"));
    }
    let pkg = package_override.unwrap_or(&deb_pkg);
    if pkg != deb_pkg {
        return Err(format!("expected .deb Package={pkg}, got {deb_pkg}"));
    }
    let deb_depends = run_capture("dpkg-deb", &["-f", &deb_str, "Depends"])?;
    assert_no_curl_in_deb_depends(&deb_depends)?;
    let deb_contents = run_capture("dpkg-deb", &["--contents", &deb_str])?;
    assert_linux_package_listing(&deb_contents, pkg, "deb")?;
    println!("[nibi-xtask] .deb verified (pkg={pkg}, zero curl)");

    // 2. .rpm metadata & listing
    let rpm_req = run_capture("rpm", &["-qpR", &rpm_str])?;
    assert_no_curl_in_rpm_requires(&rpm_req)?;
    let rpm_list = run_capture("rpm", &["-qlp", &rpm_str])?;
    assert_linux_package_listing(&rpm_list, pkg, "rpm")?;
    println!("[nibi-xtask] .rpm verified (zero curl)");

    // 3. .pkg.tar.zst listing & .PKGINFO
    let pac_list = run_capture("tar", &["--zstd", "-tf", &pac_str])?;
    if !pac_list.lines().any(|l| l.trim() == ".PKGINFO") {
        return Err(format!(".pkg.tar.zst missing .PKGINFO: {pac_str}"));
    }
    assert_linux_package_listing(&pac_list, pkg, "pacman")?;
    let pkginfo = run_capture("tar", &["--zstd", "-xOf", &pac_str, ".PKGINFO"])?;
    assert_no_curl_in_pacman_pkginfo(&pkginfo)?;
    println!("[nibi-xtask] .pkg.tar.zst verified (zero curl)");

    // 4. Real zero-FUSE .AppImage execution & extraction
    verify_linux_appimage(&appimage)?;

    if !dpkg_e2e {
        return Ok(());
    }

    // 5. Real sudo dpkg -i / upgrade / sudo dpkg -r
    let mut guard = DpkgCleanup {
        package_name: pkg.to_owned(),
        active: false,
    };
    let opt_dir = PathBuf::from(format!("/opt/{pkg}"));
    let usr_bin = PathBuf::from(format!("/usr/bin/{pkg}"));
    let desktop = PathBuf::from(format!("/usr/share/applications/{pkg}.desktop"));

    let verify_installed = || -> Result<(), String> {
        assert_file_non_empty(&opt_dir.join("nibi-desktop-gpui"), "installed GPUI binary")?;
        assert_file_non_empty(
            &opt_dir.join("resources/rust-kernel/nibi-rs"),
            "installed Rust kernel",
        )?;
        assert_file_non_empty(&opt_dir.join("LICENSE"), "installed LICENSE")?;
        assert_file_non_empty(
            &opt_dir.join("THIRD-PARTY-NOTICES.txt"),
            "installed THIRD-PARTY-NOTICES.txt",
        )?;
        assert_file_non_empty(&usr_bin, "/usr/bin symlink target")?;
        assert_file_non_empty(&desktop, "desktop entry")?;
        let pkg_type = fs::read_to_string(opt_dir.join("resources/package-type"))
            .map_err(|e| format!("read package-type failed: {e}"))?;
        if pkg_type.trim() != "deb" {
            return Err(format!(
                "expected package-type=deb, got '{}'",
                pkg_type.trim()
            ));
        }
        Ok(())
    };

    run_capture("sudo", &["dpkg", "-i", &deb_str])?;
    guard.active = true;
    verify_installed()?;
    println!(
        "[nibi-xtask] dpkg install verified -> {}",
        opt_dir.display()
    );

    run_capture("sudo", &["dpkg", "-i", &deb_str])?;
    verify_installed()?;
    println!("[nibi-xtask] dpkg upgrade re-install verified");

    run_capture("sudo", &["dpkg", "-r", pkg])?;
    guard.active = false;
    if path_exists_no_follow(&opt_dir)
        || path_exists_no_follow(&usr_bin)
        || path_exists_no_follow(&desktop)
    {
        return Err(format!(
            "dpkg -r did not cleanly remove {}, {}, or {}",
            opt_dir.display(),
            usr_bin.display(),
            desktop.display()
        ));
    }
    println!(
        "[nibi-xtask] dpkg clean removal verified ({} and {} absent)",
        opt_dir.display(),
        usr_bin.display()
    );
    Ok(())
}

pub struct InstallerE2eOpts {
    pub os: String,
    pub dist_dir: Option<PathBuf>,
    pub installer_path: Option<PathBuf>,
    pub dpkg_e2e: bool,
    pub product_name: Option<String>,
    pub aumid: Option<String>,
    pub package_name: Option<String>,
}

pub fn cmd_verify_installer_e2e(opts: InstallerE2eOpts) -> Result<(), String> {
    match opts.os.as_str() {
        "windows" | "win32" => {
            let installer = match opts.installer_path {
                Some(p) => p,
                None => {
                    let dist = opts.dist_dir.ok_or_else(|| {
                        "--os windows requires --installer <*-setup.exe> or --dist <dir>".to_owned()
                    })?;
                    find_single_by_suffix(&dist, "-setup.exe")?
                }
            };
            run_windows_e2e(
                &installer,
                opts.product_name.as_deref(),
                opts.aumid.as_deref(),
            )
        }
        "linux" => {
            let dist = opts
                .dist_dir
                .ok_or_else(|| "--os linux requires --dist <dir>".to_owned())?;
            run_linux_e2e(&dist, opts.dpkg_e2e, opts.package_name.as_deref())
        }
        other => Err(format!(
            "unsupported --os '{other}' (expected linux|windows)"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nsis_args_keep_path_switches_last_and_unquoted() {
        assert_eq!(
            normalize_windows_nsis_dir(r"\\?\C:\Temp\nibi-e2e\inst\").expect("norm"),
            r"C:\Temp\nibi-e2e\inst"
        );
        assert!(normalize_windows_nsis_dir(r#"C:\Temp\"bad""#).is_err());
        assert_eq!(
            build_nsis_install_args("C:/Temp/e2e/inst/").expect("install"),
            vec!["/S", r"/D=C:\Temp\e2e\inst"]
        );
        assert_eq!(
            build_nsis_uninstall_args("C:/Temp/e2e/inst/").expect("uninstall"),
            vec!["/S", r"_?=C:\Temp\e2e\inst"]
        );
    }

    #[test]
    fn linux_dependency_and_manifest_assertions_fail_closed() {
        assert!(assert_no_curl_in_deb_depends("libc6, libxcb1, xdg-utils").is_ok());
        assert!(assert_no_curl_in_deb_depends("libc6, xdg-utils, curl").is_err());
        assert!(assert_no_curl_in_rpm_requires("libxcb\nxdg-utils\n").is_ok());
        assert!(assert_no_curl_in_rpm_requires("libxcb\ncurl >= 7.68\n").is_err());
        assert!(assert_no_curl_in_pacman_pkginfo("depend = libxcb\ndepend = xdg-utils\n").is_ok());
        assert!(assert_no_curl_in_pacman_pkginfo("depend = curl\n").is_err());

        let valid_listing = "\
/opt/nibi/nibi-desktop-gpui
/opt/nibi/resources/rust-kernel/nibi-rs
/opt/nibi/LICENSE
/opt/nibi/THIRD-PARTY-NOTICES.txt
/usr/bin/nibi
/usr/share/applications/nibi.desktop
/usr/share/icons/hicolor/512x512/apps/nibi.png
";
        assert!(assert_linux_package_listing(valid_listing, "nibi", "rpm").is_ok());
        assert!(
            assert_linux_package_listing(
                &format!("{valid_listing}/opt/nibi/resources/nibi.cjs\n"),
                "nibi",
                "deb"
            )
            .is_err()
        );

        let valid_manifest = "LICENSE\r\nTHIRD-PARTY-NOTICES.txt\r\nnibi-desktop-gpui.exe\r\n\
            resources\\rust-kernel\\LICENSE\r\nresources\\rust-kernel\\THIRD-PARTY-NOTICES.txt\r\n\
            resources\\rust-kernel\\nibi-rs.exe\r\n";
        assert!(assert_windows_install_manifest(valid_manifest).is_ok());
        assert!(
            assert_windows_install_manifest(&format!(
                "{valid_manifest}{WINDOWS_INSTALL_MANIFEST_NAME}\r\n"
            ))
            .is_err()
        );
    }
}
