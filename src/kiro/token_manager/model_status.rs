//! 账号的 Claude 模型状态（本地特性）
//!
//! 部分账号的上游模型列表里没有 Claude，订阅类型区分不出来，只能看模型列表。
//! 这里基于 `model_cache` 给出每个账号的 Claude 模型数，并按配置定时刷新全部启用账号。
//!
//! @author wangzhong

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration as StdDuration, Instant};

use futures::StreamExt;

use super::MultiTokenManager;
use crate::model::config::Config;

/// 刷新间隔允许范围（秒）
pub const MODEL_STATUS_INTERVAL_RANGE: std::ops::RangeInclusive<u64> = 300..=86_400;

/// 配置检查周期：改开关或间隔后最迟这么久生效
const TICK: StdDuration = StdDuration::from_secs(30);

/// 同时刷新的账号数
const CONCURRENCY: usize = 3;

/// 定时刷新的运行期设置
pub(super) struct ModelStatusSettings {
    enabled: AtomicBool,
    interval_secs: AtomicU64,
}

impl ModelStatusSettings {
    pub(super) fn new(config: &Config) -> Self {
        Self {
            enabled: AtomicBool::new(config.model_status_refresh_enabled),
            interval_secs: AtomicU64::new(clamp_interval(
                config.model_status_refresh_interval_secs,
            )),
        }
    }
}

fn clamp_interval(secs: u64) -> u64 {
    secs.clamp(
        *MODEL_STATUS_INTERVAL_RANGE.start(),
        *MODEL_STATUS_INTERVAL_RANGE.end(),
    )
}

impl MultiTokenManager {
    /// 账号模型列表中的 Claude 模型数。`None` 表示还没有成功查到过模型列表。
    pub fn claude_model_count(&self, id: u64) -> Option<usize> {
        self.model_cache.lock().get(&id).map(|entry| {
            entry
                .response
                .models
                .iter()
                .filter(|m| m.model_id.to_ascii_lowercase().contains("claude"))
                .count()
        })
    }

    /// 定时刷新设置：(是否开启, 间隔秒数)
    pub fn model_status_refresh_config(&self) -> (bool, u64) {
        (
            self.model_status.enabled.load(Ordering::Relaxed),
            self.model_status.interval_secs.load(Ordering::Relaxed),
        )
    }

    /// 修改定时刷新设置并写回配置文件；参数缺省表示不变。
    pub fn set_model_status_refresh_config(
        &self,
        enabled: Option<bool>,
        interval_secs: Option<u64>,
    ) -> anyhow::Result<()> {
        let _update_guard = self.runtime_config_update_lock.lock();
        let (old_enabled, old_interval) = self.model_status_refresh_config();
        let enabled = enabled.unwrap_or(old_enabled);
        let interval = clamp_interval(interval_secs.unwrap_or(old_interval));
        self.update_config_file(move |config| {
            config.model_status_refresh_enabled = enabled;
            config.model_status_refresh_interval_secs = interval;
        })?;
        self.model_status.enabled.store(enabled, Ordering::Relaxed);
        self.model_status
            .interval_secs
            .store(interval, Ordering::Relaxed);
        Ok(())
    }

    /// 刷新全部启用账号的模型缓存。单个账号失败时保留它上次的结果。
    pub(super) async fn refresh_all_model_status(&self) {
        let ids: Vec<u64> = self
            .entries
            .lock()
            .iter()
            .filter(|e| !e.disabled)
            .map(|e| e.id)
            .collect();
        let total = ids.len();
        let failed = futures::stream::iter(ids)
            .map(|id| async move {
                match self.refresh_model_cache_for(id, true).await {
                    Ok(_) => 0usize,
                    Err(error) => {
                        tracing::warn!("凭据 #{} 定时刷新模型列表失败: {}", id, error);
                        1
                    }
                }
            })
            .buffer_unordered(CONCURRENCY)
            .fold(0usize, |sum, n| async move { sum + n })
            .await;
        tracing::info!("账号模型列表定时刷新完成：共 {}，失败 {}", total, failed);
    }

    /// 启动定时刷新任务。首轮在启动一个检查周期后执行。
    pub fn spawn_model_status_refresher(self: &Arc<Self>) {
        let manager = Arc::clone(self);
        tokio::spawn(async move {
            let mut last_run: Option<Instant> = None;
            loop {
                tokio::time::sleep(TICK).await;
                let (enabled, interval) = manager.model_status_refresh_config();
                let due = last_run.is_none_or(|at| at.elapsed() >= StdDuration::from_secs(interval));
                if enabled && due {
                    last_run = Some(Instant::now());
                    manager.refresh_all_model_status().await;
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interval_is_clamped_to_allowed_range() {
        assert_eq!(clamp_interval(1), 300);
        assert_eq!(clamp_interval(1800), 1800);
        assert_eq!(clamp_interval(u64::MAX), 86_400);
    }

    #[test]
    fn existing_config_gets_default_refresh_settings() {
        let config: Config = serde_json::from_str("{}").unwrap();
        assert!(config.model_status_refresh_enabled);
        assert_eq!(config.model_status_refresh_interval_secs, 1800);
    }
}
