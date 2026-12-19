# Workspace Directory Picker

Electron desktop workspace opening uses Electron's native directory picker from the main process. The GPUI native shell currently only switches among recent workspaces from `setting.json`; native directory picking and first-run onboarding are tracked in `docs/desktop/gpui-desktop-migration-plan.md` W1-06.

The picker is configured with `openDirectory` and `createDirectory` so users can select an existing workspace folder and, on platforms whose native dialog supports it, create a new folder before selecting it.

`createDirectory` is an Electron/macOS dialog capability. Windows and Linux behavior remains governed by the native system dialog and should not be treated as a guaranteed cross-platform folder creation flow.
