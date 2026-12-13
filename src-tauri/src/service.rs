//! ライブラリの操作（Electron 版の src/main/library-service.js を Rust に移したもの）。
//! 返す形（スナップショット）も同じにして、画面のコードを変えずに済ませる。

use crate::content;
use crate::meta;
use crate::store::{self, Result, AUDIO_DIR, COVER_DIR};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

pub const AUDIO_EXTENSIONS: [&str; 8] = ["mp3", "wav", "flac", "m4a", "aac", "ogg", "opus", "webm"];
pub const IMAGE_EXTENSIONS: [&str; 6] = ["jpg", "jpeg", "png", "webp", "gif", "bmp"];

// ---- 読み取り ----------------------------------------------------------------

pub fn snapshot() -> Result<Value> {
    let content_error = match content::ensure_bundled_content() {
        Ok(()) => Value::Null,
        Err(e) => {
            eprintln!("[content] 同梱音源を追加できませんでした: {e}");
            json!("Couldn’t add the bundled music. Check your free disk space and restart the app.")
        }
    };
    let data = store::load()?;
    let album_covers = data["albumCovers"].as_object().cloned().unwrap_or_default();
    let covers_dto: Map<String, Value> = album_covers
        .iter()
        .map(|(album, file)| {
            (album.clone(), json!({ "coverFile": file, "coverUrl": media_url(file.as_str()) }))
        })
        .collect();
    let tracks: Vec<Value> = store::tracks(&data)
        .iter()
        .map(|track| {
            let mut t = track.clone();
            let album_cover = store::str_of(track, "album")
                .and_then(|a| album_covers.get(a))
                .and_then(Value::as_str);
            let o = t.as_object_mut().unwrap();
            o.insert("audioUrl".into(), media_url(store::str_of(track, "audioFile")));
            o.insert("ownCoverUrl".into(), media_url(store::str_of(track, "coverFile")));
            o.insert("albumCoverUrl".into(), media_url(album_cover));
            t
        })
        .collect();
    let playlists: Vec<Value> = data["playlists"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            let mut p2 = p.clone();
            let url = media_url(store::str_of(p, "coverFile"));
            p2.as_object_mut().unwrap().insert("coverUrl".into(), url);
            p2
        })
        .collect();
    Ok(json!({
        "libraryPath": store::library_root().to_string_lossy(),
        "contentError": content_error,
        "tracks": tracks,
        "playlists": playlists,
        "albumCovers": covers_dto,
        "albumArtists": data["albumArtists"].clone(),
    }))
}

/// ライブラリ内の相対パスを、画面から読める URL へ。
/// Windows の WebView2 では独自のスキームを http://<スキーム>.localhost/ で開く決まり
pub fn media_url(relative: Option<&str>) -> Value {
    let Some(relative) = relative.filter(|r| !r.is_empty()) else { return Value::Null };
    let encoded: Vec<String> = relative.split(['/', '\\']).map(encode_component).collect();
    json!(format!("http://hamon-media.localhost/{}", encoded.join("/")))
}

/// JavaScript の encodeURIComponent と同じ規則
fn encode_component(part: &str) -> String {
    let mut out = String::new();
    for b in part.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

// ---- 保存先 ------------------------------------------------------------------

pub struct LocationCheck {
    pub ok: bool,
    pub reason: &'static str,
    pub has_library: bool,
}

pub fn inspect_location(target: &Path) -> LocationCheck {
    let current = store::library_root();
    let has_library = target.join("library.json").exists();
    if is_same_path(&current, target) {
        return LocationCheck { ok: false, reason: "That’s the current location", has_library };
    }
    if is_inside(target, &current) || is_inside(&current, target) {
        return LocationCheck {
            ok: false,
            reason: "You can’t choose a folder inside or around the current location",
            has_library,
        };
    }
    LocationCheck { ok: true, reason: "", has_library }
}

pub fn change_library_location(next_root: &Path, mode: &str) -> Result<Value> {
    let current = store::library_root();
    let check = inspect_location(next_root);
    if !check.ok {
        return Err(check.reason.into());
    }
    store::flush_writes();
    fs::create_dir_all(next_root).map_err(|e| e.to_string())?;
    if mode != "none" {
        if check.has_library {
            return Err("This folder already contains a PMP1 library".into());
        }
        copy_library_contents(&current, next_root)?;
    }
    store::set_library_root(next_root);
    store::ensure_directories()?;
    let warning = if mode == "move" { remove_library_contents(&current) } else { None };
    Ok(json!({ "snapshot": snapshot()?, "libraryPath": next_root.to_string_lossy(), "warning": warning }))
}

fn copy_library_contents(from: &Path, to: &Path) -> Result<()> {
    let source = from.join("library.json");
    if source.exists() {
        fs::copy(&source, to.join("library.json")).map_err(|e| e.to_string())?;
    }
    for dir in [AUDIO_DIR, COVER_DIR] {
        let origin = from.join(dir);
        if origin.exists() {
            copy_dir(&origin, &to.join(dir))?;
        }
    }
    Ok(())
}

fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to).map_err(|e| e.to_string())?;
    for entry in fs::read_dir(from).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let target = to.join(entry.file_name());
        if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn remove_library_contents(root: &Path) -> Option<String> {
    let mut leftovers = Vec::new();
    for entry in ["library.json", AUDIO_DIR, COVER_DIR] {
        let path = root.join(entry);
        let result = if path.is_dir() { fs::remove_dir_all(&path) } else if path.exists() { fs::remove_file(&path) } else { Ok(()) };
        if result.is_err() {
            leftovers.push(entry);
        }
    }
    // 空になっていれば入れ物ごと消す（中身が残っていれば失敗するので、同居するファイルは消えない）
    let _ = fs::remove_dir(root);
    (!leftovers.is_empty()).then(|| {
        format!("Moved, but couldn’t delete {} from the old folder ({})", leftovers.join(" / "), root.display())
    })
}

fn normalize_path(p: &Path) -> String {
    let absolute = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    absolute.to_string_lossy().trim_end_matches(['\\', '/']).to_lowercase()
}
fn is_same_path(a: &Path, b: &Path) -> bool {
    normalize_path(a) == normalize_path(b)
}
fn is_inside(child: &Path, parent: &Path) -> bool {
    normalize_path(child).starts_with(&(normalize_path(parent) + "\\"))
}

// ---- 取り込み ----------------------------------------------------------------

fn extension_of(path: &Path) -> String {
    path.extension().map(|e| format!(".{}", e.to_string_lossy().to_lowercase())).unwrap_or_default()
}
fn file_stem(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}
fn base_name(path: &Path) -> String {
    path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

pub fn import_files(file_paths: &[PathBuf]) -> Result<Value> {
    store::ensure_directories()?;
    let mut added = Vec::new();
    let mut skipped = Vec::new();
    let mut staged = Vec::new();
    let mut staged_album_covers: Vec<(String, String)> = Vec::new();

    let existing = store::load()?;
    // すでにジャケットが決まっているアルバムは、埋め込み画像を取り込まない
    let mut albums_with_cover: HashSet<String> =
        existing["albumCovers"].as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default();

    for source in file_paths {
        let extension = extension_of(source);
        if !AUDIO_EXTENSIONS.contains(&extension.trim_start_matches('.')) {
            skipped.push(base_name(source));
            continue;
        }
        match stage_one(source, &extension, |album| album.is_none_or(|a| !albums_with_cover.contains(a))) {
            Ok((mut track, cover_file)) => {
                if let Some(cover) = cover_file {
                    match store::str_of(&track, "album").map(str::to_owned) {
                        Some(album) => {
                            albums_with_cover.insert(album.clone());
                            staged_album_covers.push((album, cover));
                        }
                        None => track["coverFile"] = json!(cover),
                    }
                }
                staged.push(track);
            }
            Err(e) => {
                eprintln!("[library] {} の取り込みに失敗: {e}", source.display());
                skipped.push(base_name(source));
            }
        }
    }

    if !staged.is_empty() {
        store::update(|data| {
            for track in staged {
                added.push(track["id"].clone());
                store::tracks_mut(data).push(track);
            }
            let covers = store::object_mut(data, "albumCovers");
            for (album, cover) in staged_album_covers {
                covers.entry(album).or_insert(json!(cover));
            }
            Ok(())
        })?;
    }
    Ok(json!({ "snapshot": snapshot()?, "added": added, "skipped": skipped }))
}

/// エクスプローラーから開かれたファイル。前に開いたことのあるものは取り込み直さない
pub fn open_files(file_paths: &[PathBuf]) -> Result<Value> {
    if file_paths.is_empty() {
        return Ok(json!({ "snapshot": snapshot()?, "added": [], "skipped": [] }));
    }
    let data = store::load()?;
    let mut known: HashMap<String, Value> = HashMap::new();
    for track in store::tracks(&data) {
        let (Some(source), Some(audio)) = (store::str_of(track, "sourcePath"), store::str_of(track, "audioFile")) else {
            continue;
        };
        if store::resolve_in_library(audio).is_some_and(|p| p.exists()) {
            known.insert(normalize_path(Path::new(source)), track["id"].clone());
        }
    }
    let mut added = Vec::new();
    let mut skipped = Vec::new();
    for path in file_paths {
        let key = normalize_path(path);
        if !known.contains_key(&key) {
            let result = import_files(std::slice::from_ref(path))?;
            match result["added"].as_array().and_then(|a| a.first()) {
                Some(id) => {
                    known.insert(key.clone(), id.clone());
                }
                None => {
                    skipped.extend(result["skipped"].as_array().cloned().unwrap_or_default());
                    continue;
                }
            }
        }
        added.push(known[&key].clone());
    }
    Ok(json!({ "snapshot": snapshot()?, "added": added, "skipped": skipped }))
}

fn stage_one(
    source: &Path,
    extension: &str,
    wants_cover: impl Fn(Option<&str>) -> bool,
) -> Result<(Value, Option<String>)> {
    let original = file_stem(source);
    let meta = meta::read_metadata(source);
    // フォルダを開いたときに何の曲か分かるよう、元のファイル名を活かして保存する
    let audio_name = unique_name(&store::audio_dir(), &sanitize(&original), extension);
    fs::copy(source, store::audio_dir().join(&audio_name)).map_err(|e| e.to_string())?;

    let mut cover_file = None;
    if let Some(cover) = &meta.cover {
        if wants_cover(meta.album.as_deref()) {
            let base = match &meta.album {
                Some(album) => format!("album - {}", sanitize(album)),
                None => sanitize(&original),
            };
            let name = unique_name(&store::cover_dir(), &base, cover.extension);
            fs::write(store::cover_dir().join(&name), &cover.data).map_err(|e| e.to_string())?;
            cover_file = Some(format!("{COVER_DIR}/{name}"));
        }
    }
    let track = json!({
        "id": uuid::Uuid::new_v4().to_string(),
        "title": meta.title.clone().unwrap_or(original),
        "artist": meta.artist,
        "album": meta.album,
        "duration": meta.duration,
        "format": meta.format,
        "audioFile": format!("{AUDIO_DIR}/{audio_name}"),
        // 同じファイルを開き直したときに二重に取り込まないため
        "sourcePath": source.to_string_lossy(),
        "coverFile": null,
        "addedAt": now_iso(),
    });
    Ok((track, cover_file))
}

pub fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

pub fn backfill_formats() -> Result<Value> {
    let data = store::load()?;
    let missing: Vec<(String, String)> = store::tracks(&data)
        .iter()
        .filter(|t| t.get("format").is_none_or(Value::is_null))
        .filter_map(|t| Some((store::str_of(t, "id")?.to_owned(), store::str_of(t, "audioFile")?.to_owned())))
        .collect();
    if missing.is_empty() {
        return Ok(json!({ "snapshot": snapshot()?, "filled": 0 }));
    }
    let results: HashMap<String, Value> = missing
        .into_iter()
        .filter_map(|(id, audio)| Some((id, meta::read_format(&store::resolve_in_library(&audio)?)?)))
        .collect();
    let filled = results.len();
    store::update(|data| {
        for track in store::tracks_mut(data) {
            if let Some(format) = store::str_of(track, "id").and_then(|id| results.get(id)) {
                track["format"] = format.clone();
            }
        }
        Ok(())
    })?;
    Ok(json!({ "snapshot": snapshot()?, "filled": filled }))
}

// ---- 更新 --------------------------------------------------------------------

fn find_track<'a>(data: &'a mut Value, id: &str) -> Option<&'a mut Value> {
    store::tracks_mut(data).iter_mut().find(|t| store::str_of(t, "id") == Some(id))
}

pub fn update_track(track_id: &str, patch: &Value) -> Result<Value> {
    store::update(|data| {
        let track = find_track(data, track_id).ok_or("Track not found")?;
        if let Some(v) = patch.get("title") {
            if let Some(title) = normalize(v) {
                track["title"] = json!(title);
            }
        }
        for key in ["artist", "album"] {
            if let Some(v) = patch.get(key) {
                track[key] = json!(normalize(v));
            }
        }
        if let Some(d) = patch.get("duration").and_then(Value::as_f64) {
            track["duration"] = json!(d);
        }
        Ok(())
    })?;
    snapshot()
}

fn copy_image(image: &Path, base: &str) -> Result<String> {
    let extension = extension_of(image);
    if !meta::is_supported_image_extension(&extension) {
        return Err("Unsupported image format (jpg / png / webp / gif / bmp)".into());
    }
    let name = unique_name(&store::cover_dir(), base, &extension);
    fs::copy(image, store::cover_dir().join(&name)).map_err(|e| e.to_string())?;
    Ok(format!("{COVER_DIR}/{name}"))
}

pub fn set_cover(track_id: &str, image: Option<&Path>) -> Result<Value> {
    store::ensure_directories()?;
    let mut data = store::load()?;
    let track = find_track(&mut data, track_id).ok_or("Track not found")?;
    let audio = store::str_of(track, "audioFile").unwrap_or("track").to_owned();
    let previous = store::str_of(track, "coverFile").map(str::to_owned);
    let next = match image {
        Some(image) => Some(copy_image(image, &sanitize(&file_stem(Path::new(&audio))))?),
        None => None,
    };
    store::update(|data| {
        if let Some(t) = find_track(data, track_id) {
            t["coverFile"] = json!(next);
        }
        Ok(())
    })?;
    remove_file(previous.as_deref());
    snapshot()
}

pub fn replace_audio(track_id: &str, file: &Path) -> Result<Value> {
    store::ensure_directories()?;
    let mut data = store::load()?;
    let track = find_track(&mut data, track_id).ok_or("Track not found")?;
    let previous = store::str_of(track, "audioFile").map(str::to_owned);
    let extension = extension_of(file);
    if !AUDIO_EXTENSIONS.contains(&extension.trim_start_matches('.')) {
        return Err(format!("Unsupported audio format ({})", AUDIO_EXTENSIONS.join(" / ")));
    }
    let name = unique_name(&store::audio_dir(), &sanitize(&file_stem(file)), &extension);
    fs::copy(file, store::audio_dir().join(&name)).map_err(|e| e.to_string())?;
    // 長さと音質は新しい音源のもの。曲名やジャケットは読まない（差し替えるのは音だけ）
    let meta = meta::read_metadata(&store::audio_dir().join(&name));
    store::update(|data| {
        if let Some(t) = find_track(data, track_id) {
            t["audioFile"] = json!(format!("{AUDIO_DIR}/{name}"));
            t["sourcePath"] = json!(file.to_string_lossy());
            t["duration"] = json!(meta.duration);
            t["format"] = json!(meta.format);
        }
        Ok(())
    })?;
    remove_file(previous.as_deref());
    snapshot()
}

pub fn set_album_for_tracks(track_ids: &[String], album: &Value) -> Result<Value> {
    let album = normalize(album);
    store::update(|data| {
        for t in store::tracks_mut(data) {
            if store::str_of(t, "id").is_some_and(|id| track_ids.iter().any(|x| x == id)) {
                t["album"] = json!(album);
            }
        }
        Ok(())
    })?;
    snapshot()
}

pub fn set_artist_for_tracks(track_ids: &[String], artist: &Value) -> Result<Value> {
    let artist = normalize(artist);
    store::update(|data| {
        for t in store::tracks_mut(data) {
            if store::str_of(t, "id").is_some_and(|id| track_ids.iter().any(|x| x == id)) {
                t["artist"] = json!(artist);
            }
        }
        Ok(())
    })?;
    snapshot()
}

pub fn reorder_tracks(ordered: &[String]) -> Result<Value> {
    store::update(|data| {
        let tracks = store::tracks_mut(data);
        let by_id: HashMap<String, Value> =
            tracks.iter().filter_map(|t| Some((store::str_of(t, "id")?.to_owned(), t.clone()))).collect();
        let wanted: Vec<&String> = ordered.iter().filter(|id| by_id.contains_key(*id)).collect();
        let moving: HashSet<&String> = wanted.iter().copied().collect();
        let slots: Vec<usize> = tracks
            .iter()
            .enumerate()
            .filter(|(_, t)| store::str_of(t, "id").is_some_and(|id| moving.contains(&id.to_owned())))
            .map(|(i, _)| i)
            .collect();
        // 数が合わないときは触らない（削除と行き違ったとき）
        if slots.len() == wanted.len() {
            for (slot, id) in slots.into_iter().zip(wanted) {
                tracks[slot] = by_id[id].clone();
            }
        }
        Ok(())
    })?;
    snapshot()
}

fn has_album(data: &Value, album: &str) -> bool {
    store::tracks(data).iter().any(|t| store::str_of(t, "album") == Some(album))
}

pub fn set_album_artist(album: &str, artist: &Value) -> Result<Value> {
    if !has_album(&store::load()?, album) {
        return Err("Album not found".into());
    }
    let value = normalize(artist);
    store::update(|data| {
        let artists = store::object_mut(data, "albumArtists");
        match value {
            Some(v) => {
                artists.insert(album.to_owned(), json!(v));
            }
            None => {
                artists.remove(album);
            }
        }
        Ok(())
    })?;
    snapshot()
}

pub fn rename_album(old: &str, new: &Value) -> Result<Value> {
    let album = normalize(new).ok_or("Enter an album name")?;
    store::update(|data| {
        for t in store::tracks_mut(data) {
            if store::str_of(t, "album") == Some(old) {
                t["album"] = json!(album);
            }
        }
        for key in ["albumCovers", "albumArtists"] {
            let map = store::object_mut(data, key);
            if let Some(v) = map.remove(old) {
                // 移動先にすでに設定があるときは、そちらを尊重して上書きしない
                map.entry(album.clone()).or_insert(v);
            }
        }
        Ok(())
    })?;
    snapshot()
}

pub fn set_album_cover(album: &str, image: Option<&Path>) -> Result<Value> {
    store::ensure_directories()?;
    let data = store::load()?;
    if !has_album(&data, album) {
        return Err("Album not found".into());
    }
    let next = match image {
        Some(image) => Some(copy_image(image, &format!("album - {}", sanitize(album)))?),
        None => None,
    };
    let previous = data["albumCovers"].get(album).and_then(Value::as_str).map(str::to_owned);
    store::update(|data| {
        let covers = store::object_mut(data, "albumCovers");
        match &next {
            Some(file) => {
                covers.insert(album.to_owned(), json!(file));
            }
            None => {
                covers.remove(album);
            }
        }
        Ok(())
    })?;
    remove_file(previous.as_deref());
    snapshot()
}

// ---- 削除 --------------------------------------------------------------------

/// 音源とジャケットを実ファイルごと消し、プレイリストからも取り除く
pub fn delete_track(track_id: &str) -> Result<Value> {
    let data = store::load()?;
    let Some(track) = store::tracks(&data).iter().find(|t| store::str_of(t, "id") == Some(track_id)).cloned() else {
        return snapshot();
    };
    let mut orphaned = Vec::new();
    store::update(|data| {
        store::tracks_mut(data).retain(|t| store::str_of(t, "id") != Some(track_id));
        for p in store::playlists_mut(data) {
            if let Some(ids) = p.get_mut("trackIds").and_then(Value::as_array_mut) {
                ids.retain(|id| id.as_str() != Some(track_id));
            }
        }
        // アルバム最後の 1 曲が消えたら、そのアルバムのジャケットとアーティストも道連れにする
        if let Some(album) = store::str_of(&track, "album") {
            if !has_album(data, album) {
                if let Some(cover) = store::object_mut(data, "albumCovers").remove(album) {
                    orphaned.extend(cover.as_str().map(str::to_owned));
                }
                store::object_mut(data, "albumArtists").remove(album);
            }
        }
        Ok(())
    })?;
    remove_file(store::str_of(&track, "audioFile"));
    remove_file(store::str_of(&track, "coverFile"));
    for cover in orphaned {
        remove_file(Some(&cover));
    }
    snapshot()
}

// ---- プレイリスト ------------------------------------------------------------

fn find_playlist<'a>(data: &'a mut Value, id: &str) -> Option<&'a mut Value> {
    store::playlists_mut(data).iter_mut().find(|p| store::str_of(p, "id") == Some(id))
}

pub fn create_playlist(name: &Value) -> Result<Value> {
    let id = uuid::Uuid::new_v4().to_string();
    let playlist = json!({
        "id": id,
        "name": normalize(name).unwrap_or_else(|| "New playlist".into()),
        "trackIds": [],
        "createdAt": now_iso(),
    });
    store::update(|data| {
        store::playlists_mut(data).push(playlist);
        Ok(())
    })?;
    Ok(json!({ "snapshot": snapshot()?, "playlistId": id }))
}

pub fn rename_playlist(id: &str, name: &Value) -> Result<Value> {
    store::update(|data| {
        if let (Some(p), Some(name)) = (find_playlist(data, id), normalize(name)) {
            p["name"] = json!(name);
        }
        Ok(())
    })?;
    snapshot()
}

pub fn set_playlist_cover(id: &str, image: Option<&Path>) -> Result<Value> {
    store::ensure_directories()?;
    let mut data = store::load()?;
    let playlist = find_playlist(&mut data, id).ok_or("Playlist not found")?;
    let name = store::str_of(playlist, "name").unwrap_or("").to_owned();
    let previous = store::str_of(playlist, "coverFile").map(str::to_owned);
    let next = match image {
        Some(image) => Some(copy_image(image, &format!("playlist - {}", sanitize(&name)))?),
        None => None,
    };
    store::update(|data| {
        if let Some(p) = find_playlist(data, id) {
            p["coverFile"] = json!(next);
        }
        Ok(())
    })?;
    remove_file(previous.as_deref());
    snapshot()
}

pub fn delete_playlist(id: &str) -> Result<Value> {
    let mut data = store::load()?;
    // 入れ物を消したらジャケットも道連れにする（曲そのものは残す）
    let cover = find_playlist(&mut data, id).and_then(|p| store::str_of(p, "coverFile").map(str::to_owned));
    store::update(|data| {
        store::playlists_mut(data).retain(|p| store::str_of(p, "id") != Some(id));
        Ok(())
    })?;
    remove_file(cover.as_deref());
    snapshot()
}

pub fn add_to_playlist(id: &str, track_ids: &[String]) -> Result<Value> {
    store::update(|data| {
        let known: HashSet<String> =
            store::tracks(data).iter().filter_map(|t| store::str_of(t, "id").map(str::to_owned)).collect();
        let playlist = find_playlist(data, id).ok_or("Playlist not found")?;
        let ids = playlist["trackIds"].as_array_mut().ok_or("Playlist not found")?;
        for tid in track_ids {
            if known.contains(tid) && !ids.iter().any(|x| x.as_str() == Some(tid)) {
                ids.push(json!(tid));
            }
        }
        Ok(())
    })?;
    snapshot()
}

pub fn reorder_playlist(id: &str, ordered: &[String]) -> Result<Value> {
    store::update(|data| {
        let playlist = find_playlist(data, id).ok_or("Playlist not found")?;
        let current: Vec<String> = playlist["trackIds"]
            .as_array()
            .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
            .unwrap_or_default();
        let mut next: Vec<String> = ordered.iter().filter(|x| current.contains(x)).cloned().collect();
        for x in current {
            if !next.contains(&x) {
                next.push(x);
            }
        }
        playlist["trackIds"] = json!(next);
        Ok(())
    })?;
    snapshot()
}

pub fn remove_from_playlist(id: &str, track_id: &str) -> Result<Value> {
    store::update(|data| {
        if let Some(ids) = find_playlist(data, id).and_then(|p| p["trackIds"].as_array_mut()) {
            ids.retain(|x| x.as_str() != Some(track_id));
        }
        Ok(())
    })?;
    snapshot()
}

// ---- 小物 --------------------------------------------------------------------

fn normalize(value: &Value) -> Option<String> {
    let text = value.as_str()?.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// Windows のファイル名に使えない字を _ に。末尾のドットと空白は Windows が嫌うので落とす
fn sanitize(name: &str) -> String {
    let replaced: String =
        name.chars().map(|c| if "\"*/:<>?\\|".contains(c) { '_' } else { c }).collect();
    let trimmed = replaced.trim_end_matches(['.', ' ']);
    // JavaScript の slice(0, 80) は UTF-16 の単位で数える
    let utf16: Vec<u16> = trimmed.encode_utf16().take(80).collect();
    let cut = String::from_utf16_lossy(&utf16);
    let cleaned = cut.trim();
    if cleaned.is_empty() { "track".into() } else { cleaned.into() }
}

/// 同名ファイルがあれば ` (2)` を足して衝突を避ける
fn unique_name(dir: &Path, base: &str, extension: &str) -> String {
    let mut candidate = format!("{base}{extension}");
    let mut counter = 2;
    while dir.join(&candidate).exists() {
        candidate = format!("{base} ({counter}){extension}");
        counter += 1;
    }
    candidate
}

fn remove_file(relative: Option<&str>) {
    let Some(path) = relative.and_then(store::resolve_in_library) else { return };
    if let Err(e) = fs::remove_file(&path) {
        if e.kind() != std::io::ErrorKind::NotFound {
            eprintln!("[library] {} を削除できません: {e}", path.display());
        }
    }
}
