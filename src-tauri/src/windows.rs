//! 窓まわり（Electron 版の src/main/windows.js）。
//! メインの縦横の直し、動かしている間の知らせ、アクリルの貼り直し、ミニプレイヤーの出し入れ。

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tauri::window::{Effect, EffectsBuilder};
use tauri::{AppHandle, Emitter, LogicalSize, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};

const MAIN_WIDTH_OVER_HEIGHT: f64 = 488.0;
const MINI_SIZE: f64 = 384.0;
const MINI_MIN_SIZE: f64 = 240.0;
const HOVER_POLL: Duration = Duration::from_millis(120);

static MINI_ON_TOP: AtomicBool = AtomicBool::new(true);
static MOVE_GENERATION: AtomicU64 = AtomicU64::new(0);
static MOVING: AtomicBool = AtomicBool::new(false);
static HOVER_GENERATION: AtomicU64 = AtomicU64::new(0);
static MAIN_LAST_SIZE: Mutex<(f64, f64)> = Mutex::new((1300.0, 800.0));
static MINI_SIDE: Mutex<f64> = Mutex::new(MINI_SIZE);

fn acrylic() -> tauri::utils::config::WindowEffectsConfig {
    EffectsBuilder::new().effect(Effect::Acrylic).build()
}

/// Windows は非アクティブな窓のアクリルを切るので、フォーカスが変わるたびに貼り直す（Electron 版と同じ）
fn keep_backdrop_alive(window: &WebviewWindow, event: &WindowEvent) {
    if let WindowEvent::Focused(_) = event {
        let _ = window.set_effects(acrylic());
    }
}

/// 窓が後ろに回ったときもアクリルを効かせたままにする。
/// Windows は「非アクティブ」と知らされた窓のアクリルを無地に落とすので、その知らせ（WM_NCACTIVATE）を
/// 「アクティブのまま」に差し替えて渡す。Electron（Chromium）も枠なし窓で同じことをしていて、2.1.7 の見た目と揃う
#[cfg(windows)]
fn keep_looking_active(window: &WebviewWindow) {
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::WM_NCACTIVATE;

    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM, _: usize, _: usize) -> LRESULT {
        let wparam = if msg == WM_NCACTIVATE { 1 } else { wparam };
        unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
    }

    let Ok(hwnd) = window.hwnd() else { return };
    let hwnd = hwnd.0 as isize;
    // 窓の手続きの差し替えは、その窓を作ったスレッド（メイン）でしかできない
    let _ = window.run_on_main_thread(move || unsafe {
        SetWindowSubclass(hwnd as HWND, Some(proc), 1, 0);
    });
}

#[cfg(not(windows))]
fn keep_looking_active(_window: &WebviewWindow) {}

fn logical_size(window: &WebviewWindow) -> Option<(f64, f64)> {
    let scale = window.scale_factor().ok()?;
    let size = window.inner_size().ok()?.to_logical::<f64>(scale);
    Some((size.width, size.height))
}

/// 窓の大きさを、ジャケットの下が空かない縦横に直す
fn fit_main_window(window: &WebviewWindow, prefer_width: bool) {
    if window.is_maximized().unwrap_or(false) || window.is_fullscreen().unwrap_or(false) || window.is_minimized().unwrap_or(false) {
        return;
    }
    let Some((width, height)) = logical_size(window) else { return };
    if width >= height + MAIN_WIDTH_OVER_HEIGHT - 0.5 {
        return;
    }
    let next = if prefer_width {
        // 高さを変えたときは、幅を広げて合わせる
        LogicalSize::new(height + MAIN_WIDTH_OVER_HEIGHT, height)
    } else {
        // 幅を狭めたときは、高さを縮めて合わせる
        let h = (width - MAIN_WIDTH_OVER_HEIGHT).max(580.0);
        LogicalSize::new((h + MAIN_WIDTH_OVER_HEIGHT).max(1068.0), h)
    };
    let _ = window.set_size(next);
}

pub fn setup_main(app: &AppHandle) {
    let Some(main) = app.get_webview_window("main") else { return };
    let _ = main.set_effects(acrylic());
    keep_looking_active(&main);
    let window = main.clone();
    main.on_window_event(move |event| {
        keep_backdrop_alive(&window, event);
        match event {
            WindowEvent::Resized(_) => {
                let Some((w, h)) = logical_size(&window) else { return };
                let mut last = MAIN_LAST_SIZE.lock().unwrap();
                let prefer_width = (h - last.1).abs() >= (w - last.0).abs();
                *last = (w, h);
                drop(last);
                fit_main_window(&window, prefer_width);
            }
            WindowEvent::Moved(_) => {
                // 動き始めに true、止まって 250 ms たったら false（画面は動かしている間アイコンを隠す）
                if !MOVING.swap(true, Ordering::SeqCst) {
                    let _ = window.emit_to("main", "window:moving", true);
                }
                let generation = MOVE_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
                let w = window.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(250));
                    if MOVE_GENERATION.load(Ordering::SeqCst) == generation && MOVING.swap(false, Ordering::SeqCst) {
                        let _ = w.emit_to("main", "window:moving", false);
                    }
                });
            }
            WindowEvent::CloseRequested { .. } => {
                // メインを閉じたらアプリごと終える（ミニも一緒に）
                window.app_handle().exit(0);
            }
            _ => {}
        }
    });
}

pub fn main_window(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window("main")
}
pub fn mini_window(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window("mini")
}

pub fn open_mini(app: &AppHandle) {
    let Some(main) = main_window(app) else { return };
    let mini = match mini_window(app) {
        Some(m) => m,
        None => match create_mini(app) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("[windows] ミニプレイヤーを開けません: {e}");
                return;
            }
        },
    };
    if mini.is_minimized().unwrap_or(false) {
        let _ = mini.unminimize();
    }
    let _ = mini.show();
    watch_mini_hover(app.clone());
    let _ = main.emit_to("main", "window:mini-shown", true);
    let _ = main.hide();
    apply_mini_on_top(app);
}

pub fn close_mini(app: &AppHandle) {
    HOVER_GENERATION.fetch_add(1, Ordering::SeqCst);
    if let Some(mini) = mini_window(app) {
        // 出しっぱなしで畳むと、次に開いたときに出たままになる
        let _ = mini.emit_to("mini", "window:mini-hover", false);
        if mini.is_minimized().unwrap_or(false) {
            let _ = mini.unminimize();
        }
        let _ = mini.hide();
    }
    if let Some(main) = main_window(app) {
        let _ = main.emit_to("main", "window:mini-shown", false);
        let _ = main.show();
        let _ = main.set_focus();
    }
}

pub fn set_mini_on_top(app: &AppHandle, on_top: bool) {
    MINI_ON_TOP.store(on_top, Ordering::SeqCst);
    apply_mini_on_top(app);
}

fn apply_mini_on_top(app: &AppHandle) {
    if let Some(mini) = mini_window(app) {
        let _ = mini.set_always_on_top(MINI_ON_TOP.load(Ordering::SeqCst));
    }
}

pub fn focus_existing(app: &AppHandle) {
    let mini = mini_window(app).filter(|m| m.is_visible().unwrap_or(false));
    if let Some(target) = mini.or_else(|| main_window(app)) {
        let _ = target.unminimize();
        let _ = target.show();
        let _ = target.set_focus();
    }
}

fn create_mini(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    let mini = WebviewWindowBuilder::new(app, "mini", WebviewUrl::App("mini.html".into()))
        .title("PMP1 mini")
        .inner_size(MINI_SIZE, MINI_SIZE)
        .min_inner_size(MINI_MIN_SIZE, MINI_MIN_SIZE)
        .decorations(false)
        .transparent(true)
        .resizable(true)
        .maximizable(false)
        .always_on_top(MINI_ON_TOP.load(Ordering::SeqCst))
        .disable_drag_drop_handler()
        .effects(acrylic())
        .visible(false)
        .build()?;
    keep_looking_active(&mini);
    let window = mini.clone();
    mini.on_window_event(move |event| {
        keep_backdrop_alive(&window, event);
        match event {
            WindowEvent::Resized(_) => {
                // タスクバーから最小化されたらメインに戻す
                if window.is_minimized().unwrap_or(false) {
                    close_mini(window.app_handle());
                    return;
                }
                // 正方形のまま。動かした辺のほうに合わせる
                let Some((w, h)) = logical_size(&window) else { return };
                let mut side = MINI_SIDE.lock().unwrap();
                if (w - h).abs() < 1.0 {
                    *side = w;
                    return;
                }
                let horizontal = (w - *side).abs() >= (h - *side).abs();
                let next = (if horizontal { w } else { h }).max(MINI_MIN_SIZE);
                *side = next;
                let _ = window.set_size(LogicalSize::new(next, next));
            }
            WindowEvent::Destroyed => {
                HOVER_GENERATION.fetch_add(1, Ordering::SeqCst);
                if let Some(main) = main_window(window.app_handle()) {
                    let _ = main.emit_to("main", "window:mini-shown", false);
                }
            }
            _ => {}
        }
    });
    Ok(mini)
}

/// ミニの窓にマウスが入った / 出たのを知らせる（ジャケットの面は掴む所なので :hover が届かない）
fn watch_mini_hover(app: AppHandle) {
    let generation = HOVER_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    std::thread::spawn(move || {
        let mut inside = false;
        loop {
            std::thread::sleep(HOVER_POLL);
            if HOVER_GENERATION.load(Ordering::SeqCst) != generation {
                return;
            }
            let Some(mini) = mini_window(&app) else { return };
            if !mini.is_visible().unwrap_or(false) {
                return;
            }
            let (Ok(cursor), Ok(pos), Ok(size)) = (app.cursor_position(), mini.outer_position(), mini.outer_size()) else {
                continue;
            };
            let now = cursor.x >= pos.x as f64
                && cursor.x < (pos.x + size.width as i32) as f64
                && cursor.y >= pos.y as f64
                && cursor.y < (pos.y + size.height as i32) as f64;
            if now != inside {
                inside = now;
                let _ = mini.emit_to("mini", "window:mini-hover", inside);
            }
        }
    });
}
