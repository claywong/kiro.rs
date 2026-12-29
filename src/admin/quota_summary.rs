//! 凭据额度与 RPM 汇总（本地特性）
//!
//! @author wangzhong

use serde::Serialize;

use super::types::BalanceResponse;

/// 凭据 RPM 全量汇总（额度汇总见 quota_alerts 的 PoolOverview，不在此重复）
///
/// 只统计未禁用凭据；`rpm_limit == 0`（不限）的凭据不计入上限总值，单独计数。
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialRpmSummary {
    /// 未禁用凭据当前 60 秒已用请求数之和
    pub current: u64,
    /// 未禁用且设了上限的凭据 RPM 上限之和
    pub limit: u64,
    /// 未禁用且 RPM 不限的凭据数
    pub unlimited_count: usize,
}

/// 凭据额度汇总
///
/// 只统计未禁用凭据，余额取自 `balance_cache`（与列表每行显示的余额同源），
/// 所以新增凭据查到余额后立即计入，不必等后台整轮刷新。没有缓存余额的凭据
/// 不计入总量，用 `covered / active` 表示采样覆盖率。
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialQuotaSummary {
    /// 含 Claude 模型的账号剩余额度之和；无 Claude 和还没查到模型列表的账号不计入
    pub claude_remaining: f64,
    /// 剩余额度之和（单个账号超额为负时按 0 计，避免抵消其它账号）
    pub remaining: f64,
    /// 总额度之和
    pub limit: f64,
    /// 有缓存余额的未禁用凭据数
    pub covered: usize,
    /// 未禁用凭据数
    pub active: usize,
}

impl CredentialQuotaSummary {
    /// 累加一个未禁用凭据
    pub fn add_active(&mut self, balance: Option<&BalanceResponse>, has_claude: bool) {
        self.active += 1;
        let Some(b) = balance.filter(|b| {
            b.usage_limit > 0.0 && b.usage_limit.is_finite() && b.remaining.is_finite()
        }) else {
            return;
        };
        let remaining = b.remaining.max(0.0);
        self.covered += 1;
        self.limit += b.usage_limit;
        self.remaining += remaining;
        if has_claude {
            self.claude_remaining += remaining;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn balance(remaining: f64, usage_limit: f64) -> BalanceResponse {
        BalanceResponse {
            id: 1,
            subscription_title: None,
            current_usage: usage_limit - remaining,
            usage_limit,
            remaining,
            usage_percentage: 0.0,
            next_reset_at: None,
            overage_enabled: None,
            overage_capable: None,
            overage_capability_raw: None,
        }
    }

    #[test]
    fn claude_remaining_only_counts_accounts_with_claude() {
        let mut summary = CredentialQuotaSummary::default();
        summary.add_active(Some(&balance(300.0, 1000.0)), true);
        summary.add_active(Some(&balance(500.0, 1000.0)), false);
        summary.add_active(Some(&balance(-20.0, 1000.0)), true);
        summary.add_active(None, true);

        assert_eq!(summary.claude_remaining, 300.0);
        assert_eq!(summary.remaining, 800.0);
        assert_eq!(summary.limit, 3000.0);
        assert_eq!((summary.covered, summary.active), (3, 4));
    }
}
