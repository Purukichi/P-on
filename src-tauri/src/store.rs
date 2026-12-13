//! library.json の読み書きと、ライブラリの置き場所（src/main/library-store.js と同じ決まり）。
//!
//! 中身は serde_json::Value のまま扱う。Electron 版が書いた項目（sourcePath や addedAt、
//! これから足される項目も）を落とさずに書き戻すため。

use serde_json::{json, Map, Value};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, OnceLock};

pub const AUDIO_DIR: &str = "audio";
pub const COVER_DIR: &str = "covers";
const LIBRARY_DIR: &str = "P-on";
const LEGACY_LIBRARY_DIR: &str = "HAMON";

pub type Result<T> = std::result::Result<T, String>;

struct State {
    root: Option<PathBuf>,
    cache: Option<Value>,
}

static STATE: Mutex<State> = Mutex::new(State { root: None, cache: None });
/// 書き込みを 1 本にそろえる（Electron 版の writeChain と同じ役目）
static WRITE: Mutex<()> = Mutex::new(());

/// userData。Electron 版と同じ %APPDATA%\P-on（P_ON_USER_DATA_DIR で差し替えられる）
pub fn user_data_dir() -> PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        if let Ok(dir) = std::env::var("P_ON_USER_DATA_DIR") {
            if !dir.trim().is_empty() {
                return PathBuf::from(dir.trim());
            }
        }
        dirs::config_dir().unwrap_or_default().join(LIBRARY_DIR)
    })
    .clone()
}

pub fn library_root() -> PathBuf {
    let mut state = STATE.lock().unwrap();
    state.root.get_or_insert_with(resolve_initial_root).clone()
}

fn resolve_initial_root() -> PathBuf {
    for key in ["P_ON_LIBRARY_DIR", "HAMON_LIBRARY_DIR"] {
        if let Ok(dir) = std::env::var(key) {
            if !dir.trim().is_empty() {
                return PathBuf::from(dir.trim());
            }
        }
    }
    let legacy_config = dirs::config_dir().unwrap_or_default().join(LEGACY_LIBRARY_DIR).join("config.json");
    if let Some(stored) = read_root_from(&config_file()).or_else(|| read_root_from(&legacy_config)) {
        write_stored_root(&stored);
        return stored;
    }
    let documents = dirs::document_dir().unwrap_or_default();
    let preferred = documents.join(LIBRARY_DIR);
    let legacy = documents.join(LEGACY_LIBRARY_DIR);
    if !preferred.exists() && legacy.exists() {
        write_stored_root(&legacy);
        return legacy;
    }
    preferred
}

pub fn set_library_root(next: &Path) {
    let mut state = STATE.lock().unwrap();
    state.root = Some(next.to_path_buf());
    state.cache = None;
    write_stored_root(next);
}

fn config_file() -> PathBuf {
    user_data_dir().join("config.json")
}

fn read_root_from(file: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(file).ok()?;
    let parsed: Value = serde_json::from_str(&text).ok()?;
    let dir = parsed.get("libraryDir")?.as_str()?.trim();
    (!dir.is_empty()).then(|| PathBuf::from(dir))
}

fn write_stored_root(dir: &Path) {
    let _ = fs::create_dir_all(user_data_dir());
    let body = serde_json::to_string_pretty(&json!({ "libraryDir": dir.to_string_lossy() })).unwrap();
    if let Err(e) = fs::write(config_file(), body) {
        eprintln!("[library] 保存先を記録できませんでした: {e}");
    }
}

pub fn audio_dir() -> PathBuf {
    library_root().join(AUDIO_DIR)
}
pub fn cover_dir() -> PathBuf {
    library_root().join(COVER_DIR)
}
pub fn library_file() -> PathBuf {
    library_root().join("library.json")
}

/// ライブラリ内の相対パスを絶対パスへ。外を指していたら None
pub fn resolve_in_library(relative: &str) -> Option<PathBuf> {
    let relative = Path::new(relative);
    let mut out = library_root();
    let mut depth = 0;
    for part in relative.components() {
        match part {
            Component::Normal(p) => {
                out.push(p);
                depth += 1;
            }
            Component::CurDir => {}
            _ => return None,
        }
    }
    (depth > 0).then_some(out)
}

pub fn ensure_directories() -> Result<()> {
    fs::create_dir_all(audio_dir()).map_err(|e| e.to_string())?;
    fs::create_dir_all(cover_dir()).map_err(|e| e.to_string())
}

fn empty() -> Value {
    json!({ "version": 1, "tracks": [], "playlists": [], "albumCovers": {}, "albumArtists": {}, "deliveredContent": [] })
}

/// library.json を読む（無ければ空のライブラリ。読めない形なら上書きしないよう失敗にする）
pub fn load() -> Result<Value> {
    if let Some(cache) = &STATE.lock().unwrap().cache {
        return Ok(cache.clone());
    }
    let file = library_file();
    let data = match fs::read_to_string(&file) {
        Ok(text) => {
            let parsed: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
                .map_err(|e| format!("library.json を読めませんでした: {e}"))?;
            let array = |key: &str| match parsed.get(key) {
                Some(Value::Array(a)) => Value::Array(a.clone()),
                _ => Value::Array(Vec::new()),
            };
            let object = |key: &str| match parsed.get(key) {
                Some(Value::Object(o)) => Value::Object(o.clone()),
                _ => Value::Object(Map::new()),
            };
            json!({
                "version": parsed.get("version").cloned().unwrap_or(json!(1)),
                "tracks": array("tracks"),
                "playlists": array("playlists"),
                "deliveredContent": array("deliveredContent"),
                "albumCovers": object("albumCovers"),
                "albumArtists": object("albumArtists"),
            })
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => empty(),
        Err(e) => return Err(format!("library.json を読めませんでした: {e}")),
    };
    STATE.lock().unwrap().cache = Some(data.clone());
    Ok(data)
}

/// 中身を書き換えて保存する。mutator が失敗したら何も書かない
pub fn update<F>(mutator: F) -> Result<Value>
where
    F: FnOnce(&mut Value) -> Result<()>,
{
    let _guard = WRITE.lock().unwrap();
    let mut data = load()?;
    mutator(&mut data)?;
    persist(&data)?;
    STATE.lock().unwrap().cache = Some(data.clone());
    Ok(data)
}

/// 書きかけを待つ（保存先を移す前に呼ぶ）
pub fn flush_writes() {
    drop(WRITE.lock().unwrap());
}

fn persist(data: &Value) -> Result<()> {
    ensure_directories()?;
    // 書き込み途中で落ちても library.json が壊れないよう、一時ファイル経由で差し替える
    let target = library_file();
    let temporary = target.with_extension("json.tmp");
    let text = serde_json::to_string_pretty(data).map_err(|e| e.to_string())?;
    fs::write(&temporary, text).map_err(|e| e.to_string())?;
    fs::rename(&temporary, &target).map_err(|e| e.to_string())
}

// ---- 中身を触るための小物 ----

pub fn tracks(data: &Value) -> &Vec<Value> {
    data["tracks"].as_array().expect("tracks は配列")
}
pub fn tracks_mut(data: &mut Value) -> &mut Vec<Value> {
    data["tracks"].as_array_mut().expect("tracks は配列")
}
pub fn playlists_mut(data: &mut Value) -> &mut Vec<Value> {
    data["playlists"].as_array_mut().expect("playlists は配列")
}
pub fn object_mut<'a>(data: &'a mut Value, key: &str) -> &'a mut Map<String, Value> {
    data[key].as_object_mut().expect("オブジェクト")
}
pub fn str_of<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}
