# Workspace Directory Picker

Electron desktop workspace opening uses Electron's native directory picker from the main process. The GPUI native shell (W1-06) now provides native directory picking through `rfd` (Windows `IFileOpenDialog`, macOS `NSOpenPanel`, Linux XDG Desktop Portal), first-run workspace onboarding, recent-project persistence/removal and `setting.json` write-back; see `docs/desktop/gpui-workspace.md` for the implementation and validation details.

The picker is configured with `openDirectory` and `createDirectory` so users can select an existing workspace folder and, on platforms whose native dialog supports it, create a new folder before selecting it.

`createDirectory` is an Electron/macOS dialog capability; `rfd`'s macOS `NSOpenPanel` defaults to `canCreateDirectories = true`, matching it. Windows and Linux behavior remains governed by the native system dialog and should not be treated as a guaranteed cross-platform folder creation flow.
