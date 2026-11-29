"""预装工具固定入口目录的登记（桌面「帮助 → 预装工具」管理页的数据面）。

## 目录形状（与 packages/shared/src/preinstalled-tools/node.ts 同源）

`<数据根>/preinstalled-tools/<release>/bin` 是 Agent PATH 最前注入的固定入口目录；
`<数据根>/preinstalled-tools/<release>/catalog.json` 是桌面 Main 装配管理页用的本地清单。

- 数据根：`NIBI_DATA_BASE_DIR`（Host 注入）→ home，再拼 `.nibi` —— 与 services/src/paths.ts
  的 `getNibiDataRootDir()` 同语义。**不要**用 env.shared_data_dir()（那是插件数据目录，
  与 NIBI 数据根是两个概念）。
- release：`NIBI_RUNTIME_ENV=development/test` → development；production（或变量缺失）→
  production 与 preview 都登记 —— flavor 是构建期常量，插件侧拿不到；多写一份入口文件是
  幂等小成本，少写则会漏掉另一 flavor 的机器。

## 入口文件形态（Windows shim 切换，规格见 docs/preinstalled-tools/windows-entry-shim.md）

Windows 上优先写上游形态的原生入口：`<name>.exe`（shim 程序副本）+ `<name>.shim`（UTF-8
JSON 配置，schemaVersion 1）。shim 读取与自身同名的 `.shim` 配置，按配置设置环境并启动
目标，等待目标结束、透传退出码 —— 不经 shell，Python 列表参数 / pdf2image / Node execFile
都能按 PATH 找到并使用（`.cmd` 与无扩展名 sh 脚本在这些调用方下各有局限）。shim 来源由
Desktop Host 注入 `NIBI_PREINSTALLED_ENTRY_SHIM`（绝对路径，随包 resources 或开发
bundled-tools）；**该变量缺席或文件不在场时回退无扩展名 sh 脚本**（既有已验证形态）。
写入顺序照上游规格：先写 `.shim` 配置，再放入 `.exe` —— `.exe` 出现时入口才可见，
可见时配置一定已就绪。同一入口名换形态登记时，先撤旧形态文件再写新形态（正在运行的
旧调用不受影响）。POSIX 一律 sh 脚本。

清单记录里 `form` 字段如实登记实际写入的形态（"script" / "shim"），桌面 Main 据此判断
入口在位与撤下范围。入口只做转发，真实程序仍在原安装位置。

## 清单完整性（sha256 sidecar）

每次写 catalog.json 后同步写 `catalog.json.sha256`（文件字节 sha256 的 hex + 换行）；
桌面 Main 读取时校验，不匹配按清单不可用处理（fail-safe）。sidecar 与 Main 侧
`writeCatalogWithIntegrity` 同格式。

## fail-safe（照上游 catalog.ts 语义）

清单损坏时**不做**读改写合并：只用本轮登记的工具重建清单并打印警告。入口文件按登记
直接原子写（先临时后 rename）；任何一步失败都如实抛错，绝不静默回收已有入口。
"""

from __future__ import annotations

import hashlib
import json
import os
import sys
import tempfile
import uuid
from pathlib import Path

CATALOG_SCHEMA_VERSION = 1
# Windows 原生入口 shim（编译期构建，见 packages/desktop/scripts/
# build-windows-preinstalled-entry-shim.mjs）：Desktop Host 把 shim 的绝对路径注入本变量；
# 缺席或文件不在场 → 回退无扩展名 sh 脚本入口（既有已验证形态）。
NIBI_PREINSTALLED_ENTRY_SHIM_ENV = "NIBI_PREINSTALLED_ENTRY_SHIM"
# 被撤下但仍在运行、暂时删不掉的 shim 副本（上游 RETIRED_DIR 同名语义，实测结论：
# 运行中的 .exe 不能删除也不能被覆盖，但可以改名移走；进程结束后可删）。
RETIRED_DIR = ".retired"


def nibi_data_root() -> Path:
    """NIBI 数据根：NIBI_DATA_BASE_DIR → home，拼 `.nibi`（同 getNibiDataRootDir()）。"""
    base = (os.environ.get("NIBI_DATA_BASE_DIR") or "").strip() or str(Path.home())
    return Path(base) / ".nibi"


def releases_for_runtime(runtime_env: str | None = None) -> tuple[str, ...]:
    """按运行身份给出要登记的 release 目录名（见模块 docstring 的理由）。"""
    resolved = (runtime_env or os.environ.get("NIBI_RUNTIME_ENV") or "").strip().lower()
    if resolved in ("development", "test"):
        return ("development",)
    return ("production", "preview")


def preinstalled_bin_dirs(runtime_env: str | None = None) -> list[Path]:
    root = nibi_data_root()
    return [root / "preinstalled-tools" / release / "bin" for release in releases_for_runtime(runtime_env)]


def shell_quote(value: str) -> str:
    # sh 单引号转义（上游 shellQuote 同款）；不用 f-string 嵌套同名引号（兼容 3.12 之前的语法）。
    escaped = value.replace("'", "'\\''")
    return f"'{escaped}'"


def build_entry_script(target: str, args: list[str]) -> str:
    """入口 sh 脚本：设置环境后 exec 目标，参数原样透传（上游非 Windows 入口同款形状）。

    目标路径转 posix 斜杠：MSYS bash 对 `C:/...` 与反斜杠都接受，前者不需要转义。
    """
    quoted_args = " ".join(shell_quote(argument) for argument in args)
    suffix = f" {quoted_args}" if args else ""
    return f"#!/bin/sh\nexec {shell_quote(Path(target).as_posix())}{suffix} \"$@\"\n"


def build_shim_config(target: str, args: list[str]) -> str:
    """入口 shim 配置（`<name>.shim`，UTF-8 JSON，schemaVersion 照上游 = 1）。

    上游 shim 解析器逐字段校验：target/args/env 必须都在（env 可为空数组），未知字段
    直接拒绝 —— 与入口定义一一对应，不增加定义之外的字段。
    """
    return (
        json.dumps(
            {"schemaVersion": 1, "target": target, "args": list(args), "env": []},
            ensure_ascii=False,
        )
        + "\n"
    )


def _write_atomic_bytes(path: Path, content: bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    handle, temporary_name = tempfile.mkstemp(dir=str(path.parent), prefix=f".{path.name}-")
    temporary = Path(temporary_name)
    try:
        with os.fdopen(handle, "wb") as stream:
            stream.write(content)
        os.replace(temporary, path)
    finally:
        temporary.unlink(missing_ok=True)


def _write_atomic(path: Path, content: str) -> None:
    _write_atomic_bytes(path, content.encode("utf-8"))


def _resolve_shim_source() -> Path | None:
    """Host 注入的 shim 绝对路径（NIBI_PREINSTALLED_ENTRY_SHIM）；缺席或文件不在场 → None。"""
    raw = (os.environ.get(NIBI_PREINSTALLED_ENTRY_SHIM_ENV) or "").strip()
    if not raw:
        return None
    candidate = Path(raw)
    return candidate if candidate.is_file() else None


def _prune_alternate_forms(bin_dir: Path, name: str, keep_form: str) -> None:
    """撤掉同一入口名旧形态的遗留文件（换形态登记的维护步骤，照上游「先撤再放」）。

    sh 脚本与 .shim 配置不被锁定，直接删；旧形态若含 .exe（shim → script 降级）按
    retire 语义改名移走。删除失败静默放过 —— 旧文件最坏情况变成管理页展示的无主文件，
    不会让登记失败。
    """
    legacy = {
        "script": [bin_dir / f"{name}.exe", bin_dir / f"{name}.shim"],
        "shim": [bin_dir / name],
    }
    for stale in legacy.get(keep_form, []):
        if stale.name.endswith(".exe") and stale.is_file():
            _retire_executable(bin_dir, stale.name)
        else:
            try:
                stale.unlink()
            except OSError:
                pass


def _clean_retired_entries(bin_dir: Path) -> None:
    """尽力清理 .retired；仍在运行的副本留给下次入口维护，失败不影响登记。"""
    retired_dir = bin_dir / RETIRED_DIR
    if not retired_dir.is_dir():
        return
    for stale in retired_dir.iterdir():
        try:
            stale.unlink()
        except OSError:
            pass


def _retire_executable(bin_dir: Path, file_name: str) -> None:
    """运行中的 .exe 先改名移到 .retired（立即不可见），再尽力删除（上游 retire 逐字）。

    实测（Windows 10 x64）：运行中的 .exe `unlink` 报 PermissionError，`rename` 可行；
    改名后原名立即可放新文件；仍在运行的副本删不掉，留给下次入口维护。
    """
    retired_dir = bin_dir / RETIRED_DIR
    retired_dir.mkdir(parents=True, exist_ok=True)
    retired = retired_dir / f"{file_name[:-4] if file_name.lower().endswith('.exe') else file_name}-{uuid.uuid4()}.exe"
    try:
        os.replace(str(bin_dir / file_name), str(retired))
    except FileNotFoundError:
        return
    try:
        retired.unlink()
    except OSError:
        pass


def _place_shim_executable(bin_dir: Path, name: str, shim_source: Path) -> None:
    """把 shim 源副本放进 bin/<name>.exe（上游 writeWindowsEntries 同款维护语义）。

    - 以 SHA-256 判断是否需要替换：bin 里已是同一 shim 字节（入口正在运行）就跳过，
      不碰运行中的 .exe（配置 .shim 不被锁定，照常原子替换）。
    - 需要替换时：先 retire 旧 .exe（改名移走），再「临时文件 + rename」放入新字节。
    """
    executable = bin_dir / f"{name}.exe"
    source_bytes = shim_source.read_bytes()
    try:
        if executable.read_bytes() == source_bytes:
            return
    except OSError:
        pass
    if executable.exists():
        _retire_executable(bin_dir, executable.name)
    handle, temporary_name = tempfile.mkstemp(dir=str(bin_dir), prefix=f".{name}.exe-")
    temporary = Path(temporary_name)
    try:
        with os.fdopen(handle, "wb") as stream:
            stream.write(source_bytes)
        os.replace(temporary, executable)
    finally:
        temporary.unlink(missing_ok=True)


def _write_entry(
    bin_dir: Path,
    name: str,
    target: str,
    args: list[str],
    form: str,
    shim_source: Path | None,
) -> Path:
    """按形态写入入口文件；返回入口可执行文件路径（shim 形态 = .exe）。"""
    _prune_alternate_forms(bin_dir, name, form)
    if form == "shim":
        # 上游规格的写入顺序：先 .shim 配置，后 .exe —— .exe 出现时入口才可见。
        _write_atomic(bin_dir / f"{name}.shim", build_shim_config(target, args))
        assert shim_source is not None
        _place_shim_executable(bin_dir, name, shim_source)
        _clean_retired_entries(bin_dir)
        return bin_dir / f"{name}.exe"
    _write_atomic(bin_dir / name, build_entry_script(target, args))
    return bin_dir / name


def _catalog_checksum_sidecar_path(catalog_path: Path) -> Path:
    return catalog_path.with_name(catalog_path.name + ".sha256")


def _write_catalog_with_integrity(catalog_path: Path, content: str) -> None:
    """写清单 + 同步写 sha256 sidecar（与 Main 的 writeCatalogWithIntegrity 同格式）。"""
    _write_atomic(catalog_path, content)
    digest = hashlib.sha256(content.encode("utf-8")).hexdigest()
    _write_atomic(_catalog_checksum_sidecar_path(catalog_path), f"{digest}\n")


def _load_catalog_tools(catalog_path: Path) -> tuple[list[dict], bool]:
    """读现有清单的工具列表。第二个返回值 = 清单是否损坏（存在但解析不了）。

    损坏时不按损坏清单做合并取舍，由调用方打印警告后按本轮登记重建。
    """
    if not catalog_path.is_file():
        return [], False
    try:
        data = json.loads(catalog_path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError, ValueError):
        return [], True
    if not isinstance(data, dict) or data.get("schemaVersion") != CATALOG_SCHEMA_VERSION:
        return [], True
    tools = data.get("tools")
    if not isinstance(tools, list):
        return [], True
    return [tool for tool in tools if isinstance(tool, dict)], False


def register_tool(
    tool_id: str,
    display_name: str,
    version: str,
    install_dir: str | Path,
    entries: list[dict],
    runtime_env: str | None = None,
    download: dict | None = None,
) -> list[Path]:
    """把一个已装工具登记进固定入口目录：写入口文件 + 更新各 release 的本地清单。

    `entries` 形如 `[{"name": "soffice", "target": "...", "args": []}]`（target 是真实
    程序的绝对路径）。`download` 是可选的归档下载元数据（shared 契约
    `preinstalledToolArchiveSchema`：format/sizeBytes/sha256/path），未来的远程清单
    同步链路用它声明「该工具可从 CDN 下载」——桌面管理面据此出现「下载/更新」按钮；
    本地登记链不传它。返回写入的入口可执行文件路径列表（.shim 配置与清单不计入）。
    """
    if not entries:
        raise ValueError("登记需要至少一个入口")
    # 形态决策一次（两个 release 目录写同一形态）：Windows + shim 在场 → shim；否则 sh 脚本。
    shim_source = _resolve_shim_source() if sys.platform == "win32" else None
    form = "shim" if shim_source is not None else "script"
    written: list[Path] = []
    for bin_dir in preinstalled_bin_dirs(runtime_env):
        for entry in entries:
            written.append(
                _write_entry(
                    bin_dir,
                    entry["name"],
                    str(entry["target"]),
                    [str(a) for a in entry.get("args", [])],
                    form,
                    shim_source,
                )
            )
        catalog_path = bin_dir.parent / "catalog.json"
        tools, corrupt = _load_catalog_tools(catalog_path)
        if corrupt:
            print(f"  警告：{catalog_path} 无法解析，按本轮登记重建（不会撤任何入口）")
        remaining = [tool for tool in tools if tool.get("toolId") != tool_id]
        record = {
            "toolId": tool_id,
            "displayName": display_name,
            "version": version,
            "installDir": str(install_dir),
            "entries": [
                {"name": entry["name"], "target": str(entry["target"]),
                 "args": [str(a) for a in entry.get("args", [])], "env": [], "form": form}
                for entry in entries
            ],
        }
        if download is not None:
            record["download"] = download
        remaining.append(record)
        _write_catalog_with_integrity(
            catalog_path,
            json.dumps(
                {"schemaVersion": CATALOG_SCHEMA_VERSION, "tools": remaining},
                ensure_ascii=False, indent=2,
            ) + "\n",
        )
    return written


def entry_target_for_soffice(soffice: Path) -> Path:
    """Windows 上优先 soffice.com（控制台版，`--version` 有 stdout 且不弹窗）；其余平台原样。"""
    if sys.platform == "win32":
        console_variant = soffice.with_name("soffice.com")
        if console_variant.is_file():
            return console_variant
    return soffice


def register_soffice(soffice: Path, runtime_env: str | None = None) -> list[Path]:
    """LibreOffice 专用登记：入口名 `soffice`，版本取探测到的版本号。"""
    from . import engines  # 延迟导入避免环

    version = (engines.soffice_version(soffice) or "").strip() or "unknown"
    target = entry_target_for_soffice(soffice)
    install_dir = str(soffice.parent.parent if sys.platform == "win32" else soffice.parent)
    return register_tool(
        tool_id="libreoffice",
        display_name="LibreOffice",
        version=version,
        install_dir=install_dir,
        entries=[{"name": "soffice", "target": str(target), "args": []}],
        runtime_env=runtime_env,
    )


def sentinel_hint() -> str | None:
    """照哨兵变量的合同语义：有变量 → 提示「帮助 → 预装工具」；没有 → 保持原有安装引导。

    `NIBI_PREINSTALLED_TOOLS_AVAILABLE` 只作提示判定，查找程序不使用它（见
    packages/shared/src/preinstalled-tools/contract.ts）。
    """
    if (os.environ.get("NIBI_PREINSTALLED_TOOLS_AVAILABLE") or "").strip():
        return (
            "这台电脑启用了预装工具管理：装好并登记后，可在应用的 帮助 → 预装工具 里"
            "查看与移除入口。"
        )
    return None
