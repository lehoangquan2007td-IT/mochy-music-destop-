//! Normal (YouTube) songs played through the song modules that are on (port
//! of Android `MusicService.routeStream` + `SourceModules.route`): the
//! enabled modules are asked for the song at once, the first one in the
//! Modules page's order that has it plays it, and YouTube plays it when none
//! does, when they take too long, or when a module's stream won't play.
//!
//! A module's stream is handed on as a [`StreamResult`] so the rest of the
//! player (prefetch, crossfade / Mix It preloading, stream info) treats it
//! like any other; [`playing_from`] says which module a song came from.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use mochy_core::models::{Song, TrackMeta};
use mochy_core::settings::AudioQuality;
use mochy_innertube::{AudioFormat, StreamResult};
use mochy_modules::SongSource;
use mochy_modules::builtin::Found;
use mochy_modules::playback::{self as route, Route};

use crate::services::Services;

/// A module whose stream failed for a song isn't asked for it again for this long.
const FAILED_FOR: Duration = Duration::from_secs(10 * 60);

/// Where a song is playing from, when it's a module.
#[derive(Debug, Clone, PartialEq)]
pub struct PlayingFrom {
    pub module_id: String,
    pub name: String,
    /// "FLAC", "Hi-Res FLAC", "AAC 320"…
    pub quality: String,
}

static FROM: LazyLock<Mutex<HashMap<String, PlayingFrom>>> = LazyLock::new(Default::default);
static FAILED: LazyLock<Mutex<HashMap<String, Vec<(String, Instant)>>>> = LazyLock::new(Default::default);

/// The module a song's latest stream came from (`None`: YouTube or a file).
pub fn playing_from(video_id: &str) -> Option<PlayingFrom> {
    FROM.lock().ok()?.get(video_id).cloned()
}

pub(crate) fn set_from(video_id: &str, from: Option<PlayingFrom>) {
    crate::stream_facts::note_module(video_id, from.as_ref().map(|f| (f.name.clone(), f.quality.clone())));
    let Ok(mut map) = FROM.lock() else { return };
    match from {
        Some(f) => {
            if map.len() > 64 {
                map.clear();
            }
            map.insert(video_id.to_owned(), f);
        }
        None => {
            map.remove(video_id);
        }
    }
}

/// The song's stream wouldn't play. When it came from a module, that module
/// is passed over for the song for a while and `true` says "try it again"
/// (the next module or YouTube plays it); `false`: it wasn't a module's.
pub fn stream_failed(video_id: &str) -> bool {
    let Some(from) = FROM.lock().ok().and_then(|mut m| m.remove(video_id)) else { return false };
    crate::stream_facts::note_module(video_id, None);
    tracing::info!(module = %from.module_id, video_id, "module stream failed; trying the song again without it");
    if let Ok(mut f) = FAILED.lock() {
        f.retain(|_, list| {
            list.retain(|(_, at)| at.elapsed() < FAILED_FOR);
            !list.is_empty()
        });
        f.entry(video_id.to_owned()).or_default().push((from.module_id, Instant::now()));
    }
    true
}

fn skipped(video_id: &str) -> Vec<String> {
    FAILED.lock().ok().and_then(|f| f.get(video_id).map(|l| l.iter().filter(|(_, at)| at.elapsed() < FAILED_FOR).map(|(id, _)| id.clone()).collect())).unwrap_or_default()
}

/// The enabled song modules worth asking right now, in order.
pub fn playback_sources() -> Vec<SongSource> {
    let all: Vec<SongSource> = super::hub().reg.enabled().filter_map(SongSource::of).collect();
    all.into_iter().filter(SongSource::usable).collect()
}

/// Whether normal songs go through the modules at all (any song module on).
pub fn active() -> bool {
    super::hub().reg.enabled().any(|m| m.adds(mochy_modules::Feature::Songs))
}

/// A module's stream as the player's stream record.
pub fn stream_result(found: &Found, name: &str) -> StreamResult {
    let s = &found.stream;
    let codec = s.codec.as_deref().unwrap_or("").to_ascii_uppercase();
    let (format, mime, codecs) = match codec.as_str() {
        "FLAC" => (AudioFormat::Flac, "audio/flac", Some("flac")),
        "AAC" => (AudioFormat::AacM4a, "audio/mp4", Some("mp4a.40.2")),
        "MP3" => (AudioFormat::Mp3, "audio/mpeg", Some("mp3")),
        "OPUS" => (AudioFormat::OpusWebm, "audio/webm", Some("opus")),
        _ => (AudioFormat::Unknown, "", None),
    };
    // "AAC 320" → 320 kbps; lossless has no fixed bitrate
    let bitrate = (format != AudioFormat::Flac).then(|| s.quality_label.split_whitespace().find_map(|w| w.parse::<u32>().ok())).flatten();
    let headers = if s.headers.is_empty() { vec![("User-Agent".to_owned(), "Mochy".to_owned())] } else { s.headers.clone() };
    StreamResult {
        url: s.url.clone(),
        format,
        itag: None,
        bitrate_kbps: bitrate,
        sample_rate_hz: s.sample_rate,
        content_length: None,
        loudness_db: None,
        headers,
        expires_at_unix: None,
        client: name.to_owned(),
        mime_type: mime.to_owned(),
        codecs: codecs.map(str::to_owned),
        channels: None,
        approx_duration_ms: found.track.duration_ms,
        alternatives: Vec::new(),
    }
}

/// The stream for a normal song: from the first enabled module that has it,
/// else from YouTube (started alongside after a moment, so a miss costs
/// little). Notes where it came from for [`playing_from`].
pub async fn resolve(svc: Services, song: Song, quality: AudioQuality) -> Result<StreamResult, String> {
    let Some(video_id) = song.video_id.clone() else { return Err("song has no source".into()) };
    let youtube = {
        let (svc, vid) = (svc.clone(), video_id.clone());
        async move {
            let c = svc.ytm().await.map_err(|e| format!("offline: {e}"))?;
            c.resolve_stream(&vid, quality).await.map_err(|e| e.to_string())
        }
    };
    let skip = skipped(&video_id);
    let sources: Vec<SongSource> = playback_sources().into_iter().filter(|s| !skip.contains(&s.id)).collect();
    if sources.is_empty() || song.title.trim().is_empty() {
        let r = youtube.await;
        set_from(&video_id, None);
        return r;
    }
    let q = super::query_of(&TrackMeta::from(&song));
    let names: HashMap<String, String> = sources.iter().map(|s| (s.id.clone(), s.name.clone())).collect();
    let asks: Vec<_> = sources
        .into_iter()
        .map(|s| {
            let q = q.clone();
            (s.id.clone(), async move { s.resolve(&q).await })
        })
        .collect();
    let started = Instant::now();
    match route::with_fallback(route::first_found(asks, route::MODULE_DEADLINE), youtube, route::HEDGE_AFTER).await {
        Route::Module(id, found) => {
            let name = names.get(&id).cloned().unwrap_or_else(|| id.clone());
            tracing::info!(module = %id, title = %song.title, matched = %found.track.title, quality = %found.stream.quality_label, ms = started.elapsed().as_millis() as u64, "playing from a module");
            let st = stream_result(&found, &name);
            set_from(&video_id, Some(PlayingFrom { module_id: id, name, quality: found.stream.quality_label.clone() }));
            Ok(st)
        }
        Route::Fallback(r) => {
            tracing::debug!(title = %song.title, ms = started.elapsed().as_millis() as u64, "no module has it; YouTube plays it");
            set_from(&video_id, None);
            r
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mochy_modules::{CatalogTrack, ModuleStream, StreamKind};

    fn found(codec: &str, label: &str) -> Found {
        Found {
            track: CatalogTrack { id: "1".into(), duration_ms: Some(173_000), ..Default::default() },
            stream: ModuleStream {
                url: "https://cdn.example/1".into(),
                kind: StreamKind::File,
                codec: Some(codec.into()),
                quality_label: label.into(),
                sample_rate: Some(44_100),
                bit_depth: Some(16),
                headers: vec![("User-Agent".into(), "UA".into())],
            },
            confidence: 0.9,
        }
    }

    #[test]
    fn module_streams_become_stream_records() {
        let st = stream_result(&found("FLAC", "FLAC"), "Monochrome");
        assert_eq!((st.format, st.bitrate_kbps, st.mime_type.as_str(), st.client.as_str()), (AudioFormat::Flac, None, "audio/flac", "Monochrome"));
        assert_eq!(crate::stream_facts::codec_of(&st.mime_type, st.codecs.as_deref()), Some("FLAC"));
        assert_eq!(st.headers, vec![("User-Agent".to_owned(), "UA".to_owned())]);
        let st = stream_result(&found("AAC", "AAC 320"), "JioSaavn");
        assert_eq!((st.format, st.bitrate_kbps), (AudioFormat::AacM4a, Some(320)));
        assert_eq!(crate::stream_facts::codec_of(&st.mime_type, st.codecs.as_deref()), Some("AAC"));
        assert_eq!(crate::controller::format_label(&st), "AAC 320 kbps");
    }

    #[test]
    fn a_failed_module_stream_is_tried_again_without_that_module() {
        let vid = "test-failed-module-vid";
        assert!(!stream_failed(vid), "nothing from a module: the usual error path");
        set_from(vid, Some(PlayingFrom { module_id: "monochrome".into(), name: "Monochrome".into(), quality: "FLAC".into() }));
        assert_eq!(playing_from(vid).map(|f| f.name), Some("Monochrome".into()));
        assert!(stream_failed(vid));
        assert_eq!(playing_from(vid), None);
        assert_eq!(skipped(vid), vec!["monochrome".to_owned()]);
        // the retry (from YouTube) failing too goes the usual way: no loop
        assert!(!stream_failed(vid));
    }

    /// Live (not run by default): each built-in module finds a song the way
    /// playback asks for it, and the desktop decoder plays its stream.
    /// `cargo test -p mochy-app live_builtin_modules_decode -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_builtin_modules_decode() {
        use mochy_modules::{Registry, TrackQuery};
        let root = std::env::temp_dir().join(format!("mochy-app-live-builtin-{}", std::process::id()));
        let reg = Registry::load(&root);
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let cases = [
            ("monochrome", TrackQuery { title: "Eastside".into(), artists: vec!["benny blanco".into(), "Halsey".into(), "Khalid".into()], duration_secs: Some(173), ..Default::default() }),
            ("jiosaavn", TrackQuery { title: "Tum Hi Ho".into(), artists: vec!["Arijit Singh".into()], duration_secs: Some(262), ..Default::default() }),
        ];
        for (id, q) in cases {
            let src = SongSource::of(reg.get(id).unwrap()).unwrap();
            if let mochy_modules::builtin::Resolve::NotFound(why) | mochy_modules::builtin::Resolve::Unavailable(why) = rt.block_on(src.resolve(&q)) {
                panic!("{id}: {why}");
            }
            let asks = vec![(id.to_owned(), async move { src.resolve(&q).await })];
            let (got, found) = rt.block_on(route::first_found(asks, route::MODULE_DEADLINE)).expect("found");
            let st = stream_result(&found, &got);
            println!("{id}: {} · {} -> {} ({})", found.track.title, found.track.artist, st.url, crate::controller::format_label(&st));
            let source = mochy_audio::TrackSource::Remote { url: st.url.clone(), headers: st.headers.clone() };
            let mut session = mochy_audio::DecodeSession::open(&source, std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false))).expect("opens");
            let mut out = Vec::new();
            for _ in 0..50 {
                if !session.decode_next(&mut out).expect("decodes") {
                    break;
                }
            }
            println!("  decoded {} samples at {} Hz", out.len(), session.sample_rate());
            assert!(!out.is_empty() && session.sample_rate() >= 44_100);
        }
    }
}
