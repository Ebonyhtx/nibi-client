# 预装工具的许可与源码义务

预装工具按「帮助 → 预装工具」管理页分发。本文档记录每个工具的许可、对应源码来源与 NIBI 作为分发者履行的义务。清单与制品由 `scripts/preinstalled-tools/` 管线产出（来源与校验和见 `scripts/preinstalled-tools/recipes/`）。

## 义务总则

- **GPL-2.0+**（Pandoc、Poppler）：分发二进制必须随附许可全文并提供对应源码。本仓在每件制品内附带 `SOURCES.json`（指向官方源码归档的 URL 与 sha256），本文档列出同一信息；CDN 上的制品与源码指针一致。
- **MPL-2.0**（LibreOffice）：文件级弱 copyleft——随附许可文本、保留版权声明即可，不传染其余组件。
- **宽松许可**（Python/PSF、python-build-standalone/MIT、qpdf/Apache-2.0、各 pip 包的 BSD/MIT/Apache）：随附许可文本与版权声明。
- **商标**：表述为「含 LibreOffice 转换引擎」等中性描述，不暗示 The Document Foundation / upstream 项目的官方背书。

## 各工具明细

| toolId | 版本 | 许可 | 官方源码 | 制品内义务件 |
| --- | --- | --- | --- | --- |
| python | 3.12.16 | PSF-2.0（解释器）+ MIT（python-build-standalone 打包层）+ 各 pip 包（dist-info 内） | https://github.com/astral-sh/python-build-standalone/releases/tag/20261026 ；各包源码见 PyPI | LICENSES/python/*（PSF、PBS 及第三方许可 20 份）、wheel dist-info 许可 |
| qpdf | 12.4.2 | Apache-2.0 | https://github.com/qpdf/qpdf/releases/tag/v12.4.2 | LICENSES/qpdf/*（制品内） |
| pandoc | 3.13 | GPL-2.0+ | https://github.com/jgm/pandoc/releases/tag/3.13 | LICENSES + SOURCES.json（制品内） |
| poppler | 26.09.0 | GPL-2.0+（构建来自 oschwartz10612/poppler-windows v26.09.0-0） | https://poppler.freedesktop.org/releases.html （构建来源 https://github.com/oschwartz10612/poppler-windows/releases/tag/v26.09.0-0） | LICENSES + SOURCES.json（制品内） |
| libreoffice | 26.8.3 | MPL-2.0（主体） | https://download.documentfoundation.org/libreoffice/stable/26.8.3/ （镜像 mirrors.tuna.tsinghua.edu.cn） | LICENSES（MSI 内已含）+ 本仓致谢段 |
| nibi-math-venv | 3.12.10 | PSF-2.0 + 各 pip 包（numpy/scipy/sklearn 等的 BSD/MIT/Apache，dist-info 内） | 解释器 https://www.python.org/downloads/release/python-31210/ ；依赖包清单见数模插件 `tools/requirements-3.12.lock` | wheel dist-info 许可（制品内） |
| nibi-math-tex | 2026 | TeX Live 混合许可（LPPL 为主，见 tlnet 随包声明） | https://mirrors.tuna.tsinghua.edu.cn/CTAN/systems/texlive/tlnet （install-tl 快照，当日 recipe 摘要） | 随包许可声明（制品内） |

## 待办

- [ ] 官网/关于页的「开源致谢」长期落位（本仓 Dialog 致谢节为第一版）
- [ ] PyMuPDF（AGPL）如未来进入制品，须先补 AGPL 义务评审（上游同样未收录）
- [ ] 每次升级制品版本时，同步更新本表与 SOURCES.json 指针
