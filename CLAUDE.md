# Antigravity-Manager（GravitexAI 二开版）

> 官方 [lbjlaq/Antigravity-Manager](https://github.com/lbjlaq/Antigravity-Manager) 的二开版，二开主线是 `main-alpha`。
> **必须持续跟进官方**（防封号、协议对齐），同时保住二开改动。流程和防丢清单在 `docs/功能更新/功能合并/`，合并前必读。
> 主人是 vibe coding，不看代码。遇到需要决策的地方用大白话 + 例子 + 推荐方案来问。

## 仓库与分支

| 位置 | 说明 |
|---|---|
| `~/gravitexSpace/api/Antigravity-Manager` | **二开主仓库**。`origin` = GravitexAI fork，`upstream` = 官方 |
| `~/gitHubspace/Antigravity-Manager` | 官方代码只读副本，研究用，不要改 |

- 提交信息按 `api/CLAUDE.md`：`feat:bingyu xxx` / `fix:bingyu. xxx` / `style:bingyu xxx`，不加署名
- 合并流程、铁律、构建部署：`docs/功能更新/功能合并/README.md`
- 二开改动清单和合并后核对命令：`docs/功能更新/功能合并/main-alpha_独有功能清单.md`
- 官方 main/beta 进度和待摘取提交：`docs/功能更新/功能合并/官方合并待办追踪.md`

## 项目是什么

把 Google 账号的 OAuth 登录变成标准 API（OpenAI / Gemini / Claude 协议）的 Rust 网关，有 Tauri 桌面版和 headless 服务端两种形态。Gravitex 拿它当内部 Gemini 渠道。

| 层 | 关键位置 |
|---|---|
| 前端 | `src/`（React），构建产物 `dist/`，Tauri 编译需要它 |
| 鉴权 | `src-tauri/src/proxy/middleware/auth.rs`：`/v1/*` 用 API_KEY，`/api/*` 管理接口用 WEB_PASSWORD |
| OAuth 客户端 | `src-tauri/src/modules/oauth.rs`：个人版 `antigravity_enterprise`、GCP 版 `antigravity_gcp` |
| 账号存储 | JSON 文件 `~/.antigravity_tools/accounts/{uuid}.json`（不在 SQLite） |
| 配额与等级 | `src-tauri/src/modules/quota.rs`（`loadCodeAssist`、`fetchAvailableModels`） |
| 模型路由 | `src-tauri/src/proxy/model_specs.rs`、`proxy/common/model_mapping.rs`、`proxy/common/model_gate.rs` |
| 上游请求 | `src-tauri/src/proxy/upstream/client.rs` |

## Google 的两套后端（最重要的背景）

| | `cloudcode-pa.googleapis.com/v1internal` | `businessaicode.googleapis.com/v1beta` |
|---|---|---|
| 谁在用 | Manager（官方版只支持这个） | 官方 Antigravity 客户端处理企业号时 |
| 对 Gemini Enterprise Plus 号 | 当成免费档：`currentTier=free-tier`，项目被强制为 `aicode-consumers`，carbon/neon/claude 标成 `-disabled` | 按企业套餐 `gcp-ge-plus-tier` 对待，carbon/argon/neon 可用 |

Manager 已支持企业接口（12-08 二开）：账号填上企业项目 ID 就自动识别套餐并开启（12-09），生成请求改走 `businessaicode`。用法和细节见防丢清单 1.2 及 `docs/功能更新/功能合并/20261208/`。

## 服务器（47.84.191.22）

- SSH：`ssh -i ~/gravitexSpace/_antigravity-manager.pem root@47.84.191.22`
- Docker 容器 `antigravity-manager`（8045）+ nginx 80 反代
- 数据：`/root/.antigravity_tools`（账号凭证，密码级资产）；部署前自动备份到 `/root/antigravity_backup_*.tar.gz`
- 账号：caihongzhan666@gmail.com，个人版客户端，项目 `test-prj-1-498807`
- 密钥：API_KEY=`sk-ag-8800a542ad71157c3ace09f6697d643f`，WEB_PASSWORD=`MdFS9t6QnnvFz1kNNmzmsbs-Ag`
- gravitex 专用 user token：`sk-b7f2ffef63294848a539011373d3d407`

```bash
# 管理接口（WEB_PASSWORD 鉴权）
curl -X POST http://127.0.0.1:8045/api/accounts/{id}/project-id -H "Authorization: Bearer <WEB_PW>" -d '{"project_id":"xxx"}'
curl -X POST http://127.0.0.1:8045/api/accounts/{id}/clear-forbidden -H "Authorization: Bearer <WEB_PW>"
curl -X POST http://127.0.0.1:8045/api/accounts/refresh -H "Authorization: Bearer <WEB_PW>"
curl -X POST http://127.0.0.1:8045/api/accounts/{id}/warmup -H "Authorization: Bearer <WEB_PW>"
# /internal/* 只认容器内回环地址，宿主机调会被拒
```

## 踩坑记录

1. **调 Google 内部接口要带官方 UA**（`antigravity/hub/<版本> (aidev_client; ...)`）。curl 默认 UA 会拿到"不支持的客户端"降级响应，内容和程序实际收到的不一样，排查时会被误导。
2. **查官方客户端实际怎么调的**：主人 Mac 上的官方 agy 日志在 `~/.gemini/antigravity/log/` 和 `daemon/`，grep 接口域名就能看到真实请求。企业接口就是这样找到的。
3. **zsh 里变量后面紧跟冒号要加花括号**：`"$M:generateContent"` 会被 zsh 当成变量修饰符吃掉一截，路径变成 `nerateContent` 看起来像 404。要写 `"${M}:generateContent"`。
4. **企业号用 GCP 客户端加会 403**（PERMISSION_DENIED），用个人版客户端加。
5. **OAuth state mismatch**：授权链接一次性，生成后不要再点生成、关弹窗或开第二个窗口。
6. **403 的三种情况**：`VALIDATION_REQUIRED` 要在浏览器点验证链接；`PERMISSION_DENIED` 是客户端或项目不对；真封号才走申诉。账号被 403 自动禁用后要 `clear-forbidden` 才回池。
7. **Docker Hub 镜像滞后于官方代码**，要用最新修复只能自己从源码构建。
8. **Mac 本地**：rust 和 cmake 已装（`/opt/homebrew/bin`）；`cargo test` 前先 `npm run build`。Mac 没有 Docker，镜像在服务器构建（BuildKit、buildx 已装，构建必须 `nohup`）。
9. **gravitex 侧**：token key 不能含 `-`（`auth.go` 按 `-` 切分只取第一段）；改了 tokens 表要删 Redis 的 `token:{hash}:data` 缓存；token 分组要在用户可用分组里。

## 待办

- [x] 开发企业接口（BAIC）出站路由（12-08 完成，见防丢清单 1.2）
- [ ] 摘取官方 beta 的防封号提交（待办追踪第二节 🔴）
- [x] gravitex 渠道 735 接入企业模型（12-09 共 8 个，用量对账通过）
- MySQL 支持：主人 12-07 决定暂不做。SQLite 只存日志、统计、令牌、IP 名单，账号在 JSON 文件里
