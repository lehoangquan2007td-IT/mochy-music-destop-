//! Seed a (test) data dir with YouTube audio history, for screenshots of
//! the tab's personal rows.
//!
//! `cargo run -p mochy-app --example listen_seed -- <data dir>/mochy.db [query] [n]`

use mochy_innertube::YtmClient;
use mochy_innertube::youtube_web::WebSearchKind;
use mochy_storage::Db;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let db_path = a.first().expect("db path");
    let q = a.get(1).cloned().unwrap_or_else(|| "truyện audio trung quốc".into());
    let n: usize = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(4);
    let rt = tokio::runtime::Runtime::new().unwrap();
    let c = rt.block_on(YtmClient::new()).expect("client");
    c.set_locale("vi", "VN");
    let page = rt.block_on(c.web_search(&q, WebSearchKind::Long)).expect("search");
    let db = Db::open(std::path::Path::new(db_path)).expect("db");
    for v in page.videos.iter().take(n) {
        let mut s = v.song.clone();
        s.id = format!("ytl:{}", s.id);
        for ar in &mut s.artists {
            ar.id = ar.id.take().map(|c| format!("ytc:{c}"));
        }
        db.upsert_song(&s).expect("upsert");
        db.record_play(&s.id, 1200.0).expect("play");
        println!("heard {} — {}", s.title, s.artist_name());
    }
}
