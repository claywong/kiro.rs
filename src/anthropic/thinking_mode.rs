//! 按模型的 reasoning 能力判定（本地特性）。
//!
//! 收拢两件按 backend_id 分模型的判定：thinking 模式（adaptive vs 固定预算）与
//! effort 阶梯是否含 `xhigh`。二者依据不同来源——前者主要看 Anthropic 官方语义与
//! Kiro 侧约束，后者看 Kiro 官方 per-model 表，故分别在各函数文档中注明。
//!
//! 官方规则（`code.claude.com/docs/en/model-config`）：**Fable 5、Sonnet 5、
//! Opus 4.7 及更新的模型一律使用 adaptive reasoning，固定思考预算模式不适用**。
//! 只有 Opus 4.6 / Sonnet 4.6 还能退回 `budget_tokens` 模式。对更新的模型发
//! `thinking.budget_tokens` 会被 Anthropic 官方端点以 400 拒绝，报错提示
//! 「Use "thinking.type.adaptive" and "output_config.effort"」。
//!
//! 本项目上游是 Kiro / AWS Q 而非 Anthropic 官方端点，`budget_tokens` 不进 wire
//! （只由 `converter` 推导 effort），所以不会真的触发 400；此处判定的实际作用是让
//! `generate_thinking_prefix` 对这些模型走 `<thinking_effort>` 分支而不是语义已废弃的
//! `<max_thinking_length>` 分支。
//!
//! 独立成文件而非塞进 `handlers.rs` / `converter.rs`：模型协议兼容是上游迟早也会碰的
//! 领域（见 CLAUDE.md 第一条），隔离在这里让将来上游实现后可整体让位，而不必在
//! 上游大文件里拆解交织的改动。
//!
//! @author wangzhong

/// Kimi K3：Kiro 声明 `reasoning.effort`，档位只有 `low` / `high` / `max`（默认 `max`）。
pub fn is_kimi_k3(backend_id: &str) -> bool {
    backend_id.eq_ignore_ascii_case("kimi-k3")
}

/// 把通用档位收敛到 Kimi K3 的三档：`medium` 上调到 `high`，`xhigh` 上调到 `max`。
pub fn kimi_k3_effort(effort: &str) -> &str {
    match effort {
        "medium" => "high",
        "xhigh" => "max",
        other => other,
    }
}

/// 按 backend_id 判断该模型是否只支持 adaptive thinking。
///
/// 传入的应是 [`crate::anthropic::converter::map_model`] 映射后的 backend_id
/// （形如 `claude-opus-4.7`），而非客户端原始别名——原始名形态太多
/// （`4-7` / `4.7` / `-thinking` 后缀 / 自定义别名），在其上做字符串匹配不可靠。
///
/// 判定规则刻意贴着**枚举**，不做跨族的版本外推：
///
/// - Claude 5 代全系（主版本 >= 5）→ true。整代都只有 adaptive。
/// - `opus` / `sonnet` 主版本 4 且次版本 >= 6 → true。这里 4.6 与 4.7+ 的理由不同但结论一致：
///   - 4.7+ 是官方 adaptive-only（发 `budget_tokens` 会 400）；
///   - **4.6 是 Kiro 侧约束**——上游只在 adaptive 下接受 `output_config`，普通
///     `enabled` 会 400，故 `native_reasoning_requested` 对它硬要求 adaptive
///     （见 `converter.rs` 同名函数与 `test_enabled_thinking_does_not_emit_output_config_for_opus_4_6`）。
///     若这里把 4.6 判成 enabled，它的 effort 字段会彻底不下发，是功能回退。
///   - **Sonnet 4.6** 技术上在 `enabled` 下也能带 `output_config`（见 converter 的
///     `enabled_thinking_emits_output_config_for_sonnet_4_6`），但 Kiro 官方
///     per-model 表（<https://kiro.dev/docs/models/effort>）对它只列
///     `thinking.type: adaptive | disabled`，无 `enabled`；Anthropic 侧也建议
///     两种模式都可用时用 adaptive。故与 Opus 4.6 统一走 adaptive。
/// - `fable` / `mythos` → true。这两族自 5 起才存在。
/// - `haiku` 主版本 >= 5 → true（`claude-haiku-5.5`）。haiku 4.5 仍是固定预算。
/// - 其余一律 false：4.5 及更早只支持固定预算。
///
/// 无法解析的形态按 false 处理：宁可多注一个无用标签，也不要把本该带预算的模型
/// 误判成 adaptive。
pub fn backend_requires_adaptive_thinking(backend_id: &str) -> bool {
    let id = backend_id.trim().to_ascii_lowercase();
    let Some(body) = id.strip_prefix("claude-") else {
        return false;
    };

    // fable / mythos 自 5 起才存在，无固定预算模式。
    for family in ["fable", "mythos"] {
        if body.starts_with(family) {
            return true;
        }
    }

    // haiku 只看主版本：5 代起（claude-haiku-5.5）走原生 reasoning 的 adaptive，
    // 4.5 仍是固定预算。不并入下面 opus/sonnet 的「4.6 起」规则，haiku 没有 4.6。
    if let Some(rest) = body.strip_prefix("haiku") {
        let (major, _) = parse_version(rest.trim_start_matches(['-', '.']));
        return matches!(major, Some(major) if major >= 5);
    }

    for family in ["opus", "sonnet"] {
        if let Some(rest) = body.strip_prefix(family) {
            let (major, minor) = parse_version(rest.trim_start_matches(['-', '.']));
            return match (major, minor) {
                // Claude 5 代全系只有 adaptive。
                (Some(major), _) if major >= 5 => true,
                // 4.6 起走 adaptive；取 >= 4.6 而非 4.7，见函数文档。
                (Some(4), Some(minor)) => minor >= 6,
                _ => false,
            };
        }
    }

    false
}

/// 解析 `4.7` / `5` / `4-7` 等形态为 (主版本, 次版本)。次版本缺失时为 None。
fn parse_version(version: &str) -> (Option<u32>, Option<u32>) {
    let mut parts = version.split(['.', '-']);
    let major = parts.next().and_then(|p| p.parse::<u32>().ok());
    let minor = parts.next().and_then(|p| p.parse::<u32>().ok());
    (major, minor)
}

/// 该 backend 是否接受 `xhigh` effort 档位。
///
/// 依据 Kiro 官方文档 <https://kiro.dev/docs/models/effort> 的 per-model 表
/// （页面更新于 2026-08-04）：**Opus 4.6 与 Sonnet 4.6 只接受
/// `low / medium / high / max`，没有 `xhigh`**；Opus 4.7 / 4.8 / Opus 5 /
/// Sonnet 5 与 GPT-5.6 三款则含 `xhigh`。
///
/// 注意 `max` 这两个模型是支持的，缺的只有 `xhigh`——xhigh 档位晚于 max 引入，
/// 故存在「支持 max 但不支持 xhigh」的空洞，不能按阶梯高低推断。
///
/// 表中未列出的模型（Fable 5 / Mythos 5 / 自定义模型等）按原样放行，不做保守降级：
/// 无依据的降级会静默削弱请求，比撞一次 400 更难发现。
///
/// 与本仓库历史决策的关系：`a50c2fc` 曾依实测「上游各档位均已受支持」删除整套降级
/// 名单。本函数按 Kiro 文档重新引入，但只针对文档明确列出缺 `xhigh` 的两个模型，
/// 不恢复原先覆盖 4.5 系 / haiku 的大名单——那部分模型本就不在
/// `model_reasoning_field_style` 白名单内，走不到这里。
pub fn backend_supports_xhigh_effort(backend_id: &str) -> bool {
    let id = backend_id.trim().to_ascii_lowercase();
    let Some(body) = id.strip_prefix("claude-") else {
        // 非 Claude（GPT-5.6 等）按文档均支持 xhigh。
        return true;
    };

    for family in ["opus", "sonnet"] {
        if let Some(rest) = body.strip_prefix(family) {
            let (major, minor) = parse_version(rest.trim_start_matches(['-', '.']));
            // 仅 4.6 两款缺 xhigh；其余（含未知版本）放行。
            return !(major == Some(4) && minor == Some(6));
        }
    }

    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adaptive_only_models_are_detected() {
        for id in [
            "claude-sonnet-4.6",
            "claude-opus-4.7",
            "claude-opus-4.8",
            "claude-opus-5",
            "claude-sonnet-5",
            "claude-fable-5",
            "claude-mythos-5",
            "claude-haiku-5.5",
            "claude-haiku-5-5",
        ] {
            assert!(
                backend_requires_adaptive_thinking(id),
                "{id} 应判定为仅支持 adaptive"
            );
        }
    }

    #[test]
    fn fixed_budget_models_are_excluded() {
        // 4.5 及更早只支持固定预算（发 adaptive 会 400）。
        for id in ["claude-opus-4.5", "claude-sonnet-4.5", "claude-haiku-4.5"] {
            assert!(
                !backend_requires_adaptive_thinking(id),
                "{id} 不应判定为仅支持 adaptive"
            );
        }
    }

    /// Opus 4.6 必须判为 adaptive——这是 Kiro 侧约束，不是官方 400 名单的一部分。
    ///
    /// 上游 `native_reasoning_requested` 对 opus 4.6 硬要求 adaptive，普通 enabled 下
    /// `output_config` 根本不下发。判成 enabled 会静默丢掉它的 effort 字段。
    #[test]
    fn opus_4_6_requires_adaptive_due_to_kiro_constraint() {
        assert!(
            backend_requires_adaptive_thinking("claude-opus-4.6"),
            "opus 4.6 只在 adaptive 下接受 output_config，必须判为 adaptive"
        );
    }

    #[test]
    fn non_claude_models_are_excluded() {
        // GPT / 其他厂商模型走各自的 reasoning 字段，不参与 Anthropic thinking 模式判定。
        for id in ["gpt-5.6-sol", "gpt-5.6-luna", "deepseek-3.2", "", "claude-"] {
            assert!(
                !backend_requires_adaptive_thinking(id),
                "{id:?} 不应判定为仅支持 adaptive"
            );
        }
    }

    /// 4.6 是分界线，且对 opus / sonnet 一视同仁。
    #[test]
    fn boundary_sits_at_4_6_for_both_families() {
        for id in ["claude-opus-4.6", "claude-sonnet-4.6"] {
            assert!(
                backend_requires_adaptive_thinking(id),
                "{id} 应判为 adaptive"
            );
        }
        for id in ["claude-opus-4.5", "claude-sonnet-4.5"] {
            assert!(
                !backend_requires_adaptive_thinking(id),
                "{id} 在分界线以下，不应判为 adaptive"
            );
        }
    }

    /// Kiro per-model 表：仅 Opus 4.6 / Sonnet 4.6 缺 xhigh。
    #[test]
    fn only_4_6_models_lack_xhigh() {
        for id in ["claude-opus-4.6", "claude-sonnet-4.6", "claude-opus-4-6"] {
            assert!(
                !backend_supports_xhigh_effort(id),
                "{id} 按 Kiro 表不接受 xhigh"
            );
        }
        for id in [
            "claude-opus-4.7",
            "claude-opus-4.8",
            "claude-opus-5",
            "claude-sonnet-5",
            "gpt-5.6-sol",
            "gpt-5.6-terra",
            "gpt-5.6-luna",
        ] {
            assert!(backend_supports_xhigh_effort(id), "{id} 应接受 xhigh");
        }
    }

    /// 表中未列出的模型按原样放行，不做无依据的保守降级。
    #[test]
    fn undocumented_models_pass_xhigh_through() {
        for id in [
            "claude-fable-5",
            "claude-mythos-5",
            "claude-unknown-9",
            "my-custom-model",
        ] {
            assert!(
                backend_supports_xhigh_effort(id),
                "{id} 未在 Kiro 表中，应原样放行而非降级"
            );
        }
    }

    /// max 与 xhigh 是两个独立档位：4.6 两款支持 max 但不支持 xhigh，
    /// 不能按「档位越高越不支持」推断。
    #[test]
    fn xhigh_gap_does_not_imply_max_gap() {
        assert!(!backend_supports_xhigh_effort("claude-opus-4.6"));
        // max 的支持性不由本函数表达，此处仅锁定语义边界：本函数只回答 xhigh。
        assert!(backend_supports_xhigh_effort("claude-opus-4.7"));
    }

    #[test]
    fn version_parsing_is_lenient_about_separators() {
        // backend_id 正常是点号，但容忍连字符形态，避免上游改规范化格式时静默失效。
        assert!(backend_requires_adaptive_thinking("claude-opus-4-7"));
        assert!(backend_requires_adaptive_thinking("claude-opus-4-6"));
        assert!(!backend_requires_adaptive_thinking("claude-opus-4-5"));
        // 大小写与空白容错。
        assert!(backend_requires_adaptive_thinking("  Claude-Opus-5  "));
    }

    /// Kiro `ListAvailableModels`（2026-12 实测）：kimi-k3 走 `reasoning.effort`，
    /// 档位只有 low / high / max。
    #[test]
    fn kimi_k3_forwards_effort_on_reasoning_key() {
        use crate::anthropic::converter::convert_request;
        for (effort, expected) in [
            ("none", "high"),
            ("low", "low"),
            ("medium", "high"),
            ("high", "high"),
            ("xhigh", "max"),
            ("max", "max"),
        ] {
            let req: crate::anthropic::types::MessagesRequest =
                serde_json::from_value(serde_json::json!({
                    "model": "kimi-k3",
                    "max_tokens": 1024,
                    "messages": [{"role": "user", "content": "test"}],
                    "thinking": {"type": "adaptive"},
                    "output_config": {"effort": effort}
                }))
                .unwrap();
            let fields = convert_request(&req)
                .unwrap()
                .additional_model_request_fields
                .expect("kimi-k3 应下发 effort");
            assert!(fields.output_config.is_none(), "{effort}");
            assert_eq!(fields.reasoning.unwrap().effort, expected, "{effort}");
        }
    }
}
