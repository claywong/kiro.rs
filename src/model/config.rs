use anyhow::Context;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum TlsBackend {
    Rustls,
    NativeTls,
}

impl Default for TlsBackend {
    fn default() -> Self {
        Self::Rustls
    }
}

/// 对话、MCP 和管理接口使用的上游域名。默认使用 Kiro 的分离域名。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ApiDomain {
    Amazonaws,
    #[default]
    Kiro,
}

impl ApiDomain {
    /// Management APIs use a separate host from streaming requests on Kiro.
    pub fn management_host(self, region: &str) -> String {
        match self {
            Self::Amazonaws => format!("q.{}.amazonaws.com", region),
            Self::Kiro => format!("management.{}.kiro.dev", region),
        }
    }

    pub fn runtime_host(self, region: &str) -> String {
        match self {
            Self::Amazonaws => format!("q.{}.amazonaws.com", region),
            Self::Kiro => format!("runtime.{}.kiro.dev", region),
        }
    }
}

/// 工具兼容模式。
///
/// - `ClaudeCode`：把 Claude Code 内置工具（Write/Edit/Bash/Read/Glob/Grep/LS/WebSearch）
///   的工具名与入参双向适配为 Kiro 内置工具（fs_write/str_replace/... ），并替换为 Kiro 内置 schema。
/// - `Raw`（默认）：保留客户端工具名、描述和参数，仅做上游要求的名称长度与 schema 规范化。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ToolCompatibilityMode {
    ClaudeCode,
    #[default]
    Raw,
}

/// 上游 CreateResponse 接口（`runtime.<region>.kiro.dev/v1/responses`）的使用策略。
///
/// 官方 Kiro IDE 1.4 起主聊天改走 CreateResponse，`generateAssistantResponse` 只留给后台
/// 辅助调用，上游对后者单独限流（429 `USER_REQUEST_RATE_EXCEEDED`），与账号额度无关。
///
/// - `Off`：只用 `generateAssistantResponse`。
/// - `Auto`（默认）：先走 `generateAssistantResponse`，仅当返回 429
///   `USER_REQUEST_RATE_EXCEEDED` 时在同一凭据上回退到 CreateResponse。
/// - `Always`：聊天请求一律走 CreateResponse。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum CreateResponseMode {
    Off,
    #[default]
    Auto,
    Always,
}

/// 自定义模型定义。
///
/// 用户在 `config.json` 的 `customModels` 数组里声明客户端模型别名到 Kiro 后端
/// 模型 ID 的映射及元数据。运行期由 [`crate::model::custom_models`] 全局注册表按
/// `id`（大小写不敏感）精确匹配，优先于内置的模糊映射逻辑——既能新增模型，也能
/// 覆盖内置模型的映射。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomModel {
    /// 客户端请求时使用的模型名（别名）。匹配大小写不敏感。
    pub id: String,

    /// 映射到的 Kiro 后端模型 ID（实际下发给上游）。
    pub backend_id: String,

    /// `/v1/models` 展示名（可选，缺省用 `id`）。
    #[serde(default)]
    pub display_name: Option<String>,

    /// 上下文窗口大小（可选，缺省 200000）。
    #[serde(default)]
    pub context_window: Option<i32>,

    /// 单次响应最大 token 数，用于 `/v1/models` 展示（可选，缺省 64000）。
    #[serde(default)]
    pub max_tokens: Option<i32>,

    /// 是否支持原生 reasoning / `output_config`（可选，缺省 false）。
    /// 命中的自定义模型置 true 时，会按 backend_id 放行 `additionalModelRequestFields`。
    #[serde(default)]
    pub supports_reasoning: Option<bool>,

    /// `/v1/models` 的 `owned_by` 字段（可选，缺省 "custom"）。
    #[serde(default)]
    pub owned_by: Option<String>,
}

/// 卖家（Key 供应商）对接配置。
///
/// 覆盖两个方向：
/// - **入站**：卖家把 `new_keys_available` / `all_keys_dead` 事件 POST 到
///   `/webhook/vendor/{webhook_path_token}`。对方推送端不带签名，故用不可猜测的
///   路径段做唯一凭证，比对不上直接 404。入站只负责落库 + 告警，不触发任何扣费动作。
/// - **出站**：kiro.rs 拿 `api_key` 调卖家提取接口提取 Key、查库存余额、兑换充值。
///   路径前缀与鉴权头形态由 `flavor` 决定，详见 [`crate::vendor::protocol::VendorFlavor`]。
///
/// 可配置多家：用 `vendors` 数组，每家一个本配置对象。旧的单例 `vendor` 字段
/// 仍然可用（等价于只有一家），见 [`Config::resolved_vendors`]。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VendorConfig {
    /// 供应商标识。事件按它归属，面板按它切换标签页，**配好后不要再改** ——
    /// 改了会让历史事件与新配置对不上。缺省为 `default`，与单供应商时期的
    /// 存量事件保持一致。
    #[serde(default = "default_vendor_id")]
    pub id: String,

    /// 面板上展示的名字。缺省用 `id`。
    #[serde(default)]
    pub name: String,

    /// 协议风味，决定路径前缀、鉴权头与响应字段映射。缺省 `legacy`。
    ///
    /// | 值 | 卖家 | 路径 + 鉴权 |
    /// |---|---|---|
    /// | `legacy` | 首家 | `/api/my/*` + `X-API-Key` |
    /// | `kiroapp` | kiroapp**.io** | `/api/me/*` + `Authorization: Bearer` |
    /// | `kiroapp-cc` | kiroapp**.cc** | `/openapi/*` + `Authorization: Bearer` |
    /// | `drop` | drop.kiro.ss | `/api/my/*` + `X-API-Key`，人民币计价 |
    /// | `kiromarket` | api.91kiro.com | `/api/my/*` + `X-API-Key`，逐张实付 |
    /// | `kirored` | kiro.red | email + 密码登录，请求签名，响应 AES 加密 |
    /// | `kiro-ooo` | kiro.ooo | `/api/my/*` + `X-API-Key`，**余额在 `credits`** |
    ///
    /// 拼错时**直接报错而非静默回退** —— 被当成默认值会对着错误的路径和鉴权头
    /// 发请求，症状是一片 401/404。可选值见
    /// [`crate::vendor::protocol::VendorFlavor::all_names`]。
    #[serde(default)]
    pub flavor: crate::vendor::protocol::VendorFlavor,

    /// 卖家 API base URL（如 `https://vendor.example.com`，末尾斜杠会被规整掉）
    pub base_url: String,

    /// 卖家账号密钥。发送形态由 `flavor` 决定：`legacy` 用 `X-API-Key: usr-xxx`，
    /// `kiroapp` 用 `Authorization: Bearer km_xxx`。
    pub api_key: String,

    /// 入站 webhook 路径 token。请求路径需完整匹配，否则 404。
    /// 为空视为入站未启用（出站接口仍可用）。
    ///
    /// `inboundToken` 是别名：早期文档与 `config.example.json` 用的是这个名字，
    /// 而本结构没有 `deny_unknown_fields`，不加别名会让按旧文档配的人被静默
    /// 忽略成空串 —— 症状是 webhook 一直 404，极难定位。
    #[serde(default, alias = "inboundToken")]
    pub webhook_path_token: String,

    /// 手动提取入库时默认写入的凭据分组（可选）。提取弹窗仅展示，不在弹窗内编辑。
    #[serde(default)]
    pub default_groups: Vec<String>,

    /// 手动提取入库时默认的每分钟请求数上限（默认 300，与新增凭据保持一致）
    #[serde(default = "default_vendor_rpm_limit")]
    pub default_rpm_limit: u32,

    /// 提取入库时写入凭据的调度优先级。**数值越小越优先**（选号取 priority 最小者）。
    ///
    /// 不配时按 flavor 取缺省：车次制的 kiro.red 给 10（拼车号存活短，排在自有号
    /// 之后当兜底），其余家给 0（与本配置项引入前的行为一致）。取值见
    /// [`Self::effective_default_priority`]。
    #[serde(default)]
    pub default_priority: Option<u32>,

    /// 提取入库时写入凭据的 API Region（默认不写）。
    ///
    /// 卖家 Key 是 API Key 凭据，`effective_api_region` 只看凭据的 `apiRegion`
    /// 再回退全局 config，**不回退凭据的 `region` 字段**，所以想让入库的 Key 固定
    /// 落在某个区域，必须显式配这一项。缺省/空串表示不写该字段、沿用全局 region，
    /// 与未引入本配置项时的行为一致。
    #[serde(default)]
    pub default_api_region: String,

    /// 提取入库时写入凭据的 Auth Region（默认不写）。
    ///
    /// 用于 Token 刷新域名（`prod.{region}.auth.desktop.kiro.dev`）。纯 API Key
    /// 凭据不走刷新流程，这一项对它们不起作用；显式配置是为了让凭据的区域归属
    /// 完整、且卖家日后改发 OAuth 凭据时行为一致。缺省/空串表示不写、沿用全局。
    #[serde(default)]
    pub default_auth_region: String,

    /// 提取模式：true = 自动，false = 手动（默认）。
    ///
    /// 默认手动 —— 提取会真实扣费，且提取数量一旦提交就与订单号永久绑定
    /// （卖家侧改数量返回 409），把这个决策交给程序需要用户显式开启。
    /// 运行时可在管理面板切换，切换会写回本文件。
    #[serde(default)]
    pub auto_purchase: bool,

    /// 自动模式下单次提取的数量上限（默认 1）。
    ///
    /// 实际提取数量 = `min(事件声明的 newKeys, 卖家当前可提取上限, 本值)`。
    /// 取最小值是因为自动模式没有人工复核，而数量一旦绑定就无法改小。
    ///
    /// 配了 `autoPurchaseSchedule` 且当前时刻命中某段时，以该段的 `maxCount`
    /// 为准，本值退化为未命中时段时的兜底。
    #[serde(default = "default_vendor_auto_max_count")]
    pub auto_purchase_max_count: u32,

    /// 按时段调整自动提取上限（可选）。空表示全天都用 `autoPurchaseMaxCount`。
    ///
    /// 用于「下午与晚上压力大、需多持有一张 Key」这类规律性需求。时刻按**本地
    /// 时区**判定（同 usageStats，容器内需正确设置 `TZ`）。
    ///
    /// `autoPurchaseWindows` 是别名，原因同 [`VendorConfig::webhook_path_token`]。
    #[serde(default, alias = "autoPurchaseWindows")]
    pub auto_purchase_schedule: Vec<crate::vendor::schedule::AutoPurchaseWindow>,

    /// 逐渠道补货：本家只看**自己**有没有存活 Key，没有就补，不看池子总量。
    ///
    /// 逐家独立配置，故意做成**不对称**的：
    ///
    /// | 本家设置 | 判据 | 别家补货对本家的影响 |
    /// |---|---|---|
    /// | `true` | 本家存活 == 0 | 无 —— 只看自己 |
    /// | `false`（默认） | 池中存活 < `autoPurchasePoolTarget` | 有 —— 别家的号占用总量 |
    ///
    /// 开着的家彼此独立、各自保底；关着的家仍按全局总量判，而那个总量**包含**
    /// 开着的那些家买来的号。混合配置时要注意：`poolTarget` 必须大于「开了本项
    /// 的家数」，否则那些家常驻的号会把总量占满，关着的家永远轮不到补货
    /// （A 开且常驻 1 张时，`poolTarget=1` 会让 B 恒被挡住，得配 2）。
    ///
    /// 为什么它仍然是有界的：兜底路径（就地盘点）不消费卖家额度、会反复成立，
    /// 原本唯一的刹车是全局阈值。本项换了另一个刹车 —— **本家自己的盘点**：
    /// 买到一张后本家 `alive == 1`，下一条推送即被 `StillAlive` 拒掉。故上限是
    /// 「本家常驻 `autoPurchaseMaxCount` 张」，不会无限扣费。
    ///
    /// 代价要清楚：开着的每家都各自维持库存，账号消耗约等于开着的家数倍。
    /// 且买来的号若立刻被封（`Suspended`），本家又回到 `alive == 0`，会再买一张 ——
    /// 这是本项的**预期语义**（渠道无可用即补），封号率高时消耗会明显上升。
    #[serde(default)]
    pub auto_purchase_per_channel: bool,

    /// kiro.red 自动预定下一批次。默认关闭；只控制**创建新的付费预定单**，不控制
    /// 已付款订单发货后的取卡与入库。
    ///
    /// 预定与现货自动提取是两套独立策略：本项开启后，只要卖家侧没有任何待发货
    /// 预定单，就预定 1 件名称以 `Kiro拼车`（忽略空白）开头的最便宜可预定商品。
    /// 它刻意不看本地是否还有可用 Key，也不受 `autoPurchasePoolTarget` 限制，因为
    /// 目标是在旧 Key 仍可用时提前排队。
    ///
    /// 新预定会立即扣积分，故仍遵循库存轮询的总闸语义：
    /// `stockPollRespectGlobalGate=true` 时受顶层 `autoPurchaseEnabled` 控制；为 false
    /// 时与现有轮询下单一样越过总闸。轮询间隔为 0 时没有执行器，本项不会生效。
    #[serde(default)]
    pub auto_reserve: bool,

    /// 登录密码，仅 `kirored`（kiro.red）用。该家不用静态 Key，而是用
    /// email + 密码登录换 JWT —— email 复用 `api_key` 字段，密码放这里。
    ///
    /// 单独成行、放在结构体末尾且带 `#[serde(default)]`：既不打扰上游按序排列的
    /// 字段块，其余家不配也不受影响（缺省空串）。
    #[serde(default)]
    pub vendor_password: String,

    /// 轮询发现新车并自动提取的间隔（秒）。**0 = 关闭（默认）**。
    ///
    /// 给**没有 webhook 的卖家**（`kirored` / `kiroapp-cc`）用。这些家的
    /// `autoPurchase` 单独开是无效的：自动提取只由入站事件触发，而它们压根不推 ——
    /// 开关能开、面板显示「自动提取」，却一次都不会动，且不留任何跳过记录。
    /// 本项补上缺失的那一环：定时查库存，发现新车就**合成**一条
    /// `new_keys_available` 事件塞进同一条管线，下游判定与幂等完全复用。
    ///
    /// 与 `autoPurchase` 是 **AND** 关系，且 `autoPurchase` 关着时**连库存都不查**：
    /// 本项非 0 只是让轮询器跑起来，它每轮先看提取模式，手动模式整轮跳过。
    ///
    /// 早期版本在手动模式下仍会查库存并把发现的车落成事件（供「先观察、不扣费」）。
    /// 该用法已取消：观察目的用面板状态条的「X 前发车」就能达到，而落库的事件只有
    /// 面板红点、没有外部推送，等人看到时车早过期了 —— 换不来一次真实提取，白付
    /// 每分钟一次出站。
    ///
    /// 于是「停掉本家的轮询」有两种粒度：关 `autoPurchase`（轮询器仍在，转入待机，
    /// 切回自动后最迟一个周期恢复），或把本项改成 0（轮询器根本不起，改回要重启）。
    ///
    /// **有下限，且下限按 flavor 分档**：小于 [`VendorConfig::min_stock_poll_interval`]
    /// 的非 0 值会被抬到该值并告警。查一次库存的代价各家差很多 —— kiro.red 要
    /// 登录换 JWT + 请求签名 + 响应解密，间隔太密等于持续压卖家接口；`legacy`
    /// 只是一次带 `X-API-Key` 的裸 `GET /api/my/stock`，秒级也扛得住。
    #[serde(default)]
    pub stock_poll_interval_secs: u64,

    /// 库存轮询的**运行时开关**。缺省时按 `stockPollIntervalSecs > 0` 推导，
    /// 故老配置不写它行为不变。
    ///
    /// 与 [`Self::stock_poll_interval_secs`] 的分工：间隔决定**节奏**，本项决定
    /// **开不开**。早先只有间隔一个旋钮，「停掉轮询」得把它改成 0，而那会让轮询器
    /// 根本不起，改回来必须重启进程 —— 面板上没法停、也没法恢复。本项补上这一环：
    /// 轮询器只要间隔非 0 就起，每轮读本项决定要不要真查库存，面板随时可切。
    ///
    /// 本项管的**只是现货这一支**。两条路不受它影响：卖家 webhook 推送触发的自动
    /// 提取；以及 kiro.red 自动预定 —— 后者在 `poll_stock_once` 里排在本开关的判定
    /// **之前**，由 [`Self::auto_reserve`] 单独管。想整家停掉自动扣费仍是关
    /// `auto_purchase`（现货）与 `auto_reserve`（预定）。
    #[serde(default)]
    pub stock_poll_enabled: Option<bool>,

    /// 轮询是否遵循**全局自动提取总闸**（顶层 `autoPurchaseEnabled`）。默认 `true`。
    ///
    /// | 本项 | 总闸关闭时的行为 |
    /// |---|---|
    /// | `true`（默认） | 轮询直接跳过，连库存都不查 |
    /// | `false` | 继续发现新车，**并且照样自动下单** |
    ///
    /// **改成 `false` 等于让本家越过全局急停。** 总闸的价值在于它是一个能一键停掉
    /// 全部自动扣费的地方；本项关掉后，总闸对本家这条轮询链路整体失效，包括
    /// `try_auto_purchase` 那一步的扣费。想停掉本家只有两条路：关本家的
    /// `auto_purchase`，或把 [`Self::stock_poll_interval_secs`] 改成 0。
    ///
    /// 绕过的范围**只有总闸、且只有轮询触发的那条路** ——
    /// 卖家 webhook 推送触发的自动提取一律仍受总闸管，见
    /// [`AutoPurchaseSource`](crate::vendor::service::AutoPurchaseSource)。
    /// 池闸（`auto_purchase_pool_target`）、失效授权判定、并发锁都不绕，仍然有界。
    ///
    /// 什么时候该关：总闸常态关闭，但你要这一家不受总闸影响、该补货就补。
    /// 开着总闸时本项没有区别。
    #[serde(default = "default_true")]
    pub stock_poll_respect_global_gate: bool,
}

fn default_true() -> bool {
    true
}

impl VendorConfig {
    /// 库存轮询的**实际生效间隔**（秒），0 表示未启用。
    ///
    /// 与配置原值的区别是已抬过下限（见 [`Self::min_stock_poll_interval`]）。
    /// 轮询器与面板都必须用这个值，否则面板显示 10 秒而实际按 60 秒跑，
    /// 会让人误判「怎么没按我配的频率查」。
    ///
    /// **0 不受下限影响** —— 0 是「关闭」，被抬成下限等于替用户开了一条扣费路径。
    pub fn effective_stock_poll_interval(&self) -> u64 {
        match self.stock_poll_interval_secs {
            // 显式开了轮询却没给间隔：按下限跑，而不是当成关闭。
            //
            // 返回 0 会让轮询器根本不 spawn，于是 `stockPollEnabled: true` 变成一个
            // 点得动、也写回了文件、却永远不动的开关 —— 与「配了轮询但没生效」现象
            // 完全一样。用户显式开了开关，意图明确是「要轮询」，缺间隔是没填而非
            // 想关闭；关闭有它自己的表达（`stockPollEnabled: false`）。
            0 if self.stock_poll_enabled == Some(true) => self.min_stock_poll_interval(),
            0 => 0,
            v => v.max(self.min_stock_poll_interval()),
        }
    }

    /// 本家的轮询间隔下限（秒）。按查一次库存的**真实代价**分档。
    ///
    /// `legacy`（kiro.ceo）走 [`MIN_STOCK_POLL_INTERVAL_SECS_CHEAP`]：它查库存就是
    /// 一次带 `X-API-Key` 的 `GET /api/my/stock`，没有登录、签名、解密，秒级轮询的
    /// 出站开销与 60 秒时同一量级的小。而该家现在不推 webhook 了，轮询是它**唯一**
    /// 的到货触发源，分辨率直接决定抢不抢得到 —— 60 秒的下限会让先到的人买空。
    ///
    /// 其余家仍走 [`MIN_STOCK_POLL_INTERVAL_SECS`]。不给它们放宽是因为代价不同
    /// （kiro.red 一轮要登录换 JWT + 签名 + 解密），且它们的车次以十分钟计，
    /// 1 分钟的分辨率本就够。
    pub fn min_stock_poll_interval(&self) -> u64 {
        match self.flavor {
            crate::vendor::protocol::VendorFlavor::Legacy => MIN_STOCK_POLL_INTERVAL_SECS_CHEAP,
            _ => MIN_STOCK_POLL_INTERVAL_SECS,
        }
    }

    /// 库存轮询是否启用。缺省按间隔非 0 推导（老配置行为不变）。
    ///
    /// 注意这只是**启动快照**。面板可切，运行时值在
    /// [`VendorService::stock_poll_enabled`](crate::vendor::service::VendorService::stock_poll_enabled)。
    pub fn stock_poll_enabled_or_default(&self) -> bool {
        self.stock_poll_enabled
            .unwrap_or(self.stock_poll_interval_secs > 0)
    }
}

/// 轮询间隔下限（秒）。见 [`VendorConfig::stock_poll_interval_secs`]。
///
/// 定在 1 分钟。车次存活时间以十分钟计（kiro.red 实测「16 分钟 47 秒」这个量级），
/// 1 分钟的分辨率足够抢到刚发的车。再密就没有意义了 —— kiro.red 查一次库存要
/// 登录换 JWT + 请求签名 + 响应解密，秒级轮询等于持续压卖家接口。
pub const MIN_STOCK_POLL_INTERVAL_SECS: u64 = 60;

/// 廉价库存接口的轮询间隔下限（秒）。见 [`VendorConfig::min_stock_poll_interval`]。
///
/// 定在 5 秒而不是 1 秒：留一档给「卖家接口比预期敏感」的余地，同时 10 秒这个
/// 常用值不会被抬。真按 5 秒跑也只是每分钟 12 次裸 GET。
pub const MIN_STOCK_POLL_INTERVAL_SECS_CHEAP: u64 = 5;

fn default_vendor_auto_max_count() -> u32 {
    1
}

fn default_vendor_rpm_limit() -> u32 {
    300
}

/// kiro.red 入库凭据的缺省优先级。数值越小越优先，10 表示排在自有号（0）之后。
pub const DEFAULT_KIRORED_PRIORITY: u32 = 10;

/// KiroShop 入库凭据的缺省优先级。买来的个人号排在自有号之后。
pub const DEFAULT_KIROSHOP_PRIORITY: u32 = 15;

/// 单供应商时期的隐式 id。存量事件按它回填，故不能改。
pub const DEFAULT_VENDOR_ID: &str = "default";

fn default_vendor_id() -> String {
    DEFAULT_VENDOR_ID.to_string()
}

/// **已废弃**的 kiroapp.cc 独立配置块，仅为兼容存量 `config.json` 保留。
///
/// 历史背景：kiroapp.cc 最早是作为「次级卖家」单独接入的，走自己的客户端与
/// 服务层，配置写在顶层 `kiroapp` 键下。后来协议抽象层落地，它成了普通的
/// [`VendorFlavor::KiroappCc`](crate::vendor::protocol::VendorFlavor::KiroappCc)，
/// 与其余卖家共用一套实现，独立那条路径已删除。
///
/// 顶层键名 `kiroapp` 是这段历史留下的**命名陷阱**：它指的是 kiroapp**.cc**，
/// 而 `flavor: "kiroapp"` 指的是 kiroapp**.io**，两者是不同的卖家。新配置请直接
/// 写进 `vendors` 数组并显式声明 `"flavor": "kiroapp-cc"`，不要再用这个块。
///
/// 存量配置由 [`Config::resolved_vendors`] 自动转换，无需手工迁移。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyKiroappCcConfig {
    /// API base URL（如 `https://kiroapp.cc`，末尾斜杠会被规整掉）
    pub base_url: String,

    /// 账号 API Key，以 `Authorization: Bearer` 发送
    pub api_key: String,

    /// 提取入库时默认写入的凭据分组（可选）
    #[serde(default)]
    pub default_groups: Vec<String>,

    /// 提取入库时默认的每分钟请求数上限（默认 300，与新增凭据保持一致）
    #[serde(default = "default_vendor_rpm_limit")]
    pub default_rpm_limit: u32,
}

/// 存量 kiroapp.cc 配置转换后占用的卖家 id。
///
/// 固定值而非 `default`：`default` 属于单供应商时期的存量事件，两者混用会让
/// 事件归属错乱。
pub const LEGACY_KIROAPP_CC_VENDOR_ID: &str = "kiroapp-cc";

impl LegacyKiroappCcConfig {
    /// 规整后的 base URL（去掉末尾斜杠）
    pub fn normalized_base_url(&self) -> &str {
        self.base_url.trim_end_matches('/')
    }

    /// 是否可用（base_url 与 api_key 均非空）
    pub fn enabled(&self) -> bool {
        !self.normalized_base_url().is_empty() && !self.api_key.trim().is_empty()
    }

    /// 转成标准 [`VendorConfig`]。
    ///
    /// kiroapp.cc 没有 webhook，故 `webhook_path_token` 留空（入站不启用）；
    /// 也不开自动提取 —— 对方 claim 无幂等键，保持与独立路径时期一致的保守默认。
    pub fn to_vendor_config(&self) -> VendorConfig {
        VendorConfig {
            id: LEGACY_KIROAPP_CC_VENDOR_ID.to_string(),
            name: "kiroapp.cc".to_string(),
            flavor: crate::vendor::protocol::VendorFlavor::KiroappCc,
            base_url: self.base_url.clone(),
            api_key: self.api_key.clone(),
            webhook_path_token: String::new(),
            default_groups: self.default_groups.clone(),
            default_rpm_limit: self.default_rpm_limit,
            // 该家非车次制，按 flavor 缺省取 0
            default_priority: None,
            default_api_region: String::new(),
            default_auth_region: String::new(),
            auto_purchase: false,
            auto_purchase_max_count: default_vendor_auto_max_count(),
            auto_purchase_schedule: Vec::new(),
            // 不开自动提取的家谈不上逐渠道补货，与上面 auto_purchase 保持一致
            auto_purchase_per_channel: false,
            auto_reserve: false,
            // kiroapp.cc 走静态 Key，不用登录密码
            vendor_password: String::new(),
            // 存量配置不擅自开轮询：那会带来扣费行为，必须用户显式配
            stock_poll_interval_secs: 0,
            stock_poll_enabled: None,
            stock_poll_respect_global_gate: true,
        }
    }
}

impl VendorConfig {
    /// 入库凭据的调度优先级。显式配了就用配的，否则按 flavor 取缺省。
    ///
    /// kiro.red 缺省 10 而非 0：那家是拼车车次，号的存活时长以分钟计（实测多为
    /// 半小时到一小时），排在自有号之后当兜底更合适。缺省值放在代码里而不是要求
    /// 写进配置文件，是为了让「不配也对」—— 新加这家的人不必知道要补这一项。
    pub fn effective_default_priority(&self) -> u32 {
        if let Some(p) = self.default_priority {
            return p;
        }
        match self.flavor {
            crate::vendor::protocol::VendorFlavor::Kirored => DEFAULT_KIRORED_PRIORITY,
            crate::vendor::protocol::VendorFlavor::Kiroshop => DEFAULT_KIROSHOP_PRIORITY,
            _ => 0,
        }
    }

    /// 规整后的 base URL（去掉末尾斜杠）
    pub fn normalized_base_url(&self) -> &str {
        self.base_url.trim_end_matches('/')
    }

    /// 规整后的供应商 id。为空时回退到默认 id。
    pub fn vendor_id(&self) -> &str {
        let trimmed = self.id.trim();
        if trimmed.is_empty() {
            DEFAULT_VENDOR_ID
        } else {
            trimmed
        }
    }

    /// 面板展示名。未配置时回退到 id。
    pub fn display_name(&self) -> &str {
        let trimmed = self.name.trim();
        if trimmed.is_empty() {
            self.vendor_id()
        } else {
            trimmed
        }
    }

    /// 出站接口是否可用（base_url 与 api_key 均非空）。
    ///
    /// kirored（kiro.red）额外要求 `vendor_password` 非空 —— 该家用
    /// email（存在 `api_key`）+ 密码登录，缺密码则登录必失败，提前判为不可用。
    pub fn outbound_enabled(&self) -> bool {
        if self.normalized_base_url().is_empty() || self.api_key.trim().is_empty() {
            return false;
        }
        if self.flavor == crate::vendor::protocol::VendorFlavor::Kirored {
            return !self.vendor_password.trim().is_empty();
        }
        true
    }

    /// 入站 webhook 是否可用（出站可用且路径 token 非空）
    pub fn inbound_enabled(&self) -> bool {
        self.outbound_enabled() && !self.webhook_path_token.trim().is_empty()
    }
}

/// KNA 应用配置
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    #[serde(default = "default_host")]
    pub host: String,

    #[serde(default = "default_port")]
    pub port: u16,

    #[serde(default = "default_region")]
    pub region: String,

    /// Auth Region（用于 Token 刷新），未配置时回退到 region
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auth_region: Option<String>,

    /// API Region（用于 API 请求），未配置时回退到 region
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_region: Option<String>,

    #[serde(default = "default_kiro_version")]
    pub kiro_version: String,

    #[serde(default)]
    pub machine_id: Option<String>,

    #[serde(default)]
    pub api_key: Option<String>,

    #[serde(default = "default_system_version")]
    pub system_version: String,

    #[serde(default = "default_node_version")]
    pub node_version: String,

    #[serde(default = "default_tls_backend")]
    pub tls_backend: TlsBackend,

    /// Deadline for establishing an upstream API connection.
    #[serde(default = "default_upstream_connect_timeout_secs")]
    pub upstream_connect_timeout_secs: u64,

    /// Maximum silence while waiting for headers or the next upstream body read.
    #[serde(default = "default_upstream_read_timeout_secs")]
    pub upstream_read_timeout_secs: u64,

    /// Deadline for a whole upstream API request, body included. An active
    /// stream cannot reset it, so it also caps how long an answer may be.
    /// Defaults to 0 (disabled): a stream that is still delivering tokens is
    /// never cut mid-answer, and stalled upstreams are cut by
    /// `upstream_read_timeout_secs`. Set a positive value to cap request time.
    #[serde(default = "default_upstream_total_timeout_secs")]
    pub upstream_total_timeout_secs: u64,

    /// 外部 count_tokens API 地址（可选）
    #[serde(default)]
    pub count_tokens_api_url: Option<String>,

    /// count_tokens API 密钥（可选）
    #[serde(default)]
    pub count_tokens_api_key: Option<String>,

    /// count_tokens API 认证类型（可选，"x-api-key" 或 "bearer"，默认 "x-api-key"）
    #[serde(default = "default_count_tokens_auth_type")]
    pub count_tokens_auth_type: String,

    /// HTTP 代理地址（可选）
    /// 支持格式: http://host:port, https://host:port, socks5://host:port
    #[serde(default)]
    pub proxy_url: Option<String>,

    /// 代理认证用户名（可选）
    #[serde(default)]
    pub proxy_username: Option<String>,

    /// 代理认证密码（可选）
    #[serde(default)]
    pub proxy_password: Option<String>,

    /// Admin API 密钥（可选，启用 Admin API 功能）
    #[serde(default)]
    pub admin_api_key: Option<String>,

    /// 后台余额刷新完成后的等待秒数；0 表示不启动后台刷新。
    /// 优先级：配置文件 > KIRO_RS_BALANCE_REFRESH_INTERVAL_SECS > 300。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub balance_refresh_interval_secs: Option<u64>,

    /// 上一次成功更新前正在运行的版本号，用于在前端展示「回退到 vX.Y.Z」按钮。
    /// 实际回退动作通过 `<exe>.backup` 文件完成，无需访问网络。
    #[serde(default)]
    pub update_previous_version: Option<String>,

    /// GitHub Personal Access Token（可选）。设置后 GitHub Releases 接口会带上
    /// `Authorization: Bearer <token>`，把限流从匿名 60/h 提到认证 5000/h。
    /// 仅需 `public_repo` 读取权限即可。
    #[serde(default)]
    pub github_token: Option<String>,

    /// 上一次成功完成在线更新的时间（RFC3339）。前端用于显示「上次更新于 …」。
    #[serde(default)]
    pub update_last_applied_at: Option<String>,

    /// 是否启用无人值守自动更新。开启后服务会在每天的 `update_auto_apply_time`
    /// 时刻检查 GitHub Releases，发现新版本即自动下载二进制并替换重启。
    #[serde(default)]
    pub update_auto_apply: bool,

    /// 自动更新的每日触发时间（本地时区，`HH:MM` 24 小时制）。
    /// 默认 03:00 凌晨执行，对在线服务影响最小。
    #[serde(default = "default_update_auto_apply_time")]
    pub update_auto_apply_time: String,

    /// 负载均衡模式（"priority" 或 "balanced"）
    #[serde(default = "default_load_balancing_mode")]
    pub load_balancing_mode: String,

    /// 优先级反转开关（默认 false：数字小的优先；true：数字大的优先）
    #[serde(default = "default_invert_priority")]
    pub invert_priority: bool,

    /// 账号级 429 限流触发时是否冷却当前凭据并故障转移（默认 true）。
    ///
    /// 适用于 USER_REQUEST_RATE_EXCEEDED、CREDIT_CONSUMPTION_RATE_EXCEEDED
    /// 和 suspicious activity 等明确绑定账号的 429。关闭后直接返回客户端，不会由
    /// `model_api_429_retry_enabled` 在原账号上继续重试。
    #[serde(default = "default_account_throttle_failover")]
    pub account_throttle_failover: bool,

    /// 账号级 429 限流冷却时长（秒，默认 1800 = 30 分钟）。
    #[serde(default = "default_account_throttle_cooldown_secs")]
    pub account_throttle_cooldown_secs: u64,

    /// 用户级 429 限流时，按账号类型（`metadata.type`）决定在**原账号**上重试多少次
    /// 之后才换号。默认空表 = 所有类型都是 0 次，即维持「立即换号」的历史行为。
    ///
    /// 典型用法：速刷号配额恢复快，原地等一下再打同一个号比换号划算。
    /// ```json
    /// { "long_speed": 3, "short_speed": 2 }
    /// ```
    ///
    /// 语义边界：
    /// - 只作用于用户级限流（`is_user_request_rate_exceeded`），**不影响**账号级
    ///   风控（429 + suspicious activity）——那是上游针对账号的惩罚，原地重试
    ///   只会延长风控，仍按冷却换号处理。
    /// - 原号重试**不计入** `max_retries` 预算，避免把换号机会吃光；单个凭据的
    ///   重试次数由本表的值直接封顶，故不会失控。
    /// - 键是 `metadata.type` 的序列化名（`normal` / `boom` / `long_speed` /
    ///   `short_speed`）；未列出的类型按 0 处理。
    #[serde(default)]
    pub rate_limit_same_credential_retries: std::collections::BTreeMap<String, u32>,

    /// 原账号 429 重试之间的固定间隔（毫秒，默认 200）。
    ///
    /// 固定间隔而非递增退避：速刷号的配额恢复窗口短，递增退避会把请求延迟拉长到
    /// 不如换号。仅在 `rate_limit_same_credential_retries` 命中时生效。
    #[serde(default = "default_rate_limit_same_credential_retry_delay_ms")]
    pub rate_limit_same_credential_retry_delay_ms: u64,

    /// 会话亲和开关（默认 true）。
    ///
    /// 按 `metadata.user_id` 里的 session_id 把会话绑定到首次选中的凭据，后续请求
    /// 允许超出 RPM 限制复用该凭据（上限见 `session_affinity_rpm_multiplier`，其它可用性
    /// 检查照常），以提高上游 prompt cache 命中。
    #[serde(default = "default_true")]
    pub session_affinity_enabled: bool,

    /// 亲和命中时 RPM 允许突破到的倍数（默认 3.0，最小 1.0；设置页可调 1 ~ 10，即时生效）。
    ///
    /// 凭据级 `rpmLimit` 与池级 `accountRpmLimit` 各自按此倍数放宽；任一窗口达到
    /// `limit × 倍数` 时不改绑，依次尝试：短等（`session_affinity_cap_max_wait_ms`）→
    /// 溢出（`session_affinity_overflow_enabled`）→ 返回 429 + Retry-After。
    #[serde(default = "default_session_affinity_rpm_multiplier")]
    pub session_affinity_rpm_multiplier: f64,

    /// 亲和命中达到 RPM 放宽上限时，服务端等待名额释放的最长时间（毫秒，默认 3000）。
    ///
    /// 名额会在该时间内释放（窗口里最早的请求过期）时，原地等待后重试原号，保住上游缓存；
    /// 超过该值才走溢出或 429。每次选号最多等一次。0 表示不等待。
    #[serde(default = "default_session_affinity_cap_max_wait_ms")]
    pub session_affinity_cap_max_wait_ms: u64,

    /// 亲和命中达到 RPM 放宽上限且无法短等时，是否临时溢出到其它凭据（默认 true）。
    ///
    /// 溢出不改主绑定：本次请求按正常调度（1 倍 RPM、优先级分层、同层负载最低）选另一个号，
    /// 并把它记为该会话的溢出号（`session_affinity_load_window_secs` 内有效），下次溢出优先
    /// 复用，让热会话稳定摊在两个号上。关闭则维持旧行为：直接返回 429。
    #[serde(default = "default_true")]
    pub session_affinity_overflow_enabled: bool,

    /// 会话绑定的滑动 TTL（秒，默认 3600）。每次命中刷新。
    #[serde(default = "default_session_affinity_ttl_secs")]
    pub session_affinity_ttl_secs: u64,

    /// 会话绑定表最大条目数（默认 100000），超出时淘汰最久未用的会话。
    #[serde(default = "default_session_affinity_max_entries")]
    pub session_affinity_max_entries: usize,

    /// 首次绑定 / 改绑按负载选号时统计「活跃绑定」的窗口（秒，默认 300）。
    /// 同优先级层内优先选近该窗口内有请求的绑定会话最少的凭据。
    #[serde(default = "default_session_affinity_load_window_secs")]
    pub session_affinity_load_window_secs: u64,

    /// 亲和凭据遇到用户级 429 时，在原号上额外重试的次数（默认 2，即共 3 次），
    /// 仍失败才换号并改绑。
    #[serde(default = "default_session_affinity_429_retries")]
    pub session_affinity_429_retries: u32,

    /// 亲和凭据 429 原号重试的间隔（毫秒，默认 1000）。
    #[serde(default = "default_session_affinity_429_retry_delay_ms")]
    pub session_affinity_429_retry_delay_ms: u64,

    /// 速刷号（`long_speed` / `short_speed`）是否不接 haiku 系列模型（默认 false）。
    ///
    /// 开启后，模型名含 `haiku` 的请求在调度阶段完全看不到速刷号——与 opus 需付费
    /// 订阅同级的硬闸门。速刷号配额恢复快但单次容量小，把小模型的高频请求挡在外面
    /// 可以把它们的配额留给大模型。
    ///
    /// 注意这是硬闸门：若所有非速刷号都不可用，haiku 请求会直接返回限流错误，
    /// 不会退回速刷号兜底。可用性由账号池自身保证。
    #[serde(default)]
    pub speed_credentials_exclude_haiku: bool,

    /// 速刷号（`long_speed` / `short_speed`）是否不接 sonnet 系列模型（默认 false）。
    ///
    /// 语义与 [`Self::speed_credentials_exclude_haiku`] 完全一致，只是匹配 `sonnet`。
    /// 两个开关独立，可只排除其中一个系列。
    #[serde(default)]
    pub speed_credentials_exclude_sonnet: bool,

    /// 是否启用「速刷号最小 token 门槛」（默认 false）。
    ///
    /// 开启后，输入 token 数低于 [`Self::speed_credentials_min_tokens`] 的请求在调度
    /// 阶段完全看不到速刷号——与 haiku/sonnet 排除同级的硬闸门。速刷号单次容量小、
    /// 配额恢复快，把小请求挡在外面能把配额留给大上下文请求。
    ///
    /// 与模型排除开关独立、可叠加：任一条命中即排除速刷号。
    #[serde(default)]
    pub speed_credentials_min_tokens_enabled: bool,

    /// 速刷号最小 token 门槛（默认 150000）。仅在
    /// [`Self::speed_credentials_min_tokens_enabled`] 为真时生效。
    ///
    /// token 数用请求的估算输入 token（与计费口径同源）。低于此值的请求不走速刷号。
    #[serde(default = "default_speed_credentials_min_tokens")]
    pub speed_credentials_min_tokens: u64,

    /// 是否启用短速刷（`short_speed`）首字超时（默认 false）。
    ///
    /// 开启后，短速刷号的请求在 [`Self::short_speed_first_token_timeout_secs`] 内没等到
    /// 上游响应头即视为失败并立即重试，不再干等通用的首字节守卫（50s）。只作用于
    /// 短速刷；超时不计入凭据失败次数、不禁用凭据。
    #[serde(default)]
    pub short_speed_first_token_timeout_enabled: bool,

    /// 短速刷首字超时（秒，默认 10）。仅在
    /// [`Self::short_speed_first_token_timeout_enabled`] 为真时生效。
    #[serde(default = "default_short_speed_first_token_timeout_secs")]
    pub short_speed_first_token_timeout_secs: u64,

    /// 短速刷是否在已注册的全部端点（runtime / ide / codewhisperer / cli）间随机选择
    /// （默认 false）。
    ///
    /// 开启后，短速刷号每次尝试随机选一个端点，并避开上一次尝试用过的端点，
    /// 同一请求内不会连续打同一个端点。关闭时沿用凭据自身端点。
    #[serde(default)]
    pub short_speed_random_endpoint: bool,

    /// 同一凭据在 `account_throttle_hit_window_secs` 窗口内累计多少次账号级 429
    /// 才进入冷却（默认 1 = 首次命中即冷却，保持原有行为）。
    ///
    /// 设为 2 以上时，前几次账号级 429 不会冷却凭据，而是退避
    /// `account_throttle_retry_delay_ms` 后继续重试；任意一次成功或窗口过期都会
    /// 清零计数。用于吸收上游偶发的短时限流，避免单个 429 就把账号踢出调度。
    #[serde(default = "default_account_throttle_min_hits")]
    pub account_throttle_min_hits: u32,

    /// 未达到 `account_throttle_min_hits` 时，同一请求重试前的退避毫秒数
    /// （默认 800）。范围 0..=60000。
    #[serde(default = "default_account_throttle_retry_delay_ms")]
    pub account_throttle_retry_delay_ms: u64,

    /// 账号级 429 命中计数的滑动窗口（秒，默认 60）。范围 1..=3600。
    #[serde(default = "default_account_throttle_hit_window_secs")]
    pub account_throttle_hit_window_secs: u64,

    /// 普通模型 API 429 是否由中转侧自动重试（默认 true）。
    ///
    /// 仅控制不需要切换凭据的容量类 429（如 `INSUFFICIENT_MODEL_CAPACITY`）。
    /// 关闭后首个普通 429 立即返回客户端；账号级故障转移不受影响。
    #[serde(default = "default_model_api_429_retry_enabled")]
    pub model_api_429_retry_enabled: bool,

    /// 是否启用单账号每分钟请求次数（RPM）主动限流（默认 false）。
    ///
    /// 开启后：每个凭据独立维护最近 60 秒的滑动窗口计数，达到 `account_rpm_limit`
    /// 上限时，该凭据在窗口内被临时排除出候选，请求自动故障转移到下一个可用凭据；
    /// 所有凭据都超限时返回 429。窗口计数不持久化，进程重启后清空。
    /// 关闭时（默认）完全不计数、不影响调度，存量用户无感知。
    #[serde(default = "default_account_rpm_limit_enabled")]
    pub account_rpm_limit_enabled: bool,

    /// 单账号每分钟请求次数上限（默认 60）。仅在 `account_rpm_limit_enabled` 为 true 时生效。
    #[serde(default = "default_account_rpm_limit")]
    pub account_rpm_limit: u32,

    /// 是否识别账号封禁响应并立即禁用凭据（默认 true）。
    ///
    /// 开启后：某凭据收到的响应体命中内置封禁检测（JSON `reason` 为
    /// `TEMPORARILY_SUSPENDED`，或同时含 "suspended" 与 "locked" 等文案）
    /// 或命中 `suspended_ban_keywords` 中任一自定义关键词时，立即标记为
    /// `Suspended` 并禁用。**不限 HTTP 状态码**（403、429 等均可触发）。
    /// 被封禁的凭据**不参与自愈**，需人工核实后手动重置。
    ///
    /// 关闭后：完全回退旧行为，封禁响应按普通错误处理。
    #[serde(default = "default_suspended_detection_enabled")]
    pub suspended_detection_enabled: bool,

    /// 自定义封禁文案关键词列表（默认空）。
    ///
    /// 响应体中包含列表中任一关键词（大小写不敏感）时，视为账号被封禁，
    /// 立即禁用凭据。与内置检测（`TEMPORARILY_SUSPENDED` reason 等）叠加生效。
    /// 例如 `["temporarily suspended", "account has been locked"]`。
    #[serde(default)]
    pub suspended_ban_keywords: Vec<String>,

    /// 是否启用凭据自愈（默认 true）。
    ///
    /// 当前请求的 model/group 作用域没有可用凭据时，只恢复该作用域内因
    /// `TooManyFailures` 被自动禁用且仍满足冷却/上限的凭据。
    #[serde(default = "default_self_heal_enabled")]
    pub self_heal_enabled: bool,

    /// 同一凭据两次自愈之间的最小冷却间隔（秒，默认 300 = 5 分钟）。
    ///
    /// 冷却窗口内即使再次全灭也不触发自愈。这是打断 issue #51「全禁 → 自愈 →
    /// 403 → 再禁」死循环的关键：持续故障时自愈频率被限到每 5 分钟一次，
    /// 而非每个请求都重置刷屏并无效打上游。
    #[serde(default = "default_self_heal_min_interval_secs")]
    pub self_heal_min_interval_secs: u64,

    /// 连续自愈的最大轮数（默认 5，`0` 表示不限）。
    ///
    /// 同一凭据连续自愈达到此值且同一模型期间没有成功调用时，停止自愈并记录
    /// 错误日志提示人工介入。其它凭据、分组或模型的成功不会清零该计数。
    #[serde(default = "default_self_heal_max_consecutive_rounds")]
    pub self_heal_max_consecutive_rounds: u32,

    /// 是否在上游月度额度重置后自动恢复 `QuotaExceeded` 凭据（默认 false）。
    ///
    /// 开启后，后台余额任务仅在该凭据的 `nextResetAt` 到期时复查它自己；确认
    /// `remaining > 0` 后才恢复调度。关闭时，`QuotaExceeded` 凭据保持禁用，
    /// 需管理员手动恢复。
    #[serde(default)]
    pub quota_reset_recovery_enabled: bool,

    /// 是否启用凭据代理的自动检测与轮换（默认 true）。
    ///
    /// 开启后，代理池健康检查会把凭据实际在用的代理（含全局代理、凭据级代理中
    /// 未登记到池内的地址）纳入探测范围；探测判定不可用的代理会被标记，使用该
    /// 代理的凭据自动轮换到池内其它可用代理。
    #[serde(default = "default_proxy_auto_rotate_enabled")]
    pub proxy_auto_rotate_enabled: bool,

    /// 无可用代理时是否允许凭据回退直连（默认 false）。
    ///
    /// 关闭时，代理全部不可用的凭据保持原代理配置不变，请求继续失败直至代理恢复，
    /// 避免真实出口 IP 意外暴露；开启时这些凭据临时改为 `direct`，并在池内重新出现
    /// 可用代理后自动改回代理。
    #[serde(default)]
    pub proxy_direct_fallback_enabled: bool,

    /// 按凭据缓存上游可用模型列表的 TTL（秒，默认 3600）。
    #[serde(default = "default_model_cache_ttl_secs")]
    pub model_cache_ttl_secs: u64,

    /// 是否定时刷新全部启用账号的模型列表（用于标记无 Claude 的账号，默认开启）
    #[serde(default = "default_model_status_refresh_enabled")]
    pub model_status_refresh_enabled: bool,

    /// 上述定时刷新的间隔（秒，默认 1800）
    #[serde(default = "default_model_status_refresh_interval_secs")]
    pub model_status_refresh_interval_secs: u64,

    /// 是否开启非流式响应的 thinking 块提取（默认 true）
    ///
    /// 启用后，非流式响应中的 `<thinking>...</thinking>` 标签会被解析为
    /// 独立的 `{"type": "thinking", ...}` 内容块,与流式响应行为一致。
    #[serde(default = "default_extract_thinking")]
    pub extract_thinking: bool,

    /// 工具兼容模式。默认 `raw` 保留客户端工具定义与参数；`claude-code` 显式启用旧映射。
    #[serde(default = "default_tool_compatibility_mode")]
    pub tool_compatibility_mode: ToolCompatibilityMode,

    /// CreateResponse 接口使用策略，默认 `auto`（见 [`CreateResponseMode`]）。
    #[serde(default)]
    pub create_response_mode: CreateResponseMode,

    /// 默认端点名称（凭据未显式指定 endpoint 时使用，默认 "ide"）
    #[serde(default = "default_endpoint")]
    pub default_endpoint: String,

    /// 默认使用 Kiro Runtime 和 Management。显式设置 amazonaws 可切回 Q 域名。
    #[serde(default)]
    pub api_domain: ApiDomain,

    /// 是否启用中转层 prompt cache 本地计量模拟。未设置时回落到
    /// `KIRO_RS_CACHE_METERING` 环境变量，再回落到默认开启。
    ///
    /// 关闭后：不查不写任何缓存态，usage 全量计入 `input_tokens`、
    /// `cache_creation_input_tokens` / `cache_read_input_tokens` 恒为 0。
    /// 上游若下发真实 `metadataEvent.tokenUsage`，仍按真值上报，不受此开关影响。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_metering_enabled: Option<bool>,

    /// prompt cache 计量模拟的条目上限。未设置时回落到 `KIRO_RS_CACHE_CAPACITY`
    /// 环境变量，再回落到内置默认 262144。
    ///
    /// 选型公式：`C >= peak_req_per_sec * entries_per_req * TTL_secs`。
    /// 生效值钳到 `[1024, 8388608]`。启动时固定，运行时不可改。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_metering_capacity: Option<usize>,

    /// 是否把 prompt cache 计量快照落到 `cache_metering.json`。未设置时回落到
    /// `KIRO_RS_CACHE_PERSIST` 环境变量，再回落到默认**关闭**。
    ///
    /// 关闭后启动不读该文件、运行与退出都不写该文件，也不会删除已有文件。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_metering_persist_enabled: Option<bool>,

    /// prompt cache 计量快照的落盘间隔（秒）。未设置时回落到
    /// `KIRO_RS_CACHE_FLUSH_INTERVAL_SECS` 环境变量，再回落到默认 300。
    /// 生效值钳到 `[10, 3600]`。仅在落盘开启时有意义。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_metering_flush_interval_secs: Option<u64>,

    /// 是否开启 miss 归因（墓碑表，用于区分 `miss_evicted` / `miss_expired`）。
    /// 未设置时回落到 `KIRO_RS_CACHE_MISS_DIAGNOSTICS` 环境变量，再回落到默认开启。
    ///
    /// 关闭后不建墓碑表（内存归零），`miss_evicted` 退化为 `miss_no_entry`，
    /// 其余计数器与 `entries_len` 仍然输出。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_metering_miss_diagnostics: Option<bool>,

    /// 是否启用请求链路追踪（写 traces.db）。默认 true。
    ///
    /// 关闭后：不再写入 trace 记录、不走 TraceSink，但 `GET /api/admin/traces`
    /// 仍可查询历史已存记录。适合隐私敏感或磁盘紧张的场景。
    #[serde(default = "default_trace_enabled")]
    pub trace_enabled: bool,

    /// 采集上游用量并启用独立的账号成本账本。
    #[serde(default)]
    pub cost_tracking_enabled: bool,

    /// 请求链路追踪记录保留天数（默认 7）。后台任务每天清理超期记录。
    #[serde(default = "default_trace_retention_days")]
    pub trace_retention_days: u32,

    /// 请求用量日志（usage_log.*.jsonl + 聚合桶）保留天数（默认 31）。
    #[serde(default = "default_usage_log_retention_days")]
    pub usage_log_retention_days: u32,

    /// 卖家（Key 供应商）对接配置 —— 单供应商写法，保留兼容。
    /// 多家请用 `vendors`；两者同时存在时本字段等价于 `vendors` 的第一项之前，
    /// 合并规则见 [`Config::resolved_vendors`]。未配置时 webhook 端点与出站接口均不启用。
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vendor: Option<VendorConfig>,

    /// 多卖家对接配置。每家一个对象，靠 `id` 区分、`flavor` 决定协议形态。
    #[serde(default)]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub vendors: Vec<VendorConfig>,

    /// 全局提取限制：池中存活的卖家 Key 达到此数即不再自动补货。0 = 不启用（默认）。
    ///
    /// 为什么需要它：各家的失效判定按设计互不可见（见 `vendor::auto::census` 的
    /// 注释——A 家推「全部失效」时若把 B 家健康的 Key 算进来，A 的补货会被 B 挡死）。
    /// 代价是多家 Key 同期失效时，三家各自都得出「池子空了」的结论，于是各提一份。
    /// 本值补上那个缺失的全局视图，判据是 `vendor::auto::pool_alive`。
    ///
    /// 与各家 `autoPurchaseMaxCount` 是两层闸：后者管单笔提多少，本值管池子总量。
    /// 语义刻意是「池子够用」而非「别家有存活」，否则会退回被别家挡死的老问题。
    ///
    /// 沿用本项目 0 值即关闭的既有约定（同 `autoPurchaseSchedule` 的 `maxCount: 0`），
    /// 不额外设开关，避免「开关开着但阈值为 0」这种无意义组合。
    #[serde(default)]
    pub auto_purchase_pool_target: u32,

    /// 自动提取总闸。`false` = 全局关闭，任何家都不再自动下单。默认 `true`。
    ///
    /// 与各家 `autoPurchase` 的分工：那个是**逐家**的模式选择（这一家走自动还是
    /// 手动），本值是**跨家**的一刀切。想全停时逐家去关有两个毛病 —— 家数多要点
    /// N 次，且新增一家时默认值取自它自己的配置块，很容易漏掉一家又悄悄开始下单。
    /// 故单独留一个总闸，语义是「先问它，再问各家」。
    ///
    /// 关闭时**不改各家的 `autoPurchase`**：那是用户对每家的意图，总闸只是临时
    /// 压住出站。重新打开后各家回到原来各自的模式，不需要再逐家恢复一遍。
    ///
    /// 默认 `true` 而非 `false`：存量 `config.json` 里没有这个键，反过来会让升级
    /// 后自动提取集体静默停摆，且现场几乎无从发现。
    #[serde(default = "default_auto_purchase_enabled")]
    pub auto_purchase_enabled: bool,

    // 逐渠道补货是**逐家**配置，见 [`VendorConfig::auto_purchase_per_channel`]。
    // 早期版本曾在此处放过一个同名顶层开关，是设计错误：那样一开就是全家生效，
    // 无法「A 家各自保底、B 家仍按总量控」。已移除，不保留别名 —— 该版本没发布过。
    /// **已废弃**：kiroapp.cc 的独立配置块，仅兼容存量 `config.json`。
    ///
    /// 注意键名 `kiroapp` 指的是 kiroapp**.cc**，而非 `flavor: "kiroapp"` 对应的
    /// kiroapp**.io**。由 [`Config::resolved_vendors`] 自动转成 `kiroapp-cc` flavor
    /// 的普通卖家项。新配置请直接写 `vendors`，详见 [`LegacyKiroappCcConfig`]。
    #[serde(default, rename = "kiroapp")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub legacy_kiroapp_cc: Option<LegacyKiroappCcConfig>,

    /// KiroShop（kiro.yonghu.shop）独立配置段。商品制店铺，不走 `vendors`
    /// 的 flavor 框架（装不下预定排队 / 增量拿号 / 补号 / 售后）。
    /// 详见 [`crate::kiroshop::config`]。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kiroshop: Option<crate::kiroshop::config::KiroshopConfig>,

    /// 端点特定的配置
    ///
    /// 键为端点名（如 "ide" / "cli"），值为该端点自由定义的参数对象。
    /// 未在此表出现的端点沿用实现内置默认值。
    #[serde(default)]
    pub endpoints: HashMap<String, serde_json::Value>,

    /// 自定义模型映射表。
    ///
    /// 每条把一个客户端模型别名映射到 Kiro 后端模型 ID 并附带元数据。默认空数组
    /// （完全向后兼容）。启动时装入 [`crate::model::custom_models`] 全局注册表，
    /// 供 `map_model` / `get_context_window_size` / `/v1/models` 查询。
    #[serde(default)]
    pub custom_models: Vec<CustomModel>,

    /// 凭据 metadata 的 JSON Schema。未配置时使用程序内置 schema。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_metadata_schema: Option<serde_json::Value>,

    /// 自定义响应头规则列表。
    ///
    /// 允许用户在 UI / config.json 配置下发给客户端的自定义响应头。
    /// 键（header name）完全自定义；值（header value）支持变量插值（如 `{trace_id}`, `{model}` 等）。
    #[serde(default = "crate::model::custom_headers::default_custom_headers")]
    pub custom_headers: Vec<crate::model::custom_headers::CustomHeaderRule>,

    /// 上游内容过滤拒答（CONTENT_FILTERED）自动回退配置（默认关闭，可选开启）。
    ///
    /// 开启后，当映射中的源模型（默认预置 `claude-opus-5.5 -> claude-opus-4.8`）在尚未输出
    /// 正文/工具调用前收到 `CONTENT_FILTERED`（空类别或 `CYBER`）时，自动回退到目标模型重试一次，
    /// 并可按 `sessionTtlSecs` 为同一会话建立短 TTL 粘性回退。
    #[serde(default)]
    pub refusal_fallback: crate::model::refusal_fallback::RefusalFallbackConfig,

    /// 配置文件路径（运行时元数据，不写入 JSON）
    #[serde(skip)]
    config_path: Option<PathBuf>,
}

fn default_host() -> String {
    "127.0.0.1".to_string()
}

fn default_port() -> u16 {
    8080
}

fn default_region() -> String {
    "us-east-1".to_string()
}

fn default_kiro_version() -> String {
    crate::kiro::kiro_version::IDE_UA_KIRO_VERSION.to_string()
}

fn default_system_version() -> String {
    "macos".to_string()
}

fn default_node_version() -> String {
    // 官方 Kiro IDE 1.7.43 内置 Electron 44（Node v24.22.3）。
    "24.22.3".to_string()
}

fn default_count_tokens_auth_type() -> String {
    "x-api-key".to_string()
}

fn default_tls_backend() -> TlsBackend {
    TlsBackend::Rustls
}

fn default_upstream_connect_timeout_secs() -> u64 {
    15
}
fn default_upstream_read_timeout_secs() -> u64 {
    120
}
fn default_upstream_total_timeout_secs() -> u64 {
    // M6：不设整请求截止时间，静默由 read timeout（默认 120 秒）负责。
    0
}

fn default_load_balancing_mode() -> String {
    "priority".to_string()
}

fn default_invert_priority() -> bool {
    false
}

fn default_account_throttle_failover() -> bool {
    true
}

fn default_account_throttle_cooldown_secs() -> u64 {
    30 * 60
}

fn default_rate_limit_same_credential_retry_delay_ms() -> u64 {
    200
}

fn default_session_affinity_ttl_secs() -> u64 {
    3600
}

fn default_session_affinity_load_window_secs() -> u64 {
    300
}

fn default_session_affinity_max_entries() -> usize {
    100_000
}

fn default_session_affinity_rpm_multiplier() -> f64 {
    3.0
}

fn default_session_affinity_cap_max_wait_ms() -> u64 {
    3000
}

fn default_session_affinity_429_retries() -> u32 {
    2
}

fn default_session_affinity_429_retry_delay_ms() -> u64 {
    1000
}

fn default_speed_credentials_min_tokens() -> u64 {
    150_000
}

fn default_short_speed_first_token_timeout_secs() -> u64 {
    10
}

fn default_account_throttle_min_hits() -> u32 {
    1
}

fn default_account_throttle_retry_delay_ms() -> u64 {
    800
}

fn default_account_throttle_hit_window_secs() -> u64 {
    60
}

fn default_model_api_429_retry_enabled() -> bool {
    true
}

fn default_account_rpm_limit_enabled() -> bool {
    false
}

fn default_account_rpm_limit() -> u32 {
    60
}

fn default_suspended_detection_enabled() -> bool {
    true
}

fn default_self_heal_enabled() -> bool {
    true
}

fn default_self_heal_min_interval_secs() -> u64 {
    5 * 60
}

fn default_self_heal_max_consecutive_rounds() -> u32 {
    5
}

fn default_proxy_auto_rotate_enabled() -> bool {
    true
}

fn default_model_cache_ttl_secs() -> u64 {
    60 * 60
}

fn default_model_status_refresh_enabled() -> bool {
    true
}

fn default_model_status_refresh_interval_secs() -> u64 {
    30 * 60
}

fn default_update_auto_apply_time() -> String {
    "03:00".to_string()
}

fn default_extract_thinking() -> bool {
    true
}

fn default_tool_compatibility_mode() -> ToolCompatibilityMode {
    ToolCompatibilityMode::Raw
}

fn default_endpoint() -> String {
    crate::kiro::endpoint::ide::IDE_ENDPOINT_NAME.to_string()
}

fn default_trace_enabled() -> bool {
    true
}

fn default_trace_retention_days() -> u32 {
    7
}

fn default_usage_log_retention_days() -> u32 {
    31
}

/// 自动提取总闸缺省开启，理由见 [`Config::auto_purchase_enabled`]
fn default_auto_purchase_enabled() -> bool {
    true
}

impl Default for Config {
    fn default() -> Self {
        Self {
            host: default_host(),
            port: default_port(),
            region: default_region(),
            auth_region: None,
            api_region: None,
            kiro_version: default_kiro_version(),
            machine_id: None,
            api_key: None,
            kiroshop: None,
            system_version: default_system_version(),
            node_version: default_node_version(),
            tls_backend: default_tls_backend(),
            upstream_connect_timeout_secs: default_upstream_connect_timeout_secs(),
            upstream_read_timeout_secs: default_upstream_read_timeout_secs(),
            upstream_total_timeout_secs: default_upstream_total_timeout_secs(),
            count_tokens_api_url: None,
            count_tokens_api_key: None,
            count_tokens_auth_type: default_count_tokens_auth_type(),
            proxy_url: None,
            proxy_username: None,
            proxy_password: None,
            admin_api_key: None,
            balance_refresh_interval_secs: None,
            update_previous_version: None,
            github_token: None,
            update_last_applied_at: None,
            update_auto_apply: false,
            update_auto_apply_time: default_update_auto_apply_time(),
            load_balancing_mode: default_load_balancing_mode(),
            invert_priority: default_invert_priority(),
            account_throttle_failover: default_account_throttle_failover(),
            account_throttle_cooldown_secs: default_account_throttle_cooldown_secs(),
            rate_limit_same_credential_retries: std::collections::BTreeMap::new(),
            rate_limit_same_credential_retry_delay_ms:
                default_rate_limit_same_credential_retry_delay_ms(),
            session_affinity_enabled: true,
            session_affinity_rpm_multiplier: default_session_affinity_rpm_multiplier(),
            session_affinity_cap_max_wait_ms: default_session_affinity_cap_max_wait_ms(),
            session_affinity_overflow_enabled: true,
            session_affinity_ttl_secs: default_session_affinity_ttl_secs(),
            session_affinity_max_entries: default_session_affinity_max_entries(),
            session_affinity_load_window_secs: default_session_affinity_load_window_secs(),
            session_affinity_429_retries: default_session_affinity_429_retries(),
            session_affinity_429_retry_delay_ms: default_session_affinity_429_retry_delay_ms(),
            speed_credentials_exclude_haiku: false,
            speed_credentials_exclude_sonnet: false,
            speed_credentials_min_tokens_enabled: false,
            speed_credentials_min_tokens: default_speed_credentials_min_tokens(),
            short_speed_first_token_timeout_enabled: false,
            short_speed_first_token_timeout_secs: default_short_speed_first_token_timeout_secs(),
            short_speed_random_endpoint: false,
            account_throttle_min_hits: default_account_throttle_min_hits(),
            account_throttle_retry_delay_ms: default_account_throttle_retry_delay_ms(),
            account_throttle_hit_window_secs: default_account_throttle_hit_window_secs(),
            model_api_429_retry_enabled: default_model_api_429_retry_enabled(),
            account_rpm_limit_enabled: default_account_rpm_limit_enabled(),
            account_rpm_limit: default_account_rpm_limit(),
            suspended_detection_enabled: default_suspended_detection_enabled(),
            suspended_ban_keywords: Vec::new(),
            self_heal_enabled: default_self_heal_enabled(),
            self_heal_min_interval_secs: default_self_heal_min_interval_secs(),
            self_heal_max_consecutive_rounds: default_self_heal_max_consecutive_rounds(),
            quota_reset_recovery_enabled: false,
            proxy_auto_rotate_enabled: default_proxy_auto_rotate_enabled(),
            proxy_direct_fallback_enabled: false,
            model_cache_ttl_secs: default_model_cache_ttl_secs(),
            model_status_refresh_enabled: default_model_status_refresh_enabled(),
            model_status_refresh_interval_secs: default_model_status_refresh_interval_secs(),
            extract_thinking: default_extract_thinking(),
            tool_compatibility_mode: default_tool_compatibility_mode(),
            create_response_mode: CreateResponseMode::default(),
            default_endpoint: default_endpoint(),
            api_domain: ApiDomain::default(),
            cache_metering_enabled: None,
            cache_metering_capacity: None,
            cache_metering_persist_enabled: None,
            cache_metering_flush_interval_secs: None,
            cache_metering_miss_diagnostics: None,
            trace_enabled: default_trace_enabled(),
            cost_tracking_enabled: false,
            trace_retention_days: default_trace_retention_days(),
            usage_log_retention_days: default_usage_log_retention_days(),
            vendor: None,
            vendors: Vec::new(),
            auto_purchase_pool_target: 0,
            auto_purchase_enabled: default_auto_purchase_enabled(),
            legacy_kiroapp_cc: None,
            endpoints: HashMap::new(),
            custom_models: Vec::new(),
            credential_metadata_schema: None,
            custom_headers: crate::model::custom_headers::default_custom_headers(),
            refusal_fallback: crate::model::refusal_fallback::RefusalFallbackConfig::default(),
            config_path: None,
        }
    }
}

impl Config {
    /// 合并 `vendor`（单例，兼容）与 `vendors`（多家）为最终生效列表。
    ///
    /// 规则：
    /// 1. 单例 `vendor` 排在前面 —— 它是存量配置，其事件已按 `default` id 落库。
    /// 2. 按 `id` 去重，保留先出现的。两家共用一个 id 会让事件互相污染、
    ///    webhook 也无法区分来源，故重复项直接丢弃并告警，而不是静默合并。
    /// 3. 出站配置不完整（base_url / api_key 为空）的项一并丢弃 —— 留着只会
    ///    在面板上多一个永远报错的标签页。
    /// 4. 存量的顶层 `kiroapp` 块（其实是 kiroapp.cc，见 [`LegacyKiroappCcConfig`]）
    ///    转成 `kiroapp-cc` flavor 的一项，排在最后。若 `vendors` 里已显式配了同 id
    ///    的项，按第 2 条由显式配置胜出。
    pub fn resolved_vendors(&self) -> Vec<VendorConfig> {
        let mut out: Vec<VendorConfig> = Vec::new();
        // 存量 kiroapp.cc 块放在最后：显式的 vendors 配置应当覆盖自动迁移的结果。
        let migrated = self
            .legacy_kiroapp_cc
            .as_ref()
            .filter(|c| c.enabled())
            .map(|c| c.to_vendor_config());
        let candidates = self
            .vendor
            .iter()
            .chain(self.vendors.iter())
            .chain(migrated.iter());

        for cfg in candidates {
            if !cfg.outbound_enabled() {
                tracing::warn!(
                    vendor_id = cfg.vendor_id(),
                    "卖家配置不完整（baseUrl / apiKey 为空），已跳过"
                );
                continue;
            }
            if out.iter().any(|c| c.vendor_id() == cfg.vendor_id()) {
                tracing::warn!(
                    vendor_id = cfg.vendor_id(),
                    "卖家 id 重复，已跳过后出现的那一项（事件归属需唯一）"
                );
                continue;
            }
            out.push(cfg.clone());
        }
        out
    }

    pub fn resolve_balance_refresh_interval(
        &self,
        env_value: Result<String, std::env::VarError>,
    ) -> anyhow::Result<std::time::Duration> {
        let seconds = if let Some(seconds) = self.balance_refresh_interval_secs {
            seconds
        } else {
            match env_value {
                Ok(value) => value.trim().parse::<u64>().context(
                    "KIRO_RS_BALANCE_REFRESH_INTERVAL_SECS 必须是非负整数（秒，0 表示关闭）",
                )?,
                Err(std::env::VarError::NotPresent) => 300,
                Err(std::env::VarError::NotUnicode(_)) => {
                    anyhow::bail!(
                        "KIRO_RS_BALANCE_REFRESH_INTERVAL_SECS 必须是有效的 Unicode 字符串"
                    )
                }
            }
        };
        Ok(std::time::Duration::from_secs(seconds))
    }

    /// 获取默认配置文件路径
    pub fn default_config_path() -> &'static str {
        "config.json"
    }

    /// 获取有效的 Auth Region（用于 Token 刷新）
    /// 优先使用 auth_region，未配置时回退到 region
    pub fn effective_auth_region(&self) -> &str {
        self.auth_region.as_deref().unwrap_or(&self.region)
    }

    /// 获取有效的 API Region（用于 API 请求）
    /// 优先使用 api_region，未配置时回退到 region
    pub fn effective_api_region(&self) -> &str {
        self.api_region.as_deref().unwrap_or(&self.region)
    }

    /// 从文件加载配置
    pub fn load<P: AsRef<Path>>(path: P) -> anyhow::Result<Self> {
        let path = path.as_ref();
        if !path.exists() {
            // 配置文件不存在，返回默认配置
            let mut config = Self::default();
            config.config_path = Some(path.to_path_buf());
            return Ok(config);
        }

        let content = fs::read_to_string(path)?;
        let mut config: Config = serde_json::from_str(&content)?;
        config.config_path = Some(path.to_path_buf());

        // 用户手工把字符串字段清空（如 `"updateAutoApplyTime": ""`）时，serde 默认值不会
        // 介入；这里把"看起来像空"的关键字段回退到默认值，避免后续业务用到
        // 空字符串导致难以诊断的错误。
        if config.update_auto_apply_time.trim().is_empty() {
            config.update_auto_apply_time = default_update_auto_apply_time();
        }

        Ok(config)
    }

    /// 获取配置文件路径（如果有）
    pub fn config_path(&self) -> Option<&Path> {
        self.config_path.as_deref()
    }

    /// 将当前配置写回原始配置文件
    pub fn save(&self) -> anyhow::Result<()> {
        let path = self
            .config_path
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("配置文件路径未知，无法保存配置"))?;

        let content = serde_json::to_string_pretty(self).context("序列化配置失败")?;
        fs::write(path, content)
            .with_context(|| format!("写入配置文件失败: {}", path.display()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::Config;

    #[test]
    fn tool_mode_defaults_to_raw_without_overriding_explicit_compatibility() {
        for config in [Config::default(), serde_json::from_str("{}").unwrap()] {
            assert_eq!(config.tool_compatibility_mode, super::ToolCompatibilityMode::Raw);
        }
        assert_eq!(super::ToolCompatibilityMode::default(), super::ToolCompatibilityMode::Raw);
        let explicit: Config = serde_json::from_str(r#"{"toolCompatibilityMode":"claude-code"}"#).unwrap();
        assert_eq!(explicit.tool_compatibility_mode, super::ToolCompatibilityMode::ClaudeCode);
    }

    #[test]
    fn create_response_mode_defaults_to_auto_and_parses_explicit_values() {
        use super::CreateResponseMode;
        for config in [Config::default(), serde_json::from_str("{}").unwrap()] {
            assert_eq!(config.create_response_mode, CreateResponseMode::Auto);
        }
        for (raw, expected) in [
            ("off", CreateResponseMode::Off),
            ("auto", CreateResponseMode::Auto),
            ("always", CreateResponseMode::Always),
        ] {
            let json = format!(r#"{{"createResponseMode":"{raw}"}}"#);
            let config: Config = serde_json::from_str(&json).unwrap();
            assert_eq!(config.create_response_mode, expected);
            assert_eq!(serde_json::to_string(&expected).unwrap(), format!("\"{raw}\""));
        }
    }

    #[test]
    fn balance_refresh_interval_defaults_for_existing_configs() {
        for config in [Config::default(), serde_json::from_str("{}").unwrap()] {
            assert_eq!(config.balance_refresh_interval_secs, None);
            let interval = config
                .resolve_balance_refresh_interval(Err(std::env::VarError::NotPresent))
                .unwrap();
            assert_eq!(interval.as_secs(), 300);
            let serialized = serde_json::to_value(&config).unwrap();
            assert!(serialized.get("balanceRefreshIntervalSecs").is_none());
        }
    }

    #[test]
    fn balance_refresh_interval_accepts_explicit_values_and_round_trips() {
        for seconds in [0, 1, 300, 1800, 3600] {
            let value = serde_json::json!({"balanceRefreshIntervalSecs": seconds});
            let config: Config = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(config.balance_refresh_interval_secs, Some(seconds));
            assert_eq!(
                config
                    .resolve_balance_refresh_interval(Err(std::env::VarError::NotPresent))
                    .unwrap()
                    .as_secs(),
                seconds
            );
            let serialized = serde_json::to_value(&config).unwrap();
            assert_eq!(
                serialized["balanceRefreshIntervalSecs"],
                value["balanceRefreshIntervalSecs"]
            );
        }
    }

    #[test]
    fn balance_refresh_interval_uses_environment_when_unconfigured() {
        let config = Config::default();
        for (value, seconds) in [("0", 0), ("1800", 1800), (" 3600 ", 3600)] {
            assert_eq!(
                config
                    .resolve_balance_refresh_interval(Ok(value.to_string()))
                    .unwrap()
                    .as_secs(),
                seconds
            );
        }
        assert!(
            serde_json::to_value(&config)
                .unwrap()
                .get("balanceRefreshIntervalSecs")
                .is_none()
        );
    }

    #[test]
    fn balance_refresh_interval_config_takes_precedence_over_environment() {
        for seconds in [0, 1800] {
            let mut config = Config::default();
            config.balance_refresh_interval_secs = Some(seconds);
            for value in ["0", "3600", "invalid"] {
                assert_eq!(
                    config
                        .resolve_balance_refresh_interval(Ok(value.to_string()))
                        .unwrap()
                        .as_secs(),
                    seconds
                );
            }
        }
    }

    #[test]
    fn balance_refresh_interval_rejects_invalid_environment_values() {
        let config = Config::default();
        for value in ["", " ", "-1", "1.5", "invalid", "18446744073709551616"] {
            let error = config
                .resolve_balance_refresh_interval(Ok(value.to_string()))
                .unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("KIRO_RS_BALANCE_REFRESH_INTERVAL_SECS")
            );
        }
        assert!(
            config
                .resolve_balance_refresh_interval(Err(std::env::VarError::NotUnicode(
                    std::ffi::OsString::new()
                )))
                .is_err()
        );
    }

    #[test]
    fn balance_refresh_interval_rejects_invalid_config_values() {
        for value in [
            serde_json::json!(-1),
            serde_json::json!(1.5),
            serde_json::json!("1800"),
            serde_json::json!(true),
        ] {
            assert!(
                serde_json::from_value::<Config>(serde_json::json!({
                    "balanceRefreshIntervalSecs": value
                }))
                .is_err()
            );
        }
    }

    #[test]
    fn upstream_deadlines_default_for_existing_configs() {
        let config: Config = serde_json::from_str("{}").unwrap();
        assert_eq!(config.upstream_connect_timeout_secs, 15);
        assert_eq!(config.upstream_read_timeout_secs, 120);
        assert_eq!(Config::default().upstream_connect_timeout_secs, 15);
        assert_eq!(Config::default().upstream_read_timeout_secs, 120);
    }

    /// M6：默认不设整请求截止时间，仍在输出的长回复不会被切断。
    #[test]
    fn upstream_total_timeout_defaults_to_disabled() {
        let config: Config = serde_json::from_str("{}").unwrap();
        assert_eq!(config.upstream_total_timeout_secs, 0);
        assert_eq!(Config::default().upstream_total_timeout_secs, 0);
    }

    #[test]
    fn upstream_deadlines_accept_explicit_values() {
        let config: Config = serde_json::from_str(
            r#"{"upstreamConnectTimeoutSecs":7,"upstreamReadTimeoutSecs":45}"#,
        )
        .unwrap();
        assert_eq!(config.upstream_connect_timeout_secs, 7);
        assert_eq!(config.upstream_read_timeout_secs, 45);
    }

    #[test]
    fn upstream_total_timeout_accepts_explicit_value() {
        let config: Config = serde_json::from_str(r#"{"upstreamTotalTimeoutSecs":1800}"#).unwrap();
        assert_eq!(config.upstream_total_timeout_secs, 1800);
    }

    /// 0 is a meaningful setting, not a missing one: it turns the overall
    /// deadline off for deployments that would rather let long answers finish.
    #[test]
    fn upstream_total_timeout_accepts_zero_to_disable() {
        let config: Config = serde_json::from_str(r#"{"upstreamTotalTimeoutSecs":0}"#).unwrap();
        assert_eq!(config.upstream_total_timeout_secs, 0);
    }

    #[test]
    fn model_cache_ttl_defaults_for_existing_configs() {
        let config: Config = serde_json::from_str("{}").unwrap();
        assert_eq!(config.model_cache_ttl_secs, 3600);
        assert_eq!(Config::default().model_cache_ttl_secs, 3600);
    }

    #[test]
    fn model_cache_ttl_accepts_explicit_value() {
        let config: Config = serde_json::from_str(r#"{"modelCacheTtlSecs":120}"#).unwrap();
        assert_eq!(config.model_cache_ttl_secs, 120);
    }

    #[test]
    fn self_heal_config_defaults_for_existing_configs() {
        let config: Config = serde_json::from_str("{}").unwrap();
        assert!(config.suspended_detection_enabled);
        assert!(config.self_heal_enabled);
        assert_eq!(config.self_heal_min_interval_secs, 300);
        assert_eq!(config.self_heal_max_consecutive_rounds, 5);

        let default = Config::default();
        assert!(default.suspended_detection_enabled);
        assert!(default.self_heal_enabled);
        assert_eq!(default.self_heal_min_interval_secs, 300);
        assert_eq!(default.self_heal_max_consecutive_rounds, 5);
    }

    #[test]
    fn self_heal_config_accepts_explicit_values() {
        let config: Config = serde_json::from_str(
            r#"{
                "suspendedDetectionEnabled": false,
                "selfHealEnabled": false,
                "selfHealMinIntervalSecs": 60,
                "selfHealMaxConsecutiveRounds": 0
            }"#,
        )
        .unwrap();
        assert!(!config.suspended_detection_enabled);
        assert!(!config.self_heal_enabled);
        assert_eq!(config.self_heal_min_interval_secs, 60);
        assert_eq!(config.self_heal_max_consecutive_rounds, 0);
    }

    #[test]
    fn quota_reset_recovery_defaults_to_disabled() {
        let config: Config = serde_json::from_str("{}").unwrap();
        assert!(!config.quota_reset_recovery_enabled);
        let config: Config = serde_json::from_str(r#"{"quotaResetRecoveryEnabled":true}"#).unwrap();
        assert!(config.quota_reset_recovery_enabled);
    }

    #[test]
    fn account_rpm_limit_defaults_for_existing_configs() {
        let config: Config = serde_json::from_str("{}").unwrap();
        assert!(!config.account_rpm_limit_enabled);
        assert_eq!(config.account_rpm_limit, 60);

        let default = Config::default();
        assert!(!default.account_rpm_limit_enabled);
        assert_eq!(default.account_rpm_limit, 60);
    }

    #[test]
    fn model_api_429_retry_defaults_to_enabled_for_existing_configs() {
        let config: Config = serde_json::from_str("{}").unwrap();
        assert!(config.model_api_429_retry_enabled);
        assert!(Config::default().model_api_429_retry_enabled);
    }

    #[test]
    fn model_api_429_retry_accepts_explicitly_disabled() {
        let config: Config = serde_json::from_str(r#"{"modelApi429RetryEnabled":false}"#).unwrap();
        assert!(!config.model_api_429_retry_enabled);
    }

    #[test]
    fn account_rpm_limit_accepts_explicit_values() {
        let config: Config = serde_json::from_str(
            r#"{
                "accountRpmLimitEnabled": true,
                "accountRpmLimit": 120
            }"#,
        )
        .unwrap();
        assert!(config.account_rpm_limit_enabled);
        assert_eq!(config.account_rpm_limit, 120);
    }

    #[test]
    fn invert_priority_defaults_and_explicit_values() {
        let config: Config = serde_json::from_str("{}").unwrap();
        assert!(!config.invert_priority);

        let default = Config::default();
        assert!(!default.invert_priority);

        let explicit: Config =
            serde_json::from_str(r#"{"invertPriority": true}"#).unwrap();
        assert!(explicit.invert_priority);
    }

    #[test]
    fn account_throttle_hit_policy_defaults_and_explicit_values() {
        let default = Config::default();
        assert_eq!(default.account_throttle_min_hits, 1);
        assert_eq!(default.account_throttle_retry_delay_ms, 800);
        assert_eq!(default.account_throttle_hit_window_secs, 60);

        let config: Config = serde_json::from_str(
            r#"{
                "accountThrottleMinHits": 3,
                "accountThrottleRetryDelayMs": 1500,
                "accountThrottleHitWindowSecs": 120
            }"#,
        )
        .unwrap();
        assert_eq!(config.account_throttle_min_hits, 3);
        assert_eq!(config.account_throttle_retry_delay_ms, 1500);
        assert_eq!(config.account_throttle_hit_window_secs, 120);
    }

    #[test]
    fn refusal_fallback_defaults_and_roundtrips() {
        for config in [Config::default(), serde_json::from_str("{}").unwrap()] {
            assert!(!config.refusal_fallback.enabled);
            assert_eq!(
                config
                    .refusal_fallback
                    .models
                    .get("claude-opus-5.5")
                    .map(String::as_str),
                Some("claude-opus-4.8")
            );
            assert_eq!(config.refusal_fallback.session_ttl_secs, 900);
        }

        let explicit: Config = serde_json::from_str(
            r#"{
                "refusalFallback": {
                    "enabled": true,
                    "models": { "claude-opus-5.5": "claude-opus-5" },
                    "sessionTtlSecs": 300
                }
            }"#,
        )
        .unwrap();
        assert!(explicit.refusal_fallback.enabled);
        assert_eq!(
            explicit
                .refusal_fallback
                .models
                .get("claude-opus-5.5")
                .map(String::as_str),
            Some("claude-opus-5")
        );
        assert_eq!(explicit.refusal_fallback.session_ttl_secs, 300);

        let serialized = serde_json::to_value(&explicit).unwrap();
        assert_eq!(serialized["refusalFallback"]["enabled"], true);
        assert_eq!(
            serialized["refusalFallback"]["models"]["claude-opus-5.5"],
            "claude-opus-5"
        );
        assert_eq!(serialized["refusalFallback"]["sessionTtlSecs"], 300);
    }
}

/// 本地新增：卖家提取入库的 Region 配置。单独成块，避免与上游测试模块相撞。
#[cfg(test)]
mod vendor_api_region_tests {
    use super::VendorConfig;

    #[test]
    fn 未配置时不写region沿用全局() {
        let cfg: VendorConfig =
            serde_json::from_str(r#"{"baseUrl":"https://v.example.com","apiKey":"usr-x"}"#)
                .unwrap();
        assert!(cfg.default_api_region.is_empty());
        assert!(cfg.default_auth_region.is_empty());
    }

    #[test]
    fn auth与api的region可分别配置() {
        let cfg: VendorConfig = serde_json::from_str(
            r#"{"baseUrl":"https://v.example.com","apiKey":"usr-x","defaultAuthRegion":"us-east-1"}"#,
        )
        .unwrap();
        assert_eq!(cfg.default_auth_region, "us-east-1");
        // 未显式配置的一项保持不写
        assert!(cfg.default_api_region.is_empty());
    }

    #[test]
    fn 显式配置覆盖默认值() {
        let cfg: VendorConfig = serde_json::from_str(
            r#"{"baseUrl":"https://v.example.com","apiKey":"usr-x","defaultApiRegion":"us-east-1"}"#,
        )
        .unwrap();
        assert_eq!(cfg.default_api_region, "us-east-1");
    }

    #[test]
    fn 显式空串同样表示沿用全局region() {
        let cfg: VendorConfig = serde_json::from_str(
            r#"{"baseUrl":"https://v.example.com","apiKey":"usr-x","defaultApiRegion":""}"#,
        )
        .unwrap();
        assert!(cfg.default_api_region.is_empty());
    }
}

/// 本地新增：卖家配置的字段别名与 kiroapp.cc 存量配置迁移。
/// 单独成块，避免插进上游 `mod tests` 中间引发合并冲突。
#[cfg(test)]
mod vendor_config_compat_tests {
    use super::{Config, LEGACY_KIROAPP_CC_VENDOR_ID, VendorConfig};
    use crate::vendor::protocol::VendorFlavor;

    /// 旧文档与 config.example.json 用的是 `inboundToken`，不加别名会被静默忽略，
    /// 症状是 webhook 一直 404。
    #[test]
    fn inbound_token_别名生效() {
        let cfg: VendorConfig = serde_json::from_str(
            r#"{"baseUrl":"https://x","apiKey":"k","inboundToken":"whk_abc"}"#,
        )
        .unwrap();
        assert_eq!(cfg.webhook_path_token, "whk_abc");
        assert!(cfg.inbound_enabled(), "配了 token 就该启用入站");
    }

    /// 正名仍然优先可用
    #[test]
    fn webhook_path_token_正名生效() {
        let cfg: VendorConfig = serde_json::from_str(
            r#"{"baseUrl":"https://x","apiKey":"k","webhookPathToken":"whk_xyz"}"#,
        )
        .unwrap();
        assert_eq!(cfg.webhook_path_token, "whk_xyz");
    }

    #[test]
    fn 未配token时入站不启用() {
        let cfg: VendorConfig =
            serde_json::from_str(r#"{"baseUrl":"https://x","apiKey":"k"}"#).unwrap();
        assert!(!cfg.inbound_enabled());
        assert!(cfg.outbound_enabled(), "出站仍应可用");
    }

    #[test]
    fn auto_purchase_schedule_正名生效() {
        let cfg: VendorConfig = serde_json::from_str(
            r#"{"baseUrl":"https://x","apiKey":"k",
                "autoPurchaseSchedule":[{"from":"09:00","to":"12:00","maxCount":3}]}"#,
        )
        .unwrap();
        assert_eq!(cfg.auto_purchase_schedule.len(), 1);
    }

    /// 旧文档写的是 `autoPurchaseWindows` + `start`/`end`，三处名字都得兼容，
    /// 否则要么被静默丢弃、要么直接启动失败。
    #[test]
    fn auto_purchase_windows_旧名整套生效() {
        let cfg: VendorConfig = serde_json::from_str(
            r#"{"baseUrl":"https://x","apiKey":"k",
                "autoPurchaseWindows":[{"start":"09:00","end":"12:00","maxCount":3}]}"#,
        )
        .unwrap();
        assert_eq!(cfg.auto_purchase_schedule.len(), 1, "时段表不能被静默丢弃");
        let w = &cfg.auto_purchase_schedule[0];
        assert_eq!(w.from, "09:00");
        assert_eq!(w.to, "12:00");
        assert_eq!(w.max_count, 3);
    }

    /// 存量顶层 `kiroapp` 块（其实是 kiroapp.cc）应自动变成 kiroapp-cc flavor 的卖家
    #[test]
    fn 存量kiroapp_cc配置自动迁移() {
        let config: Config = serde_json::from_str(
            r#"{"kiroapp":{"baseUrl":"https://kiroapp.cc","apiKey":"km-x",
                "defaultGroups":["g1"],"defaultRpmLimit":7}}"#,
        )
        .unwrap();
        let resolved = config.resolved_vendors();
        assert_eq!(resolved.len(), 1);
        let v = &resolved[0];
        assert_eq!(v.vendor_id(), LEGACY_KIROAPP_CC_VENDOR_ID);
        assert_eq!(v.flavor, VendorFlavor::KiroappCc, "必须是 .cc 而非 .io");
        assert_eq!(v.normalized_base_url(), "https://kiroapp.cc");
        assert_eq!(v.default_groups, vec!["g1".to_string()]);
        assert_eq!(v.default_rpm_limit, 7);
        // kiroapp.cc 没有 webhook，也不该默认开自动提取
        assert!(!v.inbound_enabled());
        assert!(!v.auto_purchase);
    }

    #[test]
    fn 存量kiroapp_cc配置不完整时跳过() {
        let config: Config =
            serde_json::from_str(r#"{"kiroapp":{"baseUrl":"","apiKey":""}}"#).unwrap();
        assert!(config.resolved_vendors().is_empty());
    }

    /// 存量配置没有这个字段，必须解析为 0（不启用），否则升级后会突然挡掉自动补货
    #[test]
    fn 全局池闸默认关闭() {
        let config: Config = serde_json::from_str(r#"{}"#).unwrap();
        assert_eq!(config.auto_purchase_pool_target, 0);
    }

    #[test]
    fn 全局池闸序列化回写不丢失() {
        let mut config = Config::default();
        config.auto_purchase_pool_target = 4;
        let json = serde_json::to_string(&config).unwrap();
        assert!(json.contains("autoPurchasePoolTarget"), "落盘要带上本字段");
        let back: Config = serde_json::from_str(&json).unwrap();
        assert_eq!(back.auto_purchase_pool_target, 4);
    }

    #[test]
    fn 全局池闸读取配置值() {
        let config: Config = serde_json::from_str(r#"{"autoPurchasePoolTarget":3}"#).unwrap();
        assert_eq!(config.auto_purchase_pool_target, 3);
    }

    /// 逐渠道补货是**逐家**配置，不是顶层开关 —— 混着配是本特性的用法：
    /// 开着的家只看自己，关着的家仍按 `autoPurchasePoolTarget` 判总量。
    #[test]
    fn 逐渠道补货按家独立配置() {
        let config: Config = serde_json::from_str(
            r#"{"autoPurchasePoolTarget":2,
                "vendors":[
                  {"id":"a","baseUrl":"https://a","apiKey":"k","autoPurchasePerChannel":true},
                  {"id":"b","baseUrl":"https://b","apiKey":"k"}
                ]}"#,
        )
        .unwrap();
        let vs = config.resolved_vendors();
        let a = vs.iter().find(|v| v.vendor_id() == "a").unwrap();
        let b = vs.iter().find(|v| v.vendor_id() == "b").unwrap();
        assert!(a.auto_purchase_per_channel, "a 家开着");
        assert!(!b.auto_purchase_per_channel, "b 家默认关闭");
        // 全局阈值仍在，供 b 家使用
        assert_eq!(config.auto_purchase_pool_target, 2);
    }

    #[test]
    fn 逐渠道补货默认关闭且回写不丢() {
        let v: VendorConfig =
            serde_json::from_str(r#"{"baseUrl":"https://x","apiKey":"k"}"#).unwrap();
        assert!(
            !v.auto_purchase_per_channel,
            "默认关闭 —— 会多花钱的特性不默认开"
        );

        let mut v2 = v.clone();
        v2.auto_purchase_per_channel = true;
        let json = serde_json::to_string(&v2).unwrap();
        assert!(json.contains("autoPurchasePerChannel"), "落盘要带上本字段");
        let back: VendorConfig = serde_json::from_str(&json).unwrap();
        assert!(back.auto_purchase_per_channel);
    }

    #[test]
    fn 自动预定默认关闭且回写不丢() {
        let v: VendorConfig =
            serde_json::from_str(r#"{"baseUrl":"https://kiro.red","apiKey":"a@b.c"}"#).unwrap();
        assert!(!v.auto_reserve, "自动扣积分的功能不能在升级后默认开启");

        let mut enabled = v;
        enabled.auto_reserve = true;
        let json = serde_json::to_string(&enabled).unwrap();
        assert!(json.contains("autoReserve"));
        let back: VendorConfig = serde_json::from_str(&json).unwrap();
        assert!(back.auto_reserve);
    }

    /// vendors 里显式配了同 id 时，显式配置胜出（迁移项排在最后）
    #[test]
    fn 显式配置覆盖存量迁移项() {
        let config: Config = serde_json::from_str(
            r#"{"vendors":[{"id":"kiroapp-cc","flavor":"kiroapp-cc",
                 "baseUrl":"https://explicit","apiKey":"k2"}],
                "kiroapp":{"baseUrl":"https://kiroapp.cc","apiKey":"km-x"}}"#,
        )
        .unwrap();
        let resolved = config.resolved_vendors();
        assert_eq!(resolved.len(), 1, "同 id 只保留先出现的");
        assert_eq!(resolved[0].normalized_base_url(), "https://explicit");
    }

    /// config.example.json 必须能真正被解析出预期的卖家。
    ///
    /// 这个测试是补上历史缺口：示例里曾把字段名写成 `inboundToken` /
    /// `autoPurchaseWindows`，与结构体对不上却没人发现，因为没有任何测试
    /// 拿真实结构体解析过它。
    #[test]
    fn 示例配置能解析且卖家齐全() {
        let raw = include_str!("../../config.example.json");
        let config: Config = serde_json::from_str(raw).expect("config.example.json 必须能解析");
        let resolved = config.resolved_vendors();
        // 刻意不断言家数：往示例里加一家就得改一次测试，而下面逐家的
        // `expect` 已经能抓出「某家被静默丢掉」——那才是本测试要防的问题。

        let io = resolved
            .iter()
            .find(|v| v.flavor == VendorFlavor::Kiroapp)
            .expect("缺 kiroapp.io");
        assert!(io.normalized_base_url().contains("kiroapp.io"));
        assert!(io.inbound_enabled(), "示例里的 webhook token 必须真正生效");
        assert_eq!(io.auto_purchase_schedule.len(), 1, "示例时段表必须真正生效");

        let cc = resolved
            .iter()
            .find(|v| v.flavor == VendorFlavor::KiroappCc)
            .expect("缺 kiroapp.cc");
        assert!(cc.normalized_base_url().contains("kiroapp.cc"));

        let drop = resolved
            .iter()
            .find(|v| v.flavor == VendorFlavor::Drop)
            .expect("缺 Kiro Drop");
        assert!(drop.normalized_base_url().contains("drop.kiro.ss"));
        assert!(
            drop.inbound_enabled(),
            "示例里的 webhook token 必须真正生效"
        );
    }

    /// 示例配置里**不能有任何被 serde 静默忽略的键**。
    ///
    /// 「能解析」不等于「配置生效」：未知键不会报错，只会被丢掉。历史上
    /// `inboundToken` / `autoPurchaseWindows` 就是这样静静失效的。本测试反序列化
    /// 后再序列化回来逐键比对，被忽略的键在回程里会消失，从而被抓住。
    ///
    /// 同时也校验往返值稳定 —— 面板切换提取模式会把整个 config.json 写回，
    /// 若序列化形态与用户手写的不一致（如 `kiroapp-cc` 被改写成 `kiroappCc`），
    /// 文件会被悄悄改动。
    #[test]
    fn 示例配置无静默忽略的键且往返稳定() {
        let raw = include_str!("../../config.example.json");
        let orig: serde_json::Value = serde_json::from_str(raw).unwrap();
        let cfg: Config = serde_json::from_str(raw).unwrap();
        let back = serde_json::to_value(&cfg).unwrap();

        let mut problems = Vec::new();
        diff_json(&orig, &back, "", &mut problems);
        assert!(
            problems.is_empty(),
            "config.example.json 与 Config 结构体不一致：\n{}",
            problems.join("\n")
        );
    }

    /// 逐键比对原始 JSON 与往返后的 JSON，记录「键被忽略」与「值被改写」。
    ///
    /// 只检查原始里出现过的键 —— 回程多出的键是 serde 默认值补全，属正常。
    fn diff_json(
        orig: &serde_json::Value,
        back: &serde_json::Value,
        path: &str,
        out: &mut Vec<String>,
    ) {
        match (orig, back) {
            (serde_json::Value::Object(o), serde_json::Value::Object(b)) => {
                for (k, v) in o {
                    let p = format!("{path}.{k}");
                    match b.get(k) {
                        None => out.push(format!("  {p} —— 该键被 serde 静默忽略，配置不会生效")),
                        Some(bv) => diff_json(v, bv, &p, out),
                    }
                }
            }
            (serde_json::Value::Array(o), serde_json::Value::Array(b)) => {
                for (i, v) in o.iter().enumerate() {
                    match b.get(i) {
                        None => out.push(format!("  {path}[{i}] —— 元素丢失")),
                        Some(bv) => diff_json(v, bv, &format!("{path}[{i}]"), out),
                    }
                }
            }
            (a, b) if a != b => {
                out.push(format!("  {path} —— 往返后值变了: {a} -> {b}"));
            }
            _ => {}
        }
    }

    /// flavor 的序列化形态必须与 `as_str()` / 文档 / 报错提示一致
    #[test]
    fn flavor序列化用连字符形态() {
        let json = serde_json::to_string(&VendorFlavor::KiroappCc).unwrap();
        assert_eq!(json, r#""kiroapp-cc""#, "不能写成 kiroappCc");
        assert_eq!(
            serde_json::to_string(&VendorFlavor::Kiroapp).unwrap(),
            r#""kiroapp""#
        );
        assert_eq!(
            serde_json::to_string(&VendorFlavor::Legacy).unwrap(),
            r#""legacy""#
        );
        // 往返稳定
        for f in [
            VendorFlavor::Legacy,
            VendorFlavor::Kiroapp,
            VendorFlavor::KiroappCc,
        ] {
            let s = serde_json::to_string(&f).unwrap();
            let back: VendorFlavor = serde_json::from_str(&s).unwrap();
            assert_eq!(back, f);
        }
    }

    /// `kiroapp` 指 .io、`kiroapp-cc` 指 .cc，两者必须解析成不同 flavor
    #[test]
    fn 两个kiroapp不能混淆() {
        assert_eq!(VendorFlavor::parse("kiroapp"), Some(VendorFlavor::Kiroapp));
        assert_eq!(
            VendorFlavor::parse("kiroapp.io"),
            Some(VendorFlavor::Kiroapp)
        );
        assert_eq!(
            VendorFlavor::parse("kiroapp-cc"),
            Some(VendorFlavor::KiroappCc)
        );
        assert_eq!(
            VendorFlavor::parse("kiroapp.cc"),
            Some(VendorFlavor::KiroappCc)
        );
        assert_ne!(VendorFlavor::Kiroapp, VendorFlavor::KiroappCc);
    }

    /// kiro.red 不配 priority 时缺省 10 —— 车次号存活短，排在自有号（0）之后兜底。
    #[test]
    fn kirored不配优先级时缺省10() {
        let cfg: VendorConfig = serde_json::from_str(
            r#"{"baseUrl":"https://kiro.red","apiKey":"a@b.c","flavor":"kirored"}"#,
        )
        .unwrap();
        assert_eq!(cfg.default_priority, None, "配置里确实没这一项");
        assert_eq!(cfg.effective_default_priority(), 10);
    }

    /// 其余家缺省 0，与本配置项引入前的行为一致（原先硬编码 0）。
    #[test]
    fn 其余家不配优先级时缺省0() {
        for flavor in ["legacy", "kiroapp", "kiroapp-cc", "drop", "kiromarket"] {
            let cfg: VendorConfig = serde_json::from_str(&format!(
                r#"{{"baseUrl":"https://x","apiKey":"k","flavor":"{flavor}"}}"#
            ))
            .unwrap();
            assert_eq!(
                cfg.effective_default_priority(),
                0,
                "flavor={flavor} 应保持原有的 0"
            );
        }
    }

    /// 显式配了就以配置为准，包括把这家改回 0。
    #[test]
    fn 显式配置覆盖缺省优先级() {
        let cfg: VendorConfig = serde_json::from_str(
            r#"{"baseUrl":"https://kiro.red","apiKey":"a@b.c","flavor":"kirored",
                "defaultPriority":0}"#,
        )
        .unwrap();
        assert_eq!(cfg.effective_default_priority(), 0);

        let cfg: VendorConfig = serde_json::from_str(
            r#"{"baseUrl":"https://x","apiKey":"k","flavor":"legacy","defaultPriority":7}"#,
        )
        .unwrap();
        assert_eq!(cfg.effective_default_priority(), 7);
    }

    /// 存量 config.json 没有 `autoPurchaseEnabled` 这个键。若默认成 false，
    /// 升级后所有家的自动提取会集体静默停摆，且现场几乎无从发现。
    #[test]
    fn 自动提取总闸缺省开启() {
        let config: Config = serde_json::from_str("{}").unwrap();
        assert!(config.auto_purchase_enabled);
        assert!(Config::default().auto_purchase_enabled);
    }

    /// 已移除的健康联动 / 并发联动：存量 config.json 里残留的配置块要能被静默忽略，
    /// 不能因未知字段导致启动失败。
    #[test]
    fn 已移除联动配置块不影响加载() {
        let config: Config = serde_json::from_str(
            r#"{"healthGate":{"enabled":true,"accountIds":[1]},
                "concurrencyGate":{"enabled":true,"divisor":6},
                "trafficIngress":{"enabled":true,"minRpm":100,"accountIds":[1]}}"#,
        )
        .unwrap();
        assert!(config.auto_purchase_enabled);
    }

    /// 显式写 false 要能关掉 —— 总闸的整个用途就在这里
    #[test]
    fn 自动提取总闸可显式关闭() {
        let config: Config = serde_json::from_str(r#"{"autoPurchaseEnabled":false}"#).unwrap();
        assert!(!config.auto_purchase_enabled);
    }

    /// 总闸与阈值是两个独立的顶层字段，读一个不该带出另一个的默认值
    #[test]
    fn 总闸与池阈值互不干扰() {
        let config: Config =
            serde_json::from_str(r#"{"autoPurchaseEnabled":false,"autoPurchasePoolTarget":5}"#)
                .unwrap();
        assert!(!config.auto_purchase_enabled);
        assert_eq!(config.auto_purchase_pool_target, 5);
    }
}
