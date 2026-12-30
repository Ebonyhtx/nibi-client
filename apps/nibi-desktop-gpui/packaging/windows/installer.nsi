; NIBI Desktop (GPUI) Windows NSIS Installer (W2-11)
;
; 对齐规范：
; - docs/desktop/windows-installer-overhaul-spec.md
; - docs/desktop/windows-installer-preserve-files.md
; - docs/desktop/windows-update-install-handoff.md
; - docs/desktop/gpui-shell-launch.md
;
; 构建参数（由 tools/nibi-xtask package-desktop 传入 /D）：
;   NIBI_STAGE_DIR     暂存目录（含 nibi-desktop-gpui.exe、resources\** 与 .nibi-install-manifest）
;   NIBI_OUT_FILE      输出安装包路径
;   NIBI_VERSION       产品版本号（例如 4.3.0）
;   NIBI_PRODUCT_NAME  产品名称（默认 NIBI）
;   NIBI_AUMID         Windows AppUserModelID（默认 dev.nibi.app.gpui）
;   NIBI_ICON_PATH     图标路径（.ico）

Unicode True
SetCompressor /SOLID lzma
RequestExecutionLevel user
ShowInstDetails show
ShowUninstDetails show

!include "MUI2.nsh"
!include "FileFunc.nsh"
!include "LogicLib.nsh"
!include "StrFunc.nsh"

${StrStr}
${UnStrStr}

!ifndef NIBI_PRODUCT_NAME
  !define NIBI_PRODUCT_NAME "NIBI"
!endif
!ifndef NIBI_VERSION
  !define NIBI_VERSION "4.3.0"
!endif
!ifndef NIBI_AUMID
  !define NIBI_AUMID "dev.nibi.app.gpui"
!endif
!ifndef NIBI_EXE_NAME
  !define NIBI_EXE_NAME "nibi-desktop-gpui.exe"
!endif
!ifndef NIBI_INSTALL_MANIFEST_NAME
  !define NIBI_INSTALL_MANIFEST_NAME ".nibi-install-manifest"
!endif
!ifndef NIBI_INSTALLER_LOG_PATH
  !define NIBI_INSTALLER_LOG_PATH "$TEMP\NIBI-installer.log"
!endif
!ifndef NIBI_UNINSTALLER_LOG_PATH
  !define NIBI_UNINSTALLER_LOG_PATH "$TEMP\NIBI-uninstaller.log"
!endif

Name "${NIBI_PRODUCT_NAME} ${NIBI_VERSION}"
OutFile "${NIBI_OUT_FILE}"
InstallDir "$LOCALAPPDATA\Programs\${NIBI_PRODUCT_NAME}"
InstallDirRegKey HKCU "Software\${NIBI_PRODUCT_NAME}" "InstallDir"

!ifdef NIBI_ICON_PATH
  !define MUI_ICON "${NIBI_ICON_PATH}"
  !define MUI_UNICON "${NIBI_ICON_PATH}"
!endif

; 完成页直接启动新安装目录下的可执行文件，不依赖历史 .lnk。
!define MUI_FINISHPAGE_RUN "$INSTDIR\${NIBI_EXE_NAME}"
!define MUI_FINISHPAGE_RUN_TEXT "Launch ${NIBI_PRODUCT_NAME}"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "SimpChinese"

Var NibiIsUpdate
Var NibiIsExistingInstall
Var NibiHadStartMenuShortcut
Var NibiHadDesktopShortcut

; ── 结构化数字 PID 阶段日志（禁止写入原始 $CMDLINE） ───────────────────────────

Function NibiWriteInstallLog
  Exch $R9
  Push $R0
  Push $R1
  ClearErrors
  FileOpen $R1 "${NIBI_INSTALLER_LOG_PATH}" a
  IfErrors done
  System::Call "kernel32::GetCurrentProcessId() i.R0"
  FileSeek $R1 0 END
  FileWrite $R1 "[pid=$R0] $R9$\r$\n"
  FileClose $R1
done:
  ClearErrors
  Pop $R1
  Pop $R0
  Pop $R9
FunctionEnd

Function un.NibiWriteUninstLog
  Exch $R9
  Push $R0
  Push $R1
  ClearErrors
  FileOpen $R1 "${NIBI_UNINSTALLER_LOG_PATH}" a
  IfErrors done
  System::Call "kernel32::GetCurrentProcessId() i.R0"
  FileSeek $R1 0 END
  FileWrite $R1 "[pid=$R0] $R9$\r$\n"
  FileClose $R1
done:
  ClearErrors
  Pop $R1
  Pop $R0
  Pop $R9
FunctionEnd

!macro NIBI_LOG STAGE
  DetailPrint "NIBI: ${STAGE}"
  Push "${STAGE}"
  Call NibiWriteInstallLog
!macroend

!macro NIBI_UNLOG STAGE
  DetailPrint "NIBI: ${STAGE}"
  Push "${STAGE}"
  Call un.NibiWriteUninstLog
!macroend

; ── 安装前初始化：检测 --updated 标记 ──────────────────────────────────────────

Function .onInit
  StrCpy $NibiIsUpdate "0"
  StrCpy $NibiIsExistingInstall "0"
  ${GetParameters} $R0
  ${GetOptions} $R0 "--updated" $R1
  IfErrors +2
    StrCpy $NibiIsUpdate "1"
  Push "install-started mode=update:$NibiIsUpdate version=${NIBI_VERSION}"
  Call NibiWriteInstallLog
FunctionEnd

; ── 逐级祖先 reparse-point 与叶目录校验（防止目录 junction 穿透删除 $INSTDIR 外文件）──
; 输入：$R5 = 目标完整路径 "$INSTDIR\$R1"
; 输出：$R8 = "present" | "missing" | "reparse-point" | "unsafe-path"

!macro NIBI_DEFINE_CHECK_OWNED_PATH UN
Function ${UN}NibiCheckOwnedPath
  Push $0
  Push $1
  Push $2
  Push $3
  Push $4
  Push $R7
  StrCpy $0 "$R5"
  ${GetRoot} $0 $2
  ${If} $2 == ""
    StrCpy $R8 "unsafe-path"
    Goto check_done
  ${EndIf}
  StrCpy $R8 "present"
  StrCpy $4 "file"
  check_loop:
    System::Call 'kernel32::GetFileAttributesW(w r0) i.r1 ?e'
    Pop $R7
    ${If} $1 == -1
      ${If} $R7 != 2
      ${AndIf} $R7 != 3
        StrCpy $R8 "unsafe-path"
        Goto check_done
      ${EndIf}
      ${If} $4 == "file"
        StrCpy $R8 "missing"
      ${EndIf}
    ${Else}
      IntOp $3 $1 & 0x400
      ${If} $3 != 0
        StrCpy $R8 "reparse-point"
        Goto check_done
      ${EndIf}
      IntOp $3 $1 & 0x10
      ${If} $4 == "file"
      ${AndIf} $3 != 0
        StrCpy $R8 "unsafe-path"
        Goto check_done
      ${EndIf}
    ${EndIf}
    ${GetParent} $0 $1
    ${If} $1 == ""
    ${OrIf} $1 == $0
    ${OrIf} $1 == $2
    ${OrIf} $1 == "$2\"
      Goto check_done
    ${EndIf}
    StrCpy $0 $1
    StrCpy $4 "directory"
    Goto check_loop
  check_done:
  Pop $R7
  Pop $4
  Pop $3
  Pop $2
  Pop $1
  Pop $0
FunctionEnd
!macroend

!insertmacro NIBI_DEFINE_CHECK_OWNED_PATH ""
!insertmacro NIBI_DEFINE_CHECK_OWNED_PATH "un."

; ── 所有权清单清理（仅删除清单声明的相对路径，逐级拒绝祖先 junction 与叶目录）──

Function NibiOwnedCleanup
  !insertmacro NIBI_LOG "cleanup-started"
  IfFileExists "$INSTDIR\${NIBI_INSTALL_MANIFEST_NAME}" has_manifest
    !insertmacro NIBI_LOG "cleanup-skipped reason=manifest-missing action=preserve"
    Return
  has_manifest:
  ClearErrors
  FileOpen $R0 "$INSTDIR\${NIBI_INSTALL_MANIFEST_NAME}" r
  IfErrors bad_manifest
  loop_read:
    ClearErrors
    FileRead $R0 $R1
    IfErrors end_read
    ; 去除尾部 CR/LF
    StrCpy $R2 $R1 "" -2
    ${If} $R2 == "$\r$\n"
      StrCpy $R1 $R1 -2
    ${Else}
      StrCpy $R2 $R1 "" -1
      ${If} $R2 == "$\n"
      ${OrIf} $R2 == "$\r"
        StrCpy $R1 $R1 -1
      ${EndIf}
    ${EndIf}
    ${If} $R1 == ""
      Goto loop_read
    ${EndIf}
    ; 拒绝绝对路径、正斜杠、驱动器冒号与 .. 越界
    StrCpy $R3 $R1 1
    ${If} $R3 == "\"
    ${OrIf} $R3 == "/"
      Goto bad_entry
    ${EndIf}
    ${StrStr} $R4 $R1 ".."
    ${If} $R4 != ""
      Goto bad_entry
    ${EndIf}
    ${StrStr} $R4 $R1 ":"
    ${If} $R4 != ""
      Goto bad_entry
    ${EndIf}
    ${StrStr} $R4 $R1 "/"
    ${If} $R4 != ""
      Goto bad_entry
    ${EndIf}

    ; 逐级检查目标及所有祖先目录的 reparse point 与叶节点类型
    StrCpy $R5 "$INSTDIR\$R1"
    Call NibiCheckOwnedPath
    ${If} $R8 == "reparse-point"
      FileClose $R0
      !insertmacro NIBI_LOG "cleanup-failed reason=reparse-point"
      SetErrorLevel 2
      MessageBox MB_ICONSTOP|MB_OK "Update cleanup blocked: unsafe reparse point in installation directory." /SD IDOK
      Abort
    ${EndIf}
    ${If} $R8 == "unsafe-path"
      FileClose $R0
      !insertmacro NIBI_LOG "cleanup-failed reason=unsafe-path"
      SetErrorLevel 2
      MessageBox MB_ICONSTOP|MB_OK "Update cleanup blocked: unsafe path in installation directory." /SD IDOK
      Abort
    ${EndIf}
    ${If} $R8 == "present"
      ClearErrors
      Delete "$R5"
      IfErrors delete_failed
    ${EndIf}
    Goto loop_read

  delete_failed:
    FileClose $R0
    !insertmacro NIBI_LOG "cleanup-failed reason=permission-or-file-locked"
    SetErrorLevel 2
    MessageBox MB_ICONSTOP|MB_OK "Update cleanup failed: a file is locked or lacks write permissions. Close NIBI and retry." /SD IDOK
    Abort

  bad_entry:
    FileClose $R0
    !insertmacro NIBI_LOG "cleanup-failed reason=invalid-manifest-entry"
    SetErrorLevel 2
    MessageBox MB_ICONSTOP|MB_OK "Update cleanup aborted due to an invalid ownership manifest entry." /SD IDOK
    Abort

  bad_manifest:
    !insertmacro NIBI_LOG "cleanup-failed reason=manifest-unreadable"
    SetErrorLevel 2
    MessageBox MB_ICONSTOP|MB_OK "Update cleanup failed: could not read installation ownership manifest." /SD IDOK
    Abort

  end_read:
    FileClose $R0
    Delete "$INSTDIR\${NIBI_INSTALL_MANIFEST_NAME}"
    !insertmacro NIBI_LOG "cleanup-completed"
FunctionEnd

; ── 主安装段 ───────────────────────────────────────────────────────────────────

Section "Install"
  SetDetailsPrint listonly

  ; 记录覆盖安装前安装状态与快捷方式存在状态：无论是自动更新还是手动覆盖安装，
  ; 都尊重用户主动删除的快捷方式，不偷偷重建。
  StrCpy $NibiIsExistingInstall "0"
  StrCpy $NibiHadStartMenuShortcut "0"
  StrCpy $NibiHadDesktopShortcut "0"
  IfFileExists "$INSTDIR\${NIBI_EXE_NAME}" 0 +2
    StrCpy $NibiIsExistingInstall "1"
  IfFileExists "$SMPROGRAMS\${NIBI_PRODUCT_NAME}.lnk" 0 +2
    StrCpy $NibiHadStartMenuShortcut "1"
  IfFileExists "$DESKTOP\${NIBI_PRODUCT_NAME}.lnk" 0 +2
    StrCpy $NibiHadDesktopShortcut "1"

  ; 覆盖安装时先按所有权清单清理旧版本声明文件，保留用户无关文件。
  ${If} $NibiIsExistingInstall == "1"
    Call NibiOwnedCleanup
  ${EndIf}

  !insertmacro NIBI_LOG "extract-started"
  SetOutPath "$INSTDIR"
  File /r "${NIBI_STAGE_DIR}\*.*"
  !insertmacro NIBI_LOG "extract-completed"

  !insertmacro NIBI_LOG "shortcuts-started"
  ${If} $NibiIsUpdate == "0"
  ${AndIf} $NibiIsExistingInstall == "0"
    CreateShortcut "$SMPROGRAMS\${NIBI_PRODUCT_NAME}.lnk" "$INSTDIR\${NIBI_EXE_NAME}"
    CreateShortcut "$DESKTOP\${NIBI_PRODUCT_NAME}.lnk" "$INSTDIR\${NIBI_EXE_NAME}"
  ${Else}
    ; 更新或手动覆盖重装时仅原位修复已存在的快捷方式，不重建用户删除的快捷方式。
    ${If} $NibiHadStartMenuShortcut == "1"
      CreateShortcut "$SMPROGRAMS\${NIBI_PRODUCT_NAME}.lnk" "$INSTDIR\${NIBI_EXE_NAME}"
    ${EndIf}
    ${If} $NibiHadDesktopShortcut == "1"
      CreateShortcut "$DESKTOP\${NIBI_PRODUCT_NAME}.lnk" "$INSTDIR\${NIBI_EXE_NAME}"
    ${EndIf}
  ${EndIf}
  ; 通知 Windows Shell 刷新快捷方式缓存（SHCNE_ASSOCCHANGED = 0x08000000）
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
  !insertmacro NIBI_LOG "shortcuts-completed"

  !insertmacro NIBI_LOG "install-finalization-started"
  ; 注册卸载信息与 AUMID
  WriteRegStr HKCU "Software\${NIBI_PRODUCT_NAME}" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "Software\${NIBI_PRODUCT_NAME}" "Version" "${NIBI_VERSION}"
  WriteRegStr HKCU "Software\${NIBI_PRODUCT_NAME}" "AppUserModelId" "${NIBI_AUMID}"

  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${NIBI_AUMID}" "DisplayName" "${NIBI_PRODUCT_NAME}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${NIBI_AUMID}" "DisplayVersion" "${NIBI_VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${NIBI_AUMID}" "Publisher" "NIBI Contributors"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${NIBI_AUMID}" "URLInfoAbout" "https://github.com/Ebonyhtx/nibi-client"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${NIBI_AUMID}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${NIBI_AUMID}" "DisplayIcon" "$INSTDIR\${NIBI_EXE_NAME}"
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${NIBI_AUMID}" "NoModify" 1
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${NIBI_AUMID}" "NoRepair" 1

  ; 注册 nibi:// 深链协议（对齐 docs/desktop/gpui-shell-launch.md §3）
  WriteRegStr HKCU "Software\Classes\nibi" "" "URL:nibi Protocol"
  WriteRegStr HKCU "Software\Classes\nibi" "URL Protocol" ""
  WriteRegStr HKCU "Software\Classes\nibi\DefaultIcon" "" '"$INSTDIR\${NIBI_EXE_NAME}",0'
  WriteRegStr HKCU "Software\Classes\nibi\shell\open\command" "" '"$INSTDIR\${NIBI_EXE_NAME}" --open-url "%1"'

  ; 注册文件夹右键「Open in NIBI」
  WriteRegStr HKCU "Software\Classes\Directory\shell\NIBI.OpenInNIBI" "" "Open in ${NIBI_PRODUCT_NAME}"
  WriteRegStr HKCU "Software\Classes\Directory\shell\NIBI.OpenInNIBI" "Icon" "$INSTDIR\${NIBI_EXE_NAME}"
  WriteRegStr HKCU "Software\Classes\Directory\shell\NIBI.OpenInNIBI\command" "" '"$INSTDIR\${NIBI_EXE_NAME}" --open-workspace "%1"'
  WriteRegStr HKCU "Software\Classes\Drive\shell\NIBI.OpenInNIBI" "" "Open in ${NIBI_PRODUCT_NAME}"
  WriteRegStr HKCU "Software\Classes\Drive\shell\NIBI.OpenInNIBI" "Icon" "$INSTDIR\${NIBI_EXE_NAME}"
  WriteRegStr HKCU "Software\Classes\Drive\shell\NIBI.OpenInNIBI\command" "" '"$INSTDIR\${NIBI_EXE_NAME}" --open-workspace "%1"'

  WriteUninstaller "$INSTDIR\Uninstall.exe"
  !insertmacro NIBI_LOG "install-completed"

  ; 静默更新（/S --updated）完成后自动拉起新版本应用。
  IfSilent 0 done_section
    ${If} $NibiIsUpdate == "1"
      Exec '"$INSTDIR\${NIBI_EXE_NAME}"'
    ${EndIf}
  done_section:
SectionEnd

; ── 卸载所有权清理（仅删除清单内安全文件与空目录，逐级校验祖先 reparse point，绝不 RMDir /r）──

Function un.NibiOwnedCleanup
  !insertmacro NIBI_UNLOG "cleanup-started"
  IfFileExists "$INSTDIR\${NIBI_INSTALL_MANIFEST_NAME}" un_has_manifest
    ; 无清单时只删除已知应用主文件，不动用户无关文件。
    Delete "$INSTDIR\${NIBI_EXE_NAME}"
    Delete "$INSTDIR\resources\rust-kernel\nibi-rs.exe"
    Delete "$INSTDIR\resources\rust-kernel\LICENSE"
    Delete "$INSTDIR\resources\rust-kernel\THIRD-PARTY-NOTICES.txt"
    Delete "$INSTDIR\resources\nibi\nibi.cjs"
    !insertmacro NIBI_UNLOG "cleanup-completed mode=fallback-known-files"
    Return
  un_has_manifest:
  ClearErrors
  FileOpen $R0 "$INSTDIR\${NIBI_INSTALL_MANIFEST_NAME}" r
  IfErrors un_done_manifest
  un_loop:
    ClearErrors
    FileRead $R0 $R1
    IfErrors un_end_read
    StrCpy $R2 $R1 "" -2
    ${If} $R2 == "$\r$\n"
      StrCpy $R1 $R1 -2
    ${Else}
      StrCpy $R2 $R1 "" -1
      ${If} $R2 == "$\n"
      ${OrIf} $R2 == "$\r"
        StrCpy $R1 $R1 -1
      ${EndIf}
    ${EndIf}
    ${If} $R1 == ""
      Goto un_loop
    ${EndIf}
    StrCpy $R3 $R1 1
    ${If} $R3 == "\"
    ${OrIf} $R3 == "/"
      Goto un_loop
    ${EndIf}
    ${UnStrStr} $R4 $R1 ".."
    ${If} $R4 != ""
      Goto un_loop
    ${EndIf}
    ${UnStrStr} $R4 $R1 ":"
    ${If} $R4 != ""
      Goto un_loop
    ${EndIf}
    ${UnStrStr} $R4 $R1 "/"
    ${If} $R4 != ""
      Goto un_loop
    ${EndIf}
    StrCpy $R5 "$INSTDIR\$R1"
    Call un.NibiCheckOwnedPath
    ${If} $R8 == "present"
      Delete "$R5"
    ${ElseIf} $R8 == "reparse-point"
      !insertmacro NIBI_UNLOG "cleanup-skipped reason=reparse-point"
    ${ElseIf} $R8 == "unsafe-path"
      !insertmacro NIBI_UNLOG "cleanup-skipped reason=unsafe-path"
    ${EndIf}
    Goto un_loop
  un_end_read:
    FileClose $R0
    Delete "$INSTDIR\${NIBI_INSTALL_MANIFEST_NAME}"
  un_done_manifest:
    !insertmacro NIBI_UNLOG "cleanup-completed"
FunctionEnd

; ── 卸载段 ─────────────────────────────────────────────────────────────────────

Section "Uninstall"
  !insertmacro NIBI_UNLOG "uninstall-started"
  Delete "$SMPROGRAMS\${NIBI_PRODUCT_NAME}.lnk"
  Delete "$DESKTOP\${NIBI_PRODUCT_NAME}.lnk"
  DeleteRegKey HKCU "Software\Classes\nibi"
  DeleteRegKey HKCU "Software\Classes\Directory\shell\NIBI.OpenInNIBI"
  DeleteRegKey HKCU "Software\Classes\Drive\shell\NIBI.OpenInNIBI"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${NIBI_AUMID}"
  DeleteRegKey HKCU "Software\${NIBI_PRODUCT_NAME}"
  Delete "$INSTDIR\Uninstall.exe"
  Call un.NibiOwnedCleanup
  ; 仅清理空目录，保留任何用户自建文件或子目录。
  RMDir "$INSTDIR\resources\rust-kernel"
  RMDir "$INSTDIR\resources\nibi"
  RMDir "$INSTDIR\resources"
  RMDir "$INSTDIR"
  !insertmacro NIBI_UNLOG "uninstall-completed"
SectionEnd
