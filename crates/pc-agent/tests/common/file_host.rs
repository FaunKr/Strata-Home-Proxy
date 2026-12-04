//! A file host on localhost for the model download: answers `GET` with and
//! without `Range`, records each request, and stalls, trickles, refuses
//! ranges or damages bytes on request.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{
    Router,
    body::Body,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::Response,
    routing,
};
use sha2::{Digest, Sha256};

use super::serve;

/// One request the host got: the file and the bytes asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileRequest {
    pub name: String,
    pub range: Option<(u64, u64)>,
}

#[derive(Default)]
pub struct FakeFileHost {
    files: Mutex<HashMap<String, (Vec<u8>, String)>>,
    pub requests: Mutex<Vec<FileRequest>>,
    /// Bodies being sent right now, and the most at once.
    active: AtomicUsize,
    pub most_at_once: AtomicUsize,
    /// The next this many piece requests send `stall_after` bytes, then
    /// nothing more.
    pub stalls: AtomicUsize,
    pub stall_after: AtomicU64,
    /// The next this many piece requests send `trickle_bytes` a second.
    pub trickles: AtomicUsize,
    pub trickle_bytes: AtomicU64,
    /// Answers `200` with the whole file, never `206`.
    pub no_ranges: AtomicBool,
    /// Damages the first byte of a file this many times.
    pub wrong_bytes: AtomicUsize,
    /// Pause between the chunks of a body, so bodies overlap.
    pub pace_ms: AtomicU64,
    /// Every request stalls after its first byte.
    pub dead: AtomicBool,
    /// After this many piece requests, every one stalls.
    pub dead_after: Mutex<Option<usize>>,
}

/// How a piece body is sent.
#[derive(Clone, Copy)]
enum Pace {
    Normal(Duration),
    Stall(u64),
    Trickle(u64),
}

impl FakeFileHost {
    /// Serves the host; gives it and its base URL.
    pub async fn start() -> (Arc<Self>, String) {
        let (host, addr) = Self::start_at().await;
        (host, format!("http://{addr}/files"))
    }

    /// Serves the host; gives it and its address (`127.0.0.1:<port>`),
    /// which also serves a file as Hugging Face does:
    /// `/<owner>/<name>/resolve/<revision>/<path>` by the path's last part.
    pub async fn start_at() -> (Arc<Self>, String) {
        let host = Arc::new(Self::default());
        let addr = serve(
            Router::new()
                .route("/files/{name}", routing::get(get_file))
                .route(
                    "/{owner}/{repo}/resolve/{rev}/{*path}",
                    routing::get(get_hub_file),
                )
                .with_state(Arc::clone(&host)),
        )
        .await;
        (host, addr.to_string())
    }

    /// Serves `bytes` as `name` with ETag `etag`.
    pub fn file(&self, name: &str, bytes: Vec<u8>, etag: &str) {
        self.files
            .lock()
            .unwrap()
            .insert(name.into(), (bytes, etag.into()));
    }

    /// The requests for pieces of `name`: all but the one-byte probes.
    pub fn piece_requests(&self, name: &str) -> Vec<FileRequest> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.name == name && r.range != Some((0, 0)))
            .cloned()
            .collect()
    }

    /// Takes one from `counter` when it is above 0.
    fn take(counter: &AtomicUsize) -> bool {
        let mut n = counter.load(Ordering::SeqCst);
        while n > 0 {
            match counter.compare_exchange(n, n - 1, Ordering::SeqCst, Ordering::SeqCst) {
                Ok(_) => return true,
                Err(now) => n = now,
            }
        }
        false
    }
}

/// The hex SHA-256 of `bytes`.
pub fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// `n` bytes that differ from piece to piece.
pub fn content(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i * 7 + i / 251) as u8).collect()
}

fn range(headers: &HeaderMap) -> Option<(u64, u64)> {
    let v = headers.get("range")?.to_str().ok()?;
    let (a, b) = v.strip_prefix("bytes=")?.split_once('-')?;
    Some((a.parse().ok()?, b.parse().ok()?))
}

async fn get_hub_file(
    State(host): State<Arc<FakeFileHost>>,
    Path((_owner, _repo, _rev, path)): Path<(String, String, String, String)>,
    headers: HeaderMap,
) -> Response {
    let name = path.rsplit('/').next().unwrap_or(&path).to_string();
    get_file(State(host), Path(name), headers).await
}

async fn get_file(
    State(host): State<Arc<FakeFileHost>>,
    Path(name): Path<String>,
    headers: HeaderMap,
) -> Response {
    let asked = range(&headers);
    let pieces_before = {
        let mut requests = host.requests.lock().unwrap();
        let before = requests
            .iter()
            .filter(|r| r.name == name && r.range != Some((0, 0)))
            .count();
        requests.push(FileRequest {
            name: name.clone(),
            range: asked,
        });
        before
    };
    let Some((mut bytes, etag)) = host.files.lock().unwrap().get(&name).cloned() else {
        return Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Body::empty())
            .unwrap();
    };
    let total = bytes.len() as u64;
    let probe = asked == Some((0, 0));
    let (from, to, status) = match asked {
        Some((a, b)) if !host.no_ranges.load(Ordering::SeqCst) => {
            (a, b.min(total - 1), StatusCode::PARTIAL_CONTENT)
        }
        _ => (0, total - 1, StatusCode::OK),
    };
    if from == 0 && !probe && FakeFileHost::take(&host.wrong_bytes) {
        bytes[0] ^= 0xff;
    }
    let body = bytes[from as usize..=to as usize].to_vec();
    let pace = if probe {
        Pace::Normal(Duration::ZERO)
    } else if host.dead.load(Ordering::SeqCst)
        || host
            .dead_after
            .lock()
            .unwrap()
            .is_some_and(|n| pieces_before >= n)
    {
        Pace::Stall(0)
    } else if FakeFileHost::take(&host.stalls) {
        Pace::Stall(host.stall_after.load(Ordering::SeqCst))
    } else if FakeFileHost::take(&host.trickles) {
        Pace::Trickle(host.trickle_bytes.load(Ordering::SeqCst))
    } else {
        Pace::Normal(Duration::from_millis(host.pace_ms.load(Ordering::SeqCst)))
    };
    let mut builder = Response::builder()
        .status(status)
        .header("etag", etag)
        .header("content-length", body.len().to_string());
    if status == StatusCode::PARTIAL_CONTENT {
        builder = builder.header("content-range", format!("bytes {from}-{to}/{total}"));
    }
    builder
        .body(Body::from_stream(sending(host, body, pace)))
        .unwrap()
}

/// The body in chunks, paced as asked; counts the bodies in flight.
fn sending(
    host: Arc<FakeFileHost>,
    body: Vec<u8>,
    pace: Pace,
) -> impl futures_util::Stream<Item = Result<Vec<u8>, std::io::Error>> {
    let now = host.active.fetch_add(1, Ordering::SeqCst) + 1;
    host.most_at_once.fetch_max(now, Ordering::SeqCst);
    let guard = Active(Arc::clone(&host));
    futures_util::stream::unfold((body, 0usize, guard), move |(body, at, guard)| async move {
        if at >= body.len() {
            return None;
        }
        let (chunk, wait) = match pace {
            Pace::Normal(d) => (4096, d),
            Pace::Stall(after) if at as u64 >= after => {
                // Nothing more, until the client gives up.
                std::future::pending::<()>().await;
                unreachable!()
            }
            Pace::Stall(after) => ((after as usize - at).max(1), Duration::ZERO),
            Pace::Trickle(per_sec) => ((per_sec as usize / 10).max(1), Duration::from_millis(100)),
        };
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
        let end = (at + chunk).min(body.len());
        let piece = body[at..end].to_vec();
        Some((Ok(piece), (body, end, guard)))
    })
}

struct Active(Arc<FakeFileHost>);

impl Drop for Active {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Ordering::SeqCst);
    }
}
