# gravitex 渠道接入（测试环境）

> 最后更新：2026-12-08

## 当前配置

| 项 | 值 |
|---|---|
| 渠道 | 735 `Antigravity-Manager-1208`，测试库 `gravitex_api_test` |
| 类型 | 24（Gemini）。渠道测试默认走 `/v1beta/...:generateContent`，客户端用 OpenAI 协议时走 `/v1/chat/completions`，两条都通 |
| Base URL | `http://47.84.191.22`（nginx 80） |
| 密钥 | Antigravity 的 user token `sk-b7f2ffef63294848a539011373d3d407`（用户名 gravitex，永不过期） |
| 分组 | `test,bingyu_vip` |
| 模型 | `gemini-4-carbon`、`gemini-4-argon`、`gemini-4-neon`、`gemini-4-hydrogen`、`gemini-3.8-flash`、`gemini-3.5-flash-lite`、`gemini-3.1-pro`、`gemini-3-pro-image` |
| 测试 token | gravitex token 1623 `sk-agtestA8f3d92b7e1c4m6n8p0q`（用户 666888，分组 bingyu_vip） |

## 走的是企业额度（12-08 起）

Manager 已为这个账号开启企业接口（`businessaicode`），所有生成请求都按 Gemini Enterprise Plus 走，不再吃免费 Starter 额度。

- 企业接口没有的模型（`gemini-3.1-flash-image`、`gemini-pro-orchestrator`）已从渠道移除，开启企业接口后它们会报错
- `gemini-3.1-pro` 12-09 加入，价格照生产库 `gemini-3.1-pro-preview` 的分档表达式（≤20 万：输入 $2 / 输出 $12 / 缓存读 $0.2；>20 万：$4 / $18 / $0.4）
- 改渠道模型必须同步 `abilities` 表（直接改 `channels.models` 不会自动同步，钉渠道 `-735` 测试会绕过它而掩盖问题）
- 3.6 / 3.7-flash 企业接口开放了，但 Manager 官方规则只保留 Flash 3.8 及以上，用不了

## 思考档位

渠道里只放不带后缀的模型名，由客户端决定思考深度（主人 12-08 选定"方案 A"）：

| 客户端怎么传 | 实际效果 |
|---|---|
| 不传 | Manager 默认：hydrogen 走 high 档，flash 走 tiered 档 |
| `reasoning_effort: "low"` 等 | Manager 按档位路由 |

思考产生的 token 计入 completion，按实际用量计费。

## 价格（测试库 options）

| 模型 | ModelRatio | CompletionRatio | CacheRatio |
|---|---|---|---|
| gemini-4-hydrogen 及其后缀、gemini-pro-orchestrator | 0.75 | 5 | 0.05 |
| gemini-4-carbon 及其后缀 | 2 | 5 | 0.05 |
| gemini-3.8-flash、gemini-3.8-flash-tiered | 0.375 | 5 | 0.1 |
| gemini-3.5-flash-lite | 0.15 | 8.33 | 0.1 |
| gemini-3.1-flash-image | 0.25 | 6 | 0.1 |

带后缀的变体价格继承基模型。carbon 的价格已配好，渠道接上企业接口后直接可用。

## 已验证

- 12-08 企业模型：渠道 735 上 carbon / argon / neon / hydrogen / 3.8-flash / 3.5-flash-lite，OpenAI 与 v1beta 两种协议各一单，12 单全部落账在渠道 735，quota 与 ratio 手算一致（carbon 38×2 + 125×2×5 = 1326）
- 端到端调用和计费落账：logs 表 `quota` 与 ratio 手算一致
- 思考 token 计入 completion，`reasoning_tokens` 正确回传
- gravitex 的 OpenAI 适配器会解析 `prompt_tokens_details.cached_tokens`（`relay/channel/openai/usage.go`）。缓存命中还没实测到大于 0 的情况

## 接入时踩过的坑

1. gravitex 的 token key 不能含 `-`：`middleware/auth.go` 按 `-` 切分只取第一段去查库
2. 直接改 tokens 表后要删 Redis 的 `token:{hash}:data`，否则读到旧缓存
3. token 的分组必须在用户的可用分组里，否则报 `Unauthorized to access group`
4. **测试时要钉住渠道**：`bingyu_vip` 分组里还有别的渠道提供同名模型且优先级更高，直接调用会被分到别的渠道。管理员 token 在 key 后加 `-735`（如 `sk-xxx-735`）可以强制走渠道 735
5. 渠道测试"测试所有模型"时，Antigravity `/v1/models` 列出的是静态目录，不代表账号真有；以实测通过为准

## 用量对账（12-09）

测试环境钉渠道 735，客户端收到的 usage、Manager `proxy_logs.db`、gravitex `logs` 三方逐单比对，25 单全部一致，扣费按价格手算全部吻合。

- 覆盖：非流式 15 单（7 个模型 × 2 协议 + 画图）；流式 OpenAI / v1beta；约 4 万 token 长输入；同一长输入重发；3.1-pro 17 万（低价档）与 23 万（高价档）
- 输出 token 含思考 token，两边口径一致
- 隐式缓存会生效：同一 4 万 token 输入第二次命中 32749，gravitex 按缓存价计费（3.1-pro 该单 14236，不命中约 43812）
- carbon / argon / neon / hydrogen 输入会多约 31 token，是 Manager 注入的系统提示词，两边记录一致
