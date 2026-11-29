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

## 入口文件形态（实测结论，Windows 本机 Git Bash）

无扩展名 sh 脚本（shebang + exec 目标）能被 Git Bash 按 PATH 解析并执行（退出码透传）；
`.cmd` 文件 **不**被 bash 视为可执行。上游（zcode）用的是编译期原生 .exe shim（配合
`.shim` JSON 配置），需要一个 C 工具链与打包决策 —— 这里留了接口位（见下），NIBI 打包
批次评估后可替换为同一形态。入口只做转发，真实程序仍在原安装位置。

## fail-safe（照上游 catalog.ts 语义）

清单损坏时**不做**读改写合并：只用本轮登记的工具重建清单并打印警告。入口文件按登记
直接原子写（先临时后 rename）；任何一步失败都如实抛错，绝不静默回收已有入口。
"""

from __future__ import annotations

import json
import os
import sys
import tempfile
from pathlib import Path

CATALOG_SCHEMA_VERSION = 1
# 上游（zcode）形态：编译期原生 shim .exe + 同名 .shim JSON 配置，构建脚本见
# packages/desktop/scripts/build-windows-preinstalled-entry-shim.mjs。NIBI 当前没有该
# 构建产物（CDN/签名/打包整体待运营者拍板）；如后续接入，入口写盘函数按平台分支换成
# 「写 .shim 配置 + 拷贝 shim .exe」即可，清单与移除语义不变。
NIBI_PREINSTALLED_ENTRY_SHIM_ENV = "NIBI_PREINSTALLED_ENTRY_SHIM"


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


def _write_atomic(path: Path, content: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    handle, temporary_name = tempfile.mkstemp(dir=str(path.parent), prefix=f".{path.name}-")
    temporary = Path(temporary_name)
    try:
        with os.fdopen(handle, "w", encoding="utf-8", newline="\n") as stream:
            stream.write(content)
        os.replace(temporary, path)
    finally:
        temporary.unlink(missing_ok=True)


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
) -> list[Path]:
    """把一个已装工具登记进固定入口目录：写入口文件 + 更新各 release 的本地清单。

    `entries` 形如 `[{"name": "soffice", "target": "...", "args": []}]`（target 是真实
    程序的绝对路径）。返回写入的入口文件路径列表（清单不计入）。
    """
    if not entries:
        raise ValueError("登记需要至少一个入口")
    written: list[Path] = []
    for bin_dir in preinstalled_bin_dirs(runtime_env):
        for entry in entries:
            script = build_entry_script(str(entry["target"]), [str(a) for a in entry.get("args", [])])
            entry_path = bin_dir / entry["name"]
            _write_atomic(entry_path, script)
            written.append(entry_path)
        catalog_path = bin_dir.parent / "catalog.json"
        tools, corrupt = _load_catalog_tools(catalog_path)
        if corrupt:
            print(f"  警告：{catalog_path} 无法解析，按本轮登记重建（不会撤任何入口）")
        remaining = [tool for tool in tools if tool.get("toolId") != tool_id]
        remaining.append({
            "toolId": tool_id,
            "displayName": display_name,
            "version": version,
            "installDir": str(install_dir),
            "entries": [
                {"name": entry["name"], "target": str(entry["target"]),
                 "args": [str(a) for a in entry.get("args", [])], "env": []}
                for entry in entries
            ],
        })
        _write_atomic(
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
