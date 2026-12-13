//! 画面から呼ばれるコマンド（Electron 版の src/main/ipc.js）。
//! 名前と引数は src/renderer/src/platform/tauri-api.js と対になっている。

use crate::service::{self, AUDIO_EXTENSIONS, IMAGE_EXTENSIONS};
use crate::{store, windows};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tauri_plugin_opener::OpenerExt;

type Result<T> = std::result::Result<T, String>;

/// ファイルの読み書きは時間がかかることがあるので、画面の描画を止めないよう別のスレッドで行う
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

fn paths(list: Vec<String>) -> Vec<PathBuf> {
    list.into_iter().map(PathBuf::from).collect()
}

// ---- ライブラリ ----------------------------------------------------------------

#[tauri::command]
pub async fn library_snapshot() -> Result<Value> {
    blocking(service::snapshot).await
}

#[tauri::command]
pub async fn library_import(file_paths: Vec<String>) -> Result<Value> {
    blocking(move || service::import_files(&paths(file_paths))).await
}

#[tauri::command]
pub async fn library_pick_files(app: AppHandle) -> Result<Value> {
    blocking(move || {
        let picked = app
            .dialog()
            .file()
            .set_title("Import music")
            .add_filter("Audio", &AUDIO_EXTENSIONS)
            .add_filter("All files", &["*"])
            .set_parent(&windows::main_window(&app).ok_or("no window")?)
            .blocking_pick_files();
        match picked {
            None => Ok(json!({ "snapshot": service::snapshot()?, "added": [], "skipped": [] })),
            Some(files) => {
                let list: Vec<PathBuf> = files.into_iter().filter_map(|f| f.into_path().ok()).collect();
                service::import_files(&list)
            }
        }
    })
    .await
}

#[tauri::command]
pub async fn library_update_track(track_id: String, patch: Value) -> Result<Value> {
    blocking(move || service::update_track(&track_id, &patch)).await
}

#[tauri::command]
pub async fn library_set_cover(track_id: String, image_path: Option<String>) -> Result<Value> {
    blocking(move || service::set_cover(&track_id, image_path.as_deref().map(Path::new))).await
}

fn ask_for_image(app: &AppHandle, title: &str) -> Option<PathBuf> {
    let mut dialog = app.dialog().file().set_title(title).add_filter("Images", &IMAGE_EXTENSIONS);
    if let Some(w) = windows::main_window(app) {
        dialog = dialog.set_parent(&w);
    }
    dialog.blocking_pick_file()?.into_path().ok()
}

#[tauri::command]
pub async fn library_pick_cover(app: AppHandle, track_id: String) -> Result<Value> {
    blocking(move || match ask_for_image(&app, "Choose artwork for this track") {
        Some(image) => service::set_cover(&track_id, Some(&image)),
        None => service::snapshot(),
    })
    .await
}

#[tauri::command]
pub async fn library_set_album_cover(album_name: String, image_path: Option<String>) -> Result<Value> {
    blocking(move || service::set_album_cover(&album_name, image_path.as_deref().map(Path::new))).await
}

#[tauri::command]
pub async fn library_pick_album_cover(app: AppHandle, album_name: String) -> Result<Value> {
    blocking(move || match ask_for_image(&app, &format!("Choose artwork for “{album_name}”")) {
        Some(image) => service::set_album_cover(&album_name, Some(&image)),
        None => service::snapshot(),
    })
    .await
}

#[tauri::command]
pub async fn library_set_album_artist(album_name: String, artist: Value) -> Result<Value> {
    blocking(move || service::set_album_artist(&album_name, &artist)).await
}

#[tauri::command]
pub async fn library_rename_album(old_name: String, new_name: Value) -> Result<Value> {
    blocking(move || service::rename_album(&old_name, &new_name)).await
}

#[tauri::command]
pub async fn library_set_album(track_ids: Vec<String>, album_name: Value) -> Result<Value> {
    blocking(move || service::set_album_for_tracks(&track_ids, &album_name)).await
}

#[tauri::command]
pub async fn library_set_artist(track_ids: Vec<String>, artist: Value) -> Result<Value> {
    blocking(move || service::set_artist_for_tracks(&track_ids, &artist)).await
}

#[tauri::command]
pub async fn library_reorder_tracks(track_ids: Vec<String>) -> Result<Value> {
    blocking(move || service::reorder_tracks(&track_ids)).await
}

#[tauri::command]
pub async fn library_replace_audio(track_id: String, file_path: String) -> Result<Value> {
    blocking(move || {
        Ok(json!({ "snapshot": service::replace_audio(&track_id, Path::new(&file_path))?, "replaced": true }))
    })
    .await
}

#[tauri::command]
pub async fn library_pick_audio(app: AppHandle, track_id: String) -> Result<Value> {
    blocking(move || {
        let mut dialog = app
            .dialog()
            .file()
            .set_title("Choose replacement audio")
            .add_filter("Audio", &AUDIO_EXTENSIONS)
            .add_filter("All files", &["*"]);
        if let Some(w) = windows::main_window(&app) {
            dialog = dialog.set_parent(&w);
        }
        match dialog.blocking_pick_file().and_then(|f| f.into_path().ok()) {
            None => Ok(json!({ "snapshot": service::snapshot()?, "replaced": false })),
            Some(file) => Ok(json!({ "snapshot": service::replace_audio(&track_id, &file)?, "replaced": true })),
        }
    })
    .await
}

#[tauri::command]
pub async fn library_delete_track(track_id: String) -> Result<Value> {
    blocking(move || service::delete_track(&track_id)).await
}

#[tauri::command]
pub async fn library_backfill_formats() -> Result<Value> {
    blocking(service::backfill_formats).await
}

#[tauri::command]
pub async fn library_open_folder(app: AppHandle) -> Result<()> {
    store::ensure_directories()?;
    app.opener()
        .open_path(store::library_root().to_string_lossy(), None::<&str>)
        .map_err(|e| e.to_string())
}

// ---- 保存先の変更 ----------------------------------------------------------------

#[tauri::command]
pub async fn library_choose_location(app: AppHandle) -> Result<Value> {
    blocking(move || {
        let current = store::library_root();
        let mut dialog = app.dialog().file().set_title("Choose library location").set_directory(&current);
        if let Some(w) = windows::main_window(&app) {
            dialog = dialog.set_parent(&w);
        }
        let Some(target) = dialog.blocking_pick_folder().and_then(|f| f.into_path().ok()) else {
            return Ok(Value::Null);
        };
        let check = service::inspect_location(&target);
        if !check.ok {
            app.dialog()
                .message(format!("{}\n\n{}", check.reason, target.display()))
                .kind(MessageDialogKind::Error)
                .blocking_show();
            return Ok(Value::Null);
        }
        let target_text = target.to_string_lossy().into_owned();
        // すでにライブラリがあるフォルダは、上書きせず「そのまま使う」だけにする
        if check.has_library {
            let use_it = app
                .dialog()
                .message(format!(
                    "This folder already contains a PMP1 library\n\n{target_text}\n\nSwitch to this library?\nYour current library stays where it is."
                ))
                .buttons(MessageDialogButtons::OkCancelCustom("Use this library".into(), "Cancel".into()))
                .blocking_show();
            return Ok(if use_it { json!({ "path": target_text, "mode": "none" }) } else { Value::Null });
        }
        // Electron 版と同じく「移動 / コピー / 移動しない / キャンセル」の 4 つ。閉じる・Esc はキャンセル
        let detail = format!(
            "From: {}\nTo: {target_text}\n\nMove and Copy both finish copying before switching, so your data is safe even if something fails.",
            current.display()
        );
        let choice = ask_library_move(&app, &detail);
        let Some(mode) = choice.map(|i| ["move", "copy", "none"][i]) else {
            return Ok(Value::Null);
        };
        Ok(json!({ "path": target_text, "mode": mode }))
    })
    .await
}

#[tauri::command]
pub async fn library_apply_location(path: String, mode: String) -> Result<Value> {
    blocking(move || service::change_library_location(Path::new(&path), &mode)).await
}

// ---- プレイリスト --------------------------------------------------------------

#[tauri::command]
pub async fn playlist_create(name: Value) -> Result<Value> {
    blocking(move || service::create_playlist(&name)).await
}
#[tauri::command]
pub async fn playlist_rename(id: String, name: Value) -> Result<Value> {
    blocking(move || service::rename_playlist(&id, &name)).await
}
#[tauri::command]
pub async fn playlist_delete(id: String) -> Result<Value> {
    blocking(move || service::delete_playlist(&id)).await
}
#[tauri::command]
pub async fn playlist_add_tracks(id: String, track_ids: Vec<String>) -> Result<Value> {
    blocking(move || service::add_to_playlist(&id, &track_ids)).await
}
#[tauri::command]
pub async fn playlist_remove_track(id: String, track_id: String) -> Result<Value> {
    blocking(move || service::remove_from_playlist(&id, &track_id)).await
}
#[tauri::command]
pub async fn playlist_reorder(id: String, track_ids: Vec<String>) -> Result<Value> {
    blocking(move || service::reorder_playlist(&id, &track_ids)).await
}
#[tauri::command]
pub async fn playlist_set_cover(id: String, image_path: Option<String>) -> Result<Value> {
    blocking(move || service::set_playlist_cover(&id, image_path.as_deref().map(Path::new))).await
}
#[tauri::command]
pub async fn playlist_pick_cover(app: AppHandle, id: String, name: String) -> Result<Value> {
    blocking(move || match ask_for_image(&app, &format!("Choose artwork for “{name}”")) {
        Some(image) => service::set_playlist_cover(&id, Some(&image)),
        None => service::snapshot(),
    })
    .await
}

// ---- アプリ ----------------------------------------------------------------------

#[tauri::command]
pub fn app_info(app: AppHandle) -> Value {
    crate::updater::info(&app)
}

#[tauri::command]
pub async fn app_check_update(app: AppHandle) -> std::result::Result<Value, ()> {
    Ok(crate::updater::check_manually(app).await)
}

/// エクスプローラーから開かれたファイル（起動時の引数と、2 つ目の起動から届いた分）
pub static PENDING_FILES: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

pub fn queue_opened_files(app: &AppHandle, args: &[String], cwd: &Path) {
    let accepted: Vec<PathBuf> = args
        .iter()
        .skip(1)
        .filter(|a| !a.starts_with('-'))
        .map(|a| cwd.join(a))
        .filter(|p| {
            let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
            AUDIO_EXTENSIONS.contains(&ext.as_str()) && p.exists()
        })
        .collect();
    if accepted.is_empty() {
        return;
    }
    PENDING_FILES.lock().unwrap().extend(accepted);
    let _ = app.emit_to("main", "app:files-opened", ());
}

#[tauri::command]
pub async fn app_open_pending_files() -> Result<Value> {
    let taken = std::mem::take(&mut *PENDING_FILES.lock().unwrap());
    blocking(move || service::open_files(&taken)).await
}

/// 削除のような取り消せない操作の前に、OS 標準のダイアログで確認を取る
#[tauri::command]
pub async fn confirm(app: AppHandle, options: Value) -> Result<bool> {
    blocking(move || {
        let s = |k: &str, d: &str| options.get(k).and_then(Value::as_str).unwrap_or(d).to_owned();
        let mut text = s("message", "Continue?");
        let detail = s("detail", "");
        if !detail.is_empty() {
            text = format!("{text}\n\n{detail}");
        }
        let mut dialog = app
            .dialog()
            .message(text)
            .kind(MessageDialogKind::Warning)
            .buttons(MessageDialogButtons::OkCancelCustom(s("confirmLabel", "OK"), s("cancelLabel", "Cancel")));
        if let Some(w) = windows::main_window(&app) {
            dialog = dialog.parent(&w);
        }
        Ok(dialog.blocking_show())
    })
    .await
}

/// 画面に落とされたファイルの中身を一時ファイルに書き、その場所を返す
/// （ページ内のドラッグを生かすため、OS のファイルドロップは横取りしていない）
#[tauri::command]
pub fn stage_dropped_file(request: tauri::ipc::Request<'_>) -> Result<String> {
    let tauri::ipc::InvokeBody::Raw(bytes) = request.body() else {
        return Err("no file".into());
    };
    let raw_name = request.headers().get("x-file-name").and_then(|v| v.to_str().ok()).unwrap_or("file");
    let name = crate::media::percent_decode(raw_name);
    let name = Path::new(&name).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
    let dir = dropped_dir().join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(name);
    std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
    Ok(path.to_string_lossy().into_owned())
}

pub fn dropped_dir() -> PathBuf {
    std::env::temp_dir().join("pmp1-dropped")
}

// ---- メインとミニの間の受け渡し ---------------------------------------------------

#[tauri::command]
pub fn player_publish_state(app: AppHandle, state: Value) {
    // 畳んである（隠れている）ミニには送らない。開いたときに取り直す
    if let Some(mini) = windows::mini_window(&app).filter(|m| m.is_visible().unwrap_or(false)) {
        let _ = mini.emit_to("mini", "player:state", state);
    }
}
#[tauri::command]
pub fn player_send_command(app: AppHandle, command: Value) {
    let _ = app.emit_to("main", "player:command", command);
}
#[tauri::command]
pub fn player_request_state(app: AppHandle) {
    let _ = app.emit_to("main", "player:request-state", ());
}

// ---- 窓 ------------------------------------------------------------------------

/// 窓を作るコマンドは async にする（同期のコマンドは UI のスレッドで動き、Windows では窓の作成と行き詰まる）
#[tauri::command]
pub async fn window_open_mini(app: AppHandle) {
    windows::open_mini(&app);
}
#[tauri::command]
pub async fn window_close_mini(app: AppHandle) {
    windows::close_mini(&app);
}
#[tauri::command]
pub fn window_quit(app: AppHandle) {
    app.exit(0);
}
#[tauri::command]
pub fn window_mini_on_top(app: AppHandle, on_top: bool) {
    windows::set_mini_on_top(&app, on_top);
}
#[tauri::command]
pub fn window_minimize(app: AppHandle) {
    if let Some(w) = windows::main_window(&app) {
        let _ = w.minimize();
    }
}
#[tauri::command]
pub fn window_toggle_maximize(app: AppHandle) {
    if let Some(w) = windows::main_window(&app) {
        if w.is_maximized().unwrap_or(false) {
            let _ = w.unmaximize();
        } else {
            let _ = w.maximize();
        }
    }
}
#[tauri::command]
pub fn window_close(app: AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.close();
    }
}

/// 今のライブラリをどうするか（0: 移動 / 1: コピー / 2: 移動しない）。キャンセルは None。
/// Windows は OS の TaskDialog で 4 つのボタンを並べる。
#[cfg(windows)]
fn ask_library_move(app: &AppHandle, detail: &str) -> Option<usize> {
    let parent = windows::main_window(app).and_then(|w| w.hwnd().ok()).map(|h| h.0 as *mut std::ffi::c_void);
    crate::taskdialog::ask(
        parent,
        "PMP1",
        "What should happen to your current library?",
        detail,
        &["Move (delete from the old folder)", "Copy (keep the old folder)", "Don’t move (only change the location)"],
    )
}

/// Windows 以外は、ダイアログのプラグインで尋ねる。
/// ボタンは 3 つまでなので、まず「移動 / コピー / キャンセル」を聞き、
/// キャンセルなら続けて「場所だけ変えるか」を聞く。
#[cfg(not(windows))]
fn ask_library_move(app: &AppHandle, detail: &str) -> Option<usize> {
    use tauri_plugin_dialog::MessageDialogResult;
    let first = app
        .dialog()
        .message(format!("What should happen to your current library?\n\n{detail}"))
        .buttons(MessageDialogButtons::YesNoCancelCustom(
            "Move (delete from the old folder)".into(),
            "Copy (keep the old folder)".into(),
            "Other…".into(),
        ))
        .blocking_show_with_result();
    match first {
        MessageDialogResult::Yes => return Some(0),
        MessageDialogResult::No => return Some(1),
        MessageDialogResult::Custom(label) if label.starts_with("Move") => return Some(0),
        MessageDialogResult::Custom(label) if label.starts_with("Copy") => return Some(1),
        _ => {}
    }
    let only_location = app
        .dialog()
        .message("Change only the library location and leave your current library where it is?")
        .buttons(MessageDialogButtons::OkCancelCustom("Don’t move (only change the location)".into(), "Cancel".into()))
        .blocking_show();
    only_location.then_some(2)
}
