//! 按终端用户选分组（本地特性）所需的分组凭据统计。
//!
//! `anthropic::end_user_routing` 要区分「用户分组为空」和「分组里有账号」：
//! 管理员取消用户的独享账号时，常常只把凭据移出分组或禁用凭据，分组本身还在。
//! 这时应明确告诉用户「独享账号已停用」，而不是落到调度层报通用的「无可用凭据」。
//!
//! 本模块是本地特性，上游不涉及，独立成文件以减少与 token_manager.rs 的冲突。
//! @author wangzhong

use super::MultiTokenManager;

impl MultiTokenManager {
    /// 本地特性：统计显式归属该分组、且未禁用的凭据数。
    ///
    /// 只看禁用状态，不看限流冷却：冷却是暂时的，不能当成「账号已停用」。
    pub fn end_user_enabled_credentials_in_group(&self, group: &str) -> usize {
        self.entries
            .lock()
            .iter()
            .filter(|e| !e.disabled && e.credentials.groups.iter().any(|g| g == group))
            .count()
    }

    /// 本地特性：分组里是否有未禁用、且不确定不支持该模型的凭据。
    ///
    /// 模型支持取三态缓存：Unsupported 视为不支持；Unknown 视为可能支持，交给上游判断。
    pub fn end_user_group_may_support_model(&self, group: &str, model: &str) -> bool {
        let ids: Vec<u64> = self
            .entries
            .lock()
            .iter()
            .filter(|e| !e.disabled && e.credentials.groups.iter().any(|g| g == group))
            .map(|e| e.id)
            .collect();
        // 先放开 entries 锁，再读模型缓存，避免两把锁嵌套。
        ids.into_iter().any(|id| {
            self.cached_model_support(id, Some(model)) != super::CachedModelSupport::Unsupported
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kiro::model::credentials::KiroCredentials;
    use crate::model::config::Config;

    fn cred(token: &str, groups: &[&str]) -> KiroCredentials {
        let mut c = KiroCredentials::default();
        c.access_token = Some(token.to_string());
        c.expires_at = Some((chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339());
        c.groups = groups.iter().map(|s| s.to_string()).collect();
        c
    }

    #[test]
    fn counts_only_enabled_credentials_in_group() {
        let manager = MultiTokenManager::new(
            Config::default(),
            vec![
                cred("t1", &["wangzhong"]),
                cred("t2", &["wangzhong", "laomo"]),
                cred("t3", &[]),
            ],
            None,
            None,
            false,
        )
        .unwrap();

        assert_eq!(
            manager.end_user_enabled_credentials_in_group("wangzhong"),
            2
        );
        assert_eq!(manager.end_user_enabled_credentials_in_group("laomo"), 1);
        // 未分组的凭据不算进任何用户分组
        assert_eq!(manager.end_user_enabled_credentials_in_group("nobody"), 0);

        manager.set_disabled(1, true).unwrap();
        assert_eq!(
            manager.end_user_enabled_credentials_in_group("wangzhong"),
            1
        );
        manager.set_disabled(2, true).unwrap();
        assert_eq!(
            manager.end_user_enabled_credentials_in_group("wangzhong"),
            0
        );
        assert_eq!(manager.end_user_enabled_credentials_in_group("laomo"), 0);
    }
}
