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
        project_last_used: Default::default(),
        permission_mode: "ask".into(),
        always_allow: Vec::new(),
        project_permission_modes: Default::default(),
        auto_connect: true,
        user_disconnected: false,
        has_connected_once: Some(true),
        start_with_windows: false,
        start_minimized: false,
        theme: "dark".into(),
        email_notify: Default::default(),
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

async fn get_json(app: axum::Router, uri: &str) -> (StatusCode, serde_json::Value) {
    let mut request = Request::builder()
        .uri(uri)
        .header("authorization", format!("Bearer {TOKEN}"))
        .body(Body::empty())
        .unwrap();
    request
        .extensions_mut()
        .insert(ConnectInfo("127.0.0.1:5000".parse::<SocketAddr>().unwrap()));
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

fn batch_fixture() -> Fixture {
    let fx = fixture();
    let sub = fx.root.join("src");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(sub.join("main.txt"), "fn main() {}\n// Hola Muse\n").unwrap();
    std::fs::write(sub.join("util.txt"), "nothing here\n").unwrap();
    fx
}

#[tokio::test]
async fn tree_summarizes_folder_in_one_request() {
    let fx = batch_fixture();
    let (status, body) = get_json(
        app(&fx, false, 1024),
        &format!("/v1/tree?path={}&depth=3", enc(&fx.root)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let entries = body["entries"].as_array().unwrap();
    let names: Vec<&str> = entries.iter().filter_map(|e| e["name"].as_str()).collect();
    assert!(names.contains(&"src"));
    assert!(names.contains(&"main.txt"));
    assert!(entries.iter().all(|e| e["modified"].is_number()));
    assert_eq!(body["truncated"], false);
    // Outside the allow-list is still refused.
    let (status, _) = get_json(
        app(&fx, false, 1024),
        &format!("/v1/tree?path={}", enc(&fx.outside)),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn search_finds_text_locally() {
    let fx = batch_fixture();
    let (status, body) = get_json(
        app(&fx, false, 1024),
        &format!("/v1/search?path={}&q=hola%20muse", enc(&fx.root)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let matches = body["matches"].as_array().unwrap();
    // hello.txt ("hola muse") and src/main.txt ("Hola Muse", case-insensitive).
    assert_eq!(matches.len(), 2);
    assert!(matches.iter().any(|m| m["line"] == 2));
    // Case-sensitive narrows it to the exact one.
    let (_, body) = get_json(
        app(&fx, false, 1024),
        &format!(
            "/v1/search?path={}&q=Hola%20Muse&case_sensitive=true",
            enc(&fx.root)
        ),
    )
    .await;
    assert_eq!(body["matches"].as_array().unwrap().len(), 1);
    // No token, no search.
    assert_eq!(
        get(
            app(&fx, false, 1024),
            &format!("/v1/search?path={}&q=hola", enc(&fx.root)),
            None
        )
        .await,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn read_many_batches_and_isolates_failures() {
    let fx = batch_fixture();
    let payload = serde_json::json!({
        "paths": [
            enc(&fx.root.join("hello.txt")),
            enc(&fx.root.join("src/main.txt")),
            enc(&fx.outside.join("secret.txt")),
            enc(&fx.root.join("big.txt")),
        ]
    });
    let mut request = Request::builder()
        .method("POST")
        .uri("/v1/read-many")
        .header("authorization", format!("Bearer {TOKEN}"))
        .header("content-type", "application/json")
        .body(Body::from(payload.to_string()))
        .unwrap();
    request
        .extensions_mut()
        .insert(ConnectInfo("127.0.0.1:5000".parse::<SocketAddr>().unwrap()));
    let response = app(&fx, false, 1024).oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let results = body["results"].as_array().unwrap();
    assert_eq!(results.len(), 4);
    assert_eq!(results[0]["ok"], true);
    assert_eq!(results[0]["content"], "hola muse");
    assert_eq!(results[1]["ok"], true);
    // Outside allow-list and oversized fail per-file, not the request.
    assert_eq!(results[2]["ok"], false);
    assert_eq!(results[3]["ok"], false);
}

// ---- Permissions & proposals -------------------------------------------

fn app_mode(fx: &Fixture, mode: &str, rules: Vec<musecodex::AllowRule>) -> axum::Router {
    let config = Config {
        bind: "127.0.0.1:0".to_string(),
        token: TOKEN.to_string(),
        allowed_roots: vec![fx.root.clone()],
        max_read_bytes: 1024,
        paused: false,
        audit_log: fx._dir.join("audit.jsonl"),
        project_last_used: Default::default(),
        permission_mode: mode.to_string(),
        always_allow: rules,
        project_permission_modes: Default::default(),
        auto_connect: true,
        user_disconnected: false,
        has_connected_once: Some(true),
        start_with_windows: false,
        start_minimized: false,
        theme: "dark".into(),
        email_notify: Default::default(),
    };
    router(AppState::new(config, &fx._dir.join("musecodex.toml")))
}

fn config_for(fx: &Fixture) -> Config {
    Config {
        bind: "127.0.0.1:0".to_string(),
        token: TOKEN.to_string(),
        allowed_roots: vec![fx.root.clone()],
        max_read_bytes: 1024,
        paused: false,
        audit_log: fx._dir.join("audit.jsonl"),
        project_last_used: Default::default(),
        permission_mode: "ask".into(),
        always_allow: Vec::new(),
        project_permission_modes: Default::default(),
        auto_connect: true,
        user_disconnected: false,
        has_connected_once: Some(true),
        start_with_windows: false,
        start_minimized: false,
        theme: "dark".into(),
        email_notify: Default::default(),
    }
}

async fn post_json(
    app: axum::Router,
    uri: &str,
    payload: serde_json::Value,
) -> (StatusCode, serde_json::Value) {
    let mut request = Request::builder()
        .method("POST")
        .uri(uri)
        .header("authorization", format!("Bearer {TOKEN}"))
        .header("content-type", "application/json")
        .body(Body::from(payload.to_string()))
        .unwrap();
    request
        .extensions_mut()
        .insert(ConnectInfo("127.0.0.1:5000".parse::<SocketAddr>().unwrap()));
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

#[tokio::test]
async fn ask_mode_blocks_until_approved_then_writes_with_backup() {
    let fx = fixture();
    let target = fx.root.join("hello.txt");
    let (status, body) = post_json(
        app_mode(&fx, "ask", vec![]),
        "/v1/write",
        serde_json::json!({"path": enc(&target), "content": "nuevo contenido"}),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(body["status"], "pending");
    // Not written yet.
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "hola muse");
    let id = body["id"].as_str().unwrap().to_string();
    let applied =
        musecodex::approve_proposal(&config_for(&fx), &fx._dir.join("musecodex.toml"), &id)
            .unwrap();
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "nuevo contenido");
    // Backup of the previous version exists.
    let backup = applied.backup.expect("backup recorded");
    assert_eq!(std::fs::read_to_string(backup).unwrap(), "hola muse");
    // Undo restores it.
    musecodex::undo_proposal(&config_for(&fx), &fx._dir.join("musecodex.toml"), &id).unwrap();
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "hola muse");
}

#[tokio::test]
async fn deny_writes_nothing() {
    let fx = fixture();
    let target = fx.root.join("hello.txt");
    let (_, body) = post_json(
        app_mode(&fx, "ask", vec![]),
        "/v1/edit",
        serde_json::json!({"path": enc(&target), "old_text": "hola", "new_text": "adios"}),
    )
    .await;
    let id = body["id"].as_str().unwrap().to_string();
    musecodex::reject_proposal(&config_for(&fx), &fx._dir.join("musecodex.toml"), &id).unwrap();
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "hola muse");
    let audit = std::fs::read_to_string(fx._dir.join("audit.jsonl")).unwrap();
    assert!(audit.contains("proposal_rejected"));
}

#[tokio::test]
async fn always_allow_rule_skips_asking_for_that_kind_and_project() {
    let fx = fixture();
    let rules = vec![musecodex::AllowRule {
        kind: "edit".into(),
        root: fx.root.clone(),
    }];
    let target = fx.root.join("hello.txt");
    let (status, body) = post_json(
        app_mode(&fx, "rules", rules),
        "/v1/edit",
        serde_json::json!({"path": enc(&target), "old_text": "hola", "new_text": "buenas"}),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(body["status"], "applied");
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "buenas muse");
    // A different kind still asks.
    let (_, body) = post_json(
        app_mode(
            &fx,
            "rules",
            vec![musecodex::AllowRule {
                kind: "edit".into(),
                root: fx.root.clone(),
            }],
        ),
        "/v1/delete",
        serde_json::json!({"path": enc(&target)}),
    )
    .await;
    assert_eq!(body["status"], "pending");
    assert!(target.exists());
}

#[tokio::test]
async fn full_approval_writes_without_proposal_wait_but_with_backup_and_audit() {
    let fx = fixture();
    let target = fx.root.join("hello.txt");
    let (status, body) = post_json(
        app_mode(&fx, "full", vec![]),
        "/v1/write",
        serde_json::json!({"path": enc(&target), "content": "automatico"}),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(body["status"], "applied");
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "automatico");
    let backups: Vec<_> = std::fs::read_dir(fx._dir.join("backups"))
        .unwrap()
        .collect();
    assert_eq!(backups.len(), 1);
    let audit = std::fs::read_to_string(fx._dir.join("audit.jsonl")).unwrap();
    assert!(audit.contains("auto_approved"));
    // Delete in full mode goes to trash, never unlinks.
    let (_, body) = post_json(
        app_mode(&fx, "full", vec![]),
        "/v1/delete",
        serde_json::json!({"path": enc(&target)}),
    )
    .await;
    assert_eq!(body["status"], "applied");
    assert!(!target.exists());
    let trash: Vec<_> = std::fs::read_dir(fx._dir.join("trash")).unwrap().collect();
    assert_eq!(trash.len(), 1);
}

#[tokio::test]
async fn outside_allowlist_rejected_in_every_mode() {
    let fx = fixture();
    for mode in ["ask", "rules", "full"] {
        let (status, _) = post_json(
            app_mode(&fx, mode, vec![]),
            "/v1/write",
            serde_json::json!({
                "path": enc(&fx.outside.join("secret.txt")),
                "content": "pwned"
            }),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "mode {mode}");
        assert_eq!(
            std::fs::read_to_string(fx.outside.join("secret.txt")).unwrap(),
            "secret"
        );
    }
}

// ---- Chat inbox & commands ----------------------------------------------

#[tokio::test]
async fn chat_inbox_flow_order_reply_done() {
    let fx = fixture();
    let config_path = fx._dir.join("musecodex.toml");
    let chat = musecodex::create_chat(&config_path, None).unwrap();
    let order = musecodex::add_user_message(&config_path, &chat.id, "Crea un README").unwrap();
    // Ela reads pending orders.
    let (status, body) = get_json(app(&fx, false, 1024), "/v1/inbox").await;
    assert_eq!(status, StatusCode::OK);
    let orders = body["orders"].as_array().unwrap();
    assert_eq!(orders.len(), 1);
    assert_eq!(orders[0]["text"], "Crea un README");
    assert_eq!(orders[0]["status"], "pending");
    assert_eq!(orders[0]["chat_id"], chat.id);
    // Mark in progress, then reply: reply marks the order done.
    let (status, _) = post_json(
        app(&fx, false, 1024),
        "/v1/inbox/ack",
        serde_json::json!({"message_id": order.id, "status": "in_progress"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = post_json(
        app(&fx, false, 1024),
        "/v1/reply",
        serde_json::json!({
            "chat_id": chat.id,
            "text": "Hecho, README creado.",
            "in_reply_to": order.id,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, body) = get_json(app(&fx, false, 1024), "/v1/inbox").await;
    assert_eq!(body["orders"].as_array().unwrap().len(), 0);
    let chats = musecodex::load_chats(&musecodex::chats_path(&config_path));
    assert_eq!(chats[0].messages.len(), 2);
    assert_eq!(chats[0].messages[1].text, "Hecho, README creado.");
    // No token, no inbox.
    assert_eq!(
        get(app(&fx, false, 1024), "/v1/inbox", None).await,
        StatusCode::UNAUTHORIZED
    );
    // Paused blocks the inbox too.
    assert_eq!(
        get(app(&fx, true, 1024), "/v1/inbox", Some(TOKEN)).await,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn inbox_wait_returns_when_order_arrives() {
    let fx = fixture();
    let config_path = fx._dir.join("musecodex.toml");
    let chat = musecodex::create_chat(&config_path, None).unwrap();
    // Empty inbox with timeout 0 answers at once, no orders.
    let (status, body) = get_json(app(&fx, false, 1024), "/v1/inbox/wait?timeout=0").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["orders"].as_array().unwrap().len(), 0);
    // An order written while waiting wakes the long-poll.
    let writer_path = config_path.clone();
    let chat_id = chat.id.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        musecodex::add_user_message(&writer_path, &chat_id, "Orden al instante").unwrap();
    });
    let started = std::time::Instant::now();
    let (status, body) = get_json(app(&fx, false, 1024), "/v1/inbox/wait?timeout=10").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["orders"].as_array().unwrap().len(), 1);
    assert_eq!(body["orders"][0]["text"], "Orden al instante");
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    // No token, no wait.
    assert_eq!(
        get(app(&fx, false, 1024), "/v1/inbox/wait", None).await,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn command_asks_first_then_runs_with_output_on_approval() {
    let fx = fixture();
    let (status, body) = post_json(
        app_mode(&fx, "ask", vec![]),
        "/v1/command",
        serde_json::json!({"command": "echo hola-comando", "cwd": enc(&fx.root)}),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(body["status"], "pending");
    let id = body["id"].as_str().unwrap().to_string();
    let applied =
        musecodex::approve_proposal(&config_for(&fx), &fx._dir.join("musecodex.toml"), &id)
            .unwrap();
    assert_eq!(applied.exit_code, Some(0));
    assert!(applied.output.unwrap().contains("hola-comando"));
    let audit = std::fs::read_to_string(fx._dir.join("audit.jsonl")).unwrap();
    assert!(audit.contains("command_executed"));
}

#[tokio::test]
async fn command_full_approval_runs_and_outside_cwd_rejected() {
    let fx = fixture();
    let (status, body) = post_json(
        app_mode(&fx, "full", vec![]),
        "/v1/command",
        serde_json::json!({"command": "echo automatico", "cwd": enc(&fx.root)}),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(body["status"], "applied");
    // Outside the allow-list is refused even in full approval.
    let (status, _) = post_json(
        app_mode(&fx, "full", vec![]),
        "/v1/command",
        serde_json::json!({"command": "echo pwned", "cwd": enc(&fx.outside)}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // Denied command never runs: no output file appears.
    let marker = fx.root.join("marker.txt");
    let cmd = format!("echo x > {}", marker.display());
    let (_, body) = post_json(
        app_mode(&fx, "ask", vec![]),
        "/v1/command",
        serde_json::json!({"command": cmd, "cwd": enc(&fx.root)}),
    )
    .await;
    let id = body["id"].as_str().unwrap().to_string();
    musecodex::reject_proposal(&config_for(&fx), &fx._dir.join("musecodex.toml"), &id).unwrap();
    assert!(!marker.exists());
}

// ---- v0.6: write into folders that do not exist yet --------------------

#[tokio::test]
async fn write_creates_missing_parent_folders_inside_allowlist() {
    let fx = fixture();
    // The real v0.5 failure: PruebaMuse\prueba_2\hola.txt before
    // prueba_2 existed returned 404 "path is not writable".
    let target = fx.root.join("prueba_2").join("deep").join("hola.txt");
    let (status, body) = post_json(
        app_mode(&fx, "full", vec![]),
        "/v1/write",
        serde_json::json!({"path": enc(&target), "content": "hola desde carpeta nueva"}),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(body["status"], "applied");
    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        "hola desde carpeta nueva"
    );
}

#[tokio::test]
async fn write_into_missing_folders_outside_allowlist_still_rejected() {
    let fx = fixture();
    for mode in ["ask", "full"] {
        let target = fx.outside.join("nueva").join("secret2.txt");
        let (status, _) = post_json(
            app_mode(&fx, mode, vec![]),
            "/v1/write",
            serde_json::json!({"path": enc(&target), "content": "pwned"}),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "mode {mode}");
        assert!(!fx.outside.join("nueva").exists());
    }
    // `..` in a not-yet-existing path cannot escape either.
    let sneaky = fx.root.join("..").join("outside").join("nueva.txt");
    let (status, _) = post_json(
        app_mode(&fx, "full", vec![]),
        "/v1/write",
        serde_json::json!({"path": enc(&sneaky), "content": "pwned"}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(!fx.outside.join("nueva.txt").exists());
}

#[test]
fn auto_connect_defaults_and_disconnect_memory() {
    // Fresh config: auto-connect on, but first Connect is manual.
    let mut cfg = Config::new_default();
    cfg.allowed_roots = vec![std::env::temp_dir()];
    assert!(cfg.auto_connect);
    assert!(!cfg.connected_once());
    assert!(!cfg.should_auto_connect());
    // After the first successful connection it auto-connects.
    cfg.has_connected_once = Some(true);
    assert!(cfg.should_auto_connect());
    // Manual disconnect is remembered until the user reconnects.
    cfg.user_disconnected = true;
    assert!(!cfg.should_auto_connect());
    cfg.user_disconnected = false;
    // The setting can turn it off entirely.
    cfg.auto_connect = false;
    assert!(!cfg.should_auto_connect());
    // A pre-v0.6 config (field absent) counts as already connected.
    cfg.auto_connect = true;
    cfg.has_connected_once = None;
    assert!(cfg.connected_once());
    assert!(cfg.should_auto_connect());
}

#[cfg(unix)]
#[tokio::test]
async fn search_does_not_leak_symlinked_file_outside_allowlist() {
    let fx = fixture();
    std::fs::write(fx.outside.join("leak.txt"), "secreto-fuera\n").unwrap();
    std::os::unix::fs::symlink(fx.outside.join("leak.txt"), fx.root.join("enlace.txt")).unwrap();
    let (status, body) = get_json(
        app(&fx, false, 1024),
        &format!("/v1/search?path={}&q=secreto-fuera", enc(&fx.root)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["matches"].as_array().unwrap().len(),
        0,
        "symlinked file outside the allow-list must not leak through search"
    );
}

#[tokio::test]
async fn cancelled_order_leaves_inbox_and_cannot_be_resurrected() {
    let fx = fixture();
    let config_path = fx._dir.join("musecodex.toml");
    let chat = musecodex::create_chat(&config_path, None).unwrap();
    let order = musecodex::add_user_message(&config_path, &chat.id, "Borra todo").unwrap();
    musecodex::cancel_order(&config_path, &chat.id, &order.id).unwrap();
    let (_, body) = get_json(app(&fx, false, 1024), "/v1/inbox").await;
    assert_eq!(body["orders"].as_array().unwrap().len(), 0);
    // An ack racing in after the cancel must not resurrect it.
    let (status, _) = post_json(
        app(&fx, false, 1024),
        "/v1/inbox/ack",
        serde_json::json!({"message_id": order.id, "status": "in_progress"}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let chats = musecodex::load_chats(&musecodex::chats_path(&config_path));
    assert_eq!(
        chats[0].messages[0].status,
        musecodex::OrderStatus::Cancelled
    );
    // Cancelling twice is an error, not a silent success.
    assert!(musecodex::cancel_order(&config_path, &chat.id, &order.id).is_err());
}

#[test]
fn chat_rename_pin_project_duplicate_and_export() {
    let fx = fixture();
    let config_path = fx._dir.join("musecodex.toml");
    let chat = musecodex::create_chat(&config_path, None).unwrap();
    musecodex::rename_chat(&config_path, &chat.id, "Mi proyecto").unwrap();
    // A hand-renamed empty chat keeps its name after the first order.
    musecodex::add_user_message(&config_path, &chat.id, "Haz algo").unwrap();
    musecodex::set_chat_pinned(&config_path, &chat.id, true).unwrap();
    musecodex::set_chat_project(&config_path, &chat.id, Some("C:\\Docs\\Prueba")).unwrap();
    let chats = musecodex::load_chats(&musecodex::chats_path(&config_path));
    assert_eq!(chats[0].title, "Mi proyecto");
    assert!(chats[0].pinned);
    assert_eq!(chats[0].project.as_deref(), Some("C:\\Docs\\Prueba"));
    // Duplicate: fresh ids, pending order becomes Done in the copy.
    let copy = musecodex::duplicate_chat(&config_path, &chat.id).unwrap();
    assert_ne!(copy.id, chat.id);
    assert_eq!(copy.title, "Mi proyecto (copia)");
    assert_eq!(copy.messages[0].status, musecodex::OrderStatus::Done);
    assert!(!copy.pinned);
    let md = musecodex::export_chat_markdown(&chats[0]);
    assert!(md.contains("# Mi proyecto"));
    assert!(md.contains("Haz algo"));
    assert!(musecodex::rename_chat(&config_path, &chat.id, "  ").is_err());
}
