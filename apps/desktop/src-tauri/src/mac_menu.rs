//! Tauri's default menu bar of a Mac in German; TetherQS uses this file too (`#[path]`).

use tauri::{
    menu::{Menu, PredefinedMenuItem as Item, Submenu, WINDOW_SUBMENU_ID},
    AppHandle,
};

/// `app_name`: as the menu bar shows it. The Edit items also carry the copy and paste shortcuts.
pub fn german(app: &AppHandle, app_name: &str) -> tauri::Result<Menu<tauri::Wry>> {
    let line = Item::separator(app)?;
    Menu::with_items(
        app,
        &[
            &Submenu::with_items(
                app,
                app_name,
                true,
                &[
                    &Item::about(app, Some(&format!("Über {app_name}")), Some(Default::default()))?,
                    &line,
                    &Item::services(app, Some("Dienste"))?,
                    &line,
                    &Item::hide(app, Some(&format!("{app_name} ausblenden")))?,
                    &Item::hide_others(app, Some("Andere ausblenden"))?,
                    &line,
                    &Item::quit(app, Some(&format!("{app_name} beenden")))?,
                ],
            )?,
            &Submenu::with_items(
                app,
                "Bearbeiten",
                true,
                &[
                    &Item::undo(app, Some("Widerrufen"))?,
                    &Item::redo(app, Some("Wiederholen"))?,
                    &line,
                    &Item::cut(app, Some("Ausschneiden"))?,
                    &Item::copy(app, Some("Kopieren"))?,
                    &Item::paste(app, Some("Einsetzen"))?,
                    &Item::select_all(app, Some("Alles auswählen"))?,
                ],
            )?,
            &Submenu::with_id_and_items(app, WINDOW_SUBMENU_ID, "Fenster", true, &[&Item::minimize(app, Some("Im Dock ablegen"))?, &Item::close_window(app, Some("Fenster schließen"))?])?,
        ],
    )
}
