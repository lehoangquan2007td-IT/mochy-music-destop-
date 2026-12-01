//! The `mochy-signin --js-helper` process: spawned on first need, reused,
//! closed after [`HelperConfig::idle`] without requests (Android closes its
//! cipher/PoToken WebViews after 60 s the same way), restarted when it dies.
//! Every request has its own timeout; a helper that does not answer in time
//! is killed so the next request starts a fresh one.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::oneshot;

use super::protocol::{HELPER_SWITCH, Op, Request, Response};

/// How long a fresh helper may take to report `ready` (WebView2 cold start).
const READY_TIMEOUT: Duration = Duration::from_secs(20);
/// After a failed start, the helper is not tried again for this long.
const BROKEN_BACKOFF: Duration = Duration::from_secs(5 * 60);

/// Where the helper lives and how it is run.
#[derive(Debug, Clone)]
pub struct HelperConfig {
    /// `mochy-signin.exe` (next to mochy-app.exe).
    pub exe: PathBuf,
    /// WebView2 user-data folder for the helper (never the sign-in profile).
    pub webview_dir: PathBuf,
    /// Close the helper after this long without a request.
    pub idle: Duration,
}

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Response>>>>;

struct Running {
    child: tokio::process::Child,
    stdin: tokio::process::ChildStdin,
    pending: Pending,
    alive: Arc<AtomicBool>,
    generation: u64,
}

struct Inner {
    cfg: HelperConfig,
    state: tokio::sync::Mutex<Option<Running>>,
    next_id: AtomicU64,
    generations: AtomicU64,
    last_used: Mutex<Instant>,
    broken_until: Mutex<Option<Instant>>,
}

/// Handle to the (lazily started) helper process. Cheap to clone.
#[derive(Clone)]
pub struct HelperProcess {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for HelperProcess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HelperProcess").field("exe", &self.inner.cfg.exe).finish()
    }
}

impl HelperProcess {
    pub fn new(cfg: HelperConfig) -> Self {
        Self {
            inner: Arc::new(Inner {
                cfg,
                state: tokio::sync::Mutex::new(None),
                next_id: AtomicU64::new(1),
                generations: AtomicU64::new(0),
                last_used: Mutex::new(Instant::now()),
                broken_until: Mutex::new(None),
            }),
        }
    }

    /// The helper exists and has not failed to start recently.
    pub fn available(&self) -> bool {
        if !self.inner.cfg.exe.exists() {
            return false;
        }
        let broken = self.inner.broken_until.lock().expect("broken lock");
        !broken.is_some_and(|until| Instant::now() < until)
    }

    /// Start the helper if needed; returns its generation (bumped on every
    /// start, so callers know when page state such as a loaded player or a
    /// BotGuard minter was lost).
    pub async fn ensure_running(&self) -> Result<u64, String> {
        let mut state = self.inner.state.lock().await;
        self.ensure_locked(&mut state).await
    }

    async fn ensure_locked(&self, state: &mut Option<Running>) -> Result<u64, String> {
        if let Some(r) = state.as_ref()
            && r.alive.load(Ordering::Relaxed)
        {
            return Ok(r.generation);
        }
        if let Some(mut dead) = state.take() {
            let _ = dead.child.start_kill();
        }
        if !self.available() {
            return Err("JS helper unavailable".into());
        }
        match self.spawn().await {
            Ok(r) => {
                let generation = r.generation;
                *state = Some(r);
                self.touch();
                self.start_idle_watch(generation);
                Ok(generation)
            }
            Err(e) => {
                *self.inner.broken_until.lock().expect("broken lock") = Some(Instant::now() + BROKEN_BACKOFF);
                Err(e)
            }
        }
    }

    async fn spawn(&self) -> Result<Running, String> {
        let cfg = &self.inner.cfg;
        let mut cmd = tokio::process::Command::new(&cfg.exe);
        cmd.arg(HELPER_SWITCH)
            .arg("--data")
            .arg(&cfg.webview_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        let mut child = cmd.spawn().map_err(|e| format!("start JS helper: {e}"))?;
        let stdin = child.stdin.take().ok_or("JS helper: no stdin")?;
        let stdout = child.stdout.take().ok_or("JS helper: no stdout")?;
        if let Some(stderr) = child.stderr.take() {
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    tracing::debug!(target: "mochy_innertube::js", "helper: {line}");
                }
            });
        }
        let generation = self.inner.generations.fetch_add(1, Ordering::Relaxed) + 1;
        let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
        let alive = Arc::new(AtomicBool::new(true));
        let (ready_tx, ready_rx) = oneshot::channel::<()>();
        {
            let pending = pending.clone();
            let alive = alive.clone();
            tokio::spawn(async move {
                let mut ready_tx = Some(ready_tx);
                let mut lines = BufReader::new(stdout).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let Ok(resp) = Response::decode(&line) else {
                        tracing::debug!(target: "mochy_innertube::js", "helper wrote a non-protocol line");
                        continue;
                    };
                    if resp.event.as_deref() == Some("ready") {
                        if let Some(tx) = ready_tx.take() {
                            let _ = tx.send(());
                        }
                        continue;
                    }
                    if let Some(id) = resp.id
                        && let Some(tx) = pending.lock().expect("pending lock").remove(&id)
                    {
                        let _ = tx.send(resp);
                    }
                }
                alive.store(false, Ordering::Relaxed);
                // Dropping the senders fails every waiting request at once.
                pending.lock().expect("pending lock").clear();
            });
        }
        match tokio::time::timeout(READY_TIMEOUT, ready_rx).await {
            Ok(Ok(())) => {
                tracing::info!(target: "mochy_innertube::js", generation, "JS helper started");
                Ok(Running { child, stdin, pending, alive, generation })
            }
            Ok(Err(_)) => {
                let status = child.try_wait().ok().flatten();
                let _ = child.start_kill();
                Err(format!("JS helper exited during start ({status:?})"))
            }
            Err(_) => {
                let _ = child.start_kill();
                Err("JS helper did not start in time".into())
            }
        }
    }

    fn touch(&self) {
        *self.inner.last_used.lock().expect("last_used lock") = Instant::now();
    }

    /// Close the helper after `idle` without requests.
    fn start_idle_watch(&self, generation: u64) {
        let weak: Weak<Inner> = Arc::downgrade(&self.inner);
        let idle = self.inner.cfg.idle;
        let tick = (idle / 4).clamp(Duration::from_millis(200), Duration::from_secs(5));
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(tick).await;
                let Some(inner) = weak.upgrade() else { return };
                let mut state = inner.state.lock().await;
                let Some(r) = state.as_ref() else { return };
                if r.generation != generation || !r.alive.load(Ordering::Relaxed) {
                    return;
                }
                let quiet = inner.last_used.lock().expect("last_used lock").elapsed() >= idle;
                if quiet && r.pending.lock().expect("pending lock").is_empty() {
                    let mut r = state.take().expect("checked above");
                    drop(state);
                    let quit = Request { id: 0, op: Op::Quit }.encode() + "\n";
                    let _ = r.stdin.write_all(quit.as_bytes()).await;
                    let _ = r.stdin.flush().await;
                    if tokio::time::timeout(Duration::from_secs(3), r.child.wait()).await.is_err() {
                        let _ = r.child.start_kill();
                    }
                    tracing::info!(target: "mochy_innertube::js", generation, "JS helper closed after idling");
                    return;
                }
            }
        });
    }

    /// Send `op` and wait up to `timeout` for its answer.
    pub async fn request(&self, op: Op, timeout: Duration) -> Result<Value, String> {
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let line = Request { id, op }.encode() + "\n";
        let rx = {
            let mut state = self.inner.state.lock().await;
            self.ensure_locked(&mut state).await?;
            let r = state.as_mut().expect("ensured");
            let (tx, rx) = oneshot::channel();
            r.pending.lock().expect("pending lock").insert(id, tx);
            let written = async {
                r.stdin.write_all(line.as_bytes()).await?;
                r.stdin.flush().await
            }
            .await;
            if let Err(e) = written {
                r.pending.lock().expect("pending lock").remove(&id);
                r.alive.store(false, Ordering::Relaxed);
                return Err(format!("JS helper pipe: {e}"));
            }
            self.touch();
            rx
        };
        let answer = tokio::time::timeout(timeout, rx).await;
        self.touch();
        match answer {
            Ok(Ok(resp)) => resp.into_result(),
            Ok(Err(_)) => Err("JS helper exited".into()),
            Err(_) => {
                // A helper that stops answering is replaced, not waited on.
                self.kill().await;
                Err(format!("JS helper timed out after {} ms", timeout.as_millis()))
            }
        }
    }

    /// Stop the helper now (a later request starts a new one).
    pub async fn kill(&self) {
        if let Some(mut r) = self.inner.state.lock().await.take() {
            let _ = r.child.start_kill();
        }
    }

    /// True while a helper process is running (diagnostics/tests).
    pub async fn is_running(&self) -> bool {
        self.inner.state.lock().await.as_ref().is_some_and(|r| r.alive.load(Ordering::Relaxed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_exe_is_unavailable() {
        let h = HelperProcess::new(HelperConfig {
            exe: PathBuf::from("Z:/definitely/not/here/mochy-signin.exe"),
            webview_dir: std::env::temp_dir(),
            idle: Duration::from_secs(60),
        });
        assert!(!h.available());
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let err = rt.block_on(h.request(Op::Ping, Duration::from_secs(1))).unwrap_err();
        assert!(err.contains("unavailable"), "{err}");
        assert!(!rt.block_on(h.is_running()));
    }
}
