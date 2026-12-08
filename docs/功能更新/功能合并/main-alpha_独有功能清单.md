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

- **状态**：开发中（2026-12-08），完成后补充文件和细节
- **背景**：Gemini Enterprise / Enterprise Plus 账号的企业模型（carbon、argon、neon 等）不在 Manager 使用的 `cloudcode-pa.googleapis.com` 上，而在 `businessaicode.googleapis.com`。官方 main 和 beta 都不支持
- **接口要点**（12-08 实测）：
  - 生成：`POST https://businessaicode.googleapis.com/v1beta/projects/{项目}/locations/global:streamGenerateContent?alt=sse&entitlement.userTier={套餐}`
  - 模型清单：`GET .../locations/global:fetchConfig?entitlement.userTier={套餐}`
  - 请求体是 Gemini 原生格式 `{model, contents, ...}`，不像 `v1internal` 那样包一层 `{project, request}`
  - 模型名要带思考档位后缀（`gemini-4-carbon-high` 可用，裸名 `gemini-4-carbon` 报 `MODEL_NOT_ALLOWED`）
  - Enterprise Plus 的套餐值是 `gcp-ge-plus-tier`
  - 账号用"个人版"OAuth 客户端（`antigravity_enterprise`）拿到的 token 就能调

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
head -5 AGENTS.md | grep -c 'GravitexAI 二开版'                         # 预期：1

# 编译与测试
npm run build
cd src-tauri && cargo test --lib modules::quota
```

1.2 完成后在这里补充对应的核对命令。
