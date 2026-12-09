# 2026-12-08 Gemini Enterprise 企业接口（BAIC）开发记录

## 一、问题

主人的 Google 账号（caihongzhan666，Gemini Enterprise Plus，项目 `test-prj-1-498807`）在官方 Antigravity 里能用 carbon、argon、neon，接到 Manager 后只有 hydrogen、flash 等免费档模型。

## 二、定位过程

| 步骤 | 结论 |
|---|---|
| 用账号 token 调 `cloudcode-pa` 的 `fetchAvailableModels`，分别带两个项目和不带项目 | 结果一样：21 个模型，carbon / neon / claude 全部是 `-disabled` |
| 调 `cloudcode-pa` 的 `loadCodeAssist`，按 Gemini CLI 的写法带项目 | `currentTier=free-tier`，项目被强制为 `aicode-consumers`。`cloudcode-pa` 就是把这个号当免费用户 |
| 看主人 Mac 上官方 agy 客户端日志（`~/.gemini/antigravity/log/`） | 官方调企业模型走的是 `businessaicode.googleapis.com/v1beta/projects/test-prj-1-498807/locations/global:streamGenerateContent?entitlement.userTier=gcp-ge-plus-tier` |
| 用 Manager 里同一个 token 调这个接口 | 带档位后缀的模型名能通，carbon / argon / neon 都返回正常结果 |
| 看官方语言服务的二进制字符串 | 官方也是"把企业接口的响应转换成 cloudcode 格式再交给上层"；套餐值通过 `ManagementService/FetchLicenseLocations` 获取 |

12-07 曾把问题判断成"等级字段解析错误"并提交了修复，那是错的，已在本次撤销（见防丢清单 1.1）。

## 三、企业接口要点（实测）

| 项 | 值 |
|---|---|
| 生成 | `POST .../projects/{项目}/locations/global:{generateContent\|streamGenerateContent}?[alt=sse&]entitlement.userTier={套餐}` |
| 模型清单 | `GET .../projects/{项目}/locations/global:fetchConfig?entitlement.userTier={套餐}`，`availableExperiences[].name` 是可调用的模型名 |
| 请求体 | Gemini 原生 `{model, contents, systemInstruction, tools, toolConfig, safetySettings, generationConfig, labels}` |
| 不接受的字段 | `sessionId`、`cachedContent`、`tools[].googleSearch`（400 Unknown name） |
| 响应 | Gemini 原生，没有 `response` 外层 |
| 模型名 | 带档位后缀，与 Manager 现有命名一致（`gemini-4-carbon-high`、`gemini-3.1-pro-low`、`gemini-3-pro-image`） |
| 鉴权 | 个人版 OAuth 客户端的 access token 即可，UA 用官方 Hub UA |

12-08 该账号管理员开放的 26 个模型：carbon / argon 各 low、medium、high；neon、hydrogen 含 xhigh；3.8 / 3.7 / 3.6-flash 各三档；3.1-pro low/high；3.5-flash-lite；3-pro-image。没有 claude。

## 四、实现

设计原则：新增文件放全部逻辑，官方文件只加调用点，配置不进官方数据结构。

| 文件 | 改动 |
|---|---|
| `src-tauri/src/proxy/upstream/business.rs` | **新增**。账号→企业配置映射（存 `business_routes.json`）、请求体改写、fetchConfig、管理接口、5 个单元测试 |
| `src-tauri/src/proxy/upstream/mod.rs` | 注册模块，1 行 |
| `src-tauri/src/proxy/upstream/client.rs` | `call_v1_internal_with_headers_inner`：官方信封定稿后改写请求体和查询串（9 行）；端点列表换成企业地址（5 行） |
| `src-tauri/src/modules/quota.rs` | `fetch_quota_with_cache` 开头：企业账号改从 fetchConfig 取模型，项目以企业配置为准（8 行） |
| `src-tauri/src/proxy/server.rs` | 注册管理接口路由（6 行） |

为什么配置不放进账号的 `TokenData`：token 刷新时官方代码会整个重建 `TokenData`（`modules/oauth.rs`、`proxy/token_manager.rs` 等多处），新字段会丢；要保住就得改好几处官方代码。单独一个文件最省事，合并官方也不冲突。

### 使用方法

**12-09 起界面操作即可**：添加账号 → OAuth 授权 → 个人账号，登录完成后打开账号详情：

- 同组织已经有号登记过项目：点"自动获取"，或在"GCP Project ID"框下拉选项目后保存
- 新组织的第一个号：手填项目 ID（官方 Antigravity 客户端账号页可见）后保存

保存时系统自动识别套餐（ultra / plus / standard）并开启企业接口；填的不是这个号的企业项目会报错且不保存。清空项目 ID 即关闭企业接口。

下面的手动接口仍然保留，用于指定套餐或排查：

```bash
# 开启（会先用账号 token 调 fetchConfig 校验，返回可用模型）
curl -X POST http://127.0.0.1:8045/api/accounts/<账号ID>/business-route \
  -H "Authorization: Bearer <WEB_PASSWORD>" -H "Content-Type: application/json" \
  -d '{"project":"test-prj-1-498807","tier":"gcp-ge-plus-tier"}'
# 刷新配额让模型清单生效
curl -X POST http://127.0.0.1:8045/api/accounts/refresh -H "Authorization: Bearer <WEB_PASSWORD>"
# 查看 / 关闭（project 传空即关闭）
curl http://127.0.0.1:8045/api/accounts/<账号ID>/business-route -H "Authorization: Bearer <WEB_PASSWORD>"
```

`tier` 不传默认 `gcp-ge-plus-tier`。

### 开发中踩到的坑

1. **旧配额分组导致 argon 被拦**：官方 `Account::update_quota` 在新配额不带分组时会保留旧分组（防止一次失败的刷新抹掉数据）。企业接口不返回分组，免费档时期留下的分组（只含 Hydrogen）一直存在，网关据此认为账号没有 argon 配额桶，返回 503。修法：开启企业接口时清掉一次旧分组（`business.rs` 的 `clear_cloudcode_quota_groups`），之后企业账号的刷新不会再产生分组
2. **3.6 / 3.7-flash 用不了是官方策略**：官方基线规则（`model_mapping.rs` 的 `is_model_compliant_with_baseline`）只保留 Flash 3.8 及以上，企业接口虽然开放了 3.6 / 3.7，网关会返回"模型不存在"。不改官方规则

### 已知限制

- 项目 ID 需要人填：`fetchLicenseLocations`（`GET v1beta/projects/{p}/locations/{l}:fetchLicenseLocations`）本身要求先给项目；Cloud Resource Manager 列项目被拦（OAuth 客户端项目未启用该 API）。套餐已能自动识别（12-09）
- 套餐不匹配时 fetchConfig 的返回：standard 403 "selected license is not valid"，ultra 400 invalid argument，项目不存在 403 permission denied
- `googleSearch` 工具会被去掉（企业接口不认），需要联网搜索的请求在企业账号上不会搜索
- `countTokens` 和后台摘要（`call_v1_internal_auxiliary`）仍走 `cloudcode-pa`
- 企业接口不返回剩余配额，模型一律按 100% 显示

## 五、验证（2026-12-08，服务器 47.84.191.22，走 nginx 80）

开启企业接口后：等级 ENTERPRISE，模型 26 个，旧配额分组已清空。

| 模型 | OpenAI `/v1/chat/completions` | Gemini `/v1beta/...:generateContent` |
|---|---|---|
| gemini-4-carbon | ✅ | ✅ |
| gemini-4-argon | ✅ | ✅ |
| gemini-4-neon | ✅ | ✅ |
| gemini-4-hydrogen | ✅ | ✅ |
| gemini-3.8-flash | ✅ | ✅ |
| gemini-3.5-flash-lite | ✅ | ✅ |
| gemini-3.1-pro | ✅ | ✅ |

- 流式：OpenAI SSE（carbon）、Gemini `streamGenerateContent`（argon）正常，最后一帧带用量
- 画图：`/v1/images/generations` + `gemini-3-pro-image` 返回图片
- 单元测试：`proxy::upstream::business` 5 个、`modules::quota` 15 个、`proxy::upstream::client` 118 个全过
- 回滚镜像：`antigravity-manager:alpha-20261207`
