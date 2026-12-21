//! 按终端用户邮箱选择账号分组（本地特性，上游不会做）
//!
//! 链路：g7 → 4code → kiro.rs。g7 把终端用户邮箱写进请求头 `x-end-user-email`，
//! 4code 原样透传。客户端 Key 开启 `routeByEndUser` 后，kiro.rs 取邮箱 `@` 前的部分
//! （转小写）作为分组名，用该分组的账号处理请求。这样每开通一个用户，只需在 kiro.rs
//! 建一个同名分组并绑定账号，上游各层共用一套分组和账号。
//!
//! 规则：
//! - Key 未开启：忽略请求头，沿用 Key 绑定的分组（原行为）。
//! - Key 开启：用户名对应的分组存在时用该分组；否则回落到 Key 绑定的分组；
//!   Key 也未绑定分组时拒绝请求，避免未开通的用户用到全部账号。
//!
//! 调用方都是内部系统，不校验请求头来源。
//!
//! @author wangzhong

use axum::{
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Json, Response},
};

use crate::admin::SharedGroupManager;
use crate::admin::client_keys::ClientKeyManager;

use super::types::ErrorResponse;

/// 携带终端用户邮箱的请求头（HeaderMap 按小写匹配，大小写不敏感）
pub const END_USER_EMAIL_HEADER: &str = "x-end-user-email";

/// 分组选择结果
#[derive(Debug, PartialEq, Eq)]
pub enum EndUserRouting {
    /// 使用该分组；None 表示不限分组（仅 Key 未开启且未绑定分组时出现）
    Group(Option<String>),
    /// 拒绝请求，附带返回给调用方的说明
    Reject(String),
}

/// 从请求头取终端用户名：邮箱 `@` 前的部分，去空白并转小写；取不到时返回 None。
pub fn end_user_name(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get(END_USER_EMAIL_HEADER)?.to_str().ok()?;
    let local = raw.trim().split('@').next()?.trim().to_lowercase();
    if local.is_empty() { None } else { Some(local) }
}

/// 按规则选择分组（纯函数，便于单测）。
pub fn resolve_group(
    enabled: bool,
    key_group: Option<String>,
    end_user: Option<&str>,
    group_exists: impl Fn(&str) -> bool,
) -> EndUserRouting {
    if !enabled {
        return EndUserRouting::Group(key_group);
    }
    if let Some(user) = end_user {
        if group_exists(user) {
            return EndUserRouting::Group(Some(user.to_string()));
        }
    }
    if key_group.is_some() {
        return EndUserRouting::Group(key_group);
    }
    let reason = match end_user {
        Some(user) => format!("用户 {user} 未开通独享账号：不存在分组 {user}"),
        None => format!("缺少请求头 {END_USER_EMAIL_HEADER}，无法确定用户分组"),
    };
    EndUserRouting::Reject(reason)
}

/// 鉴权中间件调用入口：返回本次请求使用的分组，拒绝时返回 403 响应。
pub fn route_group(
    keys: &ClientKeyManager,
    groups: Option<&SharedGroupManager>,
    key_id: u64,
    key_group: Option<String>,
    headers: &HeaderMap,
) -> Result<Option<String>, Response> {
    let enabled = keys.route_by_end_user(key_id);
    if !enabled {
        return Ok(key_group);
    }
    let end_user = end_user_name(headers);
    let exists = |name: &str| groups.is_some_and(|g| g.exists(name));
    match resolve_group(enabled, key_group, end_user.as_deref(), exists) {
        EndUserRouting::Group(group) => {
            tracing::debug!(key_id, end_user = ?end_user, group = ?group, "按终端用户选择分组");
            Ok(group)
        }
        EndUserRouting::Reject(reason) => {
            tracing::warn!(key_id, end_user = ?end_user, "终端用户分组路由拒绝请求: {reason}");
            let error = ErrorResponse::new("permission_error", reason);
            Err((StatusCode::FORBIDDEN, Json(error)).into_response())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn headers(value: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert("X-End-User-Email", HeaderValue::from_str(value).unwrap());
        h
    }

    fn exists_only(name: &'static str) -> impl Fn(&str) -> bool {
        move |g| g == name
    }

    #[test]
    fn end_user_name_takes_lowercase_local_part() {
        assert_eq!(
            end_user_name(&headers("  YaoXiaoGang@g7.com.cn ")).as_deref(),
            Some("yaoxiaogang")
        );
        assert_eq!(
            end_user_name(&headers("plainname")).as_deref(),
            Some("plainname")
        );
        assert_eq!(end_user_name(&headers("@g7.com.cn")), None);
        assert_eq!(end_user_name(&headers("   ")), None);
        assert_eq!(end_user_name(&HeaderMap::new()), None);
    }

    #[test]
    fn disabled_key_ignores_header() {
        let r = resolve_group(false, Some("laomo".into()), Some("yaoxiaogang"), |_| true);
        assert_eq!(r, EndUserRouting::Group(Some("laomo".into())));
        let r = resolve_group(false, None, Some("yaoxiaogang"), |_| true);
        assert_eq!(r, EndUserRouting::Group(None));
    }

    #[test]
    fn enabled_key_uses_matching_group() {
        let r = resolve_group(
            true,
            Some("shared".into()),
            Some("yaoxiaogang"),
            exists_only("yaoxiaogang"),
        );
        assert_eq!(r, EndUserRouting::Group(Some("yaoxiaogang".into())));
        let r = resolve_group(true, None, Some("yaoxiaogang"), exists_only("yaoxiaogang"));
        assert_eq!(r, EndUserRouting::Group(Some("yaoxiaogang".into())));
    }

    #[test]
    fn enabled_key_falls_back_to_key_group() {
        let r = resolve_group(
            true,
            Some("shared".into()),
            Some("nobody"),
            exists_only("yaoxiaogang"),
        );
        assert_eq!(r, EndUserRouting::Group(Some("shared".into())));
        let r = resolve_group(
            true,
            Some("shared".into()),
            None,
            exists_only("yaoxiaogang"),
        );
        assert_eq!(r, EndUserRouting::Group(Some("shared".into())));
    }

    #[test]
    fn enabled_key_without_group_rejects() {
        match resolve_group(true, None, Some("nobody"), exists_only("yaoxiaogang")) {
            EndUserRouting::Reject(msg) => assert!(msg.contains("nobody")),
            other => panic!("应拒绝，实际 {other:?}"),
        }
        match resolve_group(true, None, None, exists_only("yaoxiaogang")) {
            EndUserRouting::Reject(msg) => assert!(msg.contains(END_USER_EMAIL_HEADER)),
            other => panic!("应拒绝，实际 {other:?}"),
        }
    }

    #[test]
    fn route_group_reads_flag_from_key_manager() {
        let keys = ClientKeyManager::new();
        let key = keys.create("k".into(), None, None);
        let groups: SharedGroupManager = std::sync::Arc::new(crate::admin::GroupManager::new());
        groups.create("yaoxiaogang".into(), None).unwrap();
        let h = headers("yaoxiaogang@g7.com.cn");

        // 未开启：忽略请求头
        assert_eq!(
            route_group(&keys, Some(&groups), key.id, None, &h).unwrap(),
            None
        );

        // 开启：命中同名分组
        assert!(keys.set_route_by_end_user(key.id, true));
        assert_eq!(
            route_group(&keys, Some(&groups), key.id, None, &h)
                .unwrap()
                .as_deref(),
            Some("yaoxiaogang")
        );

        // 开启但无分组、Key 未绑定：403
        let resp =
            route_group(&keys, Some(&groups), key.id, None, &headers("nobody@x.com")).unwrap_err();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }
}
