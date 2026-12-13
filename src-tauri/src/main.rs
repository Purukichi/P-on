//! PMP1 の Tauri 版。
//!
//! 画面は Electron 版と同じ src/renderer（HTML / CSS / JS）をそのまま載せ、
//! 裏の仕事（ライブラリの読み書き、取り込み、タグの読み取り、音源の配信、窓の出し入れ）を Rust で行う。
//! 画面とのつなぎ目は Electron の preload と同じ形の window.hamon（src/renderer/src/platform/tauri-api.js）。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod content;
mod media;
mod meta;
mod service;
mod store;
#[cfg(windows)]
mod taskdialog;
mod updater;
mod windows;

use tauri::Manager;

fn main() {
    let mut builder = tauri::Builder::default();
    // 2 つ目が立ち上がったら、開かれたファイルを今の窓へ渡して前に出す（同じライブラリを 2 つで書き換えないため）。
    // 開発や計測で P_ON_USER_DATA_DIR を指したときは、使っているアプリとぶつからずに立ち上げられるよう外す
    // （Electron 版も単一起動のロックを userData に置くので、置き場所を変えると別扱いになる）
    if std::env::var_os("P_ON_USER_DATA_DIR").is_none() {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, cwd| {
            commands::queue_opened_files(app, &args, std::path::Path::new(&cwd));
            windows::focus_existing(app);
        }));
    }
    builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .register_asynchronous_uri_scheme_protocol("hamon-media", |_ctx, request, responder| {
            // 大きな音源を読む間も画面を止めない
            std::thread::spawn(move || responder.respond(media::handle(&request)));
        })
        .setup(|app| {
            // 同梱の音源。配布物では resources/content、開発中はリポジトリの generated/content
            let bundled = app
                .path()
                .resource_dir()
                .map(|d| d.join("content"))
                .ok()
                .filter(|d| d.join("manifest.json").exists())
                .unwrap_or_else(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../generated/content"));
            content::set_source(bundled);
            // 前回落とされたファイルの一時置き場を片付ける
            let _ = std::fs::remove_dir_all(commands::dropped_dir());
            let _ = store::ensure_directories();
            windows::setup_main(app.handle());
            let args: Vec<String> = std::env::args().collect();
            let cwd = std::env::current_dir().unwrap_or_default();
            commands::queue_opened_files(app.handle(), &args, &cwd);
            updater::init(app.handle());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::library_snapshot,
            commands::library_import,
            commands::library_pick_files,
            commands::library_update_track,
            commands::library_set_cover,
            commands::library_pick_cover,
            commands::library_set_album_cover,
            commands::library_pick_album_cover,
            commands::library_set_album_artist,
            commands::library_rename_album,
            commands::library_set_album,
            commands::library_set_artist,
            commands::library_reorder_tracks,
            commands::library_replace_audio,
            commands::library_pick_audio,
            commands::library_delete_track,
            commands::library_backfill_formats,
            commands::library_open_folder,
            commands::library_choose_location,
            commands::library_apply_location,
            commands::playlist_create,
            commands::playlist_rename,
            commands::playlist_delete,
            commands::playlist_add_tracks,
            commands::playlist_remove_track,
            commands::playlist_reorder,
            commands::playlist_set_cover,
            commands::playlist_pick_cover,
            commands::app_info,
            commands::app_check_update,
            commands::app_open_pending_files,
            commands::confirm,
            commands::stage_dropped_file,
            commands::player_publish_state,
            commands::player_send_command,
            commands::player_request_state,
            commands::window_open_mini,
            commands::window_close_mini,
            commands::window_quit,
            commands::window_mini_on_top,
            commands::window_minimize,
            commands::window_toggle_maximize,
            commands::window_close,
        ])
        .build(tauri::generate_context!())
        .expect("PMP1 を起動できませんでした")
        .run(|_app, event| {
            // 「あとで」にした更新は、閉じるときに入れる
            if let tauri::RunEvent::Exit = event {
                updater::install_on_quit();
            }
        });
}
