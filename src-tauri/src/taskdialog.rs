//! Windows の確認ダイアログ（TaskDialog）を直接出す。
//! ダイアログのプラグインはボタンが 3 つまでで、閉じるボタンが 3 つ目と同じ扱いになるため、
//! 「移動 / コピー / 移動しない / キャンセル」のように 4 つ並べたいときはここを使う（Electron 版と同じ並び）。

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use windows_sys::Win32::UI::Controls::{
    TaskDialogIndirect, TASKDIALOGCONFIG, TASKDIALOG_BUTTON, TDCBF_CANCEL_BUTTON, TDF_ALLOW_DIALOG_CANCELLATION,
    TDF_POSITION_RELATIVE_TO_WINDOW, TDF_USE_COMMAND_LINKS,
};

const FIRST_ID: i32 = 100;

fn wide(text: &str) -> Vec<u16> {
    std::ffi::OsStr::new(text).encode_wide().chain(std::iter::once(0)).collect()
}

/// 選ばれたボタンの番号を返す。キャンセル（ボタン・閉じる・Esc）は None。
/// buttons は大きなボタン（コマンドリンク）として並び、その下に OS の言葉の「キャンセル」が付く。
pub fn ask(parent: Option<*mut c_void>, title: &str, message: &str, detail: &str, buttons: &[&str]) -> Option<usize> {
    let title_w = wide(title);
    let message_w = wide(message);
    let detail_w = wide(detail);
    let labels: Vec<Vec<u16>> = buttons.iter().map(|b| wide(b)).collect();
    let items: Vec<TASKDIALOG_BUTTON> = labels
        .iter()
        .enumerate()
        .map(|(i, label)| TASKDIALOG_BUTTON { nButtonID: FIRST_ID + i as i32, pszButtonText: label.as_ptr() })
        .collect();

    // SAFETY: 全部のフィールドを 0 にしてから必要なものだけ埋める（TaskDialog の決まった使い方）。
    // 文字列とボタンの配列は、この関数の終わりまで生きている
    let mut config: TASKDIALOGCONFIG = unsafe { std::mem::zeroed() };
    config.cbSize = std::mem::size_of::<TASKDIALOGCONFIG>() as u32;
    config.hwndParent = parent.unwrap_or(std::ptr::null_mut());
    config.dwFlags = TDF_ALLOW_DIALOG_CANCELLATION | TDF_USE_COMMAND_LINKS | TDF_POSITION_RELATIVE_TO_WINDOW;
    config.dwCommonButtons = TDCBF_CANCEL_BUTTON;
    config.pszWindowTitle = title_w.as_ptr();
    config.pszMainInstruction = message_w.as_ptr();
    config.pszContent = detail_w.as_ptr();
    config.cButtons = items.len() as u32;
    config.pButtons = items.as_ptr();
    config.nDefaultButton = FIRST_ID;

    let mut pressed = 0i32;
    let result = unsafe { TaskDialogIndirect(&config, &mut pressed, std::ptr::null_mut(), std::ptr::null_mut()) };
    if result < 0 {
        return None;
    }
    let index = pressed - FIRST_ID;
    (0..buttons.len() as i32).contains(&index).then_some(index as usize)
}
