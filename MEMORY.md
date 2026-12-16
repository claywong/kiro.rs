# 项目实现记录

## 凭据元数据

- 凭据元数据使用可扩展对象 `metadata`，固定字段 `type` 只接受 `normal` 或 `boom`。
- 固定字段 `saleStatus` 表示账号在售状态，只接受 `not_for_sale`、`for_sale`、`sold`，
  旧凭据默认 `not_for_sale`；它和 `type` 都只做运营标记，不参与调度，批量编辑也应支持。
- 内置可选字段 `salePrice` 是非负数字，单位固定为 CNY；未设置时不展示，卡片按人民币
  格式显示，单个编辑和批量编辑都应支持设置或清除。
- 旧凭据或新增请求未携带 `metadata` 时，`metadata.type` 默认为 `normal`。
- 未识别的 metadata 扩展键必须在读取、Admin API 编辑和持久化过程中保留。
- `metadata.type` 当前仅用于运营标记，不参与优先级或负载均衡调度。
- metadata 字段定义使用标准 JSON Schema，保存于 `config.json` 的
  `credentialMetadataSchema`；设置页负责维护 key、值类型、默认值和枚举 value。
- 新增和编辑表单按 schema 动态渲染，后端按同一 schema 校验已登记字段，避免前后端规则漂移。
- 凭据卡片用两列表格、紧凑列表用单行摘要展示全部 metadata：优先使用字段 title
  和枚举 title，schema 外扩展字段回退显示原始 key，空值不占用卡片空间。
- Schema 字段可用 `x-css` 配置卡片值样式；前后端都必须拒绝外链、脚本表达式和
  会让内容脱离卡片边界的布局属性，避免自定义样式成为数据外传或界面劫持入口。

## Anthropic Prompt Cache 本地计量

- 本项目拿不到 Kiro 上游的真实 KV 张量缓存，只能在 provider 未返回精确 usage 时，
  按请求前缀模拟 Anthropic 的 `cache_creation_input_tokens` 与
  `cache_read_input_tokens`；该模拟不会降低上游推理成本。
- 只有顶层自动缓存或显式 block `cache_control` 才写入条目；自动断点落在最后一个
  合格 block，显式断点最多 4 个，读取从各断点回溯最多 20 个位置。
- 连续 `tool_use` 和连续 `tool_result` 块分别只占一个回溯位置；断点只匹配此前真实
  写入的前缀，不为未声明的中间 block 建条目。
- 每个条目独立保存 5 分钟或 1 小时 TTL，命中后按自身 TTL 续期；混用时 1 小时
  断点必须位于 5 分钟断点之前。
- 缓存键覆盖完整结构化 block 与模型配置，并遵守 tools -> system -> messages 的
  失效层级；`tool_choice` 和图片存在性只使 message 前缀失效。
- 本地条目按客户端 Key 与 session 组合隔离；共享系统 Key 缺少 session 时禁用模拟，
  避免跨用户虚假命中。
- 代表性三轮夹具的热缓存读取率约 88.21%，仅用于验证目标工作负载；不得随机或
  硬编码制造 75%～90% 命中率。
- 已知边界：尚未按模型执行 512～4096 token 的最小缓存阈值；并发请求中条目在
  上游响应开始前即可见；JSON 解析会规范化对象键序，无法复现原始线序变化导致的失效。

## 上游退化 stray token（call / count / card）

- 上游模型（Opus、Sonnet 均出现过）在长上下文退化时，会在工具调用前吐出单独一行的
  `call` / `count` / `card`。集合定义在 `stream.rs` 的 `STRAY_INVOKE_TOKENS`。
- 处理分两条路径：文本形式的 `<invoke>` 块由 `strip_trailing_stray_tokens` 剥掉尾部
  stray 行；结构化 `toolUseEvent` 路径（`process_tool_use`）不剥离，扣住的正文原样放出。
  所以结构化工具调用前的几行 `card` 会漏给客户端，这是已知缺口，不是解析错误。
- 复读熔断要求同一 token 连续独占一行达到 32 次（`REPEAT_GUARD_TRIP_THRESHOLD`）才触发，
  并以可重试的 `stream_interrupted` 结束本轮；少量重复（如 4 行）不会触发。
- 目前只对结构化 `tool_use` 前漏出的 stray 行打 `warn` 日志（关键字
  「结构化 tool_use 前检测到 stray token」，同一 `tool_use_id` 只记一次），不改输出。
- 日志只写 stdout，systemd 下进 journal，用 `sudo journalctl -u kiro-rs.service` 查；
  `config/traces.db` 只存状态与 token 数，不存正文，无法据此还原某条消息的输出。
- 未知上游事件类型落入 `Event::Unknown {}`，在流式与非流式路径都被静默丢弃，且不带事件名，
  排查「上游是否新增事件」时没有现成线索。
