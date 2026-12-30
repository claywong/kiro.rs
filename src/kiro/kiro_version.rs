//! IDE 版本默认值用于对话和管理接口。对话可通过 `kiroVersion` 覆盖。
//! 后台获取的官方稳定版仅供对照，不自动改变请求版本。

use std::sync::OnceLock;
use std::time::Duration;

use parking_lot::RwLock;
use serde::Deserialize;

use crate::http_client::{ProxyConfig, build_client};
use crate::model::config::TlsBackend;

/// 官方稳定版元数据端点（`currentRelease` 即当前 IDE 版本，跨平台一致）。
///
/// 注意：必须使用 `linux-x64` / `darwin-*` 路径——`win32-*` 路径在 CDN 上返回 403
/// （Windows 走不同的分发格式）。版本号本身与平台无关，任选可用平台即可。
const METADATA_URL: &str =
    "https://prod.download.desktop.kiro.dev/stable/metadata-linux-x64-stable.json";

/// 官方 Kiro IDE 的 currentRelease（2026-12-15 稳定版，抓官方 1.7.43 的 agent 扩展
/// kiro.kiro-agent v1.1.1501 核对）。
pub const IDE_UA_KIRO_VERSION: &str = "1.7.43";

/// 管理接口沿用固定版本，不受用户单独配置的对话版本影响。
pub const USAGE_API_KIRO_VERSION: &str = IDE_UA_KIRO_VERSION;

/// 与 [`IDE_UA_KIRO_VERSION`] 配套的 aws-sdk-js 版本（取自官方 1.7.43 安装包里
/// `@aws/codewhisperer-streaming-client` 的最高版本）。升级时两个常量一起改。
pub const USAGE_API_AWS_SDK_VERSION: &str = "1.0.44";

/// 官方 IDE 新服务（KiroRuntime，`runtime.{region}.kiro.dev`）客户端的 SDK 版本，
/// 出现在 `aws-sdk-js/<v>` 与 `api/kiroruntime#<v>`。
pub const KIRO_RUNTIME_SDK_VERSION: &str = "1.0.0";

/// 官方 IDE 1.7.43 内置的 agent 运行时（KAS，kiro-agent-monorepo）版本，出现在新服务
/// 调用 UA 尾部的 `KAS/<v>`。抓官方 1.7.43 的 agent 扩展（Aif="0.66.172"）核对。
pub const KIRO_AGENT_VERSION: &str = "0.66.172";

/// 旧版配置曾将 CLI 版本写入 `kiroVersion`。读取旧文件时按未指定 IDE 版本处理。
const LEGACY_KIRO_VERSION: &str = "2.3.0";

static LATEST_VERSION: OnceLock<RwLock<Option<String>>> = OnceLock::new();

fn cell() -> &'static RwLock<Option<String>> {
    LATEST_VERSION.get_or_init(|| RwLock::new(None))
}

/// 已自动获取到的最新 Kiro IDE 版本（后台刷新成功后才有值）
pub fn cached() -> Option<String> {
    cell().read().clone()
}

/// 优先使用显式配置的 IDE 版本，兼容旧配置保存的 CLI 默认值。
pub fn effective_ide(configured: &str) -> String {
    let configured = configured.trim();
    if configured.is_empty() || configured == LEGACY_KIRO_VERSION {
        return IDE_UA_KIRO_VERSION.to_string();
    }
    configured.to_string()
}

#[derive(Deserialize)]
struct Metadata {
    #[serde(rename = "currentRelease")]
    current_release: Option<String>,
}

/// 拉取一次最新版本号
pub async fn fetch_latest(
    proxy: Option<&ProxyConfig>,
    tls_backend: TlsBackend,
) -> anyhow::Result<String> {
    let client = build_client(proxy, 15, tls_backend)?;
    let resp = client.get(METADATA_URL).send().await?;
    let status = resp.status();
    if !status.is_success() {
        anyhow::bail!("获取 Kiro 版本元数据失败: {}", status);
    }
    let meta: Metadata = resp.json().await?;
    meta.current_release
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| anyhow::anyhow!("元数据缺少 currentRelease"))
}

/// 启动后台任务：立即拉取一次，之后每 `interval` 刷新一次。
///
/// 获取失败仅记录告警，不影响请求。
pub fn spawn_refresher(proxy: Option<ProxyConfig>, tls_backend: TlsBackend, interval: Duration) {
    tokio::spawn(async move {
        loop {
            match fetch_latest(proxy.as_ref(), tls_backend).await {
                Ok(version) => {
                    let changed = cached().as_deref() != Some(version.as_str());
                    *cell().write() = Some(version.clone());
                    if changed {
                        tracing::info!(
                            "官方 Kiro IDE 版本 {}，本地默认版本 {}",
                            version,
                            IDE_UA_KIRO_VERSION
                        );
                    }
                }
                Err(e) => {
                    tracing::warn!("自动获取 Kiro IDE 版本失败（不影响 UA，仅少一条版本漂移提示）: {}", e);
                }
            }
            tokio::time::sleep(interval).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_metadata_parses_current_release() {
        let json = r#"{"currentRelease":"0.12.301","releases":[]}"#;
        let meta: Metadata = serde_json::from_str(json).unwrap();
        assert_eq!(meta.current_release.as_deref(), Some("0.12.301"));
    }

    #[test]
    fn test_effective_falls_back_without_cache() {
        // 显式配置的版本原样返回（钉死逻辑只在未配置时生效）
        let v = effective_ide("0.9.2");
        assert_eq!(v, "0.9.2");
    }
}

// 本地新增：IDE 版本兜底相关测试单独成块，避免与上游 `mod tests` 的改动挤在一起。
#[cfg(test)]
mod ide_fallback_tests {
    use super::*;

    #[test]
    fn test_default_ide_and_node_versions() {
        use crate::model::config::Config;

        for config in [Config::default(), serde_json::from_str("{}").unwrap()] {
            assert_eq!(config.kiro_version, "1.7.43");
            assert_eq!(config.node_version, "24.22.3");
            assert_eq!(effective_ide(&config.kiro_version), USAGE_API_KIRO_VERSION);
        }
    }

    /// 未配置（或配了 CLI 默认值 / 空串）→ 钉死值；显式配了别的值 → 原样尊重。
    #[test]
    fn test_effective_ide_pins_unless_explicitly_configured() {
        assert_eq!(effective_ide("2.3.0"), IDE_UA_KIRO_VERSION);
        assert_eq!(effective_ide(""), IDE_UA_KIRO_VERSION);
        assert_eq!(effective_ide("   "), IDE_UA_KIRO_VERSION);
        assert_eq!(effective_ide("9.9.9"), "9.9.9");
    }

    /// 钉死的核心含义：自动获取到的版本**不得**影响 UA。
    ///
    /// 直接往全局缓存里塞一个不同的版本，`effective_ide` 必须无视它。
    #[test]
    fn test_effective_ide_ignores_fetched_version() {
        *cell().write() = Some("1.0.437".to_string());
        assert_eq!(
            effective_ide("2.3.0"),
            IDE_UA_KIRO_VERSION,
            "UA 版本号已钉死，不应跟随自动获取到的版本"
        );
        assert_eq!(cached().as_deref(), Some("1.0.437"), "观测值本身仍应可读");
        *cell().write() = None;
    }
}
