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
| 同上 | 同函数，端点循环前 `candidate_endpoints` | 企业账号的端点列表换成企业地址 |
| `src-tauri/src/modules/quota.rs` | `fetch_quota_with_cache` 开头 | 企业账号走 `business::fetch_quota` 并提前返回 |
| `src-tauri/src/proxy/server.rs` | 管理路由，`project-id` 路由之后 | `/accounts/:accountId/business-route` |
| 同上 | `admin_update_account_project_id`、`admin_auto_fetch_account_project_id` 末尾 | 调 `sync_business_route`（12-09，填项目 ID 自动识别企业套餐） |
| `src-tauri/src/commands/mod.rs` | `update_account_project_id`、`auto_fetch_account_project_id` 末尾 | 同上，桌面版入口 |

- **自动识别（12-09）**：账号保存项目 ID 时，依次用 ultra / plus / standard 套餐调 fetchConfig，能拿到模型就自动开启企业接口并刷新配额；都失败就按普通号处理。Google 临时故障（5xx、网络错误）会重试，原本就是该项目的企业路由识别失败时保留不动
- **数据**：`~/.antigravity_tools/business_routes.json`（账号 ID → 项目、套餐）。不在官方账号结构里，token 刷新不会丢
- **合并注意**：官方如果重构 `call_v1_internal_with_headers_inner` 或 `fetch_quota_with_cache`，要把上面的调用点挪到新位置；如果官方自己支持了 businessaicode，评估后改用官方实现，删掉我们的模块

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
grep -c "sync_business_route" src-tauri/src/proxy/server.rs                        # 预期：3
grep -c "sync_business_route" src-tauri/src/commands/mod.rs                        # 预期：3
cd src-tauri && cargo test --lib proxy::upstream::business                         # 预期：6 passed
