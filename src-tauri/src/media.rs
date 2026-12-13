//! hamon-media: のスキーム（Electron 版の src/main/media-protocol.js）。
//! ライブラリの中のファイルだけを、Range（シーク）に応えて返す。
//! 画面は http://hamon-media.localhost/<相対パス> で読む（WebView2 の決まり）。

use crate::store;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use tauri::http::{header, Request, Response, StatusCode};

pub fn handle(request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
    let relative = percent_decode(request.uri().path().trim_start_matches('/'));
    let Some(path) = store::resolve_in_library(&relative) else {
        return plain(StatusCode::FORBIDDEN, "Outside of library");
    };
    let Ok(mut file) = File::open(&path) else {
        return plain(StatusCode::NOT_FOUND, "File not found");
    };
    let size = file.metadata().map(|m| m.len()).unwrap_or(0);
    let mime = mime_of(&path);
    let base = || {
        Response::builder()
            .header(header::CONTENT_TYPE, mime)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CACHE_CONTROL, "no-store")
            .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
    };

    let range = request.headers().get(header::RANGE).and_then(|v| v.to_str().ok());
    match range.map(|r| parse_range(r, size)) {
        None | Some(Range::Ignore) => {
            let mut body = Vec::with_capacity(size as usize);
            let _ = file.read_to_end(&mut body);
            base().status(StatusCode::OK).header(header::CONTENT_LENGTH, size).body(body).unwrap()
        }
        Some(Range::Unsatisfiable) => base()
            .status(StatusCode::RANGE_NOT_SATISFIABLE)
            .header(header::CONTENT_RANGE, format!("bytes */{size}"))
            .body(Vec::new())
            .unwrap(),
        Some(Range::Bytes(start, end)) => {
            let len = end - start + 1;
            let mut body = vec![0u8; len as usize];
            let ok = file.seek(SeekFrom::Start(start)).and_then(|_| file.read_exact(&mut body)).is_ok();
            if !ok {
                return plain(StatusCode::INTERNAL_SERVER_ERROR, "Read failed");
            }
            base()
                .status(StatusCode::PARTIAL_CONTENT)
                .header(header::CONTENT_LENGTH, len)
                .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{size}"))
                .body(body)
                .unwrap()
        }
    }
}

enum Range {
    Ignore,
    Unsatisfiable,
    Bytes(u64, u64),
}

fn parse_range(header: &str, size: u64) -> Range {
    let Some(spec) = header.trim().strip_prefix("bytes=") else { return Range::Ignore };
    let Some((raw_start, raw_end)) = spec.split_once('-') else { return Range::Ignore };
    if !raw_start.chars().chain(raw_end.chars()).all(|c| c.is_ascii_digit()) {
        return Range::Ignore;
    }
    let (start, end) = if raw_start.is_empty() {
        let suffix: u64 = raw_end.parse().unwrap_or(0);
        if suffix == 0 {
            return Range::Unsatisfiable;
        }
        (size.saturating_sub(suffix), size.saturating_sub(1))
    } else {
        let start: u64 = raw_start.parse().unwrap_or(u64::MAX);
        let end = if raw_end.is_empty() { size.saturating_sub(1) } else { raw_end.parse::<u64>().unwrap_or(0).min(size.saturating_sub(1)) };
        (start, end)
    };
    if size == 0 || start > end || start >= size {
        return Range::Unsatisfiable;
    }
    // 一度に返すのは 8 MiB まで（大きな WAV を丸ごと抱えないように。続きは画面側が取りに来る）
    Range::Bytes(start, end.min(start + 8 * 1024 * 1024 - 1))
}

fn plain(status: StatusCode, text: &str) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .body(text.as_bytes().to_vec())
        .unwrap()
}

fn mime_of(path: &std::path::Path) -> &'static str {
    match path.extension().map(|e| e.to_string_lossy().to_lowercase()).as_deref() {
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("flac") => "audio/flac",
        Some("m4a") => "audio/mp4",
        Some("aac") => "audio/aac",
        Some("ogg" | "opus") => "audio/ogg",
        Some("webm") => "audio/webm",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("bmp") => "image/bmp",
        _ => "application/octet-stream",
    }
}

pub fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = |c: u8| (c as char).to_digit(16);
            if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
