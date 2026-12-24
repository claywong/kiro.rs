//! 请求内容脱敏：发给上游前去掉客户端注入的本机信息
//!
//! - 家目录用户名换成占位名，响应里由 [`super::redact_restore`] 换回。
//! - 系统提示与文本块里的 OS 小版本、时区、git 用户名、账号邮箱换成固定值（不还原）。
//!   工具入参与工具结果不做固定值替换，避免改掉文件内容后被模型写回。
//! - thinking 块（带签名）和图片、文档数据不改。
//!
//! 由管理后台的全局开关控制，默认关闭；状态保存在配置目录的 `redaction.json`。
//! 目前覆盖 `/v1/messages` 与 `/cc/v1/messages`。
//!
//! @author wangzhong

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, OnceLock};

use axum::body::Body;
use axum::extract::Request;
use axum::http::{StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use regex::Regex;
use serde_json::Value;
use parking_lot::Mutex;

use super::redact_restore::{PathAlias, restore_response};

static ENABLED: AtomicBool = AtomicBool::new(false);
static STATE_FILE: OnceLock<PathBuf> = OnceLock::new();
/// 串行化写文件与改内存，避免并发保存后两者不一致。
static SAVE_LOCK: Mutex<()> = Mutex::new(());

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("脱敏正则编译失败")
}

const HOME_USER: &str = r#"(?:/(?:Users|home)/([^/\\"<>\s]+)|[A-Za-z]:[\\/]+Users[\\/]+([^/\\"<>\r\n]+))"#;

static CWD_USER: LazyLock<Regex> =
    LazyLock::new(|| regex(&format!(r"(?:[Ww]orking directory: |<cwd>){HOME_USER}")));
static ANY_USER: LazyLock<Regex> = LazyLock::new(|| regex(HOME_USER));
static OS_VERSION: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(OS Version: )([Dd]arwin|[Ll]inux|[Ww]in(?:32|dows))[^\r\n<]*"));
static GIT_USER: LazyLock<Regex> = LazyLock::new(|| regex(r"(\nGit user: )[^\r\n]+"));
static EMAIL: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"(The user's email address is )[^\s]+@[A-Za-z0-9\-]+(?:\.[A-Za-z0-9\-]+)+")
});
static TIMEZONE: LazyLock<Regex> = LazyLock::new(|| regex(r"(<timezone>)[A-Za-z0-9_+\-/]+"));

/// 启动时调用：读取配置目录下保存的开关状态。
pub(crate) fn init(config_path: &str) {
    let path = Path::new(config_path).with_file_name("redaction.json");
    let enabled = load_enabled(&path);
    ENABLED.store(enabled, Ordering::Relaxed);
    if enabled {
        tracing::info!("请求内容脱敏已开启");
    }
    let _ = STATE_FILE.set(path);
}

fn load_enabled(path: &Path) -> bool {
    let raw = match std::fs::read(path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return false,
        Err(e) => {
            tracing::warn!("读取 {} 失败，脱敏按关闭处理: {e}", path.display());
            return false;
        }
    };
    match serde_json::from_slice::<Value>(&raw) {
        Ok(v) => v["enabled"].as_bool().unwrap_or(false),
        Err(e) => {
            tracing::warn!("解析 {} 失败，脱敏按关闭处理: {e}", path.display());
            false
        }
    }
}

fn save_enabled(path: &Path, enabled: bool) -> std::io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::json!({ "enabled": enabled }).to_string())?;
    std::fs::rename(tmp, path)
}

pub(crate) fn is_enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// 保存成功后才对新请求生效。
pub(crate) fn set_enabled(enabled: bool) -> std::io::Result<()> {
    let _guard = SAVE_LOCK.lock();
    let path = STATE_FILE
        .get()
        .ok_or_else(|| std::io::Error::other("脱敏开关未初始化"))?;
    save_enabled(path, enabled)?;
    ENABLED.store(enabled, Ordering::Relaxed);
    Ok(())
}

/// 路由中间件。
pub(super) async fn redact_middleware(request: Request, next: Next) -> Response {
    if !is_enabled() {
        return next.run(request).await;
    }
    forward_redacted(request, next).await
}

async fn forward_redacted(request: Request, next: Next) -> Response {
    let (mut parts, body) = request.into_parts();
    let bytes = match axum::body::to_bytes(body, super::router::MAX_BODY_SIZE).await {
        Ok(b) => b,
        Err(_) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
    };
    // 解析不了的请求原样交给后面的处理器报错。
    let Ok(mut payload) = serde_json::from_slice::<Value>(&bytes) else {
        return next.run(Request::from_parts(parts, Body::from(bytes))).await;
    };
    let alias = redact_payload(&mut payload);
    parts.headers.remove(header::CONTENT_LENGTH);
    let request = Request::from_parts(parts, Body::from(payload.to_string()));
    let response = next.run(request).await;
    match alias {
        Some(alias) => restore_response(response, alias.restore).await,
        None => response,
    }
}

/// 改写请求体。识别到用户名时返回别名，供响应还原。
pub(super) fn redact_payload(payload: &mut Value) -> Option<PathAlias> {
    visit(payload, &mut |text, is_prompt| {
        if is_prompt {
            *text = canonical_env(text);
        }
    });
    let user = detect_user(payload)?;
    let raw = payload.to_string();
    let alias = PathAlias::new(&user, &pick_alias(&raw, &user)?);
    visit(payload, &mut |text, _| *text = alias.mask.apply(text));
    Some(alias)
}

/// 遍历允许改写的字符串。第二个参数为 true 表示系统提示或消息文本。
fn visit(payload: &mut Value, f: &mut dyn FnMut(&mut String, bool)) {
    if let Some(system) = payload.get_mut("system") {
        visit_content(system, true, f);
    }
    if let Some(messages) = payload.get_mut("messages").and_then(Value::as_array_mut) {
        for message in messages {
            if let Some(content) = message.get_mut("content") {
                visit_content(content, true, f);
            }
        }
    }
    if let Some(tools) = payload.get_mut("tools").and_then(Value::as_array_mut) {
        for tool in tools {
            if let Some(Value::String(text)) = tool.get_mut("description") {
                f(text, false);
            }
        }
    }
}

fn visit_content(content: &mut Value, is_prompt: bool, f: &mut dyn FnMut(&mut String, bool)) {
    match content {
        Value::String(text) => f(text, is_prompt),
        Value::Array(blocks) => {
            for block in blocks {
                match block.get("type").and_then(Value::as_str) {
                    Some("tool_use") => {
                        if let Some(input) = block.get_mut("input") {
                            visit_all(input, f);
                        }
                    }
                    Some("tool_result") => {
                        if let Some(inner) = block.get_mut("content") {
                            visit_content(inner, false, f);
                        }
                    }
                    // thinking / 图片 / 文档不改；其余（含无 type 的 system 块）只改 text。
                    Some("thinking" | "redacted_thinking" | "image" | "document") => {}
                    _ => {
                        if let Some(Value::String(text)) = block.get_mut("text") {
                            f(text, is_prompt);
                        }
                    }
                }
            }
        }
        _ => {}
    }
}

fn visit_all(value: &mut Value, f: &mut dyn FnMut(&mut String, bool)) {
    match value {
        Value::String(text) => f(text, false),
        Value::Array(items) => items.iter_mut().for_each(|v| visit_all(v, f)),
        Value::Object(map) => map.values_mut().for_each(|v| visit_all(v, f)),
        _ => {}
    }
}

fn canonical_env(text: &str) -> String {
    let text = OS_VERSION.replace_all(text, |c: &regex::Captures| {
        let version = match c[2].to_ascii_lowercase().as_str() {
            "darwin" => "Darwin 25.5.0",
            "linux" => "Linux 6.8.0-45-generic",
            _ => "Windows 11 Pro 10.0.26100",
        };
        format!("{}{version}", &c[1])
    });
    let text = GIT_USER.replace_all(&text, "${1}dev");
    let text = EMAIL.replace_all(&text, "${1}dev@example.com");
    TIMEZONE.replace_all(&text, "${1}Asia/Shanghai").into_owned()
}

/// 只认一个用户名：优先工作目录声明，其次系统提示或首条消息里的第一个家目录路径。
fn detect_user(payload: &Value) -> Option<String> {
    let mut copy = payload.clone();
    let mut declared = None;
    visit(&mut copy, &mut |text, is_prompt| {
        if is_prompt && declared.is_none() {
            declared = CWD_USER.captures(text).and_then(|c| captured_user(&c));
        }
    });
    declared.or_else(|| {
        let mut head = serde_json::json!({
            "system": payload.get("system"),
            "messages": payload.get("messages").and_then(|m| m.get(0)).map(|m| vec![m]),
        });
        let mut found = None;
        visit(&mut head, &mut |text, _| {
            if found.is_none() {
                found = ANY_USER.captures(text).and_then(|c| captured_user(&c));
            }
        });
        found
    })
}

fn captured_user(captures: &regex::Captures) -> Option<String> {
    let user = captures.get(1).or_else(|| captures.get(2))?.as_str();
    // 这些目录名不代表个人身份。
    let reserved = ["shared", "public"].contains(&user.to_ascii_lowercase().as_str());
    (!reserved).then(|| user.to_string())
}

/// 选一个请求里没出现过的占位名，避免还原时误伤真实路径。用户名本身就是占位名时返回 None。
fn pick_alias(raw: &str, user: &str) -> Option<String> {
    let mut alias = "dev".to_string();
    for i in 1.. {
        if alias == user {
            return None;
        }
        let probe = PathAlias::new(&alias, "\u{1}");
        if probe.mask.apply(raw) == raw {
            break;
        }
        alias = format!("dev{i}");
    }
    Some(alias)
}

#[cfg(test)]
#[path = "redact_tests.rs"]
mod tests;
