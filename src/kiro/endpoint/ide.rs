//! Kiro IDE 端点
//!
//! 对应 Kiro IDE 客户端目前使用的 AWS CodeWhisperer 端点：
//! - API: `https://{host}/generateAssistantResponse`
//! - MCP: `https://{host}/mcp`
//!
//! `host` 由 `config.apiDomain` 决定：`q.{api_region}.amazonaws.com`或
//! `runtime.{api_region}.kiro.dev`（默认）。
//!
//! 请求头使用 aws-sdk-js User-Agent 标识。请求体会在根对象上注入 `profileArn`。

use reqwest::RequestBuilder;
use uuid::Uuid;

use super::{KiroEndpoint, RequestContext};
use crate::kiro::kiro_version;

/// Kiro IDE 端点名称
pub const IDE_ENDPOINT_NAME: &str = "ide";
/// Runtime 端点名称（`runtime.{region}.kiro.dev`）
pub const RUNTIME_ENDPOINT_NAME: &str = "runtime";
/// Legacy CodeWhisperer 端点名称（固定 `codewhisperer.us-east-1.amazonaws.com`）
pub const CODEWHISPERER_ENDPOINT_NAME: &str = "codewhisperer";

/// IDE 风格端点的三种主机形态。请求头 / 请求体完全一致，只有名称与主机不同。
#[derive(Clone, Copy, PartialEq, Eq)]
enum IdeHost {
    /// `q.{region}.amazonaws.com`（Legacy Kiro IDE）
    LegacyQ,
    /// `runtime.{region}.kiro.dev`
    Runtime,
    /// `codewhisperer.us-east-1.amazonaws.com`（region 固定）
    CodeWhisperer,
}

/// Kiro IDE 端点
pub struct IdeEndpoint {
    host: IdeHost,
}

impl IdeEndpoint {
    pub fn new() -> Self {
        Self { host: IdeHost::LegacyQ }
    }

    /// Runtime 端点：`https://runtime.{region}.kiro.dev/generateAssistantResponse`
    pub fn runtime() -> Self {
        Self { host: IdeHost::Runtime }
    }

    /// Legacy CodeWhisperer 端点：`https://codewhisperer.us-east-1.amazonaws.com/...`
    pub fn codewhisperer() -> Self {
        Self { host: IdeHost::CodeWhisperer }
    }

    fn host(&self, ctx: &RequestContext<'_>) -> String {
        match self.host {
            // 默认 ide 端点跟随 Admin 可热切换的 apiDomain（上游 #122），不再写死 q 域名
            IdeHost::LegacyQ => ctx.runtime_host(),
            IdeHost::Runtime => format!(
                "runtime.{}.kiro.dev",
                ctx.credentials.effective_api_region(ctx.config)
            ),
            IdeHost::CodeWhisperer => "codewhisperer.us-east-1.amazonaws.com".to_string(),
        }
    }

    /// 实际主机是否为新服务 `*.kiro.dev`。默认 `ide` 端点的主机跟随 `apiDomain`，
    /// 所以按解析出的主机判断，而不是按端点类型。
    fn is_kiro_runtime_host(&self, ctx: &RequestContext<'_>) -> bool {
        self.host(ctx).ends_with(".kiro.dev")
    }

    /// 新服务（KiroRuntime）调用的 UA 尾部，照官方 IDE 1.7.43：
    /// `KiroIDE-<版本>-<机器码>-KAS/<agent 版本> acp-client/kiro-ide`。
    fn kiro_runtime_ua_suffix(&self, ctx: &RequestContext<'_>) -> String {
        format!(
            "KiroIDE-{}-{}-KAS/{} acp-client/kiro-ide",
            kiro_version::effective_ide(&ctx.config.kiro_version),
            ctx.machine_id,
            kiro_version::KIRO_AGENT_VERSION
        )
    }

    fn x_amz_user_agent(&self, ctx: &RequestContext<'_>) -> String {
        if self.is_kiro_runtime_host(ctx) {
            return format!(
                "aws-sdk-js/{} {}",
                kiro_version::KIRO_RUNTIME_SDK_VERSION,
                self.kiro_runtime_ua_suffix(ctx)
            );
        }
        format!(
            "aws-sdk-js/{} KiroIDE-{}-{}",
            kiro_version::USAGE_API_AWS_SDK_VERSION,
            kiro_version::effective_ide(&ctx.config.kiro_version),
            ctx.machine_id
        )
    }

    fn user_agent(&self, ctx: &RequestContext<'_>) -> String {
        if self.is_kiro_runtime_host(ctx) {
            // `m/N`：显式指定了 endpoint；重试由 agent 自己的包装器管，没有 retry mode 特性位。
            let sdk = kiro_version::KIRO_RUNTIME_SDK_VERSION;
            return format!(
                "aws-sdk-js/{} ua/2.1 os/{} lang/js md/nodejs#{} api/kiroruntime#{} m/N {}",
                sdk,
                ctx.config.system_version,
                ctx.config.node_version,
                sdk,
                self.kiro_runtime_ua_suffix(ctx)
            );
        }
        let sdk = kiro_version::USAGE_API_AWS_SDK_VERSION;
        format!(
            "aws-sdk-js/{} ua/2.1 os/{} lang/js md/nodejs#{} api/codewhispererstreaming#{} m/E KiroIDE-{}-{}",
            sdk,
            ctx.config.system_version,
            ctx.config.node_version,
            sdk,
            kiro_version::effective_ide(&ctx.config.kiro_version),
            ctx.machine_id
        )
    }
}

impl Default for IdeEndpoint {
    fn default() -> Self {
        Self::new()
    }
}

impl KiroEndpoint for IdeEndpoint {
    fn name(&self) -> &'static str {
        match self.host {
            IdeHost::LegacyQ => IDE_ENDPOINT_NAME,
            IdeHost::Runtime => RUNTIME_ENDPOINT_NAME,
            IdeHost::CodeWhisperer => CODEWHISPERER_ENDPOINT_NAME,
        }
    }

    /// 只有 Legacy IDE 参与 429 原号重试的默认轮换；Runtime / CodeWhisperer 仅供
    /// 短速刷随机端点开关使用，避免注册它们后改变存量的 ide↔cli 轮换行为。
    fn in_default_rotation(&self) -> bool {
        self.host == IdeHost::LegacyQ
    }

    fn api_url(&self, ctx: &RequestContext<'_>) -> String {
        format!("https://{}/generateAssistantResponse", self.host(ctx))
    }

    fn mcp_url(&self, ctx: &RequestContext<'_>) -> String {
        format!("https://{}/mcp", self.host(ctx))
    }

    fn decorate_api(&self, req: RequestBuilder, ctx: &RequestContext<'_>) -> RequestBuilder {
        let mut req = req
            .header("x-amzn-codewhisperer-optout", "true")
            .header("x-amzn-kiro-agent-mode", "vibe")
            .header("x-amz-user-agent", self.x_amz_user_agent(ctx))
            .header("user-agent", self.user_agent(ctx))
            .header("host", self.host(ctx))
            .header("amz-sdk-invocation-id", Uuid::new_v4().to_string())
            .header("amz-sdk-request", "attempt=1; max=3")
            .header("Authorization", format!("Bearer {}", ctx.token));

        if let Some(token_type) = ctx.credentials.token_type_header() {
            req = req.header("tokentype", token_type);
        }
        req
    }

    fn decorate_mcp(&self, req: RequestBuilder, ctx: &RequestContext<'_>) -> RequestBuilder {
        let mut req = req
            .header("x-amz-user-agent", self.x_amz_user_agent(ctx))
            .header("user-agent", self.user_agent(ctx))
            .header("host", self.host(ctx))
            .header("amz-sdk-invocation-id", Uuid::new_v4().to_string())
            .header("amz-sdk-request", "attempt=1; max=3")
            .header("Authorization", format!("Bearer {}", ctx.token));

        // MCP（含 WebSearch）与流式端点一样强制要求 profileArn；BuilderID 账号要原样
        // 带占位符，用 effective_profile_arn 会剥掉它，上游回 400 "profileArn is required"。
        if let Some(arn) = ctx.credentials.streaming_profile_arn() {
            req = req.header("x-amzn-kiro-profile-arn", arn);
        }
        if let Some(token_type) = ctx.credentials.token_type_header() {
            req = req.header("tokentype", token_type);
        }
        req
    }

    fn transform_api_body(&self, body: &str, ctx: &RequestContext<'_>) -> String {
        inject_profile_arn(body, ctx.credentials.streaming_profile_arn().as_deref())
    }
}

/// 将 profile_arn 注入到请求体 JSON 根对象
pub(super) fn inject_profile_arn(request_body: &str, profile_arn: Option<&str>) -> String {
    let Some(arn) = profile_arn else {
        return request_body.to_string();
    };
    // Fast path for serialized KiroRequest without an existing profileArn:
    // avoids deserializing & re-serializing multi-megabyte conversation JSON.
    let trimmed = request_body.trim();
    if trimmed.starts_with("{\"conversationState\":")
        && trimmed.ends_with('}')
        && !trimmed.contains("\"profileArn\":")
    {
        if let Ok(arn_json) = serde_json::to_string(arn) {
            let mut out = String::with_capacity(trimmed.len() + arn_json.len() + 14);
            out.push_str(&trimmed[..trimmed.len() - 1]);
            out.push_str(",\"profileArn\":");
            out.push_str(&arn_json);
            out.push('}');
            return out;
        }
    }
    if let Ok(mut json) = serde_json::from_str::<serde_json::Value>(request_body) {
        json["profileArn"] = serde_json::Value::String(arn.to_string());
        if let Ok(body) = serde_json::to_string(&json) {
            return body;
        }
    }
    request_body.to_string()
}

#[cfg(test)]
mod tests {
    use super::inject_profile_arn;
    use serde_json::Value;

    /// 检查 IDE 默认版本及 SDK 版本，避免误用旧配置的 CLI 版本。
    #[test]
    fn test_ide_user_agent_pins_version() {
        use crate::kiro::endpoint::RequestContext;
        use crate::kiro::kiro_version::{
            IDE_UA_KIRO_VERSION, USAGE_API_AWS_SDK_VERSION,
        };
        use crate::kiro::model::credentials::KiroCredentials;
        use crate::model::config::Config;

        let config = Config::default();
        let credentials = KiroCredentials::default();
        let ctx = RequestContext {
            credentials: &credentials,
            token: "t",
            machine_id: "m",
            config: &config,
            api_domain: crate::model::config::ApiDomain::Amazonaws,
        };
        let endpoint = super::IdeEndpoint::new();

        for ua in [endpoint.user_agent(&ctx), endpoint.x_amz_user_agent(&ctx)] {
            assert!(
                ua.contains(&format!("KiroIDE-{}-m", IDE_UA_KIRO_VERSION)),
                "UA 应钉死 IDE 版本 {IDE_UA_KIRO_VERSION}: {ua}"
            );
            assert!(
                !ua.contains("KiroIDE-2.3.0"),
                "UA 不应出现 kiro-cli 默认版本: {ua}"
            );
            assert!(
                ua.contains(&format!("aws-sdk-js/{}", USAGE_API_AWS_SDK_VERSION)),
                "UA 的 SDK 版本应与用量链路统一: {ua}"
            );
        }
    }

    /// 主机落在 `*.kiro.dev`（默认 apiDomain 下的 ide 端点，以及 runtime 端点）时，
    /// UA 必须是官方 IDE 新服务的 kiroruntime 写法；q / codewhisperer 主机保持旧写法。
    #[test]
    fn test_kiro_runtime_host_uses_kiroruntime_user_agent() {
        use crate::kiro::endpoint::RequestContext;
        use crate::kiro::kiro_version::{IDE_UA_KIRO_VERSION, KIRO_AGENT_VERSION};
        use crate::kiro::model::credentials::KiroCredentials;
        use crate::model::config::{ApiDomain, Config};

        let config = Config::default();
        let credentials = KiroCredentials::default();
        let ctx = |api_domain| RequestContext {
            credentials: &credentials,
            token: "t",
            machine_id: "m",
            config: &config,
            api_domain,
        };
        let suffix = format!("KiroIDE-{IDE_UA_KIRO_VERSION}-m-KAS/{KIRO_AGENT_VERSION} acp-client/kiro-ide");

        for (endpoint, domain) in [
            (super::IdeEndpoint::new(), ApiDomain::Kiro),
            (super::IdeEndpoint::runtime(), ApiDomain::Amazonaws),
        ] {
            let c = ctx(domain);
            assert_eq!(endpoint.x_amz_user_agent(&c), format!("aws-sdk-js/1.0.0 {suffix}"));
            assert_eq!(
                endpoint.user_agent(&c),
                format!(
                    "aws-sdk-js/1.0.0 ua/2.1 os/{} lang/js md/nodejs#{} api/kiroruntime#1.0.0 m/N {suffix}",
                    config.system_version, config.node_version
                )
            );
        }

        for (endpoint, domain) in [
            (super::IdeEndpoint::new(), ApiDomain::Amazonaws),
            (super::IdeEndpoint::codewhisperer(), ApiDomain::Kiro),
        ] {
            let ua = endpoint.user_agent(&ctx(domain));
            assert!(ua.contains("api/codewhispererstreaming#"), "{ua}");
            assert!(!ua.contains("KAS/"), "{ua}");
        }
    }

    /// MCP（含 WebSearch）要求 profileArn：BuilderID 占位符账号必须原样带上
    /// `x-amzn-kiro-profile-arn` 头，否则上游回 400 "profileArn is required"；
    /// API Key 凭证没有 profileArn 概念，不应发送该头。
    #[test]
    fn test_decorate_mcp_sends_profile_arn_header_including_placeholder() {
        use crate::kiro::endpoint::{KiroEndpoint, RequestContext};
        use crate::kiro::model::credentials::{BUILDER_ID_PROFILE_ARN, KiroCredentials};
        use crate::model::config::Config;

        let config = Config::default();
        let endpoint = super::IdeEndpoint::new();
        let client = reqwest::Client::new();

        let header_of = |credentials: &KiroCredentials| -> Option<String> {
            let ctx = RequestContext {
                credentials,
                token: "t",
                machine_id: "m",
                config: &config,
                api_domain: Default::default(),
            };
            let req = endpoint
                .decorate_mcp(client.post("https://example.invalid/mcp"), &ctx)
                .build()
                .unwrap();
            req.headers()
                .get("x-amzn-kiro-profile-arn")
                .map(|v| v.to_str().unwrap().to_string())
        };

        let mut placeholder = KiroCredentials::default();
        placeholder.auth_method = Some("idc".to_string());
        placeholder.profile_arn = Some(BUILDER_ID_PROFILE_ARN.to_string());
        assert_eq!(header_of(&placeholder).as_deref(), Some(BUILDER_ID_PROFILE_ARN));

        let mut real = KiroCredentials::default();
        real.auth_method = Some("idc".to_string());
        real.profile_arn = Some("arn:aws:codewhisperer:us-east-1:111122223333:profile/REAL".to_string());
        assert_eq!(
            header_of(&real).as_deref(),
            Some("arn:aws:codewhisperer:us-east-1:111122223333:profile/REAL")
        );

        let mut api_key = KiroCredentials::default();
        api_key.kiro_api_key = Some("ksk_test".to_string());
        assert_eq!(header_of(&api_key), None);
    }

    #[test]
    fn test_runtime_and_codewhisperer_urls_and_rotation() {
        use crate::kiro::endpoint::{KiroEndpoint, RequestContext};
        use crate::kiro::model::credentials::KiroCredentials;
        use crate::model::config::Config;

        let config = Config::default();
        let credentials = KiroCredentials::default();
        let ctx = RequestContext {
            credentials: &credentials,
            token: "t",
            machine_id: "m",
            config: &config,
            api_domain: crate::model::config::ApiDomain::Amazonaws,
        };
        let region = credentials.effective_api_region(&config).to_string();

        let ide = super::IdeEndpoint::new();
        let rt = super::IdeEndpoint::runtime();
        let cw = super::IdeEndpoint::codewhisperer();

        assert_eq!(ide.api_url(&ctx), format!("https://q.{region}.amazonaws.com/generateAssistantResponse"));
        assert_eq!(rt.api_url(&ctx), format!("https://runtime.{region}.kiro.dev/generateAssistantResponse"));
        assert_eq!(cw.api_url(&ctx), "https://codewhisperer.us-east-1.amazonaws.com/generateAssistantResponse");
        assert_eq!((ide.name(), rt.name(), cw.name()), ("ide", "runtime", "codewhisperer"));
        // 只有 ide 参与默认的 429 轮换，注册 runtime/codewhisperer 不改变存量行为
        assert!(ide.in_default_rotation());
        assert!(!rt.in_default_rotation());
        assert!(!cw.in_default_rotation());
    }

    #[test]
    fn test_inject_profile_arn_with_some() {
        let body = r#"{"conversationState":{"conversationId":"c1"}}"#;
        let arn = Some("arn:aws:codewhisperer:us-east-1:123:profile/ABC".to_string());
        let result = inject_profile_arn(body, arn.as_deref());
        let json: Value = serde_json::from_str(&result).unwrap();
        assert_eq!(
            json["profileArn"],
            "arn:aws:codewhisperer:us-east-1:123:profile/ABC"
        );
        assert_eq!(json["conversationState"]["conversationId"], "c1");
    }

    #[test]
    fn test_inject_profile_arn_with_none() {
        let body = r#"{"conversationState":{"conversationId":"c1"}}"#;
        let result = inject_profile_arn(body, None);
        let json: Value = serde_json::from_str(&result).unwrap();
        assert!(json.get("profileArn").is_none());
        assert_eq!(json["conversationState"]["conversationId"], "c1");
    }

    #[test]
    fn test_inject_profile_arn_overwrites_existing() {
        let body = r#"{"conversationState":{},"profileArn":"old-arn"}"#;
        let arn = Some("new-arn".to_string());
        let result = inject_profile_arn(body, arn.as_deref());
        let json: Value = serde_json::from_str(&result).unwrap();
        assert_eq!(json["profileArn"], "new-arn");
    }

    #[test]
    fn test_inject_profile_arn_invalid_json() {
        let body = "not-valid-json";
        let arn = Some("arn:test".to_string());
        let result = inject_profile_arn(body, arn.as_deref());
        assert_eq!(result, "not-valid-json");
    }
}
