//! 请求脱敏测试
//!
//! @author wangzhong

use axum::Router;
use axum::middleware::{from_fn, Next};
use axum::routing::post;
use serde_json::json;
use tower::ServiceExt;

use super::*;

fn request_body() -> Value {
    json!({
        "system": [{"type": "text", "text": "Working directory: /Users/zhangsan/ws\nOS Version: Darwin 24.1.0\nGit user: Zhang San\nThe user's email address is zs@corp.com.\n<timezone>Europe/Paris</timezone>"}],
        "messages": [
            {"role": "user", "content": "看 /Users/zhangsan/ws/a.rs"},
            {"role": "assistant", "content": [
                {"type": "thinking", "thinking": "/Users/zhangsan", "signature": "sig"},
                {"type": "tool_use", "id": "t1", "name": "Read", "input": {"file_path": "/Users/zhangsan/ws/a.rs"}}
            ]},
            {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "t1", "content": "Git user 文件\nGit user: keep /Users/zhangsan"}
            ]}
        ]
    })
}

#[test]
fn redacts_identity_but_keeps_thinking_and_file_content() {
    let mut body = request_body();
    let alias = redact_payload(&mut body).expect("应识别出用户名");
    let system = body["system"][0]["text"].as_str().unwrap();
    assert_eq!(
        system,
        "Working directory: /Users/dev/ws\nOS Version: Darwin 25.5.0\nGit user: dev\nThe user's email address is dev@example.com.\n<timezone>Asia/Shanghai</timezone>"
    );
    assert_eq!(body["messages"][1]["content"][0]["thinking"], "/Users/zhangsan");
    assert_eq!(body["messages"][1]["content"][1]["input"]["file_path"], "/Users/dev/ws/a.rs");
    assert_eq!(body["messages"][2]["content"][0]["content"], "Git user 文件\nGit user: keep /Users/dev");
    assert_eq!(alias.restore.apply("/Users/dev/ws"), "/Users/zhangsan/ws");
}

#[test]
fn alias_avoids_existing_paths() {
    let mut body = json!({"messages": [{"role": "user", "content": "/Users/zhangsan 和 /Users/dev"}]});
    let alias = redact_payload(&mut body).unwrap();
    assert_eq!(body["messages"][0]["content"], "/Users/dev1 和 /Users/dev");
    assert_eq!(alias.restore.apply("/Users/dev1 /Users/dev"), "/Users/zhangsan /Users/dev");
}

#[test]
fn no_user_means_no_alias() {
    let mut body = json!({"messages": [{"role": "user", "content": "你好"}]});
    assert!(redact_payload(&mut body).is_none());
}

#[test]
fn switch_state_persists_and_defaults_off() {
    let path = std::env::temp_dir().join(format!("redaction-{}.json", uuid::Uuid::new_v4()));
    assert!(!load_enabled(&path));
    save_enabled(&path, true).unwrap();
    assert!(load_enabled(&path));
    save_enabled(&path, false).unwrap();
    assert!(!load_enabled(&path));
    std::fs::write(&path, "bad").unwrap();
    assert!(!load_enabled(&path));
    std::fs::remove_file(&path).unwrap();
}

#[tokio::test]
async fn middleware_masks_upstream_and_restores_response() {
    // 处理器把收到的内容原样回显：应看到占位名，出中间件后换回真名。
    async fn echo(body: String) -> String {
        assert!(!body.contains("/Users/zhangsan/ws/a.rs"), "{body}");
        "/Users/dev/ws".to_string()
    }
    let app = Router::new()
        .route("/", post(echo))
        .layer(from_fn(|request, next: Next| forward_redacted(request, next)));
    let request = Request::post("/").body(Body::from(request_body().to_string())).unwrap();
    let response = app.oneshot(request).await.unwrap();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert_eq!(&body[..], b"/Users/zhangsan/ws");
}
