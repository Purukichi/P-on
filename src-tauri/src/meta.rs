//! 音源のタグと音質を読む（Electron 版の src/main/metadata.js。music-metadata の代わりに lofty）。
//! format の項目名と値の形は Electron 版と同じにする（画面の Track.js がそのまま読めるように）。

use lofty::file::{AudioFile, FileType, TaggedFileExt};
use lofty::prelude::{Accessor, ItemKey};
use lofty::probe::Probe;
use serde_json::{json, Value};
use std::path::Path;

pub struct Cover {
    pub data: Vec<u8>,
    pub extension: &'static str,
}

#[derive(Default)]
pub struct Metadata {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration: Option<f64>,
    pub cover: Option<Cover>,
    pub format: Option<Value>,
}

pub fn read_metadata(path: &Path) -> Metadata {
    let tagged = match probe(path) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("[metadata] {} のタグを読めませんでした: {e}", path.display());
            return Metadata::default();
        }
    };
    let props = tagged.properties();
    let duration = props.duration().as_secs_f64();
    let tag = tagged.primary_tag().or_else(|| tagged.first_tag());
    let text = |v: Option<std::borrow::Cow<'_, str>>| clean(v.as_deref());
    let (title, artist, album, cover) = match tag {
        Some(tag) => {
            let artist = text(tag.artist()).or_else(|| clean(tag.get_string(&ItemKey::AlbumArtist)));
            let cover = tag.pictures().first().map(|p| Cover {
                data: p.data().to_vec(),
                extension: picture_extension(p.mime_type().map(|m| m.as_str()).unwrap_or("")),
            });
            (text(tag.title()), artist, text(tag.album()), cover)
        }
        None => (None, None, None, None),
    };
    Metadata {
        title,
        artist,
        album,
        duration: (duration > 0.0).then_some(duration),
        cover,
        format: Some(format_info(tagged.file_type(), props)),
    }
}

/// 音質の表示に使う項目だけ（取り込み済みの曲に後から埋めるとき）
pub fn read_format(path: &Path) -> Option<Value> {
    let tagged = probe(path).ok()?;
    Some(format_info(tagged.file_type(), tagged.properties()))
}

/// 拡張子ではなく中身で形式を見分けて読む
fn probe(path: &Path) -> Result<lofty::file::TaggedFile, String> {
    let probe = Probe::open(path).map_err(|e| e.to_string())?;
    let probe = probe.guess_file_type().map_err(|e| e.to_string())?;
    probe.read().map_err(|e| e.to_string())
}

fn format_info(kind: FileType, props: &lofty::properties::FileProperties) -> Value {
    let bits = props.bit_depth().map(u32::from);
    // music-metadata が返す名前に寄せる（Track.js の formatName がこの名前で見分ける）
    let (container, codec, lossless) = match kind {
        FileType::Mpeg => ("MPEG", "MPEG 1 Layer 3", Some(false)),
        FileType::Flac => ("FLAC", "FLAC", Some(true)),
        FileType::Wav => ("WAVE", "PCM", Some(true)),
        FileType::Aiff => ("AIFF", "PCM", Some(true)),
        // m4a は中身が AAC か ALAC か。ALAC だけ量子化ビット数を持つ
        FileType::Mp4 if bits.is_some() => ("MPEG-4", "ALAC", Some(true)),
        FileType::Mp4 => ("MPEG-4", "AAC", Some(false)),
        FileType::Aac => ("ADTS", "AAC", Some(false)),
        FileType::Opus => ("Ogg", "Opus", Some(false)),
        FileType::Vorbis => ("Ogg", "Vorbis I", Some(false)),
        FileType::Speex => ("Ogg", "Speex", Some(false)),
        FileType::Ape => ("Monkey's Audio", "Monkey's Audio", Some(true)),
        FileType::WavPack => ("WavPack", "WavPack", None),
        _ => ("", "", None),
    };
    let or_null = |s: &str| if s.is_empty() { Value::Null } else { json!(s) };
    json!({
        "container": or_null(container),
        "codec": or_null(codec),
        "sampleRate": props.sample_rate(),
        "bitsPerSample": bits,
        "bitrate": props.audio_bitrate().or(props.overall_bitrate()).map(|k| k * 1000),
        "channels": props.channels(),
        "lossless": lossless,
    })
}

fn picture_extension(mime: &str) -> &'static str {
    match mime.to_ascii_lowercase().as_str() {
        "image/png" => ".png",
        "image/webp" => ".webp",
        "image/gif" => ".gif",
        "image/bmp" => ".bmp",
        _ => ".jpg",
    }
}

pub fn is_supported_image_extension(extension: &str) -> bool {
    matches!(extension.to_ascii_lowercase().as_str(), ".jpg" | ".png" | ".webp" | ".gif" | ".bmp")
}

fn clean(value: Option<&str>) -> Option<String> {
    let text = value?.trim();
    (!text.is_empty()).then(|| text.to_owned())
}
