!include nsDialogs.nsh
!include FileFunc.nsh

!ifndef NIBI_INSTALLER_DEFAULT_LOG_PATH
  !define NIBI_INSTALLER_DEFAULT_LOG_PATH "$TEMP\NIBI-installer.log"
!endif
!ifndef NIBI_INSTALLER_ELEVATED_LOG_PATH
  !define NIBI_INSTALLER_ELEVATED_LOG_PATH "$WINDIR\Logs\NIBI-installer.log"
!endif
!ifndef NIBI_INSTALLER_IS_ELEVATED_INNER
  ; 修复原因：来源只在测试夹具模拟内层，正式默认恒假会让提权进程继续使用调用方 /LOG。
  ; 使用 electron-builder 同一 UAC 判据；隔离夹具仍可显式替换，不改变真正的提权流程。
  !include UAC.nsh
  !define NIBI_INSTALLER_IS_ELEVATED_INNER `${UAC_IsInnerInstance}`
!endif

!ifndef NIBI_INSTALL_MANIFEST_NAME
  !define NIBI_INSTALL_MANIFEST_NAME ".nibi-install-manifest"
!endif

; 安装/更新前只按完整可执行路径清理旧进程。helper 随上一版本安装在
; resources/tools/runtime-host；首次从旧版本升级时可能尚不存在。
!ifndef NIBI_INSTALLER_PROCESS_HELPER_RELATIVE
  !define NIBI_INSTALLER_PROCESS_HELPER_RELATIVE "resources\tools\runtime-host\nibi-installer-process-helper.exe"
!endif
!ifndef NIBI_INSTALLER_PROCESS_CLEANUP_WAIT_MS
  !define NIBI_INSTALLER_PROCESS_CLEANUP_WAIT_MS 5000
!endif
!ifndef NIBI_INSTALLER_PROCESS_CLEANUP_TIMEOUT_MS
  !define NIBI_INSTALLER_PROCESS_CLEANUP_TIMEOUT_MS 15000
!endif

!ifndef NIBI_UNINSTALLER_LOG_PATH
  !define NIBI_UNINSTALLER_LOG_PATH "$TEMP\NIBI-uninstaller.log"
!endif
!ifndef NIBI_UNINSTALLER_FUNCTION_PREFIX
  !define NIBI_UNINSTALLER_FUNCTION_PREFIX "un."
!endif

!ifdef BUILD_UNINSTALLER
  Var NibiUninstallerLogUnavailable

  ; 卸载器只在更新时删除旧文件；单独记录清理阶段，避免外层把权限/空间错误误报成应用仍在运行。
  !macro NibiReportUninstallerStage MESSAGE
    DetailPrint "NIBI: ${MESSAGE}"
    Push "${MESSAGE}"
    Call ${NIBI_UNINSTALLER_FUNCTION_PREFIX}NibiWriteUninstallerLog
  !macroend

  Function ${NIBI_UNINSTALLER_FUNCTION_PREFIX}NibiWriteUninstallerLog
    Exch $R9
    Push $R0
    Push $R1
    Push $R2

    StrCmp $NibiUninstallerLogUnavailable "1" nibiUninstallerLogDone
    ClearErrors
    FileOpen $R1 "${NIBI_UNINSTALLER_LOG_PATH}" a
    IfErrors nibiUninstallerLogFailed nibiUninstallerLogWrite
    nibiUninstallerLogWrite:
      System::Call "kernel32::GetCurrentProcessId() i.R0"
      FileSeek $R1 0 END
      FileWrite $R1 "[pid=$R0] $R9$\r$\n"
      FileClose $R1
      Goto nibiUninstallerLogDone
    nibiUninstallerLogFailed:
      ; 日志不可写不应改变卸载结果，保留原始清理错误供外层处理。
      StrCpy $NibiUninstallerLogUnavailable "1"
      ClearErrors
    nibiUninstallerLogDone:
      Pop $R2
      Pop $R1
      Pop $R0
      Pop $R9
  FunctionEnd

  !macro customRemoveFilesDiagnosticsStart
    !insertmacro NibiReportUninstallerStage "cleanup-started"
  !macroend

  !macro customRemoveFilesDiagnosticsComplete
    !insertmacro NibiReportUninstallerStage "cleanup-completed"
  !macroend
  ; $R1 为清单相对路径；$R3 返回 present、missing 或失败原因，$R2 为 Win32 错误码。
  Function ${NIBI_UNINSTALLER_FUNCTION_PREFIX}NibiCheckOwnedPath
    StrCpy $R3 "invalid-path"
    StrCpy $R2 0
    StrCpy $0 $R1 1
    StrCmp $0 "" nibiCheckPathDone
    StrCmp $0 "\" nibiCheckPathDone
    StrCpy $1 0
    StrCpy $3 ""
    nibiCheckPathChar:
      StrCpy $0 $R1 1 $1
      StrCmp $0 "" nibiCheckPathEndComponent
      StrCmp $0 ":" nibiCheckPathDone
      StrCmp $0 "/" nibiCheckPathDone
      StrCmp $0 "*" nibiCheckPathDone
      StrCmp $0 "?" nibiCheckPathDone
      StrCmp $0 '"' nibiCheckPathDone
      StrCmp $0 "<" nibiCheckPathDone
      StrCmp $0 ">" nibiCheckPathDone
      StrCmp $0 "|" nibiCheckPathDone
      StrCmp $0 "$\r" nibiCheckPathDone
      StrCmp $0 "$\n" nibiCheckPathDone
      StrCmp $0 "$\t" nibiCheckPathDone
      StrCmp $0 "\" 0 nibiCheckPathAdvance
    nibiCheckPathEndComponent:
      StrCmp $3 "." nibiCheckPathDone
      StrCmp $3 " " nibiCheckPathDone
      StrCmp $3 "\" nibiCheckPathDone
      StrCmp $0 "" nibiCheckPathAbsolute
    nibiCheckPathAdvance:
      StrCpy $3 $0
      IntOp $1 $1 + 1
      Goto nibiCheckPathChar
    nibiCheckPathAbsolute:
      StrCpy $0 "$INSTDIR\$R1"
      StrLen $1 $INSTDIR
      StrLen $3 $R1
      IntOp $1 $1 + $3
      IntOp $1 $1 + 1
      StrLen $3 $0
      StrCmp $1 $3 0 nibiCheckPathDone
      ; GetFullPathName 会因已被删除的条目失败；用字面组件约束路径，再检查实际属性。
      ; 逐级检查实际属性，防止词法上在树内、实际却经过 junction 的路径被清理。
      ${GetRoot} $0 $2
      StrCmp $2 "" nibiCheckPathDone
      StrCpy $R3 "present"
      StrCpy $4 "file"
    nibiCheckPathAttributes:
      System::Call 'kernel32::GetFileAttributesW(w r0) i.r1 ?e'
      Pop $R2
      ${If} $1 == -1
        ${If} $R2 != 2
        ${AndIf} $R2 != 3
          StrCpy $R3 "unsafe-path"
          Goto nibiCheckPathDone
        ${EndIf}
        ${If} $4 == "file"
          StrCpy $R3 "missing"
        ${EndIf}
      ${Else}
        IntOp $3 $1 & 0x400
        ${If} $3 != 0
          StrCpy $R3 "reparse-point"
          Goto nibiCheckPathDone
        ${EndIf}
        IntOp $3 $1 & 0x10
        ${If} $4 == "file"
        ${AndIf} $3 != 0
          StrCpy $R3 "unsafe-path"
          Goto nibiCheckPathDone
        ${EndIf}
      ${EndIf}
      ${GetParent} $0 $1
      StrCmp $1 "" nibiCheckPathDone
      StrCmp $1 $0 nibiCheckPathDone
      ; 路径根以上没有安装目录；不能把裸盘符当成当前驱动器目录读取。
      StrCmp $1 $2 nibiCheckPathDone
      StrCmp $1 "$2\" nibiCheckPathDone
      StrCpy $0 $1
      StrCpy $4 "directory"
      Goto nibiCheckPathAttributes
    nibiCheckPathDone:
  FunctionEnd

  Var NibiOwnedCleanupIsUpdate

  !macro customRemoveFiles
    ; 修复：electron-builder 的 isUpdated 会覆盖 $R9；先保存模式，随后 $R9 专用于清单解码缓冲区。
    StrCpy $NibiOwnedCleanupIsUpdate "0"
    ${if} ${isUpdated}
      StrCpy $NibiOwnedCleanupIsUpdate "1"
    ${endIf}
    ${if} $NibiOwnedCleanupIsUpdate == "0"
      SetOutPath $TEMP
    ${endIf}
    !insertmacro customRemoveFilesDiagnosticsStart
    StrCpy $R0 ""
    StrCpy $R4 "validate"
    StrCpy $R8 0
    StrCpy $R9 0
    StrCpy $R1 "${NIBI_INSTALL_MANIFEST_NAME}"
    StrCpy $R5 0
    ClearErrors
    GetFullPathName $0 "$INSTDIR"
    IfErrors nibiOwnedBadManifest
    StrCmp $0 "$INSTDIR" 0 nibiOwnedBadManifest
    ${GetRoot} "$INSTDIR" $0
    StrCmp $0 "" nibiOwnedBadManifest
    StrCmp $0 "$INSTDIR" nibiOwnedBadManifest
    StrCmp "$0\" "$INSTDIR" nibiOwnedBadManifest
    StrCpy $0 $INSTDIR 1 -1
    StrCmp $0 "\" nibiOwnedBadManifest
    Call ${NIBI_UNINSTALLER_FUNCTION_PREFIX}NibiCheckOwnedPath
    ${If} $R3 == "missing"
      ${if} $NibiOwnedCleanupIsUpdate == "1"
        ; 仅确实缺少清单时保留历史安装的兼容行为。
        !insertmacro NibiReportUninstallerStage "cleanup-skipped reason=manifest-missing action=preserve"
        Goto nibiOwnedCleanupComplete
      ${endIf}
      StrCpy $R3 "manifest-missing"
    ${EndIf}
    StrCmp $R3 "present" 0 nibiOwnedCleanupFailed
    ; 两遍共用同一个只读句柄；只共享读访问，防止验证后清单被修改或替换。
    System::Call 'kernel32::CreateFileW(w "$INSTDIR\$R1", i 0x80000000, i 1, p 0, i 3, i 0, p 0) p.r0 ?e'
    Pop $R2
    ${If} $0 == -1
      Goto nibiOwnedBadManifestWithError
    ${EndIf}
    StrCpy $R0 $0
    ClearErrors
    FileSeek $R0 0 END $R6
    IfErrors nibiOwnedBadManifest
    IntOp $0 ${NSIS_MAX_STRLEN} * 4
    System::Alloc $0
    Pop $R8
    IntOp $0 ${NSIS_MAX_STRLEN} * 2
    System::Alloc $0
    Pop $R9
    ${If} $R8 == 0
    ${OrIf} $R9 == 0
      Goto nibiOwnedBadManifest
    ${EndIf}
    StrCpy $R5 ""
    StrCpy $R7 0

    ; 修复：旧更新边读边删并跳过坏条目，可能带着部分清理的旧版本继续安装。
    ; 两种模式都完整校验后才删除；只有普通卸载会再移除空目录和卸载元数据。
    nibiOwnedPass:
      ClearErrors
      FileSeek $R0 0 SET
      IfErrors nibiOwnedBadManifest
    nibiOwnedRead:
      ClearErrors
      FileSeek $R0 0 CUR $5
      IfErrors nibiOwnedBadManifest
      FileRead $R0 $R1
      IfErrors nibiOwnedEndPass
      FileSeek $R0 0 CUR $6
      IfErrors nibiOwnedBadManifest
      ; FileRead 按系统代码页解码，只用它定位行尾，再按打包约定解码原始 UTF-8 字节。
      IntOp $6 $6 - $5
      IntOp $0 ${NSIS_MAX_STRLEN} * 4
      ${If} $6 < 3
      ${OrIf} $6 > $0
        Goto nibiOwnedBadManifest
      ${EndIf}
      FileSeek $R0 $5 SET
      IfErrors nibiOwnedBadManifest
      System::Call 'kernel32::ReadFile(p R0, p R8, i r6, *i .r5, p 0) i.r0'
      StrCmp $0 0 nibiOwnedBadManifest
      StrCmp $5 $6 0 nibiOwnedBadManifest
      IntOp $0 ${NSIS_MAX_STRLEN} - 1
      System::Call 'kernel32::MultiByteToWideChar(i 65001, i 8, p R8, i r6, p R9, i r0) i.r5'
      StrCmp $5 0 nibiOwnedBadManifest
      IntOp $6 $5 * 2
      IntOp $6 $R9 + $6
      System::Call '*$6(&i2 0)'
      System::Call '*$R9(&w${NSIS_MAX_STRLEN} .R1)'
      StrLen $0 $R1
      StrCmp $0 $5 0 nibiOwnedBadManifest
      StrCpy $0 $R1 2 -2
      StrCmp $0 "$\r$\n" 0 nibiOwnedBadManifest
      StrCpy $R1 $R1 -2
      Call ${NIBI_UNINSTALLER_FUNCTION_PREFIX}NibiCheckOwnedPath
      StrCmp $R3 "present" nibiOwnedChecked
      StrCmp $R3 "missing" 0 nibiOwnedCleanupFailed
    nibiOwnedChecked:
      StrCmp $R1 "${APP_EXECUTABLE_FILENAME}" 0 +2
      StrCpy $R5 "1"
      ; 卸载入口和清单留到最后；受管文件失败时用户可以重试。
      StrCmp $R1 "${UNINSTALL_FILENAME}" nibiOwnedRead
      StrCmp $R1 "${NIBI_INSTALL_MANIFEST_NAME}" nibiOwnedRead
      StrCmp $R4 "validate" nibiOwnedRead
      StrCmp $R4 "prune" nibiOwnedPrune
      StrCmp $R3 "missing" nibiOwnedRead
      !insertmacro NibiReportUninstallerStage "cleanup-file path=$R1"
      ${if} $NibiOwnedCleanupIsUpdate == "1"
        ; 条目已拒绝通配符；保留更新时 NSIS 对只读受管文件的删除行为。
        ClearErrors
        Delete "$INSTDIR\$R1"
        IfErrors 0 nibiOwnedRead
        System::Call 'kernel32::GetLastError() i.R2'
        Goto nibiOwnedDeleteFailed
      ${endIf}
      System::Call 'kernel32::DeleteFileW(w "$INSTDIR\$R1") i.r0 ?e'
      Pop $R2
      StrCmp $0 0 nibiOwnedDeleteFailed
      Goto nibiOwnedRead
    nibiOwnedPrune:
      StrCpy $0 "$INSTDIR\$R1"
    nibiOwnedPruneParent:
      ${GetParent} $0 $1
      StrCmp $1 "" nibiOwnedRead
      StrCmp $1 "$INSTDIR" nibiOwnedRead
      RMDir "$1"
      StrCpy $0 $1
      Goto nibiOwnedPruneParent
    nibiOwnedEndPass:
      ClearErrors
      FileSeek $R0 0 CUR $0
      IfErrors nibiOwnedBadManifest
      StrCmp $0 $R6 0 nibiOwnedBadManifest
      ${If} $R4 == "validate"
        StrCmp $R5 "1" 0 nibiOwnedBadManifest
        ${if} $NibiOwnedCleanupIsUpdate == "1"
          StrCpy $R4 "delete"
          Goto nibiOwnedPass
        ${endIf}
        Goto nibiOwnedArtifact
      ${ElseIf} $R4 == "delete"
        ${if} $NibiOwnedCleanupIsUpdate == "0"
          StrCpy $R4 "prune"
          Goto nibiOwnedPass
        ${endIf}
      ${EndIf}
      FileClose $R0
      StrCpy $R0 ""
      System::Free $R8
      System::Free $R9
      StrCpy $R8 0
      StrCpy $R9 0
      StrCpy $R5 0
      ${if} $NibiOwnedCleanupIsUpdate == "1"
        Goto nibiOwnedCleanupComplete
      ${endIf}

      ; 这些名称由 NSIS 在打包清单生成后写入安装树，不扫描其余内容。
    nibiOwnedArtifact:
      ${Select} $R7
        ${Case} 0
          StrCpy $R1 "uninstallerIcon.ico"
        ${Case} 1
          StrCpy $R1 "resources\elevate.exe"
        ${Case} 2
          StrCpy $R1 "${NIBI_INSTALL_MANIFEST_NAME}"
        ${Case} 3
          StrCpy $R1 "${UNINSTALL_FILENAME}"
        ${Default}
          ${If} $R4 == "validate"
            StrCpy $R7 0
            StrCpy $R4 "delete"
            Goto nibiOwnedPass
          ${EndIf}
          Goto nibiOwnedCleanupDone
      ${EndSelect}
      Call ${NIBI_UNINSTALLER_FUNCTION_PREFIX}NibiCheckOwnedPath
      StrCmp $R3 "missing" nibiOwnedNextArtifact
      StrCmp $R3 "present" 0 nibiOwnedCleanupFailed
      StrCmp $R4 "validate" nibiOwnedNextArtifact
      ${If} $R7 == 2
        ; 卸载器自身可能仍被占用；先备份小型清单，失败时保留原卸载入口可重试。
        InitPluginsDir
        System::Call 'kernel32::CopyFileW(w "$INSTDIR\$R1", w "$PLUGINSDIR\$R1", i 1) i.r0 ?e'
        Pop $R2
        ${If} $0 == 0
          StrCpy $R3 "manifest-copy-failed"
          Goto nibiOwnedCleanupFailed
        ${EndIf}
      ${EndIf}
      System::Call 'kernel32::DeleteFileW(w "$INSTDIR\$R1") i.r0 ?e'
      Pop $R2
      StrCmp $0 0 nibiOwnedDeleteFailed
      ${If} $R7 == 2
        StrCpy $R5 1
      ${EndIf}
    nibiOwnedNextArtifact:
      ${If} $R4 != "validate"
      ${AndIf} $R7 == 1
        ; 只有已通过文件/父路径检查才尝试移除该目录；非空属于正常情况。
        RMDir "$INSTDIR\resources"
      ${EndIf}
      IntOp $R7 $R7 + 1
      Goto nibiOwnedArtifact
    nibiOwnedDeleteFailed:
      StrCpy $R3 "delete-failed"
      Goto nibiOwnedCleanupFailed
    nibiOwnedBadManifest:
      StrCpy $R2 0
    nibiOwnedBadManifestWithError:
      StrCpy $R3 "invalid-manifest"
    nibiOwnedCleanupFailed:
      ${if} $NibiOwnedCleanupIsUpdate == "1"
      ${andIf} $R4 == "validate"
        StrCpy $R3 "invalid-manifest"
      ${endIf}
      ${If} $R0 != ""
        FileClose $R0
      ${EndIf}
      ${If} $R8 != 0
        System::Free $R8
      ${EndIf}
      ${If} $R9 != 0
        System::Free $R9
      ${EndIf}
      !insertmacro NibiReportUninstallerStage "cleanup-failed reason=$R3 path=$R1 win32-error=$R2"
      ${If} $R4 == "prune"
      ${AndIf} $R5 == 1
        ; 保留失败路径的诊断；仅在原路径仍安全且缺失时恢复清单。
        Push $R1
        Push $R2
        Push $R3
        StrCpy $R1 "${NIBI_INSTALL_MANIFEST_NAME}"
        Call ${NIBI_UNINSTALLER_FUNCTION_PREFIX}NibiCheckOwnedPath
        ${If} $R3 == "missing"
          System::Call 'kernel32::CopyFileW(w "$PLUGINSDIR\$R1", w "$INSTDIR\$R1", i 1) i.r0 ?e'
          Pop $R2
          ${If} $0 == 0
            !insertmacro NibiReportUninstallerStage "cleanup-manifest-restore-failed win32-error=$R2"
          ${EndIf}
        ${ElseIf} $R3 != "present"
          !insertmacro NibiReportUninstallerStage "cleanup-manifest-restore-failed reason=$R3"
        ${EndIf}
        Pop $R3
        Pop $R2
        Pop $R1
      ${EndIf}
      SetErrorLevel 2
      ${If} $LANGUAGE == 2052
        Abort "无法安全卸载 NIBI：$R1（$R3，Win32 错误 $R2）"
      ${Else}
        Abort "NIBI could not uninstall safely: $R1 ($R3, Win32 error $R2)"
      ${EndIf}
    nibiOwnedCleanupDone:
      RMDir "$INSTDIR"
    nibiOwnedCleanupComplete:
      ClearErrors
      !insertmacro customRemoveFilesDiagnosticsComplete
  !macroend
!endif


!ifndef BUILD_UNINSTALLER
  Var NibiInstallerLogPath
  Var NibiInstallerLogUnavailable
  Var NibiInstallerProcessRole
  Var NibiInstallerProcessHelperPath
  Var NibiUninstallerDetailsUnavailable
  Var NibiPreviousUninstallerSupportsManifest

  ; 详情面板和文件日志共用同一条阶段事件，避免静默安装丢失关键上下文。
  !macro NibiReportInstallerStage MESSAGE
    SetDetailsPrint listonly
    DetailPrint "NIBI: ${MESSAGE}"
    Push "${MESSAGE}"
    Call NibiWriteInstallerLog
  !macroend

  Function NibiWriteInstallerLog
    Exch $R9
    Push $R0
    Push $R1
    Push $R2

    StrCmp $NibiInstallerLogPath "" nibiInstallerLogDone
    StrCmp $NibiInstallerLogUnavailable "1" nibiInstallerLogDone
    StrCpy $R2 0
    nibiInstallerLogOpen:
      ClearErrors
      FileOpen $R1 $NibiInstallerLogPath a
      IfErrors nibiInstallerLogRetry nibiInstallerLogWrite
    nibiInstallerLogRetry:
      IntOp $R2 $R2 + 1
      IntCmp $R2 3 nibiInstallerLogFailed nibiInstallerLogWait nibiInstallerLogFailed
    nibiInstallerLogWait:
      Sleep 50
      Goto nibiInstallerLogOpen
    nibiInstallerLogWrite:
      System::Call "kernel32::GetCurrentProcessId() i.R0"
      FileSeek $R1 0 END
      FileWrite $R1 "[pid=$R0] $R9$\r$\n"
      FileClose $R1
      Goto nibiInstallerLogDone
    nibiInstallerLogFailed:
      StrCpy $NibiInstallerLogUnavailable "1"
      ClearErrors
    nibiInstallerLogDone:
      Pop $R2
      Pop $R1
      Pop $R0
      Pop $R9
  FunctionEnd

  Function NibiResetUninstallerLog
    StrCpy $NibiUninstallerDetailsUnavailable ""
    ClearErrors
    FileOpen $R0 "${NIBI_UNINSTALLER_LOG_PATH}" w
    IfErrors nibiUninstallerDetailsResetFailed nibiUninstallerDetailsResetSucceeded
    nibiUninstallerDetailsResetSucceeded:
      FileClose $R0
      Goto nibiUninstallerDetailsResetDone
    nibiUninstallerDetailsResetFailed:
      ; 外层详情不能读取旧卸载器日志时仍继续安装，文件日志和退出码仍是最终依据。
      StrCpy $NibiUninstallerDetailsUnavailable "1"
      ClearErrors
    nibiUninstallerDetailsResetDone:
  FunctionEnd

  Function NibiShowUninstallerCleanupDetails
    Push $R0
    Push $R1
    Push $R2

    StrCmp $NibiUninstallerDetailsUnavailable "1" nibiShowUninstallerDetailsDone
    ClearErrors
    FileOpen $R0 "${NIBI_UNINSTALLER_LOG_PATH}" r
    IfErrors nibiShowUninstallerDetailsDone
    nibiShowUninstallerDetailsRead:
      ClearErrors
      FileRead $R0 $R1
      IfErrors nibiShowUninstallerDetailsClose
      StrCmp $R1 "" nibiShowUninstallerDetailsRead
      SetDetailsPrint listonly
      DetailPrint "NIBI: cleanup-log $R1"
      Goto nibiShowUninstallerDetailsRead
    nibiShowUninstallerDetailsClose:
      FileClose $R0
    nibiShowUninstallerDetailsDone:
      Pop $R2
      Pop $R1
      Pop $R0
  FunctionEnd

  Function NibiTerminateUpdateTargetProcesses
    Push $R0
    Push $R1
    Push $R2

    StrCpy $NibiInstallerProcessHelperPath "$INSTDIR\${NIBI_INSTALLER_PROCESS_HELPER_RELATIVE}"
    IfFileExists "$NibiInstallerProcessHelperPath" 0 nibiProcessCleanupHelperMissing

    !insertmacro NibiReportInstallerStage "process-cleanup-started"
    ; 只传完整可执行路径；helper 用 QueryFullProcessImageNameW 精确比较并复读
    ; creation time，不做命令行、窗口标题或路径子串匹配。
    nsExec::ExecToStack /TIMEOUT=${NIBI_INSTALLER_PROCESS_CLEANUP_TIMEOUT_MS} `"$NibiInstallerProcessHelperPath" --terminate --wait-ms=${NIBI_INSTALLER_PROCESS_CLEANUP_WAIT_MS} --target "$INSTDIR\${PRODUCT_FILENAME}.exe" --target "$INSTDIR\resources\rust-kernel\nibi-rs.exe" --target "$INSTDIR\resources\tools\runtime-host\nibi-runtime-host.exe" --target "$INSTDIR\resources\tools\runtime-host\nibi-installer-process-helper.exe" --target "$INSTDIR\resources\tools\ripgrep\rg.exe" --target "$INSTDIR\resources\tools\ugrep\ugrep.exe"`
    Pop $R0
    Pop $R1
    StrCmp $R0 "0" nibiProcessCleanupSucceeded

    !insertmacro NibiReportInstallerStage "process-cleanup-failed exit=$R0"
    MessageBox MB_OK|MB_ICONSTOP "无法关闭仍占用 NIBI 安装目录的进程（退出码 $R0）。请先退出 NIBI 后重新运行安装程序。日志：$NibiInstallerLogPath" /SD IDOK
    SetErrorLevel 3
    Quit

    nibiProcessCleanupSucceeded:
      !insertmacro NibiReportInstallerStage "process-cleanup-completed"
      Goto nibiProcessCleanupDone

    nibiProcessCleanupHelperMissing:
      ; 唯一允许的降级：旧安装尚未带 helper。electron-builder 后续的
      ; CHECK_APP_RUNNING 仍会执行，并且这里必须留下明确日志。
      !insertmacro NibiReportInstallerStage "process-cleanup-fallback reason=helper-missing"

    nibiProcessCleanupDone:
      Pop $R2
      Pop $R1
      Pop $R0
  FunctionEnd

  !macro preInit
    Call NibiInitializeInstallerLog
  !macroend

  !macro customInit
    Call NibiTerminateUpdateTargetProcesses
    IfSilent nibiInstallerInitSilent nibiInstallerInitInteractive
    nibiInstallerInitSilent:
      !insertmacro NibiReportInstallerStage "installer-initialized mode=silent"
      Goto nibiInstallerInitDone
    nibiInstallerInitInteractive:
      !insertmacro NibiReportInstallerStage "installer-initialized mode=interactive"
    nibiInstallerInitDone:
  !macroend

  ; 这些宏由打包时的 electron-builder installSection.nsh 补丁按安装顺序调用。
  ; 只有阶段 marker 写入详情和日志，解压文件明细由 NSIS 的 File 命令在 listonly 模式输出。
  !macro customInstallSectionStarted
    !insertmacro NibiReportInstallerStage "install-started"
  !macroend

  !macro customInstallCleanupStarted
    Call NibiResetUninstallerLog
    !insertmacro NibiReportInstallerStage "cleanup-started"
  !macroend

  !macro customInstallCleanupCompleted
    !insertmacro NibiReportInstallerStage "cleanup-completed"
    Call NibiShowUninstallerCleanupDetails
  !macroend

  !macro customInstallExtractStarted
    !insertmacro NibiReportInstallerStage "extract-started"
  !macroend

  !macro customInstallExtractCompleted
    !insertmacro NibiReportInstallerStage "extract-completed"
  !macroend

  !macro customInstallShortcutsStarted
    !insertmacro NibiReportInstallerStage "shortcuts-started"
  !macroend

  !macro customInstallShortcutsCompleted
    !insertmacro NibiReportInstallerStage "shortcuts-completed"
  !macroend

  Function NibiDetectPreviousUninstallerCapabilities
    StrCpy $NibiPreviousUninstallerSupportsManifest "0"
    ; manifest 是卸载器能力标记：存在即表示旧卸载器会按清单选择性删除。
    IfFileExists "$INSTDIR\${NIBI_INSTALL_MANIFEST_NAME}" 0 nibiPreviousUninstallerCapabilityCheckNested
      StrCpy $NibiPreviousUninstallerSupportsManifest "1"
      Return

    nibiPreviousUninstallerCapabilityCheckNested:
      ; assisted installer 的目录页会在后续 instfilesPre 才补上 APP_FILENAME 子目录，提前兼容两种形态。
      IfFileExists "$INSTDIR\${APP_FILENAME}\${NIBI_INSTALL_MANIFEST_NAME}" 0 nibiPreviousUninstallerCapabilityDone
        StrCpy $NibiPreviousUninstallerSupportsManifest "1"

    nibiPreviousUninstallerCapabilityDone:
  FunctionEnd

  !macro customUnInstallCheck
    ; handleUninstallResult 会把旧卸载器的退出码放在 $R0；失败时显示清理诊断，
    ; 不再复用 appCannotBeClosed（该文案只适用于进程占用）。
    ${if} $R0 != 0
      ; 修复原因：静默自动更新无人值守，未设置 /SD 的模态框会一直等待用户点击，
      ; 使明确的退出码无法返回 electron-updater。静默时自动采用 IDOK，交互时仍显示提示。
      SetDetailsPrint listonly
      DetailPrint "NIBI: cleanup-failed exit-code=$R0"
      Call NibiShowUninstallerCleanupDetails
      MessageBox MB_OK|MB_ICONSTOP "旧版本清理失败（错误码 $R0）。可能是文件被占用、权限不足或磁盘空间不足。详细日志：${NIBI_UNINSTALLER_LOG_PATH}" /SD IDOK
      SetErrorLevel 2
      Quit
    ${endif}
  !macroend

  !macro customUnInstallCheckCurrentUser
    ; per-machine 安装切换到 HKCU 旧版本时，electron-builder 会走另一条 hook；
    ; 复用同一诊断，避免同一个清理失败因注册表根键不同又退回默认文案。
    !insertmacro customUnInstallCheck
  !macroend
!endif

!define NIBI_INSTALL_DIR_BACK_BUTTON_WIDTH 180

!macro customHeader
  !ifndef BUILD_UNINSTALLER
    ; 修复原因：异步生成的 header 可能先 include 本文件，再注册 UAC 插件目录。
    ; 在 customHeader 展开函数，确保插件已注册；preInit 仍调用同一函数和真实 UAC 判据。
    Function NibiInitializeInstallerLog
      Push $R0
      Push $R1
      Push $R2
      StrCpy $NibiInstallerLogUnavailable ""
      ${If} ${NIBI_INSTALLER_IS_ELEVATED_INNER}
        StrCpy $NibiInstallerProcessRole "elevated-inner"
        StrCpy $NibiInstallerLogPath "${NIBI_INSTALLER_ELEVATED_LOG_PATH}"
      ${Else}
        StrCpy $NibiInstallerProcessRole "outer"
        StrCpy $R0 $CMDLINE
        ClearErrors
        ${GetOptions} $R0 "/LOG=" $R1
        IfErrors nibiInstallerLogUseDefault
        StrCmp $R1 "" nibiInstallerLogUseDefault
        StrCpy $NibiInstallerLogPath $R1
        Goto nibiInstallerLogPathReady
        nibiInstallerLogUseDefault:
          StrCpy $NibiInstallerLogPath "${NIBI_INSTALLER_DEFAULT_LOG_PATH}"
        nibiInstallerLogPathReady:
          ${GetParent} $NibiInstallerLogPath $R2
          StrCmp $R2 "" nibiInstallerLogInitialized
          CreateDirectory "$R2"
      ${EndIf}
      nibiInstallerLogInitialized:
        !insertmacro NibiReportInstallerStage "installer-process-started role=$NibiInstallerProcessRole"
      Pop $R2
      Pop $R1
      Pop $R0
    FunctionEnd

    ; 修复原因：electron-builder 的 common.nsh 先设置 ShowInstDetails nevershow；
    ; hide 在该模板组合下仍可能留下空白列表且没有可展开入口，因此直接常显阶段详情。
    ShowInstDetails show
    !ifdef allowToChangeInstallationDirectory
      ; 修复原因：electron-builder 已在 assistedInstaller.nsh 中用该开关生成安装目录页面，
      ; 但 installUtil.nsh 随后还会用它禁止无 --updated 的手动覆盖保留快捷方式，导致旧卸载器
      ; 调用 UninstShortcut 注销开始菜单固定项。页面生成后撤掉开关，让自动更新和手动覆盖
      ; 在同一安装目录覆盖时都通过 KeepShortcuts 保留同一个 .lnk。
      !undef allowToChangeInstallationDirectory
    !endif
  !endif
!macroend

!ifndef BUILD_UNINSTALLER
  ; 修复原因：electron-builder 会先编译卸载器，但快捷方式目标读取只在安装更新流程中调用。
  ; 若把函数带入卸载器，NSIS 会产生 6010 未引用告警，并在 /WX 下直接中断 Windows CI。
  Function NibiReadShortcutTarget
    Exch $R9
    Push $R1
    Push $R2

    StrCpy $R2 ""
    System::Call 'Kernel32::SetEnvironmentVariableW(w "NIBI_SHORTCUT_PATH", w "$R9") i.R1'
    StrCmp $R1 "0" nibiReadShortcutTargetDone 0

    ; /TIMEOUT 是"卡住就放弃"的上限，不是预期耗时。原值 5000ms 在高负载机器上会被打穿
    ; （实测 GitHub 的 4 核 Windows runner：冷启 PowerShell + `nsExec::ExecToStack`
    ; 取回 stdout 超过 5 秒 → 读到空串 → 安装器误判"读不到快捷方式目标"）。
    ; 真实用户机上同样有慢盘/杀软扫描的长尾，这里放宽到 30s。
    nsExec::ExecToStack /TIMEOUT=30000 `"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -Command "[Console]::Out.Write(([Activator]::CreateInstance([type]::GetTypeFromProgID('WScript.Shell'))).CreateShortcut([Environment]::GetEnvironmentVariable('NIBI_SHORTCUT_PATH')).TargetPath)"`
    Pop $R1
    Pop $R2
    StrCmp $R1 "0" nibiReadShortcutTargetDone 0
    StrCpy $R2 ""

    nibiReadShortcutTargetDone:
      System::Call 'Kernel32::SetEnvironmentVariableW(w "NIBI_SHORTCUT_PATH", p 0) i.R1'
      StrCpy $R9 "$R2"
      Pop $R2
      Pop $R1
      Exch $R9
  FunctionEnd
!endif

!macro NibiRepairShortcutIfNeeded SHORTCUT_PATH LABEL_PREFIX
  ${if} ${FileExists} "${SHORTCUT_PATH}"
    Push "${SHORTCUT_PATH}"
    Call NibiReadShortcutTarget
    Pop $R0
    StrCmp $R0 "$appExe" ${LABEL_PREFIX}Done 0

    ; 修复原因：历史版本可能留下指向已移动 exe 的 .lnk，但无条件覆盖正确快捷方式会让
    ; 部分 Windows 11 丢失“所有应用”索引或用户固定关系，因此只修复目标不一致的项。
    ClearErrors
    CreateShortCut "${SHORTCUT_PATH}" "$appExe" "" "$appExe" 0 "" "" "${APP_DESCRIPTION}"
    IfErrors ${LABEL_PREFIX}Failed ${LABEL_PREFIX}Succeeded
    ${LABEL_PREFIX}Failed:
      DetailPrint "Unable to repair shortcut: ${SHORTCUT_PATH}"
      ClearErrors
      Goto ${LABEL_PREFIX}Done
    ${LABEL_PREFIX}Succeeded:
      WinShell::SetLnkAUMI "${SHORTCUT_PATH}" "${APP_ID}"
      ; 修复后的 .lnk 必须在最后一次写入后通知 Shell，避免开始菜单继续使用旧索引。
      System::Call 'Shell32::SHChangeNotify(i 0x00002000, i 0x0005, w "${SHORTCUT_PATH}", p 0)'
    ${LABEL_PREFIX}Done:
  ${endIf}
!macroend

!macro customInstall
  !ifndef BUILD_UNINSTALLER
    !insertmacro NibiReportInstallerStage "install-finalization-started"
  !endif
  ${if} ${isUpdated}
  ${orIf} $keepShortcuts == "true"
    !ifndef DO_NOT_CREATE_START_MENU_SHORTCUT
      !insertmacro NibiRepairShortcutIfNeeded "$newStartMenuLink" nibiStartMenuShortcutRepair
    !endif

    !ifndef DO_NOT_CREATE_DESKTOP_SHORTCUT
      !insertmacro NibiRepairShortcutIfNeeded "$newDesktopLink" nibiDesktopShortcutRepair
    !endif
  ${endIf}

  ; 修复原因：手动覆盖没有 --updated，继承旧快捷方式时仍需检查目标；首次安装没有旧项，
  ; 不应额外启动 PowerShell。用户已删除的快捷方式也不会重建。
  ; assisted installer 完成页始终直接运行本次安装落盘的 exe。
  StrCpy $launchLink "$appExe"
  !ifndef BUILD_UNINSTALLER
    !insertmacro NibiReportInstallerStage "install-completed"
  !endif
!macroend

!macro customPageAfterChangeDir
  Function NibiResizeInstallDirBackButton
    GetDlgItem $1 $HWNDPARENT 3
    StrCmp $1 0 nibiResizeInstallDirBackButtonDone 0

    System::Call "*(i 0, i 0, i 0, i 0) p.r2"
    StrCmp $2 0 nibiResizeInstallDirBackButtonDone 0
    System::Call "user32::GetWindowRect(p r1, p r2)"
    System::Call "user32::MapWindowPoints(p 0, p $HWNDPARENT, p r2, i 2)"
    System::Call "*$2(i.r3,i.r4,i.r5,i.r6)"
    System::Free $2

    IntOp $7 $5 - $3
    IntOp $8 $6 - $4
    IntCmp $7 ${NIBI_INSTALL_DIR_BACK_BUTTON_WIDTH} nibiResizeInstallDirBackButtonDone nibiResizeInstallDirBackButtonResize nibiResizeInstallDirBackButtonDone

    nibiResizeInstallDirBackButtonResize:
      ; 修复原因：阻断页把“上一步”改成中文动作文案，NSIS 默认按钮宽度可能裁掉文字。
      ; 保持右边缘不动向左扩宽，避免和右侧“安装/取消”按钮重叠。
      IntOp $3 $5 - ${NIBI_INSTALL_DIR_BACK_BUTTON_WIDTH}
      System::Call "user32::MoveWindow(p r1, i r3, i r4, i ${NIBI_INSTALL_DIR_BACK_BUTTON_WIDTH}, i r8, i 1)"

    nibiResizeInstallDirBackButtonDone:
  FunctionEnd

  Function NibiFindNestedDataDir
    Exch $R9
    Push $0
    Push $1

    StrCpy $R2 ""

    IfFileExists "$R9\.nibi\*.*" 0 +2
      StrCpy $R2 "$R9\.nibi"
    StrCmp $R2 "" 0 nibiFindNestedDataDirDone
    IfFileExists "$R9\.nibi" 0 nibiFindNestedDataDirListChildren
      StrCpy $R2 "$R9\.nibi"
    StrCmp $R2 "" 0 nibiFindNestedDataDirDone

    nibiFindNestedDataDirListChildren:
      FindFirst $0 $1 "$R9\*"
      IfErrors nibiFindNestedDataDirDone

    nibiFindNestedDataDirNext:
      StrCmp $1 "" nibiFindNestedDataDirClose
      StrCmp $1 "." nibiFindNestedDataDirContinue
      StrCmp $1 ".." nibiFindNestedDataDirContinue
      IfFileExists "$R9\$1\*.*" 0 nibiFindNestedDataDirContinue
        Push "$R9\$1"
        Call NibiFindNestedDataDir
        StrCmp $R2 "" nibiFindNestedDataDirContinue nibiFindNestedDataDirClose

    nibiFindNestedDataDirContinue:
      FindNext $0 $1
      IfErrors nibiFindNestedDataDirClose
      Goto nibiFindNestedDataDirNext

    nibiFindNestedDataDirClose:
      FindClose $0

    nibiFindNestedDataDirDone:
      Pop $1
      Pop $0
      Pop $R9
  FunctionEnd

  Function NibiBlockInstallDirContainsData
    Call NibiDetectPreviousUninstallerCapabilities
    StrCmp $NibiPreviousUninstallerSupportsManifest "1" nibiInstallDirDataBlockSkip

    ; Bugfix: 用户可能把数据存储目录放进安装目录，Windows 更新覆盖安装目录时会清掉 .nibi。
    ; assisted installer 会把不含应用名的选择目录补成 "$INSTDIR\${APP_FILENAME}"，所以这里按相同规则计算最终安装目录。
    ${StrContains} $R1 "${APP_FILENAME}" "$INSTDIR"
    StrCmp $R1 "" 0 nibiInstallDirDataBlockUseSelectedDir
    StrCpy $R0 "$INSTDIR\${APP_FILENAME}"
    Goto nibiInstallDirDataBlockCheckDir

    nibiInstallDirDataBlockUseSelectedDir:
      StrCpy $R0 "$INSTDIR"

    nibiInstallDirDataBlockCheckDir:
      ; 修复原因：旧阻断只检查最终安装目录直属的 .nibi，漏掉 data\.nibi 等子目录数据。
      ; 安装器覆盖安装时会管理整个安装目录树，递归命中任意 .nibi 都必须阻断。
      Push "$R0"
      Call NibiFindNestedDataDir
      StrCmp $R2 "" nibiInstallDirDataBlockSkip nibiInstallDirDataBlockFound

    nibiInstallDirDataBlockFound:
      IfSilent nibiInstallDirDataBlockSilent

      !insertmacro MUI_HEADER_TEXT "需要修改安装目录" "当前安装目录或其子目录包含 NIBI 数据目录"
      nsDialogs::Create 1018
      Pop $0
      StrCmp $0 error nibiInstallDirDataBlockDialogFailed 0

      ${NSD_CreateLabel} 0u 0u 300u 44u "检测到该安装目录或其子目录中存在 .nibi 数据目录：$\r$\n$R2"
      Pop $1
      ${NSD_CreateLabel} 0u 54u 300u 70u "为避免历史会话和配置被安装器清理，请返回上一步选择其他安装目录。$\r$\n$\r$\n当前目录不能继续安装。"
      Pop $1

      GetDlgItem $1 $HWNDPARENT 1
      EnableWindow $1 0
      GetDlgItem $1 $HWNDPARENT 3
      EnableWindow $1 1
      SendMessage $1 ${WM_SETTEXT} 0 "STR:重选目录"
      Call NibiResizeInstallDirBackButton

      nsDialogs::Show
      Return

    nibiInstallDirDataBlockDialogFailed:
      MessageBox MB_OK|MB_ICONSTOP "检测到安装目录或其子目录中存在 .nibi 数据目录，安装已停止。请重新运行安装器并选择其他安装目录。"
      SetErrorLevel 1
      Quit

    nibiInstallDirDataBlockSilent:
      SetErrorLevel 1
      Quit

    nibiInstallDirDataBlockSkip:
      Abort
  FunctionEnd

  Function NibiBlockInstallDirContainsDataLeave
    ; 修复原因：阻断页的下一步按钮已禁用，但自动化或系统快捷键仍可能触发下一页。
    ; leave 回调只处理继续前进的路径，这里强制留在当前页，确保用户只能返回修改安装目录。
    Abort
  FunctionEnd

  Page custom NibiBlockInstallDirContainsData NibiBlockInstallDirContainsDataLeave
!macroend

; 应用运行时用 app.setAsDefaultProtocolClient 注册 nibi:// 深链，默认卸载器只删文件，
; 卸载后系统仍把 nibi:// 指向已删除的 exe（点深链会报错）。更新安装时保留注册，
; 否则新版本首次启动前深链会失效；只有真正卸载才清理。
!macro customUnInstall
  ${ifNot} ${isUpdated}
    DeleteRegKey HKCU "Software\Classes\nibi"
  ${endIf}
!macroend
