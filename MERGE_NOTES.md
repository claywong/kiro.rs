# 上游合并笔记

记录本仓库相对上游（ZyphrZero/kiro.rs）的**有意偏离**，供下次合并时快速判断某处冲突该怎么解。
只记「为什么这样选」，不记代码结构——后者看 git log 即可。

## 一、已让位给上游的决策（冲突时直接取上游，勿再恢复本地版本）

| 领域 | 本地曾经的做法 | 现在 | 原因 |
|---|---|---|---|
| 模型闸门 | 凭据 `supported_models` 白名单硬过滤，空清单也跳过 | 上游语义：调度层**不再**按订阅名称过滤（上游 `59b6d48` 连 Opus 的 Free 订阅闸门也删了），具体支持与否完全交由 `model_cache` 三态（Confirmed 优先 / Unsupported 跳过 / Unknown 放行） | 上游列表临时不可用时不该退化成本地硬白名单；新模型新账号不必等清单回填 |
| 模型映射 | `NON_CLAUDE_MODELS` 白名单 + 逐版本 if-else | 上游的开放透传 + 通用 Claude 规范化 | 白名单注定被上游取代，维护成本高 |
| `GET /v1/models` | 280 行静态 Model 清单 | 上游动态目录（按分组查上游、合并去重、按 ID 排序） | 静态清单每次新模型都要改，且与上游必然冲突 |
| 凭据级模型测试 | `POST /api/admin/credentials/{id}/test-model` + 独立弹窗 + `call_api_with_credential` / `acquire_context_for_credential` | 上游 `POST /api/admin/models/test`，入口在上游「查看可用模型」弹窗的逐行测试按钮 | 上游弹窗已含模型列表 + 逐行测试，本地那套是它的功能子集，只多一个自定义消息框，不值得为此维护一条平行链路 |

`supported_models` 字段本身保留，但**已退化为纯元数据**（Admin 展示用），调度层不再读它。

让位凭据级模型测试后，唯一的能力损失是：上游 `test_model` 用 `provider.call_api()` 由账号池挑号，
即便从某张凭据卡片进入「查看可用模型」，点测试也可能打到别的凭据（响应里的 `credentialId` 会显示
真实命中号，不算误导，但对不上弹窗标题）。若日后确实碍事，从 `4c0511e` 捞回，别重写。

上游 `test_model` 手搓 `ConversationState` 且 `additional_model_request_fields: None`，绕过了
`convert_request_with_mode`——但这不算损失：effort 键名判定（gpt-5.x 族走 `reasoning`，其他走
`output_config`，下错上游 400）由 `converter.rs` 的单测断言到序列化 JSON 那一层，回归靠
`cargo test` 挡，不依赖手点。

### 配套的本地补丁：模型缓存回填（必须保住）

让位给上游的三态语义有个前提——`model_cache` 得有数据。上游只在三条**外部事件**里填充它
（启动预热、`GET /v1/models`、Admin 手动查），业务请求路径不填。于是预热失败或运行中新增的
凭据会永久停在 `Unknown`，`discovery_rank` 对所有候选返回同一档，三态退化成无效维度。

本地补了自愈路径，凡已从上游拿到过模型列表的地方都回填缓存：

- `get_usage_limits_for` 的搭车块（余额刷新每 300s 全量触达所有凭据，是唯一的周期性路径；
  它本来就调了 `ListAvailableModels`，只写 `supported_models` 然后把响应丢掉）。
- `AdminService::update_credential` 之后（改代理会 invalidate 缓存，不重建就退回 `Unknown`）。
- `add_credential_inner` 的「直接导入」分支（`fetch_balance = false` 跳过了余额查询，
  也就跳过了搭车回填；验活路径经 `get_balance` 已覆盖）。

实现放在 `store_model_cache_entry` / `model_cache_guards` / `spawn_local_model_cache_refresh`
三个方法里，单独成块，`refresh_model_cache_for` 尾部改为调用前者。守卫（代数 + epoch）必须在
发起上游请求**之前**采样，否则在途旧请求会覆盖新缓存。上游若自己补了回填，取上游、删本地块。

未修的已知缺口：`start_balance_refresher` 只在配置了 `adminApiKey` 时启动（`main.rs`），
没配 Admin Key 的部署拿不到周期性自愈。另：`cached_model_support` 不看 TTL，stale 的
`Unsupported` 会持续硬过滤该凭据——这属于上游语义，改动前需显式决策。

## 二、本地独有、上游没有的特性（冲突时必须保住）

- **卖家 / Key 供应商对接**：`src/vendor/` 整个模块。webhook 接入、自动/手动提取模式、事件库降级内存。
  - 连带约束：`main.rs` 里 `AdminService` 必须在**顶层**构建（而非仅 Admin API 分支内），因为 webhook 要复用
    `import_one_credential`，不能依赖 `adminApiKey` 是否配置。上游把它放在分支内，每次都会冲突，保持本地写法。
- **自定义模型注册表**：`src/model/custom_models.rs`。承担上游透传管不了的四件事：别名映射
  （客户端名 ≠ 后端名）、上下文窗口覆盖、reasoning 键名判定（gpt-5.x 族走 `reasoning`，其他走
  `output_config`，下错上游 400）、`/v1/models` 元数据优先。
- **调度增强**：换号重试排除集（`excluded_ids`）、salvage 兜底跨层按 RPM 余量选号、
  TTFT EWMA 同层调度、黏性放开条件（跨层倒挂自愈）。
- **会话亲和总开关**：`session_affinity_enabled` 由启动期静态 `bool` 改为 `AtomicBool`，运行时可切换。
  读写与持久化在 `token_manager/session_affinity_switch.rs`，Admin API 在 `admin/session_affinity_switch.rs`
  （`GET/PUT /api/admin/config/session-affinity`），设置页在 `settings/session-affinity-group.tsx`。
  **关闭不清空绑定表**（用户决策）：靠 TTL 自然过期，TTL 内重开继续命中。
  冲突面：`token_manager.rs` 只有字段类型、构造、`acquire_context_for_session` 过滤点、维护日志四处小改；
  `dispatch-section.tsx` 只加一行 import 和一行组件。
- **凭证近 1 分钟额度消耗**：`src/admin/recent_spend.rs` + `GET /api/admin/credentials/recent-spend`，
  凭证卡「1分钟耗」读数。计的是上游 credits 消耗速率，用于观测单凭证负载。
- **按终端用户选分组**（2026-12-21）：规则全在 `src/anthropic/end_user_routing.rs`。客户端 Key 开启
  `routeByEndUser` 后，按请求头 `x-end-user-email` 的用户名选同名分组，服务 g7 → 4code → kiro.rs 链路。
  冲突面：`ClientKey` 加 `route_by_end_user` 字段（两处字面量）及独立 `impl` 块；`middleware.rs` 的
  `AppState` 加 `end_user_groups` 字段和 `auth_middleware` 一处调用；`admin/types.rs`、`admin/handlers.rs`
  的 Key 创建 / 更新 / 列表各加一个字段；`main.rs` 一行 `with_end_user_groups`；admin-ui 客户端 Key 编辑弹窗一个开关。
  后续补充（同日）：分组为空或不支持请求模型时返回面向用户的 403。凭据统计放在独立子模块
  `src/kiro/token_manager/end_user_group.rs`（`token_manager.rs` 只多一行 `mod end_user_group;`）；
  `handlers.rs` 两处 `request_has_no_credentials` 分支开头各插入一段 `model_unsupported_response` 调用，
  上游改这两个分支时保留该调用即可。

### 2026-07-31 kiroapp.io / kiroapp.cc 命名去歧义 + 独立路径合并

**背景**：`kiroapp` 这个词在三处指向不同东西，导致配置和文档长期错位：

| 出现位置 | 实际指向 |
|---|---|
| `flavor: "kiroapp"` | kiroapp**.io**（`/api/me/*`，功能完整，有 webhook） |
| `flavor: "kiroapp-cc"` | kiroapp**.cc**（`/openapi/*`，仅库存/余额/提取，无 webhook） |
| 顶层 `kiroapp` 配置块 | kiroapp**.cc**（历史命名，最早作为「次级卖家」独立接入） |

**做的决策**：

1. **kiroapp.cc 的两套实现合并为一套**。`ec3ab19` 建了 `kiroapp-cc` flavor 但没删老的独立路径，
   同一家卖家有两条代码路径。已删除 `src/vendor/kiroapp.rs`、`kiroapp_service.rs`、
   `admin-ui/src/components/kiroapp-card.tsx` 与 `/api/admin/vendor/kiroapp/*` 两个接口，
   统一走 flavor。`VendorState` 随之只剩 `registry` 一个字段。
2. **老路径的防御性解析必须保住**，已移植进 `flavor_kiroapp_cc.rs`：claim 返回 2xx 时先按文档形态
   严格解析，失败则按 `ksk_` 前缀扫（连裸文本响应也能捞）。原因是该接口无幂等键，2xx 即已扣费，
   按 JSON 硬解失败就等于把付过费的 Key 丢掉。配套 10 个测试一并移植。
   同时把 kiroapp.cc 的**嵌套错误体** `{"error":{"message":..}}` 解析也带了过来 ——
   `client.rs` 里通用的 `VendorError` 只认扁平的 `{"error":"文本"}`，直接复用会把错误信息丢成原文片段。
3. **顶层 `kiroapp` 配置块保留但标记废弃**，重命名为 `LegacyKiroappCcConfig`，
   由 `Config::resolved_vendors()` 自动转成 id/flavor 均为 `kiroapp-cc` 的普通卖家项，排在最后
   （显式 `vendors` 配置同 id 时胜出）。不直接删是为了不让存量 `config.json` 启动失败。
4. **修了三组字段名错位**（都加了 serde alias 兼容存量配置）：
   - `inboundToken` → 正名 `webhookPathToken`。旧名会被**静默忽略**，
     导致 `inbound_enabled()` 为 false、webhook 一律 404，极难定位。
   - `autoPurchaseWindows` → 正名 `autoPurchaseSchedule`，同样静默忽略。
   - 时段表内的 `start`/`end` → 正名 `from`/`to`。这两个是**必填字段**，
     旧名会导致启动直接失败（`missing field from`），不是静默忽略。
5. **`config.example.json` 原本根本无法解析**（`vendors` 被错误地嵌在 `vendor` 里，
   报 `missing field baseUrl`）—— 照抄示例的人起不来服务。已改为顶层 `vendors` 数组，
   并新增测试 `示例配置能解析且卖家齐全` 用 `include_str!` 拿真实结构体解析它。
   **这个测试是防回归的关键**：此前示例与结构体错位这么久没被发现，就是因为没有任何测试碰过它。

6. **`VendorFlavor` 的 `Serialize` 改成手写**，输出 `kiroapp-cc` 而非 derive 的 `kiroappCc`。
   面板切换提取模式会 `config.save()` 把整个文件写回（`VendorService::set_mode`），
   derive 形态会把用户手写的 `kiroapp-cc` 悄悄改成另一种拼法。两种都能解析，但文档、
   `as_str()`、`all_names()` 报错提示统一用连字符形态，写回也必须一致。

**踩过的坑**：给外层加 `autoPurchaseWindows` 别名后测试反而失败，暴露出内层 `start`/`end` 也对不上。
只加外层别名会把「静默忽略」变成「硬启动失败」，反而更糟。三层名字要一起兼容。

**验证示例配置的正确方法**：光断言「能解析」是不够的 —— 未知键不报错、只被丢掉，
这正是 `inboundToken` 静静失效的机制。测试 `示例配置无静默忽略的键且往返稳定` 用的是
**反序列化后再序列化回来逐键比对**：被忽略的键在回程里会消失，被改写的值也会暴露
（第 6 条就是这么发现的）。往后改示例配置或增删配置字段，以这个测试为准。

**顺手修的 bug**：`ClaimResult::into_purchase_result` 在 0 个 Key 时用 `points_cost / 0` 算单价，
得到 inf/NaN，序列化进 JSON 会变 null 或报错。已加 `purchased > 0` 守卫，但保留 `total_debit`
（人工核对扣费时需要看到钱确实扣了）。

**上游关系**：`src/vendor/` 整个模块是本地独有，上游没有对应实现，这次改动无融合风险。
但注意第 2 条移植的宽松解析是本地特有的保命逻辑，若上游日后自己做卖家对接，合并时不要被取代。

### 2026-08-10 接入第六家 kiro.red（flavor = `kirored`）

**背景**：kiro.red 与前五家协议**根本不同**，是首个不用静态 Key 的卖家。三个底层假设它全不满足：

| 维度 | 前五家 | kiro.red |
|---|---|---|
| 鉴权 | 静态 `X-API-Key` / `Bearer km_xxx` | email + 密码登录换 JWT，7 天过期，需缓存 |
| 请求 | 裸 JSON | 每个请求带 `X-Signature`（url+method+ts 双重 MD5）+ 时间戳头 |
| 响应 | 明文 JSON | `X-Signature-Status: 1` 时 body 是 AES-128-CBC 密文，key/iv 由请求签名派生 |
| 发货 | webhook 推 `new_keys_available` | **无 webhook**，下单即发货，卡密在订单详情 `cards[].content` |
| 下单 | 「提取 N 个 key」 | 商品（SKU + 积分）模型，先拉 products 选品再 `POST /user/order/create` |

**做的决策**：

1. **整套请求管线物理隔离在 `flavor_kirored.rs`（810 行），不复用 `client.rs` 的 `auth`/`parse`/`post_json`**。
   签名、AES 解密、登录换 token、进程级 token 缓存、选品、下单、查卡密全在这一个文件里。
   `client.rs` 只在 `purchase`/`stock`/`profile` 的 match 加一行 `Kirored => self.kirored_client().xxx()` 委托，
   底层方法一律不动。这是 CLAUDE.md 第二条（物理隔离）的直接应用 —— 严禁把签名/解密塞进 `client.rs` 的通用管线。
2. **token 缓存做成模块内进程级** `OnceLock<Mutex<HashMap>>`（按 `base_url\nemail` 做 key），
   **不侵入 `VendorService` 结构**。原因：service 层每次调用都 `self.client()` 新建无状态 client，
   若把 token 放 client 会每次重登。放模块级静态既避免改 service 结构，也天然跨调用共享。
3. **凭据复用 `api_key` 存 email，新增 `vendor_password` 字段**（单独成行、`#[serde(default)]`、放结构体末尾），
   `outbound_enabled()` 对 kirored 额外要求 password 非空。新增字段破坏了三处手工构造 `VendorConfig` 的地方
   （`to_vendor_config`、`client.rs`/`registry.rs` 测试的 `cfg`），已一并补 `vendor_password: String::new()`。
4. **能力集保守**：只开 `purchase_orders`（实际未做对账，走空分页），其余 `webhook_manage`/`redeem`/
   `my_keys`/`ledger`/`zoned_purchase`/`tiered_pricing` 全关。redeem/my_keys 站点其实有，但本次范围只做手动提取，
   未实现映射就关掉，与 client 层的 `unsupported`/空分页保持一致（避免面板给出点了报错的按钮）。
   改能力位时**同步改了 `local_tests` 里的断言**（本地特性的断言可改，上游测试不可改）。
5. **签名/解密用离线复算的确定性向量做单测**（`签名双重md5与前端一致` 等 10 个），锁死算法不跑偏。
   关键坑：签名的 `url` 必须是**完整路径 `/api/xxx`**（含前缀），用相对路径会被判「签名校验异常」。
6. **下单不依赖 create 响应体结构**：create 只取订单号，卡密统一走 `order/detail` 的 `cards[].content` 再拉。
   因为 create 的响应结构是从前端 JS 推断的、不确定，而 detail 已抓包验证。

**选品**：运行时拉 products，选 `latest_batch.health == good` 且积分最低者；无健康车报错不瞎买。
故意不校验 `purchasable`（库存快照滞后常为 false，健康度是更强信号）。

**上游关系**：同样是本地独有。若上游日后做卖家对接，几乎不可能撞上这套签名/解密逻辑，合并时整体保留。
唯一的融合点是 `protocol.rs` 的 `VendorFlavor` 枚举与 `config.rs` 的 `VendorConfig`（见第三节的约定）。

### 2026-08-10 接入第七家 kiro.ooo（flavor = `kiro-ooo`）

**背景**：与 `legacy` 同前缀（`/api/my/*`）同鉴权（`X-API-Key: usr-xxx`），但**字段语义不同**。
接入前用真实 Key 探过全部只读端点，差异是实测的而非照文档推断：

| 维度 | legacy | kiro.ooo |
|---|---|---|
| 余额 | `profile.remaining` | **`credits`**（且 `remaining` 恒为 0） |
| 提货路径 | `/api/my/purchase` | `/api/my/keys/claim` |
| 分区 | 下单传 `zone` | 不能选区，区域**逐 Key** 由卖家定 |
| 开号记录 | `/api/my/gen-logs` | 404 |
| `/api/status` | 无有用数据 | 有真实数据，但字段是 `uptime_secs` |

**做的决策**：

1. **必须独立 flavor，不能复用 `legacy`**。配成 `legacy` 不会 401/404（路径鉴权都一样），
   而是 `balance ← remaining` 取到 0 → 面板余额 0 → `decide_count` 恒算出 0 → **整家静默不可用**。
   这类「配错了但不报错」的坑是本次最该记住的一条。
2. **逐 Key 区域：只做全单同区，混区不管**（用户显式决定）。本家 `keys[]` 每张带 `region`
   （`us-east-1` / `eu-central-1`），而中立结构 `PurchaseResult` 只有一个 `zone`。
   **没有**给 `PurchasedKey` 加逐张区域 —— 那要改 `import_keys` 签名并动全部七家的构造点。
   改为复用既存的 `zone` 通道：全单同区就填进去（`import_purchased` 已有的 zone→`api_region`
   映射会写对），混区则留空退回默认区并 `WARN`。
   **已知代价**：混区单里非默认区的 Key 会打到错误的区域端点而失败，需人工改凭据 `apiRegion`。
   日后要修就是「给 `PurchasedKey` 加 `region` + `import_keys` 收 `Vec<KeyToImport>`」，别重新推导。
3. **`import_purchased` 的区域映射扩了一个分支**（含连字符视为完整 AWS 区域标识直接用）。
   这是唯一动到的共用代码。其余家只发 `us` / `eu` 两字母简码，走原分支，行为不变。
4. **`/api/status` 单独建 DTO 再映射进 `legacy::VendorSystemStatus`**，没给后者加
   `alias = "uptime_secs"`。那是上游文件，把本家形态混进去等于让同一个 DTO 有两个真相来源。
   本家独有的 `keys_alive` / `keys_suspect` / `auto_mode` 走它的 `extra` 透传字段。
5. **claim 走宽松解析**（与 `kiroapp-cc` / `drop` 同一道理，第三次用这个模式了）：
   2xx 即已扣积分，按结构硬解失败等于把付过费的 Key 扔掉。本家不确定性更大 ——
   文档示例脚本 `jq -r ".keys[]"` 暗示字符串数组，而 `/api/my/keys` 是对象数组，
   故 DTO 用 untagged 枚举吃下两种元素形态，外层再兜一层 `ksk_` 前缀降级扫描。
6. **`redeem` 开了，尽管文档端点表没列**。依据是 `GET /api/my/redeem` 返回 405 `allow: POST`，
   路由确实存在。响应形态未知处给足别名 —— 猜错只少显示一个到账数字，兑换本身幂等不受影响。
7. **flavor 别名容忍数错 o 的个数**（`kirooo` / `kirooooo` / `ooo` 都认）。这个域名极易写错，
   而拼错的 flavor 会直接报错拒启动。不能宽到 `kiro` —— 那会与 `kiroapp` 系混淆。

**未经实测、日后要补的两处**（已写进 `VENDOR.md`）：

- **webhook 载荷与事件名**。要在卖家侧配好地址才能收到，本次没动用户的 webhook 配置。
  事件名走 `flavor_kiroooo::normalize_event_type` 宽松归一化，候选取自本家
  `/api/my/notify/prefs` 的开关名（`on_key_new` / `on_key_dead` / `on_dispatch`）。
  **首次真实推送后核对日志**，落成 `unknown` 就补别名。故默认 `autoPurchase: false`。
  注意 `key_suspect`（疑似失效）**刻意不映射成 `all_keys_dead`** —— 那会在旧 Key 可能还活着时
  触发补货扣费，只当告警。
- **claim 响应确切形态**（会扣 45 积分，未触发）。宽松解析兜住。

**验证**：`cargo build` + `cargo test`（958 passed）+ `npx tsc --noEmit` 全过。
另外起了一个临时实例、用真实 Key 走完整代码路径验过只读接口：余额 45（取自 `credits`
而非 0 值的 `remaining`）、可提 1（受 `afford` 收敛，不是 `claimable` 的 2）、
`uptime_seconds` 1278（从 `uptime_secs` 映射）、流水的 `ref_id` 已并入备注、
密钥列表带正文。**未触发 claim**。

**上游关系**：本地独有。融合点同前六家：`VendorFlavor` 枚举、`VendorConfig`、
`client.rs` 的各个 `match self.flavor`。

## 三、需要「融合」而非取舍的点

`token_manager.rs` 的 `select_next_credential_excluding` / `acquire_context_impl` 是双方改动的
交汇处，历史上每次合并都冲突。当前形态：

- priority 分支排序是**三级**：发现档（Confirmed 优先，上游）→ 优先级层（双方）→ TTFT EWMA（本地）。
  上游原版只有前两级。上游若再加维度，按「加一个排序键」的方式并入，别重写整个 `min_by`。
- `acquire_context_impl` 参数是双方并集：`(model, group, excluded_ids, salvage, update_current)`。
  `update_current` 是上游给 Admin 只读查询用的，`excluded_ids`/`salvage` 是本地换号重试用的。
  写回 `current_id` 的条件是 `update_current && excluded_ids.is_empty()`。

### 本地偏离：网络错误不禁用凭据（provider.rs 发送失败分支）

上游在「凭据有专属代理 + 请求发送失败」时调用 `report_failure_for_request`，连续 3 次即
`TooManyFailures` 禁用。本地改为：API 路径只把该凭据加入本次请求的
`request_excluded_credentials`（有可切换目标时才加），MCP 路径仅打日志；两者都**不计
failure_count**。原因：`error sending request` 多为代理/网络抖动，不代表凭据坏了。
合并时若上游改动这两个分支，保住「不调 report_failure」这一点；
测试 `provider_network_error_tests.rs` 覆盖。

### 2026-07-29 合并上游 v0.7.4（403 自愈节流 + IDC relogin 凭据替换）

上游 `b7077b5`。7 处冲突，其中 5 处是「双方各自新增」（结构体字段、独立函数），全保留；
本地新增部分按第四节约定另起一块并加注释，不与上游字段交错。两处需要判断：

- **可用性判断抽取**：上游把 `select_next_credential_excluding` 的过滤条件抽成
  `entry_available_for_request`（disabled / throttled / 模型分组匹配 / `Unsupported` 过滤），
  取上游。但本地的 `excluded_ids` 与 RPM 滑动窗口**故意留在调用点**，不并入该 helper——
  helper 还被 `has_available_for_request`（判断「是否还有号可用」）复用，那里不该受
  单次换号重试的排除集与瞬时 RPM 影响，并进去会让「全灭」判定误报。
  本地原来在 `filter_map` 尾部用 `.then_some` 过滤 `Unsupported`，与上游放进 helper 语义等价，
  已删本地那行。
- **自愈重选的调用**：上游把内联的「全灭即全量重置」重写为受控 `try_self_heal`
  （冷却间隔 + 连续轮数上限 + 按模型隔离轮次 + 持久化 `last_self_heal_at`），取上游，
  本地内联版本整块作废。但上游自愈成功后重选走的是 `select_next_credential`
  ——那是 `#[cfg(test)]` 版本且不带排除集，本地改为 `select_next_credential_excluding(model,
  group, excluded_ids, salvage)`，否则自愈后会把刚失败的号重新选回来。上游若后续给
  `try_self_heal` 之后的重选加参数，以本地这行为准。

`reset_health` 是上游新增，只清失败/禁用/冷却 + `clear_self_heal_streak`，**不清**本地的
`ttft_ewma` / `recent_requests`：前者是性能估计（清了要重新探测），后者是 RPM 窗口
（清了等于绕过限速）。保持上游原样即可，不要顺手加。

验证：`cargo build` 通过，`cargo test` 693 passed，`npx tsc --noEmit` 无输出。
上游 `test_default_is_account_suspended` 等新测试原样保留、未改断言。

### 2026-09-08 Kiro 上游接口口径变更（UA 版本准入 + profileArn 必填）

来源不是 ZyphrZero，而是对照 `lucks-cloud/kiro-manager-lite` 的 v1.0.17 / 1.0.18 / 1.0.19。
Kiro 服务端在 2026-08 改了两处口径，**本地已按新口径改完，上游至今未跟**——这块是
「本地领先上游」，合并时冲突要取本地，别回退成上游版本。

**变更本身**（v1.0.17 实测，BuilderID 账号）：UA 里的客户端版本号被当作准入条件，
且 `profileArn` 从可选变为必填。两者是 AND 关系，只满足一个都不行：

| | 不带 profileArn | 带 profileArn |
|---|---|---|
| `KiroIDE-0.9.2` / sdk 1.0.0 | 403 not authorized | getUsageLimits 200 / ListAvailableModels **403** |
| `KiroIDE-0.12.155` / sdk 1.0.34 | 400 Invalid profileArn | 两个接口均 200 |

该门槛只作用于 BuilderID / IdC；Social（Github / Google）与 API Key 凭据两组 UA 都通，
所以升级前一直没暴露。

#### 五处本地偏离，逐条说明取舍

1. **版本对升到 `0.12.155` + `1.0.34`**（`kiro_version.rs`）。上游仍是 `USAGE_API_KIRO_VERSION
   = "0.9.2"`，且**没有** `USAGE_API_AWS_SDK_VERSION` 这个常量。两个常量必须成对升级并重新实测，
   混搭（新版本号 + 旧 SDK）未验证过。

2. **受限接口一律发 `streaming_profile_arn()`，不发 `effective_profile_arn()`**
   （`profile_arn_query` 签名从上游的 `Option<&str>` 改成 `&KiroCredentials`）。
   这**反转了上游的假设**：上游注释写「占位符对 IDE 有意义，对接口无意义」所以剥掉，
   而新口径下 BuilderID 恰恰要原样带占位符才回 200——它没有 profile 概念，
   `ListAvailableProfiles` 对它明确返回「不支持」，剥掉后候选里只剩「不带」，必然被拒。
   `effective_profile_arn()` 仍保留，但仅用于 MCP 的 `x-amzn-kiro-profile-arn` 头与导出凭据。

3. **合并 `9cde3a2` 时丢掉了上游的 `usage_api_attempts`**（上游 `20161ae` 引入的
   `区域 × (真实ARN, 不带ARN)` 矩阵）。**这是有意的**：该矩阵用 `effective_profile_arn()` 取 ARN，
   对 BuilderID 候选里只剩「不带」，在新口径下必然 400——即它的回退对 BuilderID 无效；
   而「不带」这条候选在 profileArn 已必填后只会换来 400。上游若日后改这块，
   先确认它是否已改用不剥占位符的取值，再决定取谁。

4. **IDE 类 UA 的版本号钉死，不跟随自动获取**（`IDE_UA_KIRO_VERSION` + `effective_ide`）。
   **这与上游 `kiro_version.rs` 的设计意图明确分歧**：上游那套 `spawn_refresher` /
   `METADATA_URL` 就是为了跟版，本地把它降级成「仅观测」——官方发版时只打一条日志提示
   钉死值已落后。理由是自动获取只给出 IDE 版本，拿不到它配套的 SDK 版本，跟版就会发出
   未验证的混搭；钉死还让所有部署的 UA 确定可复现，不会因官方发版而在无代码变更时改变行为。
   参照点：2026-09-08 官方 `currentRelease` 已是 `1.0.437`，本地仍发 `0.12.155`。
   `config.kiroVersion` 显式配置仍可覆盖，作为不改代码的逃生口。

5. **CLI 与 IDE 的版本语义解耦**（`cli.rs` 的 `AMAZON_Q_CLI_VERSION`）。
   `config.kiro_version` 的默认值 `2.3.0` 是**kiro-cli 的产品版本**（上游 `cfd132e` 随 CLI 端点
   引入时从 `0.11.107` 改的），但 IDE 端点和 Social 登录/刷新拿它当 `KiroIDE-<版本>` 用——
   不存在名为 `KiroIDE-2.3.0` 的发布，发出去即 403。现 CLI 的 `md/appVersion-` 用自己的常量，
   IDE 侧走 `effective_ide`（识别出「用户没配过」时落到钉死值）。
   修的四个 IDE UA 构造点：`ide.rs` 两处、`token_manager.rs` Social 刷新、`social.rs` Social 登录换 token
   （最后一处原先连自动获取都没走，直接发裸 config 值）。

#### 从 manager 侧**不要**抄的

- **Enterprise 兜底 ARN**。manager 的 `ENTERPRISE_FALLBACK`（`610548660232:profile/VNECVYCYYAWN`）
  属于另一个组织，v1.0.18 的 changelog 亲口承认它就是 `403 Invalid token` 的元凶，
  但只从用量链路撤了，写盘用的 `profileArnCandidates` 里至今还留着。
  本地 `default_profile_arn()` 只返回 Social ARN 或 BuilderID 占位符，**从不构造别家组织的 ARN**——
  抄过来等于引入 1.0.18 的 bug。
- **os / node 指纹取宿主真值**。manager 是单机桌面应用，取真值最自然；kiro.rs 是服务端代理，
  一个进程扛几十个凭据，取宿主真值的结果是 Docker 里全报 Linux，且几十个凭据 os/node 全同、
  只有 machineId 不同——那个组合本身就是特征。真要改，方向是按凭据派生（像 machineId 那样），
  不是取宿主真值。且 1.0.17 用排除法确认过版本号是唯一变量，这条不是 403 的成因。
- **UA 不带 machineId**。manager 是唯一不带的；Kiro-Go / kirogo-api / kiro-login-helper 三家全带
  `KiroIDE-<版本>-<machineId>`。本地带，保持。
- **api 段与 `m/` 标志不分链路**。manager 对用量 REST 复用了 streaming 口味的 UA。
  本地按链路分（流式 `codewhispererstreaming` + `m/E`，用量 `codewhispererruntime` + `m/N,E`），
  与 Kiro-Go 的 `buildStreamingHeaderValues` / `buildRuntimeHeaderValues` 一致，保持。

#### 无落点的部分

v1.0.19 的两条修复在 kiro.rs 没有对应物，不必跟进：控制面三接口
（`CreateApiKey` / `ListApiKeys` / `DeleteApiKey`，本地一个都没有，kiro.rs 只消费 API Key 作
Bearer token）、门户 `ProfileArn` cookie 注入（本地 `KIRO_PORTAL_URL` 只用于拼 OAuth `/signin` 跳转）。
v1.0.17 点名修的「添加账号验活传 undefined」也无对应物：本地 `add_credential` 只刷 token、不查用量。

#### 已知缺口（未修，需要时再评估）

Enterprise 凭据 + `ListAvailableProfiles` **瞬时失败**时，本地会带着 `fill_default_profile_arn`
写入的 BuilderID 占位符把该次请求发出去吃一个 403。因未标记「已尝试」，下次请求会重新解析，
**是自愈的，只损失一次请求**。v1.0.18 的做法是在同一次请求内逐个换候选 ARN。
本地已有 1.0.18 最要紧的那条判别（`is_no_profile_concept_response` 只认
`Builder ID is not supported for this operation` 这一种确定性否定，不用「非 200 一律当无 profile」
的粗口径，避免 Enterprise 在网络抖动后错用占位符），所以差距比看起来小。
若要补候选链，按第四节约定单独成文件，别内联进 `token_manager.rs`（6000+ 行，冲突重灾区）。

验证：`cargo build` 警告数维持基线 14，`cargo test` 1196 passed。
钉死语义有专门测试锁住（往全局缓存塞 `1.0.437` 后断言 UA 仍发钉死值），
IDE UA 断言同时校验版本号与 SDK 版本，防止只改一处。

### 合并 hank9999/kiro.rs（origin）：Opus 5 支持 + 质量门控 CI

`origin` 是 hank9999 的仓库（并非 ZyphrZero 上游），这次带来 `5ca5703`（Opus 5 支持）和
`e09625c`（`.github/workflows/quality-gates.yaml`）。

- `converter.rs` / `handlers.rs` / `README.md` 冲突区**全取本地**：本地早已支持 opus-5（还多
  opus-5.5 / fable-5），`/v1/models` 已让位给动态目录（见第一节），adaptive thinking 走
  `thinking_mode::backend_requires_adaptive_thinking`。对方的改动都是基于旧版逐版本 if-else
  和静态清单写的，取了反而是回退；`test_map_model_opus_5` 本地已有同名测试，取了会编译报重复定义。
- CI workflow 原样收下。注意其中 `cargo fmt --check` 与 `clippy -D warnings` 在本地代码上
  目前过不了（fmt 有 51 个文件差异，build 有 14 个警告），推 PR 到对方仓库时会红，
  本仓库自己的 Actions 是否启用另行决定。

验证：`cargo build` 警告数维持 14，`cargo test` 1246 passed。

### 合并 hank9999/kiro.rs（origin）：Fable 5.1 + tool_result 图片 + v2026.10.1

来自 `fcb6e7a`（Fable 5.1 / tool_result 图片）、`9741858`（Opus 5.5）、`9da05bc`（版本号）。

- `converter.rs` / `handlers.rs` / `README.md` 冲突区**全取本地**，理由同上一节：对方基于旧版逐版本
  if-else 写的，本地 `normalize_claude_model` 已能归一 `claude-fable-5-1` → `claude-fable-5.1`，
  tool_result 图片本地已有 `extract_kiro_image`（带去重），上游那版无去重，取了会回退。
  冲突区之外的自动合并残片需检查：`extract_tool_result_content` 尾部残留了上游的 `(text, images)`，已删。
- **本地补丁**：`get_context_window_size` 的 1M 列表此前只有 `claude-fable-5`，漏了 `claude-fable-5.1`，
  会让 5.1 的 usage 上报缩小 5 倍；已补，并加 `test_map_model_fable_5_1`。
- 上游 `test_map_model_sonnet/opus` 等断言被本地的更宽松版本取代（冲突取本地），未改上游断言语义。
- `Cargo.toml` / `Cargo.lock` 版本号：与 origin 保持一致，取 `2026.10.1`（本地原为 `0.8.0`）。
- **本地补丁**：`claude-sonnet-5.5` 的 1M 窗口兜底（上游尚无 Sonnet 5.5 映射，等上游实现后移除）；
  `get_context_window_size` 改为 sonnet / opus / fable / mythos 主版本 ≥ 5 自动 1M
  （`is_claude_5_plus_1m_family`），新小版本不必再逐个登记。haiku 不按主版本推断，仍默认 200k。
- 待决：`map_model("claude-fable-5")` 仍返回 `claude-fable-5`，而 Kiro 实测只认 `claude-fable-5.1`。

验证：`cargo build` 警告数维持 14，`cargo test` 1219 passed。

### 已整体移除的本地特性（冲突时不要恢复）

| 特性 | 移除提交 | 说明 |
|---|---|---|
| 健康联动 / 并发联动 | `64fca10` | `health_gate.rs` / `health_probe.rs` / `concurrency_gate.rs` / `concurrency_client.rs` |
| 流量入口 | 本次 | `traffic_ingress.rs`（RPM 容量闸门 + 手动开关，推送外部 `schedulable`），连带 `schedulable_client.rs`、`token_manager.available_rpm_total`、`TrafficIngressConfig` 与设置页分组 |

- 三者都已无调用方。`config.rs` 里保留了一条测试，确认存量 `config.json` 里残留的
  `healthGate` / `concurrencyGate` / `trafficIngress` 块会被静默忽略，不会因未知字段启动失败。
- 需要找回时从对应提交的父提交捞（流量入口从本次提交的父提交），别重写。
- 合并时若上游改动落在这几个文件上，直接取删除。

### 2026-11-16 合并上游 ZyphrZero v0.9.9（`c37fe5a`，169 个提交，基点 v0.8.0）

规模：36 个冲突文件。上游这一轮在调度、会话粘性、流式处理、缓存计量上都做了大改，
与本地并行实现撞上了好几处，下面是每处的取舍。

**用户拍板的两个决策**

1. **会话亲和：保留本地，上游粘性只留 trace 字段。**
   上游新增了自己的「会话粘性路由」（`src/kiro/session_affinity.rs` 绑定表、`/config/session-affinity`
   接口与设置页、`acquire_context_routed` / `bind_session`）。本地的亲和（RPM 放宽、触顶短等、溢出、
   `AtomicBool` 总开关）更完整，所以整套删掉上游的绑定表、接口与类型。
   为保住上游新增的链路页 / 命中统计，`RequestTracer` 在 finalize 时把本地 `affinity` 映射到上游 trace 列：
   hit→`HIT`、bind→`MISS_FIRST`、rebind/overflow→`MISS_UNAVAILABLE`、其余→`OFF`（`sticky_from_affinity`）。
   `TraceSink::on_route` 保留但无调用方。
2. **调度：保留本地 least-used，上游调度仅留元数据。**
   上游 balanced 改成 SWRR + `load_factor` 加权 + 在途并发避让。本地 balanced / priority 都按 success_count
   + 使用率 least-used（号池寿命，见记忆 `scheduling-least-used-intent`），所以：
   - `load_factor` 字段、Admin 接口、前端编辑 UI 保留，**调度不读它**；
   - `in_flight` / `current_weight` / `InFlightGuard` 不接入（`CallContext._in_flight` 与
     `KiroCallResult._in_flight` 恒为 `None`，仅为字段兼容；`InFlightGuard::new` 标了 `allow(dead_code)`）；
   - 上游依赖这些的测试已删：SWRR 分布 / 交错、`load_factor` 生效、balanced 随机均衡类
     （`balanced_*`、`test_balanced_mode_independent_per_group`、`switching_from_balanced_to_priority_*`）、
     在途并发类（含 `mcp_in_flight_guard_covers_response_body`）、粘性路由类。均衡类断言的恰好是
     「新凭据不独占 / 老凭据也分到流量」，与本地 least-used 意图相反，是明确的语义分歧，不是漏改。
   - `add_credential_warms_model_cache_*` 的末尾「随机选到新凭据」断言改为「预热后标为 Confirmed」。
   - **上游的分组级均衡覆盖与优先级反转**（`resolve_load_balancing_for_group`、`invert_priority`）已接进本地选号：
     `select_next_credential_excluding` 与 `acquire_context_impl` 用它取模式，
     `pick_by_discovery_priority_least_used` 多了 `invert_priority` 参数（用 `priority_key`）。

**让位给上游（冲突时直接取上游，勿恢复）**

| 领域 | 本地曾经的做法 | 现在 | 原因 |
|---|---|---|---|
| 上游错误帧暴露 | `StreamContext.upstream_error` / `mark_upstream_error` / `UpstreamEventError`，非流式与 websearch 里 `DecoderStopped` 专门处理 | 上游 `upstream_event_error` + `settlement.interrupt` + `StreamFailure`；websearch 用 `stream_error` | 上游重写了整个流式收尾，目标相同（不把截断响应记成 success） |
| `/cc/v1/messages` 缓冲流 | `BufferedStreamContext`（缓冲到流尾修正 `message_start.input_tokens`） | 直接走 `handle_stream_request` | 上游已移除缓冲路径（`14f9b6c`） |
| 本地 token 估算 | `count_content_block` / `count_json_value` | 上游 `count_content_block_tokens`（还计 thinking / image） | 上游是超集 |
| 缓存计量容量 | 默认 1M 条（`1ea5b0a`） | 上游默认 262144，`config.json` 的 `cacheMeteringCapacity` 或环境变量 `KIRO_RS_CACHE_CAPACITY` 可调（1024 ~ 8388608，启动时生效） | 上游改成可配置，压测要更大值请在配置里设 |
| HTTP Client | `build_streaming_client` + 固定读超时 | 上游 `build_client_with_timeouts`（`upstreamConnect/Read/TotalTimeoutSecs` 可配） | 同上 |
| Opus 订阅闸门 | `credential_matches_request` 里 `supports_opus()` | 删除，只剩分组匹配 | 上游 `59b6d48` |
| `usage_api_attempts` 矩阵 | 本地早已丢弃（2026-09-08 一节） | 依然丢弃，用量接口只加 `api_domain.management_host(region)` | 上游仍用 `effective_profile_arn`，BuilderID 在新口径下必然被拒 |

**本地独有、这次保住的**

- `http_client::build_client` 仍统一带 50s 建连超时（上游没有）。
- `credential_matches_request_local`（速刷号小模型闸门）、速刷号 / 短速刷 / 原号 429 重试、凭据 `credit_limit`、
  `alive_duration_secs`、卖家 / vendor 全套、`recent_spend`、TTFT EWMA、思考观测、effort 记录、
  `UsageRecordHook.tracer`（web_search 补 trace）。
- 429 路径组合：用户级 429（`USER_REQUEST_RATE_EXCEEDED`）**先**走本地的「亲和原号重试 → 速刷号原号重试 → 临时排除换号」，
  剩下的（账号级风控等）再进上游的 `ModelApi429Action` 分流。本地 RPM 限流错误改用上游的
  `UpstreamRateLimitError::local_rpm_limit`（标成本地限流，trace 不记成上游 429）。
- 只剩「被限流冷却」的凭据时，`acquire_context_impl` 回 429 + Retry-After（上游语义），不再报「所有凭据已禁用」。
- `converter.rs` 的 reasoning 键名判定：本地 `ReasoningFieldStyle` 保留，吸收了 grok-4.7（走 `reasoning` 键，
  `max` 映射为 `xhigh`）与 haiku-5；上游的 `model_supports_native_reasoning` 保留为
  `model_reasoning_field_style(..).is_some()` 的薄包装。`is_claude_5_plus_1m_family` 继续作为
  上游窗口清单的补充（覆盖 fable-5.1 等未登记小版本）。
- `IdeEndpoint::LegacyQ` 的 host 改为 `ctx.runtime_host()`，跟随上游的 apiDomain 热切换；
  `Runtime` / `CodeWhisperer` 仍是固定主机（短速刷随机端点用）。
- `main.rs`：`AdminService` 仍在顶层构建，新增 `.with_quota_alerts` / `.with_cache_meter` / `.with_custom_headers`。

**已知行为变化 / 遗留**

- **TTFT 口径变了**：上游把 `first_token_ms` 改成「首个可发送内容」（`mark_first_content`），不再是首个上游 chunk。
  本地 TTFT EWMA 读的就是它，带思考的请求会偏大。这是上游设计，未保留旧口径。
- `gateway_reuses_upstream_connection` 在**上游原样代码**上也失败（服务端回 `connection: close`，3 次请求 3 条连接），
  与本次合并无关，本机环境问题，未处理。
- 版本号保持本地 `2026.10.1`（上游 `0.9.9`）。上游在线更新按版本比较，二者格式不同，别指望对齐。
- 上游 `usage_api_attempts` / `is_builder_id_unsupported` / `should_retry_usage_api_without_profile_arn` 的测试因函数不存在而未带入；
  `test_usage_rest_urls_omit_builder_id_placeholder` 是上游测试，断言与本地「BuilderID 必须带占位符」相反，取本地。

### 2026-11-16 拉取 mine/master（与上面的上游合并并行开发的提交）

- **thinking 解析：用 mine 的多段规则（用户拍板）。** 上游 M1 是「只有回复开头的 `<thinking>` 才是思考块」，
  mine 的 `cbd41cf` 是「一条回复内可有多段，第二段起也识别」。取 mine：流式去掉了 M1 的开头限制，
  `extract_thinking_from_complete_text` 返回交替片段 `Vec<(bool, String)>`（结束标签剥离沿用上游的
  `thinking_end_tag_strip_len`，保住上游 L1 的单个 `\n` 情形）。上游测试
  `fixresp_m1_literal_thinking_mid_text_stays_text` 断言的正是 M1，已删除；
  `fixresp_l1_single_newline_after_thinking_end` 只改了返回值形态的断言。
- Opus 订阅闸门：mine 的 `3663bf2` 与上游 `59b6d48` 殊途同归，取 mine 的注释与新增测试。
- 前端：保留上游 `AppLayout`，标签集合以 mine 为准（概览 / 凭据 / 请求日志 / KiroShop / 设置），
  分组 / 客户端 Key / 供应商收进设置页；供应商未处理角标挂在设置菜单与子菜单上。
  凭证卡指标区沿用合并后的「核心指标 + 本地扩展」两行，没有采用 mine 的 3×2 网格。
- 新模块 `src/kiroshop/`、`pick_random_proxy_url`（卖家入库随机代理）无冲突，原样带入。

### 2026-12-16 合并 zyphr/master v0.9.11（`01856e1`）

- 本地版本号沿用 `2026.10.1`。保留本地的会话亲和、调度和响应头超时。上游的账号级限流计数窗口与本地重试配置并存。
- 用量和模型列表沿用本地固定的 IDE / SDK 版本组合与 `profileArn` 规则。保留上游的版本过期诊断，不引入自动跟版和省略 ARN 的重试分支。相关测试沿用本地语义。
- 保留顶层共享的 `AdminService`。管理页和网关共享同一个拒答回退管理器。指定凭据的模型测试仍走 `call_api_pinned`，定向调用与 CreateResponse 回退均接入上游成本计量。
- 请求日志保留首段思考耗时和亲和结果，另存上游的思考一致性及回退字段。前端分别用 `thinkingDuration` 和 `thinking` 标识两列。
- 本机默认环境下，连接复用测试观测到 3 条连接。仅为测试命令设置 `NO_PROXY=localhost,127.0.0.1,::1` 和同值的 `no_proxy` 后，全量测试通过。

## 四、降低未来冲突的约定

1. **本地新增的 `use` 名字单独成行**，不要插进上游按字母排序的 `use {...}` 块中间。
   上游那些块每次增删都会重排，插在里面等于保证冲突。已按此整理 `admin/{service,handlers,router}.rs`。
2. **本地新增方法避免与上游可能的命名撞车**。这次 `AdminService::with_kiro_provider` 和
   `KiroProvider::token_manager` 双方各自加了同名方法，git 不视为冲突（不同位置），直到编译期才报
   duplicate definition。新增构造器/访问器时考虑加本地前缀。
3. **本地测试单独放**，别插进上游 `mod tests` 中间。上游测试保持原样不改动——它们是判断「我是否
   改变了上游意图」最快的探针。若某个上游测试必须改才能过，说明存在语义分歧，需要显式决策而非
   顺手改断言。
4. **勤拉上游**。这次 base 是 v0.7.2，本地 41 个提交 vs 上游 3 个，提交数比例越悬殊越难解。
5. **不要与上游并行实现同一件事**。判据：如果上游也在解决这个问题，就等上游的方案；本地只做上游
   明确不管的事（vendor 对接、本地运维便利接口）。第一节那几条全是违反此判据的代价。
6. **新增任何 Kiro 上游接口调用，默认带 `streaming_profile_arn()`**，不要用
   `effective_profile_arn()`（后者剥 BuilderID 占位符）。profileArn 在 Kiro 受限接口上已是必填，
   且 BuilderID 必须原样带占位符。这条规律被反复验证了四次：manager v1.0.17 在用量 / 模型列表 /
   对话三条链路上各踩一次，v1.0.19 又在控制面三接口上踩第四次——每次都是同一个原因，
   即沿用了「占位符对接口无意义」的旧假设。与其逐个记接口，不如记这条口径，它能覆盖还没出现的接口。
   例外只有 MCP 的 `x-amzn-kiro-profile-arn` 头和导出凭据（见第三节 2026-09-08 小节）。
7. **IDE 类 UA 的版本号不要改成跟随自动获取**。`kiro_version.rs` 的 `spawn_refresher` 现在只做观测，
   这是有意的（理由见第三节 2026-09-08 小节第 4 条）。版本号与 `USAGE_API_AWS_SDK_VERSION` 必须
   成对实测后一起改，`IDE_UA_KIRO_VERSION` 与 `USAGE_API_KIRO_VERSION` 同源、不得各自取值。
