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

#[cfg(not(target_os = "macos"))]
fn acrylic() -> tauri::utils::config::WindowEffectsConfig {
    EffectsBuilder::new().effect(Effect::Acrylic).build()
}

/// Mac にはアクリルが無いので、サイドバーのすりガラスで代える
#[cfg(target_os = "macos")]
fn acrylic() -> tauri::utils::config::WindowEffectsConfig {
    EffectsBuilder::new().effect(Effect::Sidebar).state(tauri::window::EffectState::Active).build()
}

/// Windows は非アクティブな窓のアクリルを切るので、フォーカスが変わるたびに貼り直す（Electron 版と同じ）
fn keep_backdrop_alive(window: &WebviewWindow, event: &WindowEvent) {
    if let WindowEvent::Focused(_) = event {
        let _ = window.set_effects(acrylic());
    }
}

/// 窓の手続きに割り込む 2 つの手直し（Windows だけ）。
/// - 後ろに回ってもアクリルを効かせたままにする。Windows は「非アクティブ」と知らされた窓のアクリルを
///   無地に落とすので、その知らせ（WM_NCACTIVATE）を「アクティブのまま」に差し替える（Electron も枠なし窓で同じ）
/// - 縁を掴んで大きさを変えている間は縦横を直さず、手を離したとき（WM_EXITSIZEMOVE）に 1 回だけ直す。
///   ドラッグ中に直すと、掴んだ辺と直した大きさが取り合って画面がかくつく（Electron 版も手を離してから直す）。
///   ミニは掴んでいる間も正方形のまま広げる（WM_SIZING で四角を直す。Electron 版の setAspectRatio と同じ）
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Main = 0,
    Mini = 1,
}

static SIZING: AtomicBool = AtomicBool::new(false);
static APP: std::sync::OnceLock<AppHandle> = std::sync::OnceLock::new();

#[cfg(windows)]
fn hook_window(window: &WebviewWindow, kind: Kind) {
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        WMSZ_BOTTOM, WMSZ_BOTTOMLEFT, WMSZ_LEFT, WMSZ_RIGHT, WMSZ_TOP, WMSZ_TOPLEFT, WMSZ_TOPRIGHT, WM_ENTERSIZEMOVE,
        WM_EXITSIZEMOVE, WM_NCACTIVATE, WM_SIZING,
    };

    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM, _: usize, kind: usize) -> LRESULT {
        match msg {
            WM_NCACTIVATE => return unsafe { DefSubclassProc(hwnd, msg, 1, lparam) },
            WM_ENTERSIZEMOVE => SIZING.store(true, Ordering::SeqCst),
            WM_EXITSIZEMOVE => {
                SIZING.store(false, Ordering::SeqCst);
                if let Some(app) = APP.get() {
                    let app = app.clone();
                    let kind = if kind == Kind::Mini as usize { Kind::Mini } else { Kind::Main };
                    let _ = app.clone().run_on_main_thread(move || match kind {
                        Kind::Main => {
                            if let Some(w) = main_window(&app) {
                                refit_main(&w);
                            }
                        }
                        Kind::Mini => {
                            if let Some(w) = app.get_webview_window("mini") {
                                refit_mini(&w);
                            }
                        }
                    });
                }
            }
            WM_SIZING if kind == Kind::Mini as usize => {
                // 掴んだ辺や角に合わせて、反対側の辺を動かして正方形にする
                let rect = unsafe { &mut *(lparam as *mut RECT) };
                let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
                let edge = wparam as u32;
                let side = match edge {
                    WMSZ_LEFT | WMSZ_RIGHT => w,
                    WMSZ_TOP | WMSZ_BOTTOM => h,
                    _ => w.max(h),
                };
                if matches!(edge, WMSZ_TOP | WMSZ_TOPLEFT | WMSZ_TOPRIGHT) {
                    rect.top = rect.bottom - side;
                } else {
                    rect.bottom = rect.top + side;
                }
                if matches!(edge, WMSZ_LEFT | WMSZ_TOPLEFT | WMSZ_BOTTOMLEFT) {
                    rect.left = rect.right - side;
                } else {
                    rect.right = rect.left + side;
                }
                return 1;
            }
            _ => {}
        }
        unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
    }

    let _ = APP.set(window.app_handle().clone());
    let Ok(hwnd) = window.hwnd() else { return };
    let hwnd = hwnd.0 as isize;
    // 窓の手続きの差し替えは、その窓を作ったスレッド（メイン）でしかできない
    let _ = window.run_on_main_thread(move || unsafe {
        SetWindowSubclass(hwnd as HWND, Some(proc), 1, kind as usize);
    });
}

#[cfg(not(windows))]
fn hook_window(window: &WebviewWindow, _kind: Kind) {
    let _ = APP.set(window.app_handle().clone());
}

/// メインの縦横を直す。幅と高さのどちらを動かしたかは、前に直したときの大きさと比べて決める
fn refit_main(window: &WebviewWindow) {
    let Some((w, h)) = logical_size(window) else { return };
    let mut last = MAIN_LAST_SIZE.lock().unwrap();
    let prefer_width = (h - last.1).abs() >= (w - last.0).abs();
    *last = (w, h);
    drop(last);
    fit_main_window(window, prefer_width);
}

/// ミニを正方形に直す。動かした辺のほうに合わせる
fn refit_mini(window: &WebviewWindow) {
    let Some((w, h)) = logical_size(window) else { return };
    let mut side = MINI_SIDE.lock().unwrap();
    if (w - h).abs() < 1.0 {
        *side = w;
        return;
    }
    let horizontal = (w - *side).abs() >= (h - *side).abs();
    let next = (if horizontal { w } else { h }).max(MINI_MIN_SIZE);
    *side = next;
    drop(side);
    let _ = window.set_size(LogicalSize::new(next, next));
}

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
    hook_window(&main, Kind::Main);
    let window = main.clone();
    main.on_window_event(move |event| {
        keep_backdrop_alive(&window, event);
        match event {
            WindowEvent::Resized(_) => {
                // 縁を掴んでいる間は触らない（手を離したときに hook_window が直す）
                if !SIZING.load(Ordering::SeqCst) {
                    refit_main(&window);
                }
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

/// いま見えている窓。ミニプレイヤーに切り替えているときはそちら
pub fn visible_window(app: &AppHandle) -> Option<WebviewWindow> {
    mini_window(app).filter(|m| m.is_visible().unwrap_or(false)).or_else(|| main_window(app))
}

pub fn focus_existing(app: &AppHandle) {
    if let Some(target) = visible_window(app) {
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
    hook_window(&mini, Kind::Mini);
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
                // 正方形のまま（縁を掴んでいる間は hook_window が四角を保つ）
                if !SIZING.load(Ordering::SeqCst) {
                    refit_mini(&window);
                }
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
