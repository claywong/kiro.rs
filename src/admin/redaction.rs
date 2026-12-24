//! 请求内容脱敏全局开关的 Admin API
//!
//! - `GET /api/admin/config/redaction` → `{ "enabled": bool }`
//! - `PUT` 同一路径，请求体相同
//!
//! @author wangzhong

use axum::{Json, http::StatusCode, response::IntoResponse};
use serde::{Deserialize, Serialize};

use super::types::AdminErrorResponse;
use crate::anthropic::redact;

#[derive(Debug, Serialize, Deserialize)]
pub struct RedactionSetting {
    pub enabled: bool,
}

/// GET /api/admin/config/redaction
pub async fn get_redaction() -> impl IntoResponse {
    Json(RedactionSetting {
        enabled: redact::is_enabled(),
    })
}

/// PUT /api/admin/config/redaction
pub async fn set_redaction(Json(payload): Json<RedactionSetting>) -> impl IntoResponse {
    if let Err(e) = redact::set_enabled(payload.enabled) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(AdminErrorResponse::new("internal_error", e.to_string())),
        )
            .into_response();
    }
    get_redaction().await.into_response()
}
