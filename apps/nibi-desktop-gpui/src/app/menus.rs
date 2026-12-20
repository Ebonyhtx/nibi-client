//! 应用菜单模型（W2-01）：macOS 原生菜单栏与 Windows/Linux 窗口内 `AppMenuBar` 共用。

use crate::i18n::{Locale, t};
use crate::platform::APP_NAME;
use crate::shortcuts::shell_actions::{
    CheckForUpdates, ExportLogs, MinimizeWindow, QuitNibi, ShowAbout, ShowFeedbackCenter,
    ShowModelTrajectory, ShowPreinstalledTools, ShowResourceManager, ToggleFullScreen,
};
use crate::shortcuts::shortcut_actions::{
    CloseActiveContext, NewTask, OpenWorkspace, ResetZoom, ZoomIn, ZoomOut,
};
use crate::window_state::{ZOOM_MAX_LEVEL, ZOOM_MIN_LEVEL, clamp_zoom_level};
use gpui_kit::component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use gpui_kit::{Menu, MenuItem, OsAction, SystemMenuType};

fn build_app_menu(locale: Locale, production: bool) -> Menu {
    let mut items = vec![MenuItem::action(t(locale, "menu.about"), ShowAbout)];
    if production {
        items.push(MenuItem::action(
            t(locale, "menu.check_for_updates"),
            CheckForUpdates,
        ));
    }
    items.push(MenuItem::separator());
    items.push(MenuItem::os_submenu(
        t(locale, "menu.services"),
        SystemMenuType::Services,
    ));
    items.push(MenuItem::separator());
    items.push(MenuItem::action(t(locale, "menu.quit"), QuitNibi));
    Menu::new(APP_NAME).items(items)
}

pub(in crate::app) fn build_application_menus(
    locale: Locale,
    zoom_level: i32,
    production: bool,
) -> Vec<Menu> {
    let mut menus = Vec::new();
    if cfg!(target_os = "macos") {
        menus.push(build_app_menu(locale, production));
    }
    menus.push(Menu::new(t(locale, "menu.file")).items(vec![
        MenuItem::action(t(locale, "menu.new_task"), NewTask),
        MenuItem::action(t(locale, "menu.open_workspace"), OpenWorkspace),
        MenuItem::separator(),
        MenuItem::action(t(locale, "menu.close_window"), CloseActiveContext),
    ]));
    menus.push(Menu::new(t(locale, "menu.edit")).items(vec![
        MenuItem::os_action(t(locale, "menu.undo"), Undo, OsAction::Undo),
        MenuItem::os_action(t(locale, "menu.redo"), Redo, OsAction::Redo),
        MenuItem::separator(),
        MenuItem::os_action(t(locale, "menu.cut"), Cut, OsAction::Cut),
        MenuItem::os_action(t(locale, "menu.copy"), Copy, OsAction::Copy),
        MenuItem::os_action(t(locale, "menu.paste"), Paste, OsAction::Paste),
        MenuItem::separator(),
        MenuItem::os_action(t(locale, "menu.select_all"), SelectAll, OsAction::SelectAll),
    ]));
    let level = clamp_zoom_level(zoom_level);
    menus.push(Menu::new(t(locale, "menu.view")).items(vec![
        MenuItem::action(t(locale, "menu.toggle_full_screen"), ToggleFullScreen),
        MenuItem::separator(),
        MenuItem::action(t(locale, "menu.zoom_in"), ZoomIn).disabled(level >= ZOOM_MAX_LEVEL),
        MenuItem::action(t(locale, "menu.zoom_out"), ZoomOut).disabled(level <= ZOOM_MIN_LEVEL),
        MenuItem::action(t(locale, "menu.actual_size"), ResetZoom).disabled(level == 0),
    ]));
    menus.push(
        Menu::new(t(locale, "menu.window")).items(vec![MenuItem::action(
            t(locale, "menu.minimize"),
            MinimizeWindow,
        )]),
    );
    let mut help_items = Vec::new();
    if !cfg!(target_os = "macos") {
        help_items.push(MenuItem::action(t(locale, "menu.about"), ShowAbout));
        if production {
            help_items.push(MenuItem::action(
                t(locale, "menu.check_for_updates"),
                CheckForUpdates,
            ));
        }
        help_items.push(MenuItem::separator());
    }
    help_items.push(MenuItem::action(
        t(locale, "menu.preinstalled_tools"),
        ShowPreinstalledTools,
    ));
    help_items.push(MenuItem::action(
        t(locale, "menu.model_trajectory"),
        ShowModelTrajectory,
    ));
    help_items.push(MenuItem::action(
        t(locale, "menu.resource_manager"),
        ShowResourceManager,
    ));
    help_items.push(MenuItem::action(
        t(locale, "menu.feedback"),
        ShowFeedbackCenter,
    ));
    help_items.push(MenuItem::action(t(locale, "menu.export_logs"), ExportLogs));
    menus.push(Menu::new(t(locale, "menu.help")).items(help_items));
    menus
}

#[cfg(test)]
mod tests {
    use super::build_application_menus;
    use crate::i18n::Locale;
    use crate::window_state::ZOOM_MAX_LEVEL;
    use gpui_kit::MenuItem;

    #[test]
    fn builds_expected_menus_and_zoom_states() {
        let menus = build_application_menus(Locale::EnUs, ZOOM_MAX_LEVEL, true);
        let names: Vec<String> = menus.iter().map(|menu| menu.name.to_string()).collect();
        if cfg!(target_os = "macos") {
            assert_eq!(
                names,
                vec!["NIBI", "File", "Edit", "View", "Window", "Help"]
            );
        } else {
            assert_eq!(names, vec!["File", "Edit", "View", "Window", "Help"]);
        }
        let view = menus
            .iter()
            .find(|menu| menu.name.as_ref() == "View")
            .expect("view");
        assert_eq!(view.items.len(), 5);
        assert!(view.items[2].is_disabled(), "zoom in disabled at max level");
        assert!(!view.items[3].is_disabled());
        assert!(!view.items[4].is_disabled());
        let help = menus
            .iter()
            .find(|menu| menu.name.as_ref() == "Help")
            .expect("help");
        let help_labels: Vec<String> = help
            .items
            .iter()
            .filter_map(|item| match item {
                MenuItem::Action { name, .. } => Some(name.to_string()),
                _ => None,
            })
            .collect();
        if cfg!(target_os = "macos") {
            assert_eq!(
                help_labels,
                vec![
                    "Preinstalled tools",
                    "Model trajectory",
                    "Resource manager",
                    "Feedback",
                    "Export logs"
                ]
            );
        } else {
            assert_eq!(
                help_labels,
                vec![
                    "About NIBI",
                    "Check for updates",
                    "Preinstalled tools",
                    "Model trajectory",
                    "Resource manager",
                    "Feedback",
                    "Export logs"
                ]
            );
        }
    }

    #[test]
    fn preview_flavor_hides_update_entries() {
        let menus = build_application_menus(Locale::ZhCn, 0, false);
        let help = menus
            .iter()
            .find(|menu| menu.name.as_ref() == "帮助")
            .expect("help");
        let labels: Vec<String> = help
            .items
            .iter()
            .filter_map(|item| match item {
                MenuItem::Action { name, .. } => Some(name.to_string()),
                _ => None,
            })
            .collect();
        assert!(!labels.iter().any(|label| label == "检查更新"));
        if cfg!(target_os = "macos") {
            let app = menus.first().expect("app menu");
            let app_labels: Vec<String> = app
                .items
                .iter()
                .filter_map(|item| match item {
                    MenuItem::Action { name, .. } => Some(name.to_string()),
                    _ => None,
                })
                .collect();
            assert!(!app_labels.iter().any(|label| label == "检查更新"));
        }
    }
}
