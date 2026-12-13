//! 同梱の音源をライブラリへ入れる（Electron 版の src/main/bundled-content.js と
//! src/shared/bundled-content.js）。一度入れた曲は、消されても入れ直さない（deliveredContent に記録）。

use crate::store::{self, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

static COMPLETED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
static SOURCE: OnceLock<PathBuf> = OnceLock::new();

/// 同梱の音源の置き場所（起動時に main.rs が決める）
pub fn set_source(dir: PathBuf) {
    let _ = SOURCE.set(dir);
}

fn content_track_id(id: &str) -> String {
    format!("purukichi:{}", id.to_lowercase())
}

pub fn ensure_bundled_content() -> Result<()> {
    let root = store::library_root();
    if COMPLETED.lock().unwrap().contains(&root) {
        return Ok(());
    }
    let Some(source) = SOURCE.get() else { return Ok(()) };
    let manifest: Value = match fs::read_to_string(source.join("manifest.json")) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| e.to_string())?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            COMPLETED.lock().unwrap().push(root);
            return Ok(());
        }
        Err(e) => return Err(e.to_string()),
    };
    validate(&manifest)?;

    let state = store::load()?;
    let mut delivered: HashSet<String> = state["deliveredContent"]
        .as_array()
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
        .unwrap_or_default();
    delivered.extend(store::tracks(&state).iter().filter_map(|t| store::str_of(t, "id").map(str::to_owned)));
    let incoming: Vec<&Value> = manifest["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| !delivered.contains(&content_track_id(t["id"].as_str().unwrap_or(""))))
        .collect();

    store::ensure_directories()?;
    let mut tracks = Vec::new();
    for item in incoming {
        let s = |k: &str| item.get(k).and_then(Value::as_str).unwrap_or("");
        let ext = |p: &str| Path::new(p).extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
        let audio_file = format!("audio/purukichi-{}-{}{}", s("id"), s("audioSha256"), ext(s("audio")));
        let cover_file = (!s("cover").is_empty()).then(|| format!("covers/purukichi-{}{}", s("coverSha256"), ext(s("cover"))));
        copy_verified(&source.join(s("audio")), &root.join(&audio_file), s("audioSha256"))?;
        if let Some(cover) = &cover_file {
            copy_verified(&source.join(s("cover")), &root.join(cover), s("coverSha256"))?;
        }
        tracks.push(json!({
            "id": content_track_id(s("id")),
            "title": s("title"),
            "artist": item.get("artist").and_then(Value::as_str).unwrap_or("Purukichi"),
            "album": item.get("album").cloned().unwrap_or(Value::Null),
            "duration": item.get("duration").cloned().unwrap_or(Value::Null),
            "audioFile": audio_file,
            "coverFile": cover_file,
            "format": null,
            "addedAt": crate::service::now_iso(),
        }));
    }
    if store::library_root() != root {
        return Err("The library location changed. Please open it again".into());
    }
    if !tracks.is_empty() {
        store::update(|state| {
            merge_content(state, tracks);
            Ok(())
        })?;
    }
    COMPLETED.lock().unwrap().push(root);
    Ok(())
}

fn merge_content(state: &mut Value, tracks: Vec<Value>) {
    let mut received: Vec<String> = state["deliveredContent"]
        .as_array()
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
        .unwrap_or_default();
    let mut existing: HashSet<String> =
        store::tracks(state).iter().filter_map(|t| store::str_of(t, "id").map(str::to_owned)).collect();
    for track in tracks {
        let id = store::str_of(&track, "id").unwrap_or("").to_owned();
        if !received.contains(&id) && !existing.contains(&id) {
            existing.insert(id.clone());
            store::tracks_mut(state).push(track);
        }
        if !received.contains(&id) {
            received.push(id);
        }
    }
    state["deliveredContent"] = json!(received);
}

fn copy_verified(source: &Path, target: &Path, expected: &str) -> Result<()> {
    let mut file = fs::File::open(source).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if digest != expected {
        return Err("Bundled music failed verification".into());
    }
    let temporary = target.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let result = fs::copy(source, &temporary).and_then(|_| fs::rename(&temporary, target));
    let _ = fs::remove_file(&temporary);
    result.map_err(|e| e.to_string())
}

/// 置き場所の名前と、ハッシュがそろっているかだけを見る（細かい検査は配る前の scripts 側で済んでいる）
fn validate(manifest: &Value) -> Result<()> {
    if manifest["schemaVersion"] != json!(1) || !manifest["tracks"].is_array() {
        return Err("manifest.jsonにはschemaVersion: 1、contentVersion、tracksが必要です".into());
    }
    for track in manifest["tracks"].as_array().unwrap() {
        let id = track["id"].as_str().unwrap_or("");
        let ok_id = !id.is_empty() && id.len() <= 80 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if !ok_id {
            return Err("曲IDが不正、または重複しています".into());
        }
        for (field, prefix) in [("audio", "audio/"), ("cover", "covers/")] {
            let Some(path) = track[field].as_str() else {
                if field == "cover" {
                    continue;
                }
                return Err(format!("{id}: {field}のファイル指定が不正です"));
            };
            if !path.starts_with(prefix) || path.split('/').any(|p| p.is_empty() || p == "." || p == "..") || path.contains(['\\', ':']) {
                return Err(format!("{id}: {field}のファイル指定が不正です"));
            }
            let hash = track[format!("{field}Sha256")].as_str().unwrap_or("");
            if hash.len() != 64 || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err(format!("{id}: {field}のハッシュがありません"));
            }
        }
    }
    Ok(())
}
