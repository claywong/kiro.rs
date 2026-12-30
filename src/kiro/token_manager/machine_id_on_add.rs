//! 新增 / 导入凭据时固定 machineId（本地特性）的测试。
//!
//! 单独成文件，避免插进上游 `mod tests` 造成合并冲突。
//! @author wangzhong

use std::sync::Arc;

use super::MultiTokenManager;
use crate::kiro::machine_id;
use crate::kiro::model::credentials::KiroCredentials;
use crate::model::config::Config;

fn empty_manager() -> Arc<MultiTokenManager> {
    Arc::new(MultiTokenManager::new(Config::default(), vec![], None, None, false).unwrap())
}

fn api_key_cred(key: &str) -> KiroCredentials {
    KiroCredentials {
        kiro_api_key: Some(key.to_string()),
        auth_method: Some("api_key".to_string()),
        ..KiroCredentials::default()
    }
}

fn stored_machine_id(manager: &MultiTokenManager, id: u64) -> Option<String> {
    manager
        .entries
        .lock()
        .iter()
        .find(|e| e.id == id)
        .and_then(|e| e.credentials.machine_id.clone())
}

#[tokio::test]
async fn add_without_machine_id_generates_and_keeps_it() {
    let manager = empty_manager();
    let cred = api_key_cred("ksk_machine_id_missing");
    let expected = machine_id::generate_from_credentials(&cred, &Config::default());

    let id = manager.add_credential(cred).await.unwrap();

    assert_eq!(stored_machine_id(&manager, id), Some(expected));
}

#[tokio::test]
async fn add_with_machine_id_keeps_imported_value() {
    let manager = empty_manager();
    let mut cred = api_key_cred("ksk_machine_id_given");
    cred.machine_id = Some("a".repeat(64));

    let id = manager.add_credential(cred).await.unwrap();

    assert_eq!(stored_machine_id(&manager, id), Some("a".repeat(64)));
}
