//! Accept loop with an idle-connection reap deadline.
//!
//! Dec 2026: ~1010 idle keep-alive connections piled up to the fd limit
//! over ~47h of uptime. `axum::serve` never closes an idle connection
//! (correct per RFC, fatal here: ~2% of clients/edge never say goodbye,
//! ~21/hr). Once fds ran out, `accept` AND the DB pool failed — every
//! request hung with the process otherwise healthy.
//!
//! This loop mirrors `axum::serve` (auto HTTP/1+2, `ConnectInfo`
//! injection, graceful shutdown) but reaps a connection that has been
//! IDLE (no new request started) for `max_age`. It is a deadline, not a
//! lifetime cap: every request pushes it out, so a busy keep-alive
//! connection lives as long as it keeps working. A single normal
//! request running longer than `max_age` is still reaped (stuck-client
//! protection); long-streaming routes (`LONG_ROUTE_PREFIXES`, e.g. the
//! `/events` SSE stream) push it out by `LONG_ROUTE_GRACE` instead, so
//! minute-long streams are never cut mid-flight while idle keep-alive
//! hoarders still disappear within minutes. (Evolution of the
//! slugpost-rust fix, Dec 2026: the first cut was a flat lifetime cap,
//! which itself cut long AI streams mid-generation.)

use std::{convert::Infallible, future::Future, sync::Arc, time::Duration};

use axum::{Router, body::Body, extract::ConnectInfo};
use http::Request;
use hyper::body::Incoming;
use hyper_util::{
    rt::{TokioExecutor, TokioIo},
    server::conn::auto::Builder,
    service::TowerToHyperService,
};
use tokio::{net::TcpListener, sync::Notify, task::JoinSet};
use tower::{Service, ServiceExt};

/// Idle window for one TCP connection: reaped when no new request has
/// started for this long. Production default; tests pass smaller values.
pub const MAX_CONN_AGE: Duration = Duration::from_secs(120);

/// Reap deadline granted to long-streaming routes (the `/events` SSE
/// stream is effectively infinite; 420s lets a stream run long stretches
/// while still bounding a dead peer, and clients reconnect cheaply).
const LONG_ROUTE_GRACE: Duration = Duration::from_secs(420);

/// Path prefixes whose requests extend the reap deadline by
/// `LONG_ROUTE_GRACE` instead of `max_age`. Keep this list to genuinely
/// long-lived responses (SSE, proxied LLM streams); a normal request
/// running past `max_age` is exactly what the reap exists to kill.
const LONG_ROUTE_PREFIXES: &[&str] = &["/events", "/api/ai/"];

#[derive(Debug)]
struct ConnDeadline {
    at: std::sync::Mutex<tokio::time::Instant>,
}

impl ConnDeadline {
    fn new(at: tokio::time::Instant) -> Self {
        Self { at: std::sync::Mutex::new(at) }
    }
    fn deadline(&self) -> tokio::time::Instant {
        *self.at.lock().unwrap()
    }
    fn extend(&self, by: Duration) {
        let mut g = self.at.lock().unwrap();
        let until = tokio::time::Instant::now() + by;
        if until > *g {
            *g = until;
        }
    }
}

/// Serve `app` on `listener` until `shutdown` resolves, then drain
/// in-flight connections gracefully.
pub async fn run(
    listener: TcpListener,
    app: Router,
    max_age: Duration,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    run_with_grace(listener, app, max_age, LONG_ROUTE_GRACE, shutdown).await
}

async fn run_with_grace(
    listener: TcpListener,
    app: Router,
    max_age: Duration,
    long_grace: Duration,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    let mut make_svc = app.into_make_service();
    let notify = Arc::new(Notify::new());
    let mut conns = JoinSet::new();
    tokio::pin!(shutdown);

    loop {
        let (stream, addr) = tokio::select! {
            _ = &mut shutdown => break,
            res = listener.accept() => res?,
        };
        tracing::trace!("connection {addr} accepted");

        let deadline_state = Arc::new(ConnDeadline::new(tokio::time::Instant::now() + max_age));
        let dl = deadline_state.clone();
        // Same service axum::serve builds (Router), plus the same
        // ConnectInfo<SocketAddr> extension into_make_service_with_connect_info
        // injects — reconstructed here because axum keeps its IncomingStream
        // wrapper private.
        // `poll_ready` is trivially ready for IntoMakeService, so call directly.
        let tower_svc = <axum::routing::IntoMakeService<Router> as Service<()>>::call(&mut make_svc, ())
            .await
            .unwrap_or_else(|e: Infallible| match e {})
            .map_request(move |req: Request<Incoming>| {
                // Activity pushes the reap deadline out; long-streaming
                // routes get the grace window.
                if LONG_ROUTE_PREFIXES.iter().any(|p| req.uri().path().starts_with(p)) {
                    dl.extend(long_grace);
                } else {
                    dl.extend(max_age);
                }
                let mut req = req.map(Body::new);
                req.extensions_mut().insert(ConnectInfo(addr));
                req
            });
        let hyper_svc = TowerToHyperService::new(tower_svc);
        let done = notify.clone();
        conns.spawn(async move {
            let builder = Builder::new(TokioExecutor::new());
            let conn =
                builder.serve_connection_with_upgrades(TokioIo::new(stream), hyper_svc);
            tokio::pin!(conn);
            let shutdown = done.notified();
            tokio::pin!(shutdown);
            loop {
                let deadline = deadline_state.deadline();
                tokio::select! {
                    res = &mut conn => {
                        if let Err(e) = res {
                            tracing::trace!("connection {addr} serve error: {e:#}");
                        }
                        break;
                    }
                    _ = &mut shutdown => {
                        conn.as_mut().graceful_shutdown();
                        if let Err(e) = (&mut conn).await {
                            tracing::trace!("connection {addr} drain error: {e:#}");
                        }
                        break;
                    }
                    _ = tokio::time::sleep_until(deadline) => {
                        if tokio::time::Instant::now() >= deadline_state.deadline() {
                            tracing::debug!("connection {addr} reaped (idle past reap deadline)");
                            break;
                        }
                        // Deadline was extended by a new request; wait again.
                    }
                }
            }
        });
    }

    notify.notify_waiters();
    while conns.join_next().await.is_some() {}
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::get;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpStream,
        sync::oneshot,
    };

    async fn read_all(stream: &mut TcpStream) -> Vec<u8> {
        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            match stream.read(&mut buf).await {
                Ok(0) => break,
                Ok(n) => out.extend_from_slice(&buf[..n]),
                Err(_) => break,
            }
        }
        out
    }

    /// The loop must serve requests normally AND close idle keep-alive
    /// connections (the Dec 2026 fd pile-up). Both over real TCP.
    #[tokio::test]
    async fn serves_requests_and_reaps_idle_connections() {
        let app = Router::new().route("/ping", get(|| async { "pong" }));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = oneshot::channel::<()>();
        let server = tokio::spawn(run(listener, app, Duration::from_millis(150), async move {
            rx.await.ok();
        }));

        // Normal request on a closing connection works.
        let mut s = TcpStream::connect(addr).await.unwrap();
        s.write_all(b"GET /ping HTTP/1.1\r\nhost: x\r\nconnection: close\r\n\r\n")
            .await
            .unwrap();
        let res = read_all(&mut s).await;
        assert!(res.windows(4).any(|w| w == b"pong"), "expected pong, got {res:?}");

        // Keep-alive connection left idle must be reaped, not held forever.
        let mut idle = TcpStream::connect(addr).await.unwrap();
        idle.write_all(b"GET /ping HTTP/1.1\r\nhost: x\r\n\r\n").await.unwrap();
        let closed = tokio::time::timeout(Duration::from_secs(5), read_all(&mut idle)).await;
        assert!(closed.is_ok(), "idle connection was not reaped");
        let res = closed.unwrap();
        assert!(res.windows(4).any(|w| w == b"pong"), "expected pong first, got {res:?}");

        tx.send(()).ok();
        server.await.unwrap().unwrap();
    }

    /// The v2 semantics the flat lifetime cap got wrong: a slow NORMAL
    /// request past the idle window is reaped (stuck-client protection),
    /// but a slow LONG-ROUTE request (grace prefix) completes.
    #[tokio::test]
    async fn long_routes_survive_past_idle_window_normal_ones_do_not() {
        let app = Router::new()
            .route("/ping", get(|| async {
                tokio::time::sleep(Duration::from_millis(450)).await;
                "ping-slow"
            }))
            .route("/events", get(|| async {
                tokio::time::sleep(Duration::from_millis(450)).await;
                "events-slow"
            }));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = oneshot::channel::<()>();
        let server = tokio::spawn(run_with_grace(
            listener,
            app,
            Duration::from_millis(150),
            Duration::from_secs(5),
            async move {
                rx.await.ok();
            },
        ));

        let mut s = TcpStream::connect(addr).await.unwrap();
        s.write_all(b"GET /events HTTP/1.1\r\nhost: x\r\nconnection: close\r\n\r\n").await.unwrap();
        let res = read_all(&mut s).await;
        assert!(res.windows(11).any(|w| w == b"events-slow"), "long route must complete, got {res:?}");

        let mut s = TcpStream::connect(addr).await.unwrap();
        s.write_all(b"GET /ping HTTP/1.1\r\nhost: x\r\nconnection: close\r\n\r\n").await.unwrap();
        let res = read_all(&mut s).await;
        assert!(!res.windows(10).any(|w| w == b"ping-slow"), "normal slow request must be reaped, got {res:?}");

        tx.send(()).ok();
        server.await.unwrap().unwrap();
    }
}
