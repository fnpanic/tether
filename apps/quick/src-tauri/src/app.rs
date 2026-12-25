//! One window. Unlike the technician app, the connection manager runs in this process too: the
//! core's server connects to the `_cm` IPC listener started here, so no `--cm` process (and no
//! second window) is spawned. If the core does start `--cm` (listener not up), that process shows
//! the same window.

use tauri::{
    menu::{Menu, PredefinedMenuItem as Item, Submenu, WINDOW_SUBMENU_ID},
    AppHandle, Emitter, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder,
};

use crate::{commands, policy, sink, update};

pub fn run(args: Vec<String>) {
    let cm_process = args.first().map(String::as_str) == Some("--cm");
    let mut builder = tauri::Builder::default();
    // Started again while running: show the first window (one ID, one password). A `--cm`
    // process must keep running, the server talks to it.
    if !cm_process {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            // A newly downloaded file can bring an invitation in its name.
            if let Some(exe) = argv.first() {
                crate::invite::from_file(exe);
            }
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.show();
                let _ = w.set_focus();
            }
        }));
    }
    // The menu bar of a Mac; Tauri's own is in English.
    if cfg!(target_os = "macos") && crate::lang::german() {
        builder = builder.menu(german_menu);
    }
    builder
        .invoke_handler(commands::handler())
        .setup(move |app| {
            sink::install(app.handle().clone());
            crate::custom::log_status();
            if !cm_process {
                // `--cm` already started the status sync inside core_main.
                librustdesk::ui::api::start_status_sync();
                let h = app.handle().clone();
                policy::spawn(move || {
                    let _ = h.emit_to("main", "cm", serde_json::json!({ "name": "policy", "payload": null }));
                    update::wake();
                });
                update::spawn();
                crate::invite::spawn();
            }
            librustdesk::ui::cm::start();
            WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title(policy::current().get("customer.title"))
                .inner_size(420.0, 560.0)
                .resizable(false)
                .maximizable(false)
                .decorations(false)
                .visible(false) // shown by the page after first paint, avoids a white flash
                // macOS: the first click into an inactive window clicks too (Accept needed two clicks)
                .accept_first_mouse(true)
                .center()
                .build()?;
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("failed to start TetherQS")
        // Closing the window ends support: the in-process server stops with the process.
        .run(|_, e| {
            if let RunEvent::Exit = e {
                crate::leave();
            }
        });
}

/// Tauri's default menu in German (the Edit items also carry the copy and paste shortcuts).
fn german_menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let line = Item::separator(app)?;
    Menu::with_items(
        app,
        &[
            &Submenu::with_items(
                app,
                "TetherQS",
                true,
                &[
                    &Item::about(app, Some("Über TetherQS"), Some(Default::default()))?,
                    &line,
                    &Item::services(app, Some("Dienste"))?,
                    &line,
                    &Item::hide(app, Some("TetherQS ausblenden"))?,
                    &Item::hide_others(app, Some("Andere ausblenden"))?,
                    &line,
                    &Item::quit(app, Some("TetherQS beenden"))?,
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
