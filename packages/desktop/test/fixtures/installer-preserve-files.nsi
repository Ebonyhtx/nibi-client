Unicode true
Name "Nibi preserve-files smoke"
OutFile "${OUTPUT_FILE}"
InstallDir "$TEMP\nibi-preserve-files-smoke"
RequestExecutionLevel user
SilentInstall silent

!addincludedir "${NSIS_INCLUDE_DIR}"
!addincludedir "${ELECTRON_BUILDER_NSIS_INCLUDE_DIR}"
!addplugindir /x86-unicode "${NSIS_PLUGIN_DIR}"
!include "LogicLib.nsh"

!define APP_FILENAME "Nibi"
!define APP_EXECUTABLE_FILENAME "Nibi.exe"
!define APP_ID "dev.nibistudio.nibi.preserve-files-smoke"
!define UNINSTALL_FILENAME "uninstaller.exe"
!define isUpdated `1 == 1`
; This fixture has no electron-builder uninstaller.nsh section; use a normal function for log smoke coverage.
!ifdef BUILD_UNINSTALLER
  !define NIBI_UNINSTALLER_FUNCTION_PREFIX ""
!endif

Var appExe

!include "${NIBI_INSTALLER_NSH}"

Section
  SetOutPath "$INSTDIR"
  File /oname=Nibi.exe "${FIXTURE_EXE}"
  StrCpy $appExe "$INSTDIR\Nibi.exe"
  !ifndef OMIT_MANIFEST
    FileOpen $0 "$INSTDIR\.nibi-install-manifest" w
    FileWrite $0 "Nibi.exe$\r$\n"
    FileWrite $0 "owned-by-nibi.txt$\r$\n"
    !ifdef SELF_MANIFEST
      FileWrite $0 ".nibi-install-manifest$\r$\n"
    !endif
    !ifdef BAD_MANIFEST
      FileWrite $0 "..\user-data.txt$\r$\n"
    !endif
    FileClose $0
  !endif
  !ifdef FAIL_DELETE
    ; Keep the file handle open so Windows denies the manifest cleanup delete.
    FileOpen $0 "$INSTDIR\owned-by-nibi.txt" w
    FileWrite $0 "locked app payload"
  !else
    FileOpen $0 "$INSTDIR\owned-by-nibi.txt" w
    FileWrite $0 "old app payload"
    FileClose $0
  !endif
  FileOpen $0 "$INSTDIR\user-data.txt" w
  FileWrite $0 "keep me"
  FileClose $0
  !insertmacro customRemoveFiles
  ; 成功清理后模拟新版本文件落盘（主程序在清单里，清理阶段会被删掉）。
  SetOutPath "$INSTDIR"
  File /oname=Nibi.exe "${FIXTURE_EXE}"
  IfFileExists "$INSTDIR\owned-by-nibi.txt" 0 nibiOwnedRemoved
    StrCpy $1 "present"
    Goto nibiWriteMarker
  nibiOwnedRemoved:
    StrCpy $1 "removed"
  nibiWriteMarker:
    FileOpen $0 "$INSTDIR\remove-result.txt" w
    FileWrite $0 "$1"
    FileClose $0
SectionEnd
