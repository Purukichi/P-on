//! 自動更新。Electron 版の src/main/updater.js と同じ流れにしている。
//!
//! 配信元は GitHub Releases の latest.json（tauri.conf.json の plugins.updater）。
//! Windows の分は scripts/tauri-build.mjs が書き、Mac の分は Actions（mac-pkg.yml）が書き足す。
//!
//! 流れ:
//!   起動 -> 少し置いて確認 -> 裏でダウンロード（署名を確かめる）-> 出来たら再起動を促す
//!
//! 「あとで」を選んでも、次にアプリを閉じたときに入れる（Electron 版の autoInstallOnAppQuit と同じ）。

use serde_json::{json, Value};

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tauri::AppHandle;
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tauri_plugin_updater::{Update, UpdaterExt};

/// 起動直後は取り込みや描画で忙しいので、少し待ってから確認する
const FIRST_CHECK_DELAY: Duration = Duration::from_secs(8);

/// ダウンロードと署名の確認が済んだ更新。閉じるときに入れるために持っておく
static READY: Mutex<Option<(Update, Vec<u8>)>> = Mutex::new(None);
/// いまダウンロードしている版（同じ更新を二重に落とさないため）
static DOWNLOADING: Mutex<Option<String>> = Mutex::new(None);
/// 再起動を促すのは 1 回だけ
static PROMPTED: AtomicBool = AtomicBool::new(false);

/// この環境で自動更新が使えるか。使えない理由は画面にそのまま出す
fn support() -> Result<(), &'static str> {
    if cfg!(debug_assertions) {
        return Err("Updates aren’t checked in development builds.");
    }
    let exe = std::env::current_exe().ok();
    #[cfg(target_os = "macos")]
    {
        // Mac は .app の中身を入れ替えて更新する。ダウンロードしたまま開いた .app は、
        // OS が一時的な場所へ移して（App Translocation）動かすので入れ替えられない
        let path = exe.as_deref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        if !path.contains(".app/Contents/MacOS/") || path.contains("/AppTranslocation/") {
            return Err("Move PMP1 to the Applications folder to receive updates automatically.");
        }
        return Ok(());
    }
    #[cfg(not(target_os = "macos"))]
    {
        // インストール版は exe の横にアンインストーラがある。無ければ、持ち歩き用の exe として動いている
        let installed = exe
            .as_deref()
            .and_then(std::path::Path::parent)
            .is_some_and(|dir| dir.join("uninstall.exe").exists());
        if !installed {
            return Err("The portable version doesn’t update automatically. Please replace it with the new version manually.");
        }
        Ok(())
    }
}

/// バージョン情報のパネルに出す内容
pub fn info(app: &AppHandle) -> Value {
    let version = app.package_info().version.to_string();
    let (supported, reason) = match support() {
        Ok(()) => (true, ""),
        Err(reason) => (false, reason),
    };
    json!({ "version": version, "buildVersion": version, "supported": supported, "reason": reason })
}

/// 起動のときに呼ぶ。少し待ってから確認し、見つかれば裏で落として再起動を促す
pub fn init(app: &AppHandle) {
    if support().is_err() {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio_sleep(FIRST_CHECK_DELAY).await;
        // 確認に失敗してもアプリの用は足りている。オフラインのたびに謝られるのは煩わしいので画面には出さない
        if let Err(error) = check_and_download(&app).await {
            eprintln!("[updater] 更新を確認できませんでした: {error}");
        }
    });
}

/// 手動での更新確認。見つかればそのまま裏でダウンロードが始まり、済んだら再起動を促す
pub async fn check_manually(app: AppHandle) -> Value {
    if let Err(reason) = support() {
        return json!({ "status": "unsupported", "message": reason });
    }
    if let Some((update, _)) = READY.lock().unwrap().as_ref() {
        return json!({ "status": "downloaded", "version": update.version });
    }
    if let Some(version) = DOWNLOADING.lock().unwrap().clone() {
        return json!({ "status": "available", "version": version });
    }
    let update = match app.updater().map_err(|e| e.to_string()) {
        Ok(updater) => updater.check().await.map_err(|e| e.to_string()),
        Err(error) => Err(error),
    };
    match update {
        Ok(None) => json!({ "status": "latest", "version": app.package_info().version.to_string() }),
        Ok(Some(update)) => {
            let version = update.version.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(error) = download(&app, update).await {
                    eprintln!("[updater] 更新を落とせませんでした: {error}");
                }
            });
            json!({ "status": "available", "version": version })
        }
        Err(error) => json!({ "status": "error", "message": readable_error(&error) }),
    }
}

/// 生のエラーは URL まで含んでいて画面に出せないので、よくある原因だけ言い換える
fn readable_error(error: &str) -> &'static str {
    // 置き場の latest.json が取れなかった（まだ公開していない、またはつながらない）
    if error.contains("404") || error.contains("release JSON") {
        return "Couldn’t find the update source. The release may not be published yet.";
    }
    let lower = error.to_lowercase();
    if ["dns", "connect", "timed out", "network"].iter().any(|k| lower.contains(k)) {
        return "Couldn’t connect to the network.";
    }
    "Couldn’t check for updates."
}

async fn check_and_download(app: &AppHandle) -> Result<(), String> {
    if READY.lock().unwrap().is_some() || DOWNLOADING.lock().unwrap().is_some() {
        return Ok(());
    }
    let updater = app.updater().map_err(|e| e.to_string())?;
    match updater.check().await.map_err(|e| e.to_string())? {
        Some(update) => download(app, update).await,
        None => Ok(()),
    }
}

async fn download(app: &AppHandle, update: Update) -> Result<(), String> {
    {
        let mut downloading = DOWNLOADING.lock().unwrap();
        if downloading.is_some() || READY.lock().unwrap().is_some() {
            return Ok(());
        }
        *downloading = Some(update.version.clone());
    }
    // download は落とし終えたあと署名まで確かめる。通らなければここでエラーになる
    let result = update.download(|_, _| {}, || {}).await.map_err(|e| e.to_string());
    *DOWNLOADING.lock().unwrap() = None;
    let bytes = result?;
    let version = update.version.clone();
    *READY.lock().unwrap() = Some((update, bytes));
    prompt_restart(app, &version);
    Ok(())
}

/// 再起動を促す。「あとで」なら、閉じるときに入れる
fn prompt_restart(app: &AppHandle, version: &str) {
    if PROMPTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let mut dialog = app
        .dialog()
        .message(format!(
            "PMP1 {version} is ready\n\nRestart to apply the update. Updates that include music also add the new tracks to your library.\nIf you choose Later, it’s applied automatically the next time you quit."
        ))
        .title("PMP1")
        .kind(MessageDialogKind::Info)
        .buttons(MessageDialogButtons::OkCancelCustom("Restart and update".into(), "Later".into()));
    if let Some(window) = crate::windows::visible_window(app) {
        dialog = dialog.parent(&window);
    }
    let app = app.clone();
    dialog.show(move |restart| {
        if restart && install(true) {
            // Windows はインストーラが起動し直してくれる。Mac は .app を入れ替えるだけなので、ここで起動し直す
            #[cfg(target_os = "macos")]
            app.restart();
        }
        let _ = &app;
    });
}

/// 落としてある更新を入れる。入れられたら true。
/// Windows ではインストーラを起動して、そのままこのアプリを終える。Mac では .app の中身を入れ替える
/// （書き込めない場所にあるときは、OS が管理者のパスワードを尋ねる）
fn install(restart: bool) -> bool {
    let Some((update, bytes)) = READY.lock().unwrap().take() else { return false };
    match update.restart_after_install(restart).install(bytes) {
        Ok(()) => true,
        Err(error) => {
            eprintln!("[updater] 更新を入れられませんでした: {error}");
            false
        }
    }
}

/// アプリを閉じるときに呼ぶ。「あとで」にした更新があれば、ここで入れる（入れたあと起動し直しはしない）
pub fn install_on_quit() {
    install(false);
}

async fn tokio_sleep(duration: Duration) {
    let (tx, rx) = tauri::async_runtime::channel::<()>(1);
    std::thread::spawn(move || {
        std::thread::sleep(duration);
        let _ = tx.blocking_send(());
    });
    let mut rx = rx;
    let _ = rx.recv().await;
}
