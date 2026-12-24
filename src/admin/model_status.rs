//! 账号模型状态定时刷新的 Admin API
//!
//! - `GET /api/admin/config/model-status-refresh` → `{ "enabled": bool, "intervalSecs": u64 }`
//! - `PUT` 同一路径，各字段可选（缺省表示不变）
//!
//! @author wangzhong

use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use serde::{Deserialize, Serialize};

use super::middleware::AdminState;
use super::types::AdminErrorResponse;
use crate::kiro::token_manager::{MODEL_STATUS_INTERVAL_RANGE, MultiTokenManager};

/// 定时刷新设置响应
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelStatusRefreshResponse {
    pub enabled: bool,
    pub interval_secs: u64,
}

/// 修改定时刷新设置请求
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetModelStatusRefreshRequest {
    pub enabled: Option<bool>,
    pub interval_secs: Option<u64>,
}

fn current_state(manager: &MultiTokenManager) -> ModelStatusRefreshResponse {
    let (enabled, interval_secs) = manager.model_status_refresh_config();
    ModelStatusRefreshResponse {
        enabled,
        interval_secs,
    }
}

/// GET /api/admin/config/model-status-refresh
pub async fn get_model_status_refresh(State(state): State<AdminState>) -> impl IntoResponse {
    Json(current_state(state.service.token_manager()))
}

/// PUT /api/admin/config/model-status-refresh
pub async fn set_model_status_refresh(
    State(state): State<AdminState>,
    Json(payload): Json<SetModelStatusRefreshRequest>,
) -> impl IntoResponse {
    if payload
        .interval_secs
        .is_some_and(|secs| !MODEL_STATUS_INTERVAL_RANGE.contains(&secs))
    {
        let message = format!(
            "intervalSecs 须在 {} ~ {} 之间",
            MODEL_STATUS_INTERVAL_RANGE.start(),
            MODEL_STATUS_INTERVAL_RANGE.end()
        );
        return (
            StatusCode::BAD_REQUEST,
            Json(AdminErrorResponse::invalid_request(message)),
        )
            .into_response();
    }
    let manager = state.service.token_manager();
    if let Err(e) =
        manager.set_model_status_refresh_config(payload.enabled, payload.interval_secs)
    {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(AdminErrorResponse::new("internal_error", e.to_string())),
        )
            .into_response();
    }
    Json(current_state(manager)).into_response()
}
