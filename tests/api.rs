use axum::{
    body::Body,
    extract::ConnectInfo,
    http::{Request, StatusCode},
};
use musecodex::{router, AppState, Config};
use std::net::SocketAddr;
use std::path::PathBuf;
use tower::ServiceExt;

const TOKEN: &str = "test-token-0123456789abcdef";

struct Fixture {
    root: PathBuf,
    outside: PathBuf,
    _dir: PathBuf,
}

fn fixture() -> Fixture {
    let base = std::env::temp_dir().join(format!(
        "musecodex-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let root = base.join("allowed");
    let outside = base.join("outside");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(root.join("hello.txt"), "hola muse").unwrap();
    std::fs::write(root.join("big.txt"), "x".repeat(2048)).unwrap();
    std::fs::write(outside.join("secret.txt"), "secret").unwrap();
    Fixture {
        root,
        outside,
        _dir: base,
    }
}

fn app(fx: &Fixture, paused: bool, max_read: u64) -> axum::Router {
    let config = Config {
        bind: "127.0.0.1:0".to_string(),
        token: TOKEN.to_string(),
        allowed_roots: vec![fx.root.clone()],
        max_read_bytes: max_read,
        paused,
        audit_log: fx._dir.join("audit.jsonl"),
    };
    router(AppState::new(config, &fx._dir.join("musecodex.toml")))
}

async fn get(app: axum::Router, uri: &str, token: Option<&str>) -> StatusCode {
    let mut req = Request::builder().uri(uri);
    if let Some(t) = token {
        req = req.header("authorization", format!("Bearer {t}"));
    }
    let mut request = req.body(Body::empty()).unwrap();
    request
        .extensions_mut()
        .insert(ConnectInfo("127.0.0.1:5000".parse::<SocketAddr>().unwrap()));
    app.oneshot(request).await.unwrap().status()
}

fn enc(p: &std::path::Path) -> String {
    // Paths in tests contain no characters needing percent-encoding beyond / and .
    p.to_string_lossy().replace('\\', "/")
}

#[tokio::test]
async fn health_needs_no_token() {
    let fx = fixture();
    assert_eq!(
        get(app(&fx, false, 1024), "/health", None).await,
        StatusCode::OK
    );
}

#[tokio::test]
async fn missing_and_wrong_token_rejected() {
    let fx = fixture();
    let uri = format!("/v1/list?path={}", enc(&fx.root));
    assert_eq!(
        get(app(&fx, false, 1024), &uri, None).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        get(app(&fx, false, 1024), &uri, Some("wrong-token-0123456789")).await,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn list_and_read_inside_allowlist() {
    let fx = fixture();
    let uri = format!("/v1/list?path={}", enc(&fx.root));
    assert_eq!(
        get(app(&fx, false, 1024), &uri, Some(TOKEN)).await,
        StatusCode::OK
    );
    let uri = format!("/v1/read?path={}", enc(&fx.root.join("hello.txt")));
    assert_eq!(
        get(app(&fx, false, 1024), &uri, Some(TOKEN)).await,
        StatusCode::OK
    );
}

#[tokio::test]
async fn outside_allowlist_rejected() {
    let fx = fixture();
    let uri = format!("/v1/read?path={}", enc(&fx.outside.join("secret.txt")));
    assert_eq!(
        get(app(&fx, false, 1024), &uri, Some(TOKEN)).await,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn traversal_with_dotdot_rejected() {
    let fx = fixture();
    let sneaky = fx.root.join("..").join("outside").join("secret.txt");
    let uri = format!("/v1/read?path={}", enc(&sneaky));
    assert_eq!(
        get(app(&fx, false, 1024), &uri, Some(TOKEN)).await,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn relative_path_rejected() {
    let fx = fixture();
    assert_eq!(
        get(
            app(&fx, false, 1024),
            "/v1/read?path=hello.txt",
            Some(TOKEN)
        )
        .await,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn paused_blocks_list_and_read() {
    let fx = fixture();
    let uri = format!("/v1/list?path={}", enc(&fx.root));
    assert_eq!(
        get(app(&fx, true, 1024), &uri, Some(TOKEN)).await,
        StatusCode::FORBIDDEN
    );
    let uri = format!("/v1/read?path={}", enc(&fx.root.join("hello.txt")));
    assert_eq!(
        get(app(&fx, true, 1024), &uri, Some(TOKEN)).await,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn read_size_limit_enforced() {
    let fx = fixture();
    let uri = format!("/v1/read?path={}", enc(&fx.root.join("big.txt")));
    assert_eq!(
        get(app(&fx, false, 1024), &uri, Some(TOKEN)).await,
        StatusCode::PAYLOAD_TOO_LARGE
    );
}

#[cfg(unix)]
#[tokio::test]
async fn symlink_escaping_allowlist_rejected() {
    let fx = fixture();
    let link = fx.root.join("escape.txt");
    std::os::unix::fs::symlink(fx.outside.join("secret.txt"), &link).unwrap();
    let uri = format!("/v1/read?path={}", enc(&link));
    assert_eq!(
        get(app(&fx, false, 1024), &uri, Some(TOKEN)).await,
        StatusCode::FORBIDDEN
    );
}
