//! Pure-Rust zero-dependency build, policy, packaging, SBOM, compliance, and E2E CLI (`nibi-xtask`).

mod appimage_stub;
mod crypto;
mod installer_e2e;
mod json;
mod package_desktop;
mod package_server;
mod policy;
mod release_status;
mod sbom_notices;

use std::env;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use installer_e2e::{InstallerE2eOpts, cmd_verify_installer_e2e};
use package_desktop::{
    ComplianceOpts, PackageDesktopOpts, cmd_package_desktop, verify_gpui_release_compliance,
};
use package_server::{PackageServerOpts, cmd_assemble_server_descriptor, cmd_package_server};
use policy::{check_commit_msg, check_policy, resolve_product_version};
use release_status::cmd_release_status;
use sbom_notices::cmd_generate_notices;

fn find_repo_root() -> PathBuf {
    if let Ok(cwd) = env::current_dir() {
        let mut cur = cwd.as_path();
        loop {
            if cur.join("VERSION").is_file() && cur.join("apps/nibi-desktop-gpui").is_dir() {
                return cur.to_path_buf();
            }
            match cur.parent() {
                Some(parent) => cur = parent,
                None => break,
            }
        }
    }
    let manifest_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    if manifest_root.join("VERSION").is_file() {
        return manifest_root;
    }
    env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn default_os_name() -> String {
    if cfg!(windows) {
        "windows".to_owned()
    } else if cfg!(target_os = "macos") {
        "macos".to_owned()
    } else {
        "linux".to_owned()
    }
}

fn default_arch_name() -> String {
    if cfg!(target_arch = "aarch64") {
        "arm64".to_owned()
    } else {
        "x64".to_owned()
    }
}

fn next_arg(args: &[String], i: &mut usize, flag: &str) -> Result<String, String> {
    *i += 1;
    args.get(*i)
        .cloned()
        .ok_or_else(|| format!("missing value for {flag}"))
}

fn print_usage() {
    println!(
        "nibi-xtask (100% pure-Rust std automation CLI)\n\n\
         Subcommands:\n  \
         version\n  \
         check-policy [--root <dir>]\n  \
         check-commit-msg <text-or-file>\n  \
         generate-notices --write <path> [--root <dir>]\n  \
         package-desktop --os <linux|windows> --arch <x64|arm64> [--formats ...] [--output-dir <dir>] [--binary <path>] [--kernel <path>] [--cdn-base-url <url>] [--stage-only]\n  \
         verify-compliance --os <linux|windows> --arch <x64|arm64> --dist <dir> --stage <dir> [--version <ver>] [--no-require-artifacts] [--allow-legacy-node-bundle] [--smoke-kernel]\n  \
         package-server --target <linux-x64|linux-arm64|windows-x64> --kernel <path> --out <dir> [--version <ver>] [--smoke]\n  \
         assemble-server-descriptor --dir <dir> [--version <ver>]\n  \
         verify-installer-e2e --os <linux|windows> --dist <dir> [--installer <path>] [--dpkg-e2e]\n  \
         release-status [--json|--markdown] [--root <dir>]"
    );
}

fn run_cli(args: &[String]) -> Result<(), String> {
    let Some(sub) = args.first().map(String::as_str) else {
        print_usage();
        return Err("missing subcommand".to_owned());
    };
    let rest = &args[1..];
    let default_root = find_repo_root();

    match sub {
        "-h" | "--help" | "help" => {
            print_usage();
            Ok(())
        }
        "version" => {
            let ver = resolve_product_version(&default_root)?;
            println!("{ver}");
            Ok(())
        }
        "check-policy" => {
            let mut root = default_root;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--root" => root = PathBuf::from(next_arg(rest, &mut i, "--root")?),
                    other => return Err(format!("unknown check-policy flag: {other}")),
                }
                i += 1;
            }
            match check_policy(&root) {
                Ok(scanned) => {
                    println!(
                        "[nibi-xtask] policy OK: scanned {scanned} tracked text files, 0 violations"
                    );
                    Ok(())
                }
                Err(violations) => {
                    let preview: Vec<&str> =
                        violations.iter().take(80).map(String::as_str).collect();
                    Err(format!(
                        "policy check FAILED ({} violation(s)):\n- {}",
                        violations.len(),
                        preview.join("\n- ")
                    ))
                }
            }
        }
        "check-commit-msg" => {
            let target = rest
                .first()
                .ok_or_else(|| "usage: nibi-xtask check-commit-msg <text-or-file>".to_owned())?;
            check_commit_msg(target)?;
            println!("[nibi-xtask] commit message OK");
            Ok(())
        }
        "generate-notices" => {
            let mut root = default_root;
            let mut write_path: Option<PathBuf> = None;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--write" => {
                        write_path = Some(PathBuf::from(next_arg(rest, &mut i, "--write")?))
                    }
                    "--root" => root = PathBuf::from(next_arg(rest, &mut i, "--root")?),
                    other => return Err(format!("unknown generate-notices flag: {other}")),
                }
                i += 1;
            }
            let out =
                write_path.ok_or_else(|| "generate-notices requires --write <path>".to_owned())?;
            let version = resolve_product_version(&root)?;
            cmd_generate_notices(&root, &version, &out)
        }
        "package-desktop" => {
            let mut os = default_os_name();
            let mut arch = default_arch_name();
            let mut formats: Option<Vec<String>> = None;
            let mut output_dir = default_root.join("apps/nibi-desktop-gpui/dist");
            let mut binary_path: Option<PathBuf> = None;
            let mut kernel_path: Option<PathBuf> = None;
            let mut cdn_base_url = env::var("NIBI_UPDATE_CDN_BASE_URL").unwrap_or_default();
            let mut stage_only = false;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--os" => os = next_arg(rest, &mut i, "--os")?.to_ascii_lowercase(),
                    "--arch" => arch = next_arg(rest, &mut i, "--arch")?.to_ascii_lowercase(),
                    "--formats" => {
                        let raw = next_arg(rest, &mut i, "--formats")?;
                        formats = Some(
                            raw.split(',')
                                .map(|s| s.trim().to_ascii_lowercase())
                                .filter(|s| !s.is_empty())
                                .collect(),
                        );
                    }
                    "--output-dir" | "--out" => {
                        output_dir = PathBuf::from(next_arg(rest, &mut i, "--output-dir")?);
                    }
                    "--binary" => {
                        binary_path = Some(PathBuf::from(next_arg(rest, &mut i, "--binary")?))
                    }
                    "--kernel" => {
                        kernel_path = Some(PathBuf::from(next_arg(rest, &mut i, "--kernel")?))
                    }
                    "--cdn-base-url" => cdn_base_url = next_arg(rest, &mut i, "--cdn-base-url")?,
                    "--stage-only" => stage_only = true,
                    other => return Err(format!("unknown package-desktop flag: {other}")),
                }
                i += 1;
            }
            cmd_package_desktop(PackageDesktopOpts {
                repo_root: default_root,
                os,
                arch,
                formats,
                output_dir,
                binary_path,
                kernel_path,
                cdn_base_url,
                stage_only,
            })
        }
        "verify-compliance" => {
            let mut os = default_os_name();
            let mut arch = default_arch_name();
            let mut dist_dir = default_root.join("apps/nibi-desktop-gpui/dist");
            let mut stage_dir: Option<PathBuf> = None;
            let mut version: Option<String> = None;
            let mut require_artifacts = true;
            let mut allow_legacy_node_bundle = false;
            let mut smoke_kernel = false;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--os" => os = next_arg(rest, &mut i, "--os")?.to_ascii_lowercase(),
                    "--arch" => arch = next_arg(rest, &mut i, "--arch")?.to_ascii_lowercase(),
                    "--dist" => dist_dir = PathBuf::from(next_arg(rest, &mut i, "--dist")?),
                    "--stage" => {
                        stage_dir = Some(PathBuf::from(next_arg(rest, &mut i, "--stage")?))
                    }
                    "--version" => version = Some(next_arg(rest, &mut i, "--version")?),
                    "--no-require-artifacts" => require_artifacts = false,
                    "--allow-legacy-node-bundle" => allow_legacy_node_bundle = true,
                    "--smoke-kernel" => smoke_kernel = true,
                    "--verify-dist" => {}
                    other => return Err(format!("unknown verify-compliance flag: {other}")),
                }
                i += 1;
            }
            let resolved_stage =
                stage_dir.unwrap_or_else(|| dist_dir.join(format!("stage-{os}-{arch}")));
            match verify_gpui_release_compliance(&ComplianceOpts {
                repo_root: default_root,
                stage_dir: Some(resolved_stage),
                dist_dir: Some(dist_dir),
                os: os.clone(),
                version,
                require_artifacts,
                allow_legacy_node_bundle,
                smoke_kernel,
            }) {
                Ok(ver) => {
                    println!(
                        "[nibi-xtask] compliance PASSED (v{ver}, os={os}, arch={arch}, smoke_kernel={smoke_kernel})"
                    );
                    Ok(())
                }
                Err(violations) => {
                    Err(format!("compliance FAILED:\n- {}", violations.join("\n- ")))
                }
            }
        }
        "package-server" => {
            let mut target: Option<String> = None;
            let mut kernel_path: Option<PathBuf> = None;
            let mut out_dir = default_root.join("apps/nibi-desktop-gpui/dist");
            let mut version: Option<String> = None;
            let mut smoke = false;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--target" => target = Some(next_arg(rest, &mut i, "--target")?),
                    "--kernel" => {
                        kernel_path = Some(PathBuf::from(next_arg(rest, &mut i, "--kernel")?))
                    }
                    "--out" | "--output-dir" => {
                        out_dir = PathBuf::from(next_arg(rest, &mut i, "--out")?);
                    }
                    "--version" => version = Some(next_arg(rest, &mut i, "--version")?),
                    "--smoke" => smoke = true,
                    other => return Err(format!("unknown package-server flag: {other}")),
                }
                i += 1;
            }
            let target =
                target.unwrap_or_else(|| format!("{}-{}", default_os_name(), default_arch_name()));
            let is_win = target.starts_with("windows-");
            let kernel = kernel_path.unwrap_or_else(|| {
                default_root.join(if is_win {
                    "kernel/target/release/nibi-rs.exe"
                } else {
                    "kernel/target/release/nibi-rs"
                })
            });
            cmd_package_server(PackageServerOpts {
                repo_root: default_root,
                target,
                kernel_path: kernel,
                out_dir,
                version,
                smoke,
            })
        }
        "assemble-server-descriptor" => {
            let mut dir: Option<PathBuf> = None;
            let mut version: Option<String> = None;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--dir" => dir = Some(PathBuf::from(next_arg(rest, &mut i, "--dir")?)),
                    "--version" => version = Some(next_arg(rest, &mut i, "--version")?),
                    other => {
                        return Err(format!("unknown assemble-server-descriptor flag: {other}"));
                    }
                }
                i += 1;
            }
            let dir =
                dir.ok_or_else(|| "assemble-server-descriptor requires --dir <dir>".to_owned())?;
            cmd_assemble_server_descriptor(&default_root, &dir, version)
        }
        "verify-installer-e2e" => {
            let mut os = default_os_name();
            let mut dist_dir: Option<PathBuf> = None;
            let mut installer_path: Option<PathBuf> = None;
            let mut dpkg_e2e = false;
            let mut product_name: Option<String> = None;
            let mut aumid: Option<String> = None;
            let mut package_name: Option<String> = None;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--os" => os = next_arg(rest, &mut i, "--os")?.to_ascii_lowercase(),
                    "--dist" => dist_dir = Some(PathBuf::from(next_arg(rest, &mut i, "--dist")?)),
                    "--installer" => {
                        installer_path =
                            Some(PathBuf::from(next_arg(rest, &mut i, "--installer")?));
                    }
                    "--dpkg-e2e" => dpkg_e2e = true,
                    "--product-name" => {
                        product_name = Some(next_arg(rest, &mut i, "--product-name")?)
                    }
                    "--aumid" => aumid = Some(next_arg(rest, &mut i, "--aumid")?),
                    "--package-name" => {
                        package_name = Some(next_arg(rest, &mut i, "--package-name")?)
                    }
                    other => return Err(format!("unknown verify-installer-e2e flag: {other}")),
                }
                i += 1;
            }
            cmd_verify_installer_e2e(InstallerE2eOpts {
                os,
                dist_dir,
                installer_path,
                dpkg_e2e,
                product_name,
                aumid,
                package_name,
            })
        }
        "release-status" => {
            let mut root = default_root;
            let mut json = false;
            let mut markdown = false;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--json" => json = true,
                    "--markdown" => markdown = true,
                    "--root" => root = PathBuf::from(next_arg(rest, &mut i, "--root")?),
                    other => return Err(format!("unknown release-status flag: {other}")),
                }
                i += 1;
            }
            cmd_release_status(&root, json, markdown)
        }
        other => Err(format!("unknown subcommand '{other}' (run with --help)")),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    match run_cli(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("[nibi-xtask] ERROR: {err}");
            ExitCode::FAILURE
        }
    }
}
