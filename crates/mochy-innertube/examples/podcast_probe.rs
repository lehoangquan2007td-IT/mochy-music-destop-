//! Podcast smoke test / raw dump (debug).
//!
//! ```text
//! cargo run -p mochy-innertube --example podcast_probe                 # parsed: search shows + episodes + a show page + stream
//! cargo run -p mochy-innertube --example podcast_probe -- raw <browseId|search:query> [params] [out.json]
//! ```
//! `HL` / `GL` env vars set the locale (default vi / VN).
use mochy_core::settings::AudioQuality;
use mochy_innertube::YtmClient;

#[tokio::main]
async fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let c = YtmClient::new().await.expect("client");
    c.set_locale(std::env::var("HL").unwrap_or("vi".into()), std::env::var("GL").unwrap_or("VN".into()));
    if a.first().map(String::as_str) == Some("raw") {
        let id = a.get(1).cloned().unwrap_or_else(|| "FEmusic_home".into());
        let params = a.get(2).filter(|s| !s.is_empty() && *s != "-").cloned();
        let r = match id.strip_prefix("search:") {
            Some(q) => c.search_raw(q, params.as_deref()).await,
            None => c.browse_raw(Some(&id), params.as_deref(), None).await,
        };
        match r {
            Ok(v) => {
                let s = serde_json::to_string_pretty(&v).unwrap();
                let out = a.get(3).cloned().unwrap_or_else(|| format!("probe_{}.json", id.replace(':', "_")));
                std::fs::write(&out, &s).unwrap();
                println!("ok {} bytes -> {out}", s.len());
            }
            Err(e) => println!("ERR {e}"),
        }
        return;
    }
    let q = a.first().cloned().unwrap_or_else(|| "podcast".into());
    let shows = c.search_podcasts(&q).await.expect("shows");
    println!("== {} shows for {q:?}", shows.len());
    for s in shows.iter().take(5) {
        println!("  {} | {} | {} | thumb={}", s.title, s.author, s.id, s.thumbnail.is_some());
    }
    let eps = c.search_episodes(&q).await.expect("episodes");
    println!("== {} episodes, more={}", eps.episodes.len(), eps.continuation.is_some());
    for e in eps.episodes.iter().take(5) {
        println!("  {} | {} | {:?} | {:?} | {}", e.song.title, e.date, e.show_title, e.show_id, e.song.id);
    }
    if let Some(t) = &eps.continuation {
        let more = c.search_episodes_more(t).await.expect("episodes more");
        println!("== more episodes: {} (more={})", more.episodes.len(), more.continuation.is_some());
    }
    let Some(show) = shows.first() else { return };
    let page = c.podcast_show(&show.id).await.expect("show");
    println!("== show {:?} by {:?}: {} episodes, more={}, desc={}ch", page.show.title, page.show.author, page.episodes.len(), page.continuation.is_some(), page.description.len());
    for e in page.episodes.iter().take(3) {
        println!("  {} | {} | {} ({:?}s) | desc {}ch", e.song.title, e.date, e.duration_text, e.song.duration_secs, e.description.len());
    }
    if let Some(t) = &page.continuation {
        let more = c.podcast_show_more(t, &page.show).await.expect("show more");
        println!("== show more: {} (more={})", more.episodes.len(), more.continuation.is_some());
        if let Some(e) = more.episodes.first() {
            println!("  {} | {}", e.song.title, e.date);
        }
    }
    if let Some(e) = page.episodes.first() {
        match c.resolve_stream(&e.song.id, AudioQuality::default()).await {
            Ok(s) => println!("== stream OK {:?} {:?} kbps", s.format, s.bitrate_kbps),
            Err(err) => println!("== stream ERR {err}"),
        }
    }
}
