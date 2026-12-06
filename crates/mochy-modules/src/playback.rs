//! Playing a normal song through the song modules (port of the walk in
//! Android `SourceModules.route`): every enabled module is asked at once, so
//! a slow one up front doesn't hold up the rest, and the answers are taken in
//! the Modules page's order — the first module that has the song plays it.
//! Nothing found (or nothing in time) hands the song back to YouTube.
//!
//! The desktop also starts YouTube's own lookup when the modules are still
//! thinking after a moment ([`with_fallback`]), so a module that ends up not
//! having the song costs next to no extra wait.

use std::future::Future;
use std::time::Duration;

use crate::builtin::{Found, Resolve};

/// How long the modules may take altogether before YouTube plays the song
/// (Android waits 12 s; the desktop keeps it shorter).
pub const MODULE_DEADLINE: Duration = Duration::from_secs(8);
/// After this long without an answer from the modules, YouTube's lookup starts alongside.
pub const HEDGE_AFTER: Duration = Duration::from_millis(2500);

/// The first module, in order, that found the song within `deadline`;
/// every lookup still running then is dropped.
pub async fn first_found<F>(asks: Vec<(String, F)>, deadline: Duration) -> Option<(String, Found)>
where
    F: Future<Output = Resolve> + Send + 'static,
{
    let until = tokio::time::Instant::now() + deadline;
    let mut running: Vec<(String, tokio::task::JoinHandle<Resolve>)> = asks.into_iter().map(|(id, f)| (id, tokio::spawn(f))).collect();
    let mut hit = None;
    for (id, handle) in running.iter_mut() {
        match tokio::time::timeout_at(until, handle).await {
            Ok(Ok(Resolve::Found(found))) => {
                hit = Some((id.clone(), *found));
                break;
            }
            Ok(Ok(Resolve::NotFound(why))) => tracing::info!(module = %id, "song module: {why}"),
            Ok(Ok(Resolve::Unavailable(why))) => tracing::info!(module = %id, "song module unavailable: {why}"),
            Ok(Err(e)) => tracing::warn!(module = %id, "song module lookup failed: {e}"),
            // past the deadline the ones further down still count if they've already answered
            Err(_) => tracing::info!(module = %id, "song module took longer than {} s, moving on", deadline.as_secs()),
        }
    }
    // the ones further down the order aren't needed once one has the song
    for (_, handle) in &running {
        handle.abort();
    }
    hit
}

/// Where a song ended up playing from.
#[derive(Debug)]
pub enum Route<T> {
    Module(String, Found),
    /// No module had it: what the fallback (YouTube) answered.
    Fallback(Result<T, String>),
}

/// The modules' answer, or `fallback`'s when they have nothing. The fallback
/// starts as soon as the modules give up, or after `hedge` when they're still
/// asking (and is dropped if a module then has the song).
pub async fn with_fallback<M, Y, T>(modules: M, fallback: Y, hedge: Duration) -> Route<T>
where
    M: Future<Output = Option<(String, Found)>> + Send,
    Y: Future<Output = Result<T, String>> + Send + 'static,
    T: Send + 'static,
{
    tokio::pin!(modules);
    tokio::select! {
        r = &mut modules => return match r {
            Some((id, found)) => Route::Module(id, found),
            None => Route::Fallback(fallback.await),
        },
        _ = tokio::time::sleep(hedge) => {}
    }
    let early = tokio::spawn(fallback);
    match modules.await {
        Some((id, found)) => {
            early.abort();
            Route::Module(id, found)
        }
        None => Route::Fallback(early.await.unwrap_or_else(|e| Err(format!("lookup stopped: {e}")))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web::{CatalogTrack, ModuleStream, StreamKind};
    use std::pin::Pin;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    type Ask = Pin<Box<dyn Future<Output = Resolve> + Send>>;

    fn found(url: &str) -> Resolve {
        Resolve::Found(Box::new(Found {
            track: CatalogTrack { id: url.into(), ..Default::default() },
            stream: ModuleStream { url: url.into(), kind: StreamKind::File, codec: None, quality_label: "FLAC".into(), sample_rate: None, bit_depth: None, headers: Vec::new() },
            confidence: 0.9,
        }))
    }

    fn after(ms: u64, r: Resolve) -> Ask {
        Box::pin(async move {
            tokio::time::sleep(Duration::from_millis(ms)).await;
            r
        })
    }

    fn asks(list: Vec<(&str, Ask)>) -> Vec<(String, Ask)> {
        list.into_iter().map(|(id, a)| (id.to_owned(), a)).collect()
    }

    #[tokio::test(start_paused = true)]
    async fn the_first_in_order_wins_even_when_a_later_one_answers_sooner() {
        let r = first_found(asks(vec![("a", after(900, found("a"))), ("b", after(10, found("b")))]), MODULE_DEADLINE).await;
        assert_eq!(r.map(|(id, _)| id).as_deref(), Some("a"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_module_without_the_song_passes_to_the_next() {
        let r = first_found(
            asks(vec![("a", after(5, Resolve::NotFound("no".into()))), ("b", after(20, Resolve::Unavailable("down".into()))), ("c", after(30, found("c")))]),
            MODULE_DEADLINE,
        )
        .await;
        assert_eq!(r.map(|(id, f)| (id, f.stream.url)), Some(("c".to_owned(), "c".to_owned())));
        let none = first_found(asks(vec![("a", after(5, Resolve::NotFound("no".into())))]), MODULE_DEADLINE).await;
        assert!(none.is_none());
        assert!(first_found(Vec::<(String, Ask)>::new(), MODULE_DEADLINE).await.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_module_doesnt_hold_the_song_past_the_deadline() {
        let start = tokio::time::Instant::now();
        let r = first_found(asks(vec![("slow", after(60_000, found("slow"))), ("b", after(10, found("b")))]), Duration::from_secs(8)).await;
        assert_eq!(r.map(|(id, _)| id).as_deref(), Some("b"), "the slow first one is passed over, the next one's answer is taken");
        assert!(start.elapsed() <= Duration::from_secs(8) + Duration::from_millis(5));
        let r = first_found(asks(vec![("slow", after(60_000, found("slow"))), ("slower", after(70_000, found("x")))]), Duration::from_secs(8)).await;
        assert!(r.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn youtube_plays_when_no_module_has_it_without_waiting_for_the_hedge() {
        let start = tokio::time::Instant::now();
        let r: Route<&str> = with_fallback(async { None }, async { Ok("yt") }, HEDGE_AFTER).await;
        assert!(matches!(r, Route::Fallback(Ok("yt"))));
        assert!(start.elapsed() < Duration::from_millis(10));
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_module_answer_still_wins_and_stops_youtube() {
        let started = Arc::new(AtomicBool::new(false));
        let s = started.clone();
        let modules = async {
            tokio::time::sleep(Duration::from_secs(4)).await;
            Some(("m".to_owned(), match found("m") { Resolve::Found(f) => *f, _ => unreachable!() }))
        };
        let youtube = async move {
            s.store(true, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_secs(30)).await;
            Ok("yt")
        };
        let r = with_fallback(modules, youtube, HEDGE_AFTER).await;
        assert!(matches!(r, Route::Module(ref id, _) if id == "m"));
        assert!(started.load(Ordering::SeqCst), "youtube was started alongside after the hedge delay");
    }

    #[tokio::test(start_paused = true)]
    async fn after_the_hedge_youtubes_answer_is_ready_when_the_modules_give_up() {
        let start = tokio::time::Instant::now();
        let modules = async {
            tokio::time::sleep(Duration::from_secs(6)).await;
            None
        };
        let youtube = async {
            tokio::time::sleep(Duration::from_secs(2)).await;
            Ok("yt")
        };
        let r: Route<&str> = with_fallback(modules, youtube, HEDGE_AFTER).await;
        assert!(matches!(r, Route::Fallback(Ok("yt"))));
        // 6 s of modules, youtube already done by then (2.5 + 2 s): no extra wait
        assert!(start.elapsed() < Duration::from_millis(6_100));
    }
}
