# main-alpha 独有功能清单（防丢清单）

> **每次合并官方前必读，合完必核对。**
> 这里记录 main-alpha 相对官方的所有改动。官方合并时的冲突或自动合并都可能把它们改没。
> 每新增一个二开改动，都在这里补一条，并在第二节补一条核对命令。

---

## 零、当前基线

| 项 | 值 |
|---|---|
| 官方共同祖先 | `28c64889`（官方 v5.0.6，2026-12-06） |
| 最后更新 | 2026-12-08 |

---

## 一、改动清单

### 1.1 loadCodeAssist 的 `isDefault` 字段反序列化修复

- **文件**：`src-tauri/src/modules/quota.rs`，`struct Tier` 的 `is_default` 字段
- **改动**：加 `#[serde(rename = "isDefault")]`，并加测试 `test_tier_struct_deserializes_camel_case_is_default`
- **原因**：Google 返回驼峰 `isDefault`，官方结构体没写 rename，导致该字段永远是空值，按 `isDefault` 查找默认档位的分支永远不生效
- **合并注意**：官方 beta 的 `82c04e6a`（#4228）重写了这附近的等级推导逻辑。合并后先看官方有没有自己修掉这个 rename；修掉了就删我们的测试以官方为准，没修就保留这一行
- **说明**：这一条只修字段读取，不改等级判断。12-07 曾提交过一版"把 standard-tier 判成 ENTERPRISE"的改动，推理有误（standard-tier 只表示"可开通"，不代表已持有），已在 12-08 撤销，不要再加回来

### 1.2 Gemini Enterprise 企业接口（BAIC）出站路由

- **背景**：Gemini Enterprise / Enterprise Plus 账号的企业模型（carbon、argon、neon 等）不在 Manager 使用的 `cloudcode-pa.googleapis.com` 上，而在 `businessaicode.googleapis.com`。官方 main 和 beta 都不支持。定位和接口细节见 [20261208/企业接口BAIC开发记录.md](20261208/企业接口BAIC开发记录.md)
- **新增文件**：`src-tauri/src/proxy/upstream/business.rs`（全部逻辑和测试都在这里）
- **改动的官方文件**（合并冲突时只需保住这几处调用）：

| 文件 | 位置 | 改动 |
|---|---|---|
| `src-tauri/src/proxy/upstream/mod.rs` | 模块列表 | `pub mod business;` |
| `src-tauri/src/proxy/upstream/client.rs` | `call_v1_internal_with_headers_inner`，`finalize_request_body` 之后 | 取 `business_route`，改写 `query_string` 和请求体 |
| 同上 | 同函数，非成功响应最终返回前（"不可重试的错误或已是最后一个端点"） | 企业账号的 400 `Quota pool exhausted ... Resets in X` 经 `business::rewrite_quota_pool_exhausted` 改写成 429 `RESOURCE_EXHAUSTED`/`QUOTA_EXHAUSTED`（带 `quotaResetDelay`），走官方配额耗尽锁号、换号，全池不可用回 429 让 gravitex 换渠道（12-10，额度池用完时 746 把 400 直接甩给客户） |
| 同上 | 同一处（12-11 扩到 400 和 429） | 响应含 `Quota pool exhausted` 时 `tokio::spawn(business::on_quota_pool_exhausted)`：同项目账号全部系统停用（`toggle_proxy_status_with_intent(.., false)`），原因"企业周额度用完（项目 X），MM-DD HH:MM 重置后自动启用"，重置时刻存 `pool_exhausted.json` |
| `src-tauri/src/proxy/server.rs` | `AppState` 构建前 | `business::install_pool_recovery(token_manager)`：后台每分钟到点恢复（只恢复原因以"企业周额度用完"开头的号） |
| 同上 | 同函数，端点循环前 `candidate_endpoints` | 企业账号的端点列表换成企业地址 |
| `src-tauri/src/modules/quota.rs` | `fetch_quota_with_cache` 开头 | 企业账号走 `business::fetch_quota` 并提前返回 |
| `src-tauri/src/proxy/server.rs` | 管理路由，`project-id` 路由之后 | `/accounts/:accountId/business-route` |
| 同上 | `admin_update_account_project_id` | 保存前先 `business::apply_project`，不是企业项目返回 400 不保存 |
| 同上 | `admin_auto_fetch_account_project_id` | 整体替换为 `business::auto_detect_project`（不再调官方的，官方会返回 `aicode-consumers`） |
| 同上 | 管理路由 | `/business-projects`（下拉选项） |
| `src-tauri/src/commands/mod.rs` | `update_account_project_id`、`auto_fetch_account_project_id` | 同上，桌面版入口 |
| `src/components/accounts/AccountDetailsDialog.tsx` | 项目 ID 输入框 | `datalist` 下拉；`aicode-consumers` 显示为未设置 |
| `src/services/accountService.ts`、`src/utils/request.ts` | 末尾 / 命令映射 | `listBusinessProjects` → `GET /api/business-projects` |
| `src/stores/useAccountStore.ts` | `updateAccountProjectId`、`autoFetchAccountProjectId` | 成功后 `fetchAccounts(true)`，等级和模型立即刷新 |
| `src/locales/zh.json` | `project_id_hint`、`auto_fetch_failed` | 中文提示改成企业号用法 |

- **自动识别（12-09）**：保存项目 ID 时依次用 ultra / plus / standard 套餐调 fetchConfig，能拿到模型就开启企业接口并刷新配额；Google 明确拒绝则报错且不保存（避免被官方刷新改成 `aicode-consumers`）。Google 临时故障（5xx、网络错误）会重试，仍失败时原本就是该项目的企业路由保留不动
- **项目下拉与自动获取（12-09）**：Google 没有给这个 OAuth 客户端开放列项目的接口（Cloud Resource Manager 未启用、`fetchLicenseLocations` 要先给项目），所以下拉内容是 Manager 自己记住的、识别成功过的企业项目（`business_projects.json`，只增不减）。"自动获取"拿这些项目逐个试。新组织的第一个号仍需手填一次
- **数据**：`~/.antigravity_tools/business_routes.json`（账号 ID → 项目、套餐）。不在官方账号结构里，token 刷新不会丢
- **合并注意**：官方如果重构 `call_v1_internal_with_headers_inner` 或 `fetch_quota_with_cache`，要把上面的调用点挪到新位置；如果官方自己支持了 businessaicode，评估后改用官方实现，删掉我们的模块

### 1.2.1 界面修正（12-09，纯前端 + 一个响应字段）

| 文件 | 改动 | 原因 |
|---|---|---|
| `src-tauri/src/proxy/server.rs` | `AccountResponse` 加 `project_id` 字段，三处构造都带上 | 网页版 `/api/accounts` 不下发 token，账号详情拿不到项目 ID，自动获取/保存后框被清空 |
| `src/types/account.ts`、`AccountDetailsDialog.tsx` 的 `accountProjectId()`、`useAccountStore.ts` | 读 `token.project_id ?? project_id` | 同上 |
| `AccountDetailsDialog.tsx` | 下拉的 `useEffect` 必须在 `if (!account) return null` 之前 | 放在后面 hook 数量变化，打开详情页面崩溃跳回首页 |
| `AccountDetailsDialog.tsx` | 新增"可调用模型"汇总（按基础名分组，档位合并，被网关屏蔽的划线） | 主人要看号能调哪些模型 |
| `AccountDetailsDialog.tsx` 两处 `const label =` | 不用 `t(config.i18nKey)`，用 `config.label` | 官方多个模型共用 `proxy.model.flash_preview`，翻译后重名被去重，26 个模型只剩 5 个 |
| `src/components/dashboard/CurrentAccount.tsx` | 加 `enterprise` 徽标分支 | 官方漏了，企业号首页显示 FREE |
| `Navbar.tsx`、`Settings.tsx`、`App.tsx` | 注释掉 `/apikey-fun`（中转站）入口和路由 | alpha 不显示 APIKEY.FUN |
| `src/config/alpha.ts`（新增）+ `AccountSwitchMenu.tsx`、`AccountActionsModal.tsx`、`pages/Dashboard.tsx` | `SHOW_CLIENT_SWITCH = false`：切换按钮不渲染、账号操作总览去掉"客户端快速切换"、仪表盘去掉当前账号/最佳账号两张卡 | 客户端切换只对本机桌面客户端有用，服务端没意义（12-09） |
| `src/pages/UserToken.tsx` | 续期菜单加"永不过期" | 官方只有 1 天/1 周/1 月，点错续期后改不回永久；后端 `renew_token` 本来支持 `never`（12-09） |
| `src-tauri/src/proxy/middleware/monitor.rs` `collect_response_meta` / `attach_response_meta`；`payload_audit.rs` 简要模式保留 + `CORE_FIELD_ORDER` 置顶；`src/components/proxy/concisePayload.ts`、`StructuredPayloadView.tsx` | 流量日志响应存的是官方"简要版报文"（只有思考/正文/工具/用量），新增 `response_meta`：Gemini 的 modelVersion、responseId、finishReason 等，OpenAI 的 id、model、finish_reason，Claude 的 id、model、stop_reason；简要存储模式也保留并排在最前 | 日志详情看不到响应模型（12-09） |

### 1.2.2 Gemini 原生响应对齐官方字段（12-09，改官方文件）

- **背景**：Manager 的非流式请求实际是向上游发流式、再由 `collect_stream_to_json_with_anchor_and_count` 拼成一个 JSON。官方只收 `candidates` 和 `usageMetadata`，`modelVersion`、`responseId` 全丢；Gemini 把 `thoughtSignature` 放在最后一个空文本块上，官方合并普通文本时没把签名带过去，签名也丢。流式不受影响。官方 main / beta 都没修
- **改动**：`src-tauri/src/proxy/mappers/gemini/collector.rs` 三处 `[GravitexAI]`：收集顶层字段（除 candidates / usageMetadata 外原样保留，后到的覆盖）、合并普通文本时带上签名、拼装结果时写回顶层字段；新增测试 `test_collect_keeps_top_level_fields_and_trailing_signature`
- **候选级字段**：同一处还保留第一个候选的 `safetyRatings`、`citationMetadata`、`finishMessage`、`groundingMetadata`、`logprobsResult` 等（除 content / finishReason 外原样保留）；测试 `test_collect_keeps_candidate_level_fields`
- **思考文本按客户端要求下发**：Manager 出站总会打开 `includeThoughts`，官方 Gemini 只有客户端传 `includeThoughts: true` 才返回思考文本。`handlers/gemini.rs` 的 `client_hides_thoughts` + `mappers/gemini/streaming.rs` 的 `with_hide_thoughts` / `strip_thought_parts`：没要时去掉思考文本，带签名的思考块只留 `{"text":"","thoughtSignature":...}`；画图模型除外（Google 直连不传也返回思考块）。只影响 Gemini 原生接口，OpenAI / Claude 协议不变
- **对照方法**：服务器 `/root/cmp.py`，同一请求分别直连企业接口和走 Manager，按字段路径对比（6 个场景 × 流式/非流式）。12-09 结果：Manager 不丢任何字段；多出的只有 `index` 和非流式的 `thoughtSignature`（都是官方文档字段，企业接口非流式不给、流式给）
- **请求侧**：企业接口顶层只认 `model / contents / systemInstruction / tools / toolConfig / safetySettings / generationConfig / labels`，`serviceTier`、`store`、`cachedContent`、`cacheControl`、`continuationToken` 以及 `googleSearch / urlContext / codeExecution` 工具实测都是 400 Unknown name；`generationConfig` 全部参数原样透传（`responseLogprobs` 由上游报"不支持"）。注意请求日志里的 `upstream_request_body` 是精简版，没有 `labels` 不代表没发
- **说明**：`usageMetadata.trafficType` 是 Vertex 才有的字段，企业接口（businessaicode）上游本身就不返回，不是我们丢的
- **合并注意**：官方如果重写 collector，要确认这两个问题是否已修，没修就把三处挪过去

### 1.2.3 按用户 Token 的 ZDR（零数据留存，12-09）

- **效果**：开了 ZDR 的 Token，流量日志不存请求体、转出报文、响应正文和思考内容，只留时间、模型、状态、耗时、用量、账号、IP、日志 ID 和 `response_meta` 里的标识字段（modelVersion / responseId / finishReason / id / model 等，groundingMetadata 之类可能带内容的不留），响应体带 `"_zdr": true`；思考缓存只留内存、不写 `thinking_store.db`。开启时会把这个 Token 已有的日志正文（按 username 匹配）和思考缓存清掉，不可恢复
- **新增文件**：`src-tauri/src/proxy/zdr.rs`（名单、日志脱敏、思考缓存拦截、管理接口、测试）。名单存 `~/.antigravity_tools/zdr_tokens.json`，不改官方 `user_tokens` 表
- **改动的官方文件**：

| 文件 | 改动 |
|---|---|
| `src-tauri/src/proxy/mod.rs` | `pub mod zdr;` |
| `src-tauri/src/proxy/middleware/monitor.rs` | 4 处 `monitor.log_request(log)` 前加 `zdr::apply_to_log(&user_token_identity, &mut log)` |
| `src-tauri/src/modules/proxy_db.rs` | `save_thinking_record_with_anchor` 开头：`zdr::is_zdr_session_key` 命中直接返回（会话键前缀 = sha256(token_id) 前 16 位，与 `thinking_store::tenant_component` 一致） |
| `src-tauri/src/proxy/server.rs` | 路由 `GET /user-tokens/zdr`、`POST /user-tokens/:id/zdr` |
| `src/utils/request.ts` | `list_zdr_tokens`、`set_zdr_token` |
| `src/pages/UserToken.tsx` | 用户名旁 ZDR 徽标、操作列 ZDR 开关（开启前二次确认） |
| `src/components/proxy/StructuredPayloadView.tsx` | 响应带 `_zdr` 时显示"未记录内容"提示 |

- **合并注意**：官方若改了思考缓存的租户算法（`tenant_component`），`zdr::tenant_hash` 要跟着改，否则思考内容会照常落盘
- **验证（12-09）**：临时建两个 Token，一个开 ZDR：其日志无请求/转出报文、响应只有元数据，暗号文本搜不到，思考缓存 0 条；另一个照常记录、思考缓存 2 条；对它开 ZDR 后历史 2 条正文、2 条思考缓存被清空；不存在的 Token 返回 token not found。测试 Token 已删

### 1.2.4 企业项目周用量（12-10）

- **效果**：账号列表和卡片的原有配额条下面，多一行「企业周用量」。读的是控制台「编码工具 / Antigravity」那条项目共用周额度（美元、剩余比例、重置时间），不替换原来的 100% 条。桌面版和网页版都显示这一行
- **接口**：网页版 `GET /api/accounts/:id/enterprise-usage`。桌面版同一数据走命令 `get_enterprise_pool_usage`（`commands/mod.rs`，并在 `lib.rs` 的 `generate_handler` 里注册）。用账号自己的登录，请求头带 `X-Goog-User-Project` 指向企业项目。监控指标 `agentic_wtu_tier_enterprise_plus_pp_weekly_regional`（standard 套餐换 standard）。单位除以 500000 得到美元
- **代理**：监控请求走该账号绑定的代理（`http_client(Some(account_id))`）。不传账号时会从代理池另挑一个
- **缓存**：同一企业项目、同一套餐 60 秒内共用一次结果；同时进来的请求合并成一次。失败不缓存
- **文件**：`src-tauri/src/proxy/upstream/business.rs` 的 `fetch_pooled_usage`；`server.rs` 注册路由；`commands/mod.rs` 与 `lib.rs` 的桌面命令；前端 `EnterprisePoolUsage.tsx`
- **验证（12-10）**：账号 cxx15113062111@gmail.com 读到已用 83.45 / 上限 187.50 美元，剩余 55.5%，重置 2026-12-14 17:05。列表和卡片都显示在原配额条下面

### 1.2.4 对外报错精简（12-11）

- **背景**：官方报错在协议标准字段外附带 `gateway_error` / `upstream_error` / `is_server_error` 和中文诊断（如"【网关调度受限】网关本地账号池..."），经 gravitex 原样到最终用户
- **做法**：新增 `src-tauri/src/proxy/middleware/concise_error.rs`，挂在 AI 路由最外层（`server.rs` 里 `stage_trace_middleware` 之后，`middleware/mod.rs` 注册）。只改写带上述附件的 JSON 报错：保留各协议标准形状（Gemini `code/message/status`、OpenAI `message/type/param/code`、Claude `type:error`）；429、5xx、网关账号池状态给简短英文句子（OpenAI 429 的 code 统一 `rate_limit_exceeded`）；普通 4xx 保留标准 message（上游原文或 Claude 的 prompt is too long 归一化），是中文诊断时退回上游原文
- **不改官方**：`handlers/common.rs` 的 `build_dual_track_error` 和它的测试不动；monitor 在里层，Manager 流量日志仍记完整诊断
- **未覆盖**：流式 200 里的 SSE error 事件

### 1.2.5 企业号界面与日志默认值（12-11）

| 文件 | 改动 |
|---|---|
| `AccountTable.tsx`、`AccountCard.tsx` | 企业号不显示 cloudcode 的 Gemini 5H / 周配额条（企业接口不返回配额组，恒为 N/A），只留企业周用量条；操作列直接放"详情"按钮（`common.details`，占原切换按钮的位置） |
| `src-tauri/src/commands/user_token.rs` `create_user_token` | 新建 Token 后 `zdr::set_zdr(id, true)`，默认 ZDR |
| `src-tauri/src/proxy/config.rs` | `payload_storage_mode` 新增 `minimal` 并设为默认；`update_global_audit_config` 归一化时未知值落到 minimal |
| `src-tauri/src/proxy/monitor.rs` 入库前、`zdr.rs` `apply_minimal_storage` | minimal：不存请求和转出报文；成功响应只留 `response_meta` 标识（含新加的 `raw_usage` 上游原始用量）、`usage`、`_timing`；报错保留原报错 |
| `src-tauri/src/proxy/middleware/monitor.rs` `collect_response_meta` | 收集 `raw_usage`（Gemini usageMetadata / OpenAI、Claude usage，按键合并） |
| `ProxyMonitor.tsx`、`types/config.ts` | 存储模式下拉加"极简"并默认 |
| `ProxyPoolSettings.tsx` | 去掉 ProxyLane 广告横幅 |
| `pages/TokenStats.tsx` `DEFAULT_PRICING` | 去掉 gemini-pro-orchestrator；Gemini 价格按 gravitex 生产（ModelRatio×2 等）；`PRICING_STORAGE_KEY` 换成 `_v2026_12` 让旧缓存作废 |

服务器 12-11 已通过 `/api/config` 把现网存储模式从 simple 切到 minimal（旧配置文件里写死了 simple，改默认值不影响它）。

### 1.2.6 批量导入带项目、优先级方向反转、模型测试（12-12）

| 文件 | 改动 |
|---|---|
| `src-tauri/src/models/account.rs` `ImportAccountEntry` | 新增 `project_id`（别名 projectId）；`modules/account.rs` 里构造处补 `project_id: None` |
| `src-tauri/src/proxy/server.rs` `admin_batch_import_accounts` + `apply_imported_projects` | 导入后按 refresh_token 找回账号：带 project_id 走 `business::apply_project`，不带走 `auto_detect_project`；结果放进响应的 `project_summary` |
| `src-tauri/src/proxy/server.rs` `flip_priority` | 优先级对外"越大越优先"：`to_account_response` 和两处列表构造输出 `100 - 内部值`，`admin_update_account_priority` 存之前换回；官方测试 `account_priority_web_response_preserves_saved_and_default_values` 期望值改成换算后的 |
| `src/pages/Accounts.tsx` `parseImportEntries`、`types/account.ts` | 读 project_id，导入后提示项目设置结果 |
| `src/locales/zh.json`、`en.json` | `priority_hint` 改成越大越优先 |
| `src/components/accounts/AccountModelTestDialog.tsx`（新增）+ `AccountTable.tsx` / `AccountCard.tsx` | 操作列"测试"按钮，按模型调 `/api/proxy/test-model`（指定账号） |

### 1.2.7 账号管理对齐 new-api 渠道管理（12-12）

- **新增后端** `src-tauri/src/proxy/account_ops.rs`：测活记录（`account_health.json`）、批量测活、定时自动测活（连续失败停用、测通启用，原因前缀"自动测活失败"）、账号级限流（`account_limits.json`）；`server.rs` 启动时 `account_ops::install(token_manager, port)`，注册 5 个路由
- **改官方文件**：
  - `text_scheduler.rs` `try_acquire`、`acquire_retry_rpm_ticket`：`cfg = account_ops::apply_limit(self.config(), account_id)`
  - `token_manager.rs` `get_text_token_scoped`：`if !cfg.is_active() && !account_ops::has_any_limits()`（有账号单独限流时全局没开也走调度器）
- **新增前端**：`services/accountOps.ts`、`hooks/useAccountHealth.ts`（测活共享状态、停用原因分类）、`components/accounts/HealthSettingsDialog.tsx`、`components/token_stats/ProjectUsageCard.tsx`
- **改官方前端**：`pages/Accounts.tsx`（测活全部 / 自动测活设置 / 状态筛选 / 按组织分组 `renderGroupedTables` / 批量改优先级、设标签 / 分组时不分页）、`AccountTable.tsx`（最后使用下方测活结果、徽章下停用原因）、`AccountDetailsDialog.tsx`（账号限流区块）、`TokenStats.tsx`（按企业项目汇总卡片）
- **未做**：网格视图（AccountCard）还没显示测活结果和停用原因

### 1.2.8 行内改优先级/权重、账号权重调度、上号员角色（12-12）

- **账号权重**：`account_ops.rs` 的 `AccountLimit.weight`、`weight_of`、`weighted_index`；**改官方** `token_manager.rs` `select_with_p2c_for_model`：有号权重 ≠ 1 时在全部候选里按权重抽两个再走官方比较，否则保持官方等概率
- **上号员角色**：新增 `src-tauri/src/proxy/operator_role.rs`（`operator_auth.json` 多个上号员、白名单 `allowed`、`/config` 脱敏、`/whoami`、`/operators` 增删改）；**改官方** `middleware/auth.rs`：管理员密码不匹配时，若是上号员密码走 `operator_role::handle`
- **前端**：新增 `hooks/useRole.ts`、`hooks/useAccountLimits.ts`、`components/accounts/InlineEditBadge.tsx`、`components/settings/OperatorRoleCard.tsx`；改官方 `Navbar.tsx`（上号员只显示两个菜单并跳转）、`AccountTable.tsx` / `AccountCard.tsx`（优先级/权重徽章可点改、上号员隐藏停用/更多/删除/标签）、`Accounts.tsx`（上号员隐藏导出/预热/自动测活设置/批量操作）、`AccountDetailsDialog.tsx`（权重输入、上号员隐藏限流区）、`Settings.tsx`（账号页签顶部上号员管理卡片）；`Navbar.tsx` 右上角显示上号员名字
- 网格视图（AccountCard）补了测活结果和停用原因

### 1.3 仓库内文档（不进官方，合并一般不冲突）

| 文件 | 内容 |
|---|---|
| `CLAUDE.md` | 二开记忆体：仓库结构、部署、踩坑记录、待办 |
| `AGENTS.md` 开头的「GravitexAI 二开版特殊规则」块 | 二开规则，官方规范在其后保持原样。合并时如果官方改了 AGENTS.md，保留我们的开头块，其余取官方 |
| `docs/gravitex/` | 与 gravitex 平台对接的文档 |
| `docs/功能更新/功能合并/` | 本套合并文档 |

### 1.4 仓库外的部署资产（不在 git 里，服务器重装时要重建）

| 位置 | 内容 |
|---|---|
| 47.84.191.22 `/root/deploy-alpha.sh` | 一键部署+自检脚本 |
| 47.84.191.22 `/etc/docker/daemon.json` | `{"features":{"buildkit":true}}` |
| 47.84.191.22 `/usr/local/lib/docker/cli-plugins/docker-buildx` | buildx v0.39.1（dnf 没有这个包，从 GitHub 下载的二进制） |
| 47.84.191.22 `/etc/nginx/conf.d/antigravity.conf` | 80 端口反代，关闭缓冲以支持流式 |

> Dockerfile 我们没改，用的是官方的 `docker/Dockerfile.backend.localdist`。

---

## 二、合并后核对命令

在仓库根目录逐条执行，全部符合预期才算合并完成：

```bash
# 1.1 isDefault rename 还在（或官方已有等价修复）
grep -n 'rename = "isDefault"' src-tauri/src/modules/quota.rs          # 预期：1 行

# 1.1 不能出现 12-07 撤销掉的错误等级逻辑
grep -n 'extract_raw_tier\|is_non_free_named_tier' src-tauri/src/modules/quota.rs   # 预期：无输出

# 1.3 AGENTS.md 开头的二开规则块还在
head -5 AGENTS.md | grep -c 'GravitexAI 二开版'                         # 预期：≥ 1

# 编译与测试
npm run build
cd src-tauri && cargo test --lib modules::quota
```

# 1.2 企业接口的调用点都还在
grep -c "pub mod business" src-tauri/src/proxy/upstream/mod.rs                     # 预期：1
grep -c "business::route_for_request\|business_route" src-tauri/src/proxy/upstream/client.rs   # 预期：≥ 3
grep -c "business::route_for_account" src-tauri/src/modules/quota.rs               # 预期：1
grep -c "business-route" src-tauri/src/proxy/server.rs                             # 预期：1
grep -c "install_pool_recovery" src-tauri/src/proxy/server.rs                        # 预期：1
grep -c "on_quota_pool_exhausted" src-tauri/src/proxy/upstream/client.rs              # 预期：1
grep -c "apply_minimal_storage" src-tauri/src/proxy/monitor.rs                         # 预期：1
grep -c "zdr::set_zdr" src-tauri/src/commands/user_token.rs                         # 预期：1
grep -c "operator_role::handle" src-tauri/src/proxy/middleware/auth.rs                   # 预期：1
grep -c "account_ops::weighted_index" src-tauri/src/proxy/token_manager.rs              # 预期：2
grep -c "account_ops::install" src-tauri/src/proxy/server.rs                          # 预期：1
grep -c "account_ops::apply_limit" src-tauri/src/proxy/text_scheduler.rs               # 预期：2
grep -c "account_ops::has_any_limits" src-tauri/src/proxy/token_manager.rs             # 预期：1
grep -c "fn flip_priority\|apply_imported_projects" src-tauri/src/proxy/server.rs     # 预期：≥ 2
grep -c "project_id" src-tauri/src/models/account.rs                                  # 预期：≥ 1（ImportAccountEntry）
grep -c "concise_error_middleware" src-tauri/src/proxy/server.rs                     # 预期：1
grep -c "rewrite_quota_pool_exhausted" src-tauri/src/proxy/upstream/client.rs          # 预期：1
grep -c "business::apply_project\|business::auto_detect_project" src-tauri/src/proxy/server.rs    # 预期：2
grep -c "business::apply_project\|business::auto_detect_project" src-tauri/src/commands/mod.rs  # 预期：2
grep -c "business-projects" src-tauri/src/proxy/server.rs                          # 预期：1
grep -c "business-project-options" src/components/accounts/AccountDetailsDialog.tsx # 预期：2
grep -c "accountProjectId\|callableModelGroups" src/components/accounts/AccountDetailsDialog.tsx # 预期：≥ 4
grep -c "project_id: acc.token.project_id\|project_id: account.token.project_id" src-tauri/src/proxy/server.rs  # 预期：3
grep -c "tier === 'enterprise'" src/components/dashboard/CurrentAccount.tsx        # 预期：1
grep -c "^ *{ path: '/apikey-fun'" src/components/navbar/Navbar.tsx src/pages/Settings.tsx  # 预期：都是 0
grep -c "top_level_fields" src-tauri/src/proxy/mappers/gemini/collector.rs           # 预期：≥ 3
grep -c "candidate_fields" src-tauri/src/proxy/mappers/gemini/collector.rs           # 预期：≥ 3
grep -c "zdr::apply_to_log" src-tauri/src/proxy/middleware/monitor.rs              # 预期：4
grep -c "zdr::is_zdr_session_key" src-tauri/src/modules/proxy_db.rs               # 预期：1
cd src-tauri && cargo test --lib proxy::zdr && cd ..                              # 预期：2 passed
grep -c "collect_response_meta" src-tauri/src/proxy/middleware/monitor.rs  # 预期：≥ 4
grep -c "response_meta" src-tauri/src/proxy/payload_audit.rs src/components/proxy/concisePayload.ts  # 预期：各 ≥ 1
grep -c "SHOW_CLIENT_SWITCH" src/components/accounts/AccountSwitchMenu.tsx src/components/accounts/AccountActionsModal.tsx src/pages/Dashboard.tsx  # 预期：各 ≥ 1
grep -c "handleRenew(token.id, 'never')" src/pages/UserToken.tsx  # 预期：1
grep -c "with_hide_thoughts" src-tauri/src/proxy/handlers/gemini.rs src-tauri/src/proxy/mappers/gemini/streaming.rs  # 预期：各 1
cd src-tauri && cargo test --lib proxy::mappers::gemini::collector                # 预期：含 test_collect_keeps_top_level_fields_and_trailing_signature 全过
grep -c "fn get_enterprise_pool_usage" src-tauri/src/commands/mod.rs                 # 预期：1
grep -c "commands::get_enterprise_pool_usage" src-tauri/src/lib.rs                   # 预期：1
grep -c "http_client(Some(account_id))" src-tauri/src/proxy/upstream/business.rs    # 预期：1
cd src-tauri && cargo test --lib proxy::upstream::business                         # 预期：12 passed
