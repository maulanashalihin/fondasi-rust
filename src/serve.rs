//! Accept loop with a per-connection lifetime cap.
//!
//! Dec 2026: ~1010 idle keep-alive connections piled up to the fd limit
//! over ~47h of uptime. `axum::serve` never closes an idle connection
//! (correct per RFC, fatal here: ~2% of clients/edge never say goodbye,
//! ~21/hr). Once fds ran out, `accept` AND the DB pool failed — every
//! request hung with the process otherwise healthy.
//!
//! This loop mirrors `axum::serve` (auto HTTP/1+2, `ConnectInfo`
//! injection, graceful shutdown) but drops any connection older than
//! `max_age`. Normal responses finish in milliseconds; the client just
//! reconnects, which is cheap — unlike EMFILE.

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

/// Max lifetime of one TCP connection in production. Idle keep-alive
/// hoarders are reaped; active requests comfortably fit (slowest legit
/// traffic is ~1s, uploads stream for seconds).
pub const MAX_CONN_AGE: Duration = Duration::from_secs(120);

/// Serve `app` on `listener` until `shutdown` resolves, then drain
/// in-flight connections gracefully (each still bounded by `max_age`,
/// so shutdown can never hang on a stuck client).
pub async fn run(
    listener: TcpListener,
    app: Router,
    max_age: Duration,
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

        // Same service axum::serve builds (Router), plus the same
        // ConnectInfo<SocketAddr> extension into_make_service_with_connect_info
        // injects — reconstructed here because axum keeps its IncomingStream
        // wrapper private.
        // `poll_ready` is trivially ready for IntoMakeService, so call directly.
        let tower_svc = <axum::routing::IntoMakeService<Router> as Service<()>>::call(&mut make_svc, ())
            .await
            .unwrap_or_else(|e: Infallible| match e {})
            .map_request(move |req: Request<Incoming>| {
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
            let task = async {
                tokio::select! {
                    res = &mut conn => {
                        if let Err(e) = res {
                            tracing::trace!("connection {addr} serve error: {e:#}");
                        }
                    }
                    _ = done.notified() => {
                        conn.as_mut().graceful_shutdown();
                        if let Err(e) = (&mut conn).await {
                            tracing::trace!("connection {addr} drain error: {e:#}");
                        }
                    }
                }
            };
            if tokio::time::timeout(max_age, task).await.is_err() {
                tracing::debug!("connection {addr} reaped after {max_age:?}");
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
        idle
            .write_all(b"GET /ping HTTP/1.1\r\nhost: x\r\n\r\n")
            .await
            .unwrap();
        let closed = tokio::time::timeout(Duration::from_secs(5), read_all(&mut idle)).await;
        assert!(closed.is_ok(), "idle connection was not reaped");
        let res = closed.unwrap();
        assert!(res.windows(4).any(|w| w == b"pong"), "expected pong first, got {res:?}");

        tx.send(()).ok();
        server.await.unwrap().unwrap();
    }
}
