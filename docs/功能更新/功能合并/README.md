# main-alpha 合并官方上游流程

> 每次把官方 [lbjlaq/Antigravity-Manager](https://github.com/lbjlaq/Antigravity-Manager) 的更新吸收进 GravitexAI 的 `main-alpha` 时用这套流程。
> 目标：**持续吸收官方的防封号、协议对齐和修复，同时不丢 main-alpha 的二开改动。**
>
> 配套文档：
> - [main-alpha_独有功能清单.md](main-alpha_独有功能清单.md)：防丢清单，合并前必读、合完必核对
> - [官方合并待办追踪.md](官方合并待办追踪.md)：活文档，记录官方 main/beta 走到哪、我们合到哪、哪些还没吸收
> - `YYYYMMDD/`：每次合并或二开一个目录，写当次的决策和验证记录

---

## 零、为什么必须持续跟官方

这个项目的本质是**冒充官方 Antigravity 客户端**去调 Google 内部接口。Google 会不断调整风控（客户端版本号、TLS 指纹、请求头、请求体字段），官方维护者跟得很紧。
我们落后太久的后果是**号被封或请求被拒**，不是少几个功能。所以：

- **防封类改动优先吸收**：Hub 版本号 / CL 编号、TLS 指纹、请求头、`requestType`、封号探针、提示词风控清理
- **协议对齐类次之**：新模型、新思考档位、新端点
- **UI 和桌面版功能最后**：我们跑的是 Docker headless，桌面托盘、开机自启这类可以不急

---

## 一、两条上游线

| 线 | 含义 | 我们的策略 |
|---|---|---|
| `upstream/main` | 官方稳定版，打 tag（如 `v5.0.6`） | **整体合并**。每次官方发正式版就合一次 |
| `upstream/beta` | 官方预览版，新修复先进这里 | **挑着摘**（cherry-pick）。只摘防封号和我们正好踩到的修复，其余等它进 main |

> 从 beta 摘过的提交，等官方把它合进 main 后再合 main 时会出现"重复改动"，一般能自动合并。如果冲突，以官方 main 的版本为准。

---

## 二、铁律

1. **合并在工作分支上做**：从 `main-alpha` 拉 `merge-upstream-YYYYMMDD`，合完、测完再合回 `main-alpha`。
2. **冲突文件只改冲突块**：不要 `git checkout --theirs/--ours` 整份取一侧。冲突文件里同时有冲突块和自动合并区，整份取一侧会丢掉另一侧的自动合并结果。误用了可以 `git checkout -m -- <file>` 恢复冲突状态重来。
3. **合并中途不用 `git stash`、不用 `commit --amend`**：两者都会破坏合并状态。
4. **冲突必须问主人**：涉及[防丢清单](main-alpha_独有功能清单.md)里条目的冲突，用大白话说明"官方改成了什么、我们原来是什么、各自的后果"，给出推荐，由主人决定。
5. **提交信息按 `api/CLAUDE.md` 规范**：`feat:bingyu xxx` / `fix:bingyu. xxx` / `style:bingyu xxx`，不加任何署名或其它文字。合并提交写 `feat:bingyu 合并官方 vX.Y.Z`。
6. **二开改动要小**：能新增文件就不改官方文件；必须改官方文件时只改必要的几行，并登记到防丢清单。改得越散，以后每次合并越痛。

---

## 三、合并步骤

### 3.1 看官方走到哪了

```bash
cd ~/gravitexSpace/api/Antigravity-Manager
git fetch upstream --tags
git rev-list --count main-alpha..upstream/main   # main 领先多少
git rev-list --count main-alpha..upstream/beta   # beta 领先多少
git log --oneline --no-merges main-alpha..upstream/main
```

把结果更新到 [官方合并待办追踪.md](官方合并待办追踪.md) 第一节。

### 3.2 合并 upstream/main

```bash
git switch -c merge-upstream-YYYYMMDD main-alpha
git merge upstream/main --no-ff --no-commit
git diff --name-only --diff-filter=U        # 冲突文件
```

逐个解决冲突，先对照防丢清单。

### 3.3 从 beta 摘单个提交

```bash
git cherry-pick -x <commit>     # -x 会在提交信息里记下原提交号，方便以后对账
```

摘了什么、为什么摘，记到待办追踪第二节。

### 3.4 验证（Mac 本地）

```bash
npm ci --legacy-peer-deps && npm run build          # Tauri 编译需要 dist/
cd src-tauri
cargo test --lib <改动模块>                          # 例：modules::quota
```

然后按[防丢清单](main-alpha_独有功能清单.md)第二节的核对命令逐条跑。

### 3.5 构建镜像与部署（服务器 47.84.191.22）

Mac 上没有 Docker，镜像在服务器构建。服务器已装好 BuildKit 和 buildx。

```bash
# Mac：打源码包（含 dist）
cd ~/gravitexSpace/api/Antigravity-Manager
tar czf /tmp/ag-src.tar.gz --exclude=node_modules --exclude=.git --exclude=src-tauri/target .
scp -i ~/gravitexSpace/_antigravity-manager.pem /tmp/ag-src.tar.gz root@47.84.191.22:/root/

# 服务器：解压并后台构建（必须 nohup，SSH 断开会杀掉前台构建）
cd /root/build-alpha && find . -mindepth 1 -maxdepth 1 ! -name '*.log' -exec rm -rf {} +
tar xzf /root/ag-src.tar.gz
nohup env DOCKER_BUILDKIT=1 docker build -t antigravity-manager:alpha \
  -f docker/Dockerfile.backend.localdist . > /root/build.log 2>&1 &
# 完成标志：build.log 里出现 "naming to docker.io/library/antigravity-manager:alpha done"

# 部署+自检：备份数据 → 换容器 → 刷配额 → 预热 → 端到端调用
bash /root/deploy-alpha.sh
```

依赖层有缓存时只重编主 crate，大约 5 分钟；依赖变了要 20～40 分钟。

### 3.6 合回 main-alpha 并留档

```bash
git switch main-alpha && git merge --no-ff merge-upstream-YYYYMMDD
```

在 `YYYYMMDD/` 写合并记录：官方合了哪些、冲突怎么解的、验证结果。更新防丢清单和待办追踪。

---

## 四、回滚

```bash
# 换回上一个能用的镜像（官方镜像或之前打的 tag）
docker stop antigravity-manager && docker rm antigravity-manager
docker run -d --name antigravity-manager --init --restart unless-stopped -p 8045:8045 \
  -e API_KEY=... -e WEB_PASSWORD=... -e ABV_MAX_BODY_SIZE=104857600 \
  -v /root/.antigravity_tools:/root/.antigravity_tools <镜像>
```

账号和配置在宿主机 `/root/.antigravity_tools`，换镜像不会丢。`deploy-alpha.sh` 每次部署前会把它打包备份到 `/root/antigravity_backup_MMDD_HHMM.tar.gz`。

> 建议每次部署成功后给镜像打一个日期 tag（`docker tag antigravity-manager:alpha antigravity-manager:alpha-YYYYMMDD`），回滚时直接用。
