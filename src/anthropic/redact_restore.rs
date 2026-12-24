//! 脱敏的路径记号替换与响应还原
//!
//! 请求里的家目录用户名换成占位名后，响应里出现的占位路径必须换回真名，
//! 否则客户端的工具调用会指向不存在的目录。流式响应里一个路径会被拆到多个增量事件，
//! 按内容块缓存「可能是占位路径开头」的尾部，拼上下一个增量后再替换。
//!
//! @author wangzhong

use std::collections::BTreeMap;
use std::convert::Infallible;

use axum::body::{Body, Bytes};
use axum::http::header;
use axum::response::Response;
use futures::StreamExt;
use serde_json::{Value, json};

/// 按路径记号做替换。记号后面紧跟字母、数字、下划线时不算命中（避免 /Users/dev 命中 /Users/develop）。
/// 所有记号都以 `/`、`\`、`-` 开头。
#[derive(Debug, Clone, Default)]
pub(super) struct Replacer {
    pairs: Vec<(String, String)>,
}

impl Replacer {
    fn add(&mut self, from: String, to: String) {
        self.pairs.push((from, to));
    }

    /// 返回 (已替换部分, 暂扣的尾部)。`last` 为 true 时不暂扣。
    pub(super) fn replace(&self, s: &str, last: bool) -> (String, String) {
        let mut out = String::with_capacity(s.len());
        let mut copied = 0;
        let mut i = 0;
        let bytes = s.as_bytes();
        'scan: while i < bytes.len() {
            if !matches!(bytes[i], b'/' | b'\\' | b'-') {
                i += 1;
                continue;
            }
            let rest = &s[i..];
            // 尾部还可能长成某个记号时先扣住。
            if !last && self.pairs.iter().any(|(f, _)| f.len() >= rest.len() && f.starts_with(rest)) {
                out.push_str(&s[copied..i]);
                return (out, rest.to_string());
            }
            for (from, to) in &self.pairs {
                if rest.starts_with(from.as_str()) {
                    let next = rest.as_bytes().get(from.len());
                    if next.is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_') {
                        continue;
                    }
                    out.push_str(&s[copied..i]);
                    out.push_str(to);
                    i += from.len();
                    copied = i;
                    continue 'scan;
                }
            }
            i += 1;
        }
        out.push_str(&s[copied..]);
        (out, String::new())
    }

    pub(super) fn apply(&self, s: &str) -> String {
        self.replace(s, true).0
    }
}

/// 一次请求内的用户名别名。
#[derive(Debug, Clone)]
pub(super) struct PathAlias {
    pub(super) mask: Replacer,
    pub(super) restore: Replacer,
}

impl PathAlias {
    pub(super) fn new(user: &str, alias: &str) -> Self {
        let mut mask = Replacer::default();
        let mut restore = Replacer::default();
        // Claude Code 的项目目录名把非字母数字字符都换成 "-"。
        let slug: String = user
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let forms = [
            ("/Users/", user),
            ("/home/", user),
            ("-Users-", slug.as_str()),
            ("-home-", slug.as_str()),
            // Windows：解码后的文本、嵌一层 JSON。
            (r"\Users\", user),
            (r"\\Users\\", user),
        ];
        for (prefix, name) in forms {
            mask.add(format!("{prefix}{name}"), format!("{prefix}{alias}"));
            restore.add(format!("{prefix}{alias}"), format!("{prefix}{name}"));
        }
        Self { mask, restore }
    }
}

/// 流式响应按事件还原。
struct SseRestorer {
    replacer: Replacer,
    /// 尚未收齐的事件文本
    buffer: Vec<u8>,
    /// 内容块序号 -> (增量类型, 字段名, 暂扣尾部)
    held: BTreeMap<i64, (&'static str, &'static str, String)>,
}

impl SseRestorer {
    fn new(replacer: Replacer) -> Self {
        Self {
            replacer,
            buffer: Vec::new(),
            held: BTreeMap::new(),
        }
    }

    fn push(&mut self, chunk: &[u8]) -> String {
        self.buffer.extend_from_slice(chunk);
        let mut out = String::new();
        while let Some(end) = self.buffer.windows(2).position(|w| w == b"\n\n") {
            let event: Vec<u8> = self.buffer.drain(..end + 2).collect();
            self.process(&String::from_utf8_lossy(&event), &mut out);
        }
        out
    }

    fn finish(&mut self) -> String {
        let mut out = String::new();
        self.flush_all(&mut out);
        let rest = std::mem::take(&mut self.buffer);
        out.push_str(&self.replacer.apply(&String::from_utf8_lossy(&rest)));
        out
    }

    fn process(&mut self, event: &str, out: &mut String) {
        let Some(data) = event.lines().find_map(|l| l.strip_prefix("data:")) else {
            out.push_str(event);
            return;
        };
        let Ok(mut value) = serde_json::from_str::<Value>(data.trim()) else {
            out.push_str(event);
            return;
        };
        let index = value["index"].as_i64().unwrap_or(0);
        match value["type"].as_str() {
            Some("content_block_delta") => {
                let (kind, field) = match value["delta"]["type"].as_str() {
                    Some("text_delta") => ("text_delta", "text"),
                    Some("input_json_delta") => ("input_json_delta", "partial_json"),
                    // thinking 带签名，改动会让下一轮校验失败。
                    _ => return out.push_str(event),
                };
                let mut text = self.held.remove(&index).map(|h| h.2).unwrap_or_default();
                text.push_str(value["delta"][field].as_str().unwrap_or_default());
                let (done, tail) = self.replacer.replace(&text, false);
                if !tail.is_empty() {
                    self.held.insert(index, (kind, field, tail));
                }
                if !done.is_empty() {
                    value["delta"][field] = Value::String(done);
                    out.push_str(&sse("content_block_delta", &value));
                }
            }
            Some("content_block_stop") => {
                self.flush(index, out);
                out.push_str(event);
            }
            Some("message_delta" | "message_stop" | "error") => {
                self.flush_all(out);
                out.push_str(event);
            }
            // content_block_start 可能直接带完整内容。
            Some("content_block_start") => out.push_str(&self.replacer.apply(event)),
            _ => out.push_str(event),
        }
    }

    fn flush(&mut self, index: i64, out: &mut String) {
        let Some((kind, field, tail)) = self.held.remove(&index) else {
            return;
        };
        let mut delta = json!({ "type": kind });
        delta[field] = Value::String(self.replacer.apply(&tail));
        let value = json!({ "type": "content_block_delta", "index": index, "delta": delta });
        out.push_str(&sse("content_block_delta", &value));
    }

    fn flush_all(&mut self, out: &mut String) {
        let indexes: Vec<i64> = self.held.keys().copied().collect();
        for index in indexes {
            self.flush(index, out);
        }
    }
}

fn sse(event: &str, data: &Value) -> String {
    format!("event: {event}\ndata: {data}\n\n")
}

/// 给响应套上还原：SSE 逐事件处理，其他响应整体替换。
pub(super) async fn restore_response(response: Response, replacer: Replacer) -> Response {
    let is_sse = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("text/event-stream"));
    let (mut parts, body) = response.into_parts();
    parts.headers.remove(header::CONTENT_LENGTH);

    if !is_sse {
        let body = match axum::body::to_bytes(body, usize::MAX).await {
            Ok(bytes) => Body::from(replacer.apply(&String::from_utf8_lossy(&bytes))),
            Err(e) => {
                tracing::warn!("读取响应体失败，无法还原脱敏路径: {e}");
                parts.status = axum::http::StatusCode::BAD_GATEWAY;
                Body::empty()
            }
        };
        return Response::from_parts(parts, body);
    }

    let state = (body.into_data_stream(), SseRestorer::new(replacer), false);
    let stream = futures::stream::unfold(state, |(mut upstream, mut restorer, done)| async move {
        if done {
            return None;
        }
        let (out, done) = match upstream.next().await {
            Some(Ok(chunk)) => (restorer.push(&chunk), false),
            Some(Err(e)) => {
                tracing::warn!("上游响应流中断: {e}");
                (restorer.finish(), true)
            }
            None => (restorer.finish(), true),
        };
        Some((Ok::<_, Infallible>(Bytes::from(out)), (upstream, restorer, done)))
    });
    Response::from_parts(parts, Body::from_stream(stream))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alias() -> PathAlias {
        PathAlias::new("zhang.san", "dev")
    }

    #[test]
    fn mask_and_restore_all_forms() {
        let real = r"/Users/zhang.san/a /home/zhang.san -Users-zhang-san-ws C:\Users\zhang.san\x";
        let masked = alias().mask.apply(real);
        assert!(!masked.contains("zhang"), "{masked}");
        assert_eq!(alias().restore.apply(&masked), real);
    }

    #[test]
    fn longer_names_are_not_touched() {
        assert_eq!(alias().restore.apply("/Users/developer"), "/Users/developer");
    }

    fn text_of(sse: &str, field: &str) -> String {
        sse.lines()
            .filter_map(|l| l.strip_prefix("data: "))
            .filter_map(|d| serde_json::from_str::<Value>(d).ok())
            .filter_map(|v| v["delta"][field].as_str().map(str::to_string))
            .collect()
    }

    #[test]
    fn stream_restores_at_every_split_point() {
        for (kind, field) in [("text_delta", "text"), ("input_json_delta", "partial_json")] {
            let full = "读取 /Users/dev/项目/a.rs 和 /Users/dev";
            for (cut, _) in full.char_indices().skip(1) {
                let mut r = SseRestorer::new(alias().restore);
                let mut input = String::new();
                for part in [&full[..cut], &full[cut..]] {
                    let mut delta = json!({ "type": kind });
                    delta[field] = json!(part);
                    input += &sse("content_block_delta", &json!({"type":"content_block_delta","index":1,"delta":delta}));
                }
                input += &sse("content_block_stop", &json!({"type":"content_block_stop","index":1}));
                // 连事件本身也按任意字节切开。
                let (a, b) = input.as_bytes().split_at(input.len() / 2);
                let out = r.push(a) + &r.push(b) + &r.finish();
                assert_eq!(text_of(&out, field), "读取 /Users/zhang.san/项目/a.rs 和 /Users/zhang.san", "cut={cut}");
                // 暂扣尾部必须在内容块结束之前冲刷。
                assert!(out.rfind("content_block_delta") < out.rfind("content_block_stop"), "cut={cut}");
            }
        }
    }
}
