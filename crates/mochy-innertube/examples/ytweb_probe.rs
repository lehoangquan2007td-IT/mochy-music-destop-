//! youtube.com listening probe (debug).
//!
//! ```text
//! cargo run -p mochy-innertube --example ytweb_probe -- [query]        # parsed: search, long, playlists, channels, related, channel, playlist
//! cargo run -p mochy-innertube --example ytweb_probe -- raw <search|next|browse> <json-extra> [out]
//! ```
use mochy_innertube::YtmClient;
use mochy_innertube::youtube_web::{WebPage, WebSearchKind};

fn show(label: &str, p: &WebPage) {
    println!("== {label}: {} videos, {} playlists, {} channels, more={}", p.videos.len(), p.playlists.len(), p.channels.len(), p.continuation.is_some());
    for v in p.videos.iter().take(4) {
        println!("   v {} | {} | {:?}s | {} ({:?}) | {:?} | {:?}", v.song.id, v.song.title, v.song.duration_secs, v.channel, v.channel_id, v.views, v.published);
    }
    for pl in p.playlists.iter().take(3) {
        println!("   p {} | {} | {:?} ({:?}) | {:?} | thumb={}", pl.id, pl.title, pl.channel, pl.channel_id, pl.count, pl.thumbnail.is_some());
    }
    for c in p.channels.iter().take(3) {
        println!("   c {} | {} | {:?} | {:?} | thumb={}", c.id, c.title, c.handle, c.subscribers, c.thumbnail.is_some());
    }
}

#[tokio::main]
async fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let c = YtmClient::new().await.expect("client");
    c.set_locale(std::env::var("HL").unwrap_or("vi".into()), std::env::var("GL").unwrap_or("VN".into()));
    if a.first().map(String::as_str) == Some("raw") {
        let ep = a[1].clone();
        let extra: serde_json::Value = serde_json::from_str(&a[2]).expect("json");
        match c.web_raw(&ep, extra).await {
            Ok(v) => {
                let s = serde_json::to_string_pretty(&v).unwrap();
                let out = a.get(3).cloned().unwrap_or_else(|| format!("ytweb_{ep}.json"));
                std::fs::write(&out, &s).unwrap();
                println!("ok {} bytes -> {out}", s.len());
            }
            Err(e) => println!("ERR {e}"),
        }
        return;
    }
    if a.first().map(String::as_str) == Some("pl") {
        let pl = c.web_playlist(&a[1]).await.expect("playlist");
        println!("== playlist {:?}", pl.playlist);
        show("playlist", &pl.page);
        let mut tok = pl.page.continuation.clone();
        while let Some(t) = tok {
            let p = c.web_playlist_more(&t).await.expect("more");
            show("more", &p);
            tok = p.continuation.clone().filter(|_| !p.videos.is_empty());
        }
        return;
    }
    if a.first().map(String::as_str) == Some("chpl") {
        show("channel playlists", &c.web_channel_playlists(&a[1]).await.expect("channel playlists"));
        return;
    }
    let q = a.first().cloned().unwrap_or_else(|| "truyện audio trung quốc".into());
    let all = c.web_search(&q, WebSearchKind::All).await.expect("search");
    show("all", &all);
    let long = c.web_search(&q, WebSearchKind::Long).await.expect("long");
    show("long", &long);
    if let Some(t) = &long.continuation {
        show("long more", &c.web_search_more(t).await.expect("more"));
    }
    let pls = c.web_search(&q, WebSearchKind::Playlists).await.expect("playlists");
    show("playlists", &pls);
    show("channels", &c.web_search(&q, WebSearchKind::Channels).await.expect("channels"));
    let Some(v) = long.videos.first() else { return };
    let rel = c.web_related(&v.song.id).await.expect("related");
    show("related", &rel);
    if let Some(t) = &rel.continuation {
        show("related more", &c.web_related_more(t).await.expect("related more"));
    }
    if let Some(cid) = &v.channel_id {
        let ch = c.web_channel(cid).await.expect("channel");
        println!("== channel {:?}", ch.channel);
        show("channel videos", &ch.page);
        if let Some(t) = &ch.page.continuation {
            show("channel more", &c.web_channel_more(t, &ch.channel).await.expect("channel more"));
        }
        show("channel playlists", &c.web_channel_playlists(cid).await.expect("channel playlists"));
    }
    if let Some(p) = pls.playlists.first() {
        let pl = c.web_playlist(&p.id).await.expect("playlist");
        println!("== playlist {:?}", pl.playlist);
        show("playlist", &pl.page);
        if let Some(t) = &pl.page.continuation {
            show("playlist more", &c.web_playlist_more(t).await.expect("playlist more"));
        }
    }
}
