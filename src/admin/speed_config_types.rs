//! 账号类型调度相关的 Admin 配置类型（本地特性）：429 原号重试、速刷号、短速刷
//!
//! @author wangzhong

use serde::{Deserialize, Serialize};

/// 用户级 429「原号重试」配置响应
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RateLimitSameCredentialConfigResponse {
    /// 按账号类型（metadata.type）配置的原号重试次数；未列出的类型为 0
    pub retries: std::collections::BTreeMap<String, u32>,
    /// 原号重试之间的固定间隔（毫秒）
    pub retry_delay_ms: u64,
    /// 可用账号类型的键列表，供前端渲染表单（避免前端硬编码）
    pub known_types: Vec<String>,
    /// 单个账号允许配置的最大重试次数
    pub max_retries_per_type: u32,
}

/// 更新用户级 429「原号重试」配置
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetRateLimitSameCredentialConfigRequest {
    /// 按账号类型的重试次数表；整表替换语义，缺省表示不修改
    #[serde(default)]
    pub retries: Option<std::collections::BTreeMap<String, u32>>,
    /// 固定重试间隔（毫秒）；缺省表示不修改，50..=60000
    #[serde(default)]
    pub retry_delay_ms: Option<u64>,
}

/// 速刷号小模型排除配置响应
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeedCredentialsExcludeConfigResponse {
    /// 速刷号是否不接 haiku 系列
    pub exclude_haiku: bool,
    /// 速刷号是否不接 sonnet 系列
    pub exclude_sonnet: bool,
}

/// 更新速刷号小模型排除配置
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetSpeedCredentialsExcludeConfigRequest {
    /// 是否排除 haiku 系列；缺省表示不修改
    #[serde(default)]
    pub exclude_haiku: Option<bool>,
    /// 是否排除 sonnet 系列；缺省表示不修改
    #[serde(default)]
    pub exclude_sonnet: Option<bool>,
}

/// 速刷号最小 token 门槛配置响应
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeedCredentialsMinTokensConfigResponse {
    /// 是否启用最小 token 门槛
    pub enabled: bool,
    /// 门槛值：输入 token 低于此值的请求不走速刷号
    pub min_tokens: u64,
}

/// 更新速刷号最小 token 门槛配置
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetSpeedCredentialsMinTokensConfigRequest {
    /// 是否启用；缺省表示不修改
    #[serde(default)]
    pub enabled: Option<bool>,
    /// 门槛值（1..=10000000）；缺省表示不修改
    #[serde(default)]
    pub min_tokens: Option<u64>,
}

/// 短速刷配置响应
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortSpeedConfigResponse {
    /// 是否启用首字超时
    pub first_token_timeout_enabled: bool,
    /// 首字超时（秒）
    pub first_token_timeout_secs: u64,
    /// 是否在全部端点间随机选择
    pub random_endpoint: bool,
}

/// 更新短速刷配置
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetShortSpeedConfigRequest {
    /// 是否启用首字超时；缺省表示不修改
    #[serde(default)]
    pub first_token_timeout_enabled: Option<bool>,
    /// 首字超时秒数（1..=50）；缺省表示不修改
    #[serde(default)]
    pub first_token_timeout_secs: Option<u64>,
    /// 是否随机端点；缺省表示不修改
    #[serde(default)]
    pub random_endpoint: Option<bool>,
}
