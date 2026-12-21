//! 按终端用户邮箱选择账号分组（本地特性，上游不会做）
//!
//! 链路：g7 → 4code → kiro.rs。g7 把终端用户邮箱写进请求头 `x-end-user-email`，
//! 4code 原样透传。客户端 Key 开启 `routeByEndUser` 后，kiro.rs 取邮箱 `@` 前的部分
//! （转小写）作为分组名，用该分组的账号处理请求。这样每开通一个用户，只需在 kiro.rs
//! 建一个同名分组并绑定账号，上游各层共用一套分组和账号。
//!
//! 规则：
//! - Key 未开启：忽略请求头，沿用 Key 绑定的分组（原行为）。
//! - Key 开启：用户名对应的分组存在、且有未禁用的凭据时用该分组；否则回落到
//!   Key 绑定的分组；Key 也未绑定分组时返回 403，避免未开通的用户用到全部账号。
//! - 分组存在但没有未禁用的凭据（管理员取消了独享账号）与分组不存在同样处理，
//!   只是拒绝说明不同。拒绝说明都含「独享账号」，4code / g7 的错误透传规则按它匹配，
//!   把原因原样转给终端用户。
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

/// 用户分组的状态
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupStatus {
    /// 分组不存在
    Missing,
    /// 分组存在，但没有未禁用的凭据（独享账号已取消或停用）
    Empty,
    /// 分组存在，且有未禁用的凭据
    Ready,
}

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
    group_status: impl Fn(&str) -> GroupStatus,
) -> EndUserRouting {
    if !enabled {
        return EndUserRouting::Group(key_group);
    }
    let status = end_user.map(&group_status);
    if let (Some(user), Some(GroupStatus::Ready)) = (end_user, status) {
        return EndUserRouting::Group(Some(user.to_string()));
    }
    if key_group.is_some() {
        return EndUserRouting::Group(key_group);
    }
    let reason = match (end_user, status) {
        (Some(user), Some(GroupStatus::Empty)) => {
            format!("用户 {user} 的独享账号已停用，请联系管理员")
        }
        (Some(user), _) => format!("用户 {user} 未开通独享账号，请联系管理员"),
        (None, _) => format!("缺少请求头 {END_USER_EMAIL_HEADER}，无法确定用户的独享账号"),
    };
    EndUserRouting::Reject(reason)
}

/// 由「分组是否存在」和「分组内未禁用凭据数」得出分组状态。
/// 凭据数未知（None，例如未接入 Provider）时按 Ready 处理，交给调度层判断。
fn group_status_of(exists: bool, enabled_credentials: Option<usize>) -> GroupStatus {
    match (exists, enabled_credentials) {
        (false, _) => GroupStatus::Missing,
        (true, Some(0)) => GroupStatus::Empty,
        (true, _) => GroupStatus::Ready,
    }
}

/// 鉴权中间件调用入口：返回本次请求使用的分组，拒绝时返回 403 响应。
///
/// `enabled_credentials` 返回分组内未禁用的凭据数，取不到时返回 None。
pub fn route_group(
    keys: &ClientKeyManager,
    groups: Option<&SharedGroupManager>,
    key_id: u64,
    key_group: Option<String>,
    headers: &HeaderMap,
    enabled_credentials: impl Fn(&str) -> Option<usize>,
) -> Result<Option<String>, Response> {
    let enabled = keys.route_by_end_user(key_id);
    if !enabled {
        return Ok(key_group);
    }
    let end_user = end_user_name(headers);
    let status = |name: &str| {
        let exists = groups.is_some_and(|g| g.exists(name));
        group_status_of(exists, exists.then(|| enabled_credentials(name)).flatten())
    };
    match resolve_group(enabled, key_group, end_user.as_deref(), status) {
        EndUserRouting::Group(group) => {
            tracing::debug!(key_id, end_user = ?end_user, group = ?group, "按终端用户选择分组");
            Ok(group)
        }
        EndUserRouting::Reject(reason) => {
            tracing::warn!(key_id, end_user = ?end_user, "终端用户分组路由拒绝请求: {reason}");
            Err(forbidden(reason))
        }
    }
}

fn forbidden(reason: String) -> Response {
    let error = ErrorResponse::new("permission_error", reason);
    (StatusCode::FORBIDDEN, Json(error)).into_response()
}

/// 本次请求的分组是否来自终端用户邮箱：Key 开启了路由，且分组不是 Key 自己绑定的回落分组。
fn routed_end_user_group<'a>(
    keys: &ClientKeyManager,
    key_id: u64,
    group: Option<&'a str>,
) -> Option<&'a str> {
    let group = group?;
    if !keys.route_by_end_user(key_id) || keys.group_of(key_id).as_deref() == Some(group) {
        return None;
    }
    Some(group)
}

/// 用户分组里有账号，但都不支持该模型时的说明；其他原因（限流冷却等）返回 None。
fn model_unsupported_reason(user: &str, model: &str, may_support: bool) -> Option<String> {
    (!may_support).then(|| format!("用户 {user} 的独享账号不支持模型 {model}，请换用其他模型"))
}

/// 「无可用凭据」分支调用：按终端用户选分组的请求，若用户分组里没有账号支持该模型，
/// 返回 403 说明（含「独享账号」，供 4code / g7 的错误透传规则匹配）；其他情况返回 None，
/// 由调用方保持原有的 401。
pub fn model_unsupported_response(
    keys: Option<&ClientKeyManager>,
    provider: &crate::kiro::provider::KiroProvider,
    key_id: u64,
    group: Option<&str>,
    model: &str,
) -> Option<Response> {
    let user = routed_end_user_group(keys?, key_id, group)?;
    let mapped = super::converter::map_model(model)?;
    let may_support = provider
        .token_manager()
        .end_user_group_may_support_model(user, &mapped);
    let reason = model_unsupported_reason(user, model, may_support)?;
    tracing::warn!(
        key_id,
        end_user = user,
        model,
        "终端用户分组不支持该模型: {reason}"
    );
    Some(forbidden(reason))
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

    /// 只有 `name` 是 Ready 分组，其余都不存在
    fn exists_only(name: &'static str) -> impl Fn(&str) -> GroupStatus {
        move |g| {
            if g == name {
                GroupStatus::Ready
            } else {
                GroupStatus::Missing
            }
        }
    }

    /// 只有 `name` 存在，但没有未禁用的凭据
    fn empty_only(name: &'static str) -> impl Fn(&str) -> GroupStatus {
        move |g| {
            if g == name {
                GroupStatus::Empty
            } else {
                GroupStatus::Missing
            }
        }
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
        let ready = |_: &str| GroupStatus::Ready;
        let r = resolve_group(false, Some("laomo".into()), Some("yaoxiaogang"), ready);
        assert_eq!(r, EndUserRouting::Group(Some("laomo".into())));
        let r = resolve_group(false, None, Some("yaoxiaogang"), ready);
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
    fn empty_group_is_treated_as_not_provisioned() {
        // 分组为空：Key 绑定了分组时回落
        let r = resolve_group(
            true,
            Some("shared".into()),
            Some("wangzhong"),
            empty_only("wangzhong"),
        );
        assert_eq!(r, EndUserRouting::Group(Some("shared".into())));

        // 分组为空且 Key 未绑定：拒绝，说明与「不存在」不同，但都含「独享账号」
        let empty = resolve_group(true, None, Some("wangzhong"), empty_only("wangzhong"));
        let missing = resolve_group(true, None, Some("wangzhong"), exists_only("other"));
        match (empty, missing) {
            (EndUserRouting::Reject(e), EndUserRouting::Reject(m)) => {
                assert!(e.contains("wangzhong") && e.contains("已停用"));
                assert!(m.contains("wangzhong") && m.contains("未开通"));
                assert!(e.contains("独享账号") && m.contains("独享账号"));
            }
            other => panic!("应拒绝，实际 {other:?}"),
        }
    }

    #[test]
    fn routed_group_excludes_key_fallback_group() {
        let keys = ClientKeyManager::new();
        let plain = keys.create("plain".into(), None, None);
        let shared = keys.create("shared".into(), None, Some("fallback".into()));
        assert!(keys.set_route_by_end_user(shared.id, true));

        // 未开启路由的 Key：不算终端用户分组
        assert_eq!(
            routed_end_user_group(&keys, plain.id, Some("wangzhong")),
            None
        );
        // 开启路由：用户分组算，Key 自己的回落分组不算
        assert_eq!(
            routed_end_user_group(&keys, shared.id, Some("wangzhong")),
            Some("wangzhong")
        );
        assert_eq!(
            routed_end_user_group(&keys, shared.id, Some("fallback")),
            None
        );
        assert_eq!(routed_end_user_group(&keys, shared.id, None), None);
    }

    #[test]
    fn model_unsupported_reason_only_when_no_candidate() {
        assert_eq!(
            model_unsupported_reason("wangzhong", "claude-opus-5-5", true),
            None
        );
        let msg = model_unsupported_reason("wangzhong", "claude-opus-5-5", false).unwrap();
        assert!(msg.contains("wangzhong") && msg.contains("claude-opus-5-5"));
        assert!(msg.contains("独享账号"));
    }

    #[test]
    fn group_status_from_existence_and_count() {
        assert_eq!(group_status_of(false, Some(3)), GroupStatus::Missing);
        assert_eq!(group_status_of(true, Some(0)), GroupStatus::Empty);
        assert_eq!(group_status_of(true, Some(1)), GroupStatus::Ready);
        // 凭据数未知时交给调度层判断
        assert_eq!(group_status_of(true, None), GroupStatus::Ready);
    }

    #[test]
    fn route_group_reads_flag_from_key_manager() {
        let keys = ClientKeyManager::new();
        let key = keys.create("k".into(), None, None);
        let groups: SharedGroupManager = std::sync::Arc::new(crate::admin::GroupManager::new());
        groups.create("yaoxiaogang".into(), None).unwrap();
        let h = headers("yaoxiaogang@g7.com.cn");

        let one = |_: &str| Some(1);

        // 未开启：忽略请求头
        assert_eq!(
            route_group(&keys, Some(&groups), key.id, None, &h, one).unwrap(),
            None
        );

        // 开启：命中同名分组
        assert!(keys.set_route_by_end_user(key.id, true));
        assert_eq!(
            route_group(&keys, Some(&groups), key.id, None, &h, one)
                .unwrap()
                .as_deref(),
            Some("yaoxiaogang")
        );

        // 凭据数未知：仍命中同名分组
        assert_eq!(
            route_group(&keys, Some(&groups), key.id, None, &h, |_| None)
                .unwrap()
                .as_deref(),
            Some("yaoxiaogang")
        );

        // 开启但无分组、Key 未绑定：403
        let resp = route_group(
            &keys,
            Some(&groups),
            key.id,
            None,
            &headers("nobody@x.com"),
            one,
        )
        .unwrap_err();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);

        // 分组存在但凭据都被移走或禁用、Key 未绑定：403
        let resp = route_group(&keys, Some(&groups), key.id, None, &h, |_| Some(0)).unwrap_err();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }
}
