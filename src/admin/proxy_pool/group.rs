//! 代理分组（本地功能）
//!
//! 有分组的代理只能手工指定：自动入库、轮询分配不会取到它；
//! 账号代理故障时只在同一分组内轮换。
//!
//! @author wangzhong

use super::{ProxyHealth, ProxyPoolManager, proxy_address};
use crate::http_client::ProxyConfig;

impl ProxyPoolManager {
    /// 设置代理分组，空串视为默认组
    pub fn set_group(&self, id: u64, group: Option<String>) -> anyhow::Result<()> {
        let group = group
            .map(|g| g.trim().to_string())
            .filter(|g| !g.is_empty());
        let mut entries = self.entries.lock();
        let entry = entries
            .iter_mut()
            .find(|e| e.id == id)
            .ok_or_else(|| anyhow::anyhow!("代理不存在: {}", id))?;
        entry.group = group;
        drop(entries);
        self.persist()
    }

    /// 默认组的可分配代理
    pub fn assignable_urls(&self) -> Vec<String> {
        self.assignable_urls_in(None)
    }

    /// 与给定代理同组的可分配代理
    pub fn assignable_urls_for(&self, current: Option<&ProxyConfig>) -> Vec<String> {
        let group = current.and_then(|proxy| self.group_of(&proxy.url));
        self.assignable_urls_in(group.as_deref())
    }

    /// 该地址是否属于某个非默认分组
    pub fn is_grouped_url(&self, url: Option<&str>) -> bool {
        url.is_some_and(|url| self.group_of(url).is_some())
    }

    fn group_of(&self, url: &str) -> Option<String> {
        self.entries
            .lock()
            .iter()
            .find(|e| e.url == url)
            .and_then(|e| e.group.clone())
    }

    fn assignable_urls_in(&self, group: Option<&str>) -> Vec<String> {
        self.entries
            .lock()
            .iter()
            .filter(|e| e.group.as_deref() == group)
            .filter(|e| e.enabled && e.health != ProxyHealth::Unhealthy)
            .filter(|e| {
                // 自动登记的条目只有在无认证且探测健康时才可分配
                !e.auto_detected
                    || (e.health == ProxyHealth::Healthy
                        && e.runtime_proxy.as_ref().is_some_and(|proxy| {
                            proxy.username.is_none()
                                && proxy.password.is_none()
                                && proxy_address(&proxy.url) == proxy.url
                        }))
            })
            .map(|e| e.url.clone())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::config::TlsBackend;

    #[test]
    fn grouped_proxy_is_excluded_from_default_assignment() {
        let pool = ProxyPoolManager::new(None, TlsBackend::Rustls);
        let a = pool.add("socks5://u:p@a.example:1".into(), None).unwrap();
        let b = pool.add("socks5://u:p@b.example:1".into(), None).unwrap();
        pool.set_group(b.id, Some(" no-claude ".into())).unwrap();

        assert_eq!(pool.assignable_urls(), vec![a.url.clone()]);
        assert!(pool.is_grouped_url(Some(&b.url)));
        assert!(!pool.is_grouped_url(Some(&a.url)));
        assert_eq!(
            pool.assignable_urls_for(Some(&ProxyConfig::new(b.url.clone()))),
            vec![b.url.clone()]
        );

        pool.set_group(b.id, Some(String::new())).unwrap();
        assert_eq!(pool.assignable_urls().len(), 2);
    }
}
