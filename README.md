# CloudNest

![CI](https://github.com/katriyda/cloudnest/actions/workflows/ci.yml/badge.svg) ![Release](https://img.shields.io/github/v/release/katriyda/cloudnest)

CloudNest 是一个轻量、可靠的个人云盘：单个静态二进制 + SQLite，提供 Web 文件管理、分享链接、多用户与配额管理，适合部署在家庭服务器、NAS 或小型 VPS 上自用。

- 项目主页 / 仓库：<https://github.com/katriyda/cloudnest>
- 许可证：MIT
- 版本：以 [Cargo.toml](Cargo.toml) 的 `version` 与 [Releases](https://github.com/katriyda/cloudnest/releases) 为准

## 功能

- **单二进制部署**：Rust 编写的服务端，无外部运行时依赖；Linux x86_64 / aarch64 静态构建。
- **界面技术**：Askama 服务端模板 + htmx 局部刷新 + Alpine.js 3.17.5（CSP 构建，不需要 `unsafe-eval`），浅色/深色主题与移动端抽屉导航。
- **文件管理**：上传、下载、新建文件夹、重命名、移动、删除；大文件自动分片上传并支持断点续传；支持列表/网格视图、按名称/大小/时间排序与搜索。
- **回收站**：删除的文件进入回收站，可查看并恢复，避免误删。
- **在线预览**：图片、视频、音频、文本等常见类型可直接预览。
- **分享链接**：为文件或文件夹创建公开分享链接，可设置访问密码、有效期与下载次数限制；设置次数上限时，下载与内联取用都计入次数，分享页改为显式下载（不自动预览）。
- **多用户与配额**：首次启动完成管理员初始化；管理员可管理用户与配额，用户可查看自己的空间用量。
- **安全基础**：Argon2 密码哈希、HttpOnly 会话 Cookie、CSRF 防护；HTTPS 场景可强制 Secure Cookie。
- **运维友好**：配置文件 + 环境变量覆盖、systemd 服务与日志、CLI 备份/恢复、SHA256 校验的发布产物。
- **网页设置与在线更新**：管理员可在「站点设置」直接修改可调配置（保存后大多立即生效，无需重启），并在「版本更新」中检查、一键安装新版本，程序自动重启。
- **MCP 服务端**：内置 `POST /mcp`（协议版本 `2026-07-28`），AI 客户端可用 Bearer 令牌浏览、读写文件并创建分享链接。

> 说明：功能说明与当前实现保持一致；如有差异以实际版本为准。

## 界面预览

### 文件管理
![文件列表](docs/screenshots/files-light.png)

### 网格视图
![网格视图](docs/screenshots/files-grid.png)

### 分享链接
![分享链接](docs/screenshots/shares-light.png)

### 访客分享页
![访客分享页](docs/screenshots/share-public.png)

### 用户与存储
![用户与存储](docs/screenshots/admin-light.png)

### 站点设置与版本更新
![站点设置](docs/screenshots/settings-light.png)

### 登录页
![登录页](docs/screenshots/login.png)

### 移动端
![移动端文件列表](docs/screenshots/mobile-files.png)

## 快速安装

支持 Linux x86_64 / aarch64，安装脚本需要 root 权限与 systemd。

### 方式一：一键安装（推荐）

```bash
curl -fsSL https://github.com/katriyda/cloudnest/releases/latest/download/install.sh | sudo bash
```

指定版本：

```bash
curl -fsSL https://github.com/katriyda/cloudnest/releases/latest/download/install.sh | \
  sudo env CLOUDNEST_VERSION='<版本号>' bash
```

`<版本号>` 取 Releases 页面上的版本（与 `Cargo.toml` 的 `version` 一致）。

安装完成后：

1. 编辑 `/etc/cloudnest/config.toml`，至少修改 `public_url` 与 `secure_cookies`；
2. 执行 `sudo systemctl restart cloudnest.service`；
3. 浏览器访问 `public_url`，完成管理员账号初始化。

### 方式二：使用发布包离线安装

```bash
curl -LO https://github.com/katriyda/cloudnest/releases/latest/download/cloudnest-linux-x86_64.tar.gz
curl -LO https://github.com/katriyda/cloudnest/releases/latest/download/SHA256SUMS
sha256sum -c SHA256SUMS --ignore-missing
tar -xzf cloudnest-linux-x86_64.tar.gz
sudo bash ./install.sh
```

aarch64 机器将文件名中的 `x86_64` 换成 `aarch64`。

### 安装脚本做了什么

安装脚本 [scripts/install.sh](scripts/install.sh) 会：

- 检测系统架构并从 GitHub Releases 下载对应架构的 tar.gz，使用 `.sha256` 或 `SHA256SUMS` 校验完整性；
- 创建系统用户 `cloudnest`，创建目录 `/opt/cloudnest`、`/etc/cloudnest`、`/var/lib/cloudnest`；
- 将二进制安装到 `/opt/cloudnest/cloudnest`，安装 systemd 服务 `/etc/systemd/system/cloudnest.service`；
- 复制配置示例 `/etc/cloudnest/config.toml`（已存在时不会覆盖），并执行 `systemctl enable --now cloudnest.service`。

安装脚本支持环境变量 `CLOUDNEST_VERSION`、`CLOUDNEST_REPO`，以及 `--version`、`--no-start` 参数。

## 配置

默认配置路径：`/etc/cloudnest/config.toml`。

```toml
listen = "0.0.0.0:8080"
data_dir = "/var/lib/cloudnest"
public_url = "https://cloud.example.com"
secure_cookies = true
max_upload_size_mb = 2048
default_quota_gb = 10
session_days = 30
```

| 字段 | 默认值 | 说明 |
| --- | --- | --- |
| `listen` | `0.0.0.0:8080` | HTTP 监听地址。同机反向代理时建议改为 `127.0.0.1:8080`。 |
| `data_dir` | `/var/lib/cloudnest` | 数据目录，存放 SQLite 数据库与用户文件。 |
| `public_url` | 空 | 对外访问地址，用于生成绝对链接与 Cookie 作用域。 |
| `secure_cookies` | `false` | 仅通过 HTTPS 发送会话 Cookie；`public_url` 为 https 时自动启用。 |
| `max_upload_size_mb` | `2048` | 源站单次请求体上限（MiB）；超过 16 MiB 的文件会自动走分片上传，不受此请求体上限约束。 |
| `default_quota_gb` | `10` | 新用户默认配额（GiB），0 表示不限。 |
| `session_days` | `30` | 登录会话有效期（天，1-365）。 |

环境变量 `CLOUDNEST_LISTEN`、`CLOUDNEST_DATA_DIR`、`CLOUDNEST_PUBLIC_URL` 可覆盖对应配置项，优先级高于配置文件。

### 网页设置（热更新）

管理员登录后访问「站点设置」（`/admin/settings`）即可修改 `public_url`、`secure_cookies`、`max_upload_size_mb`、`default_quota_gb` 与 `session_days`，保存后写入配置文件并立即生效：

| 字段 | 是否立即生效 |
| --- | --- |
| `public_url`、`secure_cookies`、`session_days` | 立即生效（影响新会话与新生成的分享链接） |
| `max_upload_size_mb`、`default_quota_gb` | 立即生效（影响之后的请求与新建账户） |
| `listen`、`data_dir` | 保存到文件，需重启服务后生效 |

> 网页保存会重写 `config.toml`，手工注释不会保留。被 `CLOUDNEST_*` 环境变量覆盖的字段以环境变量为准，页面会给出提示。
> 安装脚本已为服务用户开放配置目录与程序目录的写权限；如果自行加固了权限，网页保存/更新会提示无法写入，此时改回 CLI 或 root 操作即可。

完整示例见 [packaging/config.toml.example](packaging/config.toml.example)。

## 反向代理与 HTTPS

CloudNest 自身不处理 TLS，建议由 Caddy 或 Nginx 终止 HTTPS，并将请求转发到本机监听端口。此时请设置：

```toml
listen = "127.0.0.1:8080"
public_url = "https://cloud.example.com"
secure_cookies = true
```

### Caddy

```caddyfile
cloud.example.com {
    reverse_proxy 127.0.0.1:8080
}
```

### Nginx

```nginx
server {
    listen 443 ssl http2;
    server_name cloud.example.com;

    ssl_certificate     /etc/nginx/ssl/fullchain.pem;
    ssl_certificate_key /etc/nginx/ssl/privkey.pem;

    # 与 max_upload_size_mb 匹配，按需调大
    client_max_body_size 2g;

    location / {
        proxy_pass http://127.0.0.1:8080;
        proxy_http_version 1.1;
        proxy_set_header Host $host;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
        proxy_request_buffering off;
        proxy_read_timeout 3600s;
        proxy_send_timeout 3600s;
    }
}
```

### Cloudflare

Cloudflare 免费版把单个请求体限制为 100 MB，该限制在 Cloudflare 边缘生效，源站配置的 `max_upload_size_mb = 2048` 无法放宽它。CloudNest 前端对超过 16 MiB 的文件会自动改用分片上传：每片 4 MiB，逐片提交并支持断点续传，因此 100 MB 以上的文件无需升级套餐也能上传。分片接口同样要求登录会话、CSRF 校验与配额检查，单个文件的总大小受用户配额限制。

## systemd 管理

服务名称为 `cloudnest.service`（unit 文件 [packaging/cloudnest.service](packaging/cloudnest.service)）。

```bash
sudo systemctl status cloudnest.service
sudo systemctl restart cloudnest.service
sudo systemctl stop cloudnest.service
sudo systemctl disable --now cloudnest.service
```

## 日志

服务日志写入 journald：

```bash
sudo journalctl -u cloudnest.service -f
sudo journalctl -u cloudnest.service -n 200 --no-pager
sudo journalctl -u cloudnest.service --since "1 hour ago"
```

日志级别可通过 systemd 单元中的 `Environment=RUST_LOG=info` 调整（例如临时设置 `RUST_LOG=debug`）。

## CLI

```bash
cloudnest serve --config /etc/cloudnest/config.toml   # 启动服务（默认子命令）
cloudnest version                                     # 查看版本
cloudnest status                                      # 查看运行状态
cloudnest update                                      # 检查并更新
cloudnest uninstall                                   # 卸载程序与服务
cloudnest uninstall --purge                           # 同时删除配置与数据
cloudnest backup --output DIR                         # 备份到目录
cloudnest restore --from DIR                          # 从备份目录恢复
```

无子命令时默认执行 `serve`，并读取默认配置文件 `/etc/cloudnest/config.toml`。

## MCP（让 AI 操作云盘）

服务端内置 MCP（Model Context Protocol）端点，遵循 `2026-07-28` 版协议：无状态、单次 POST、单个 JSON 响应，不需要 `initialize` 握手与 `Mcp-Session-Id`，也不需要额外进程。

- 端点：`POST /mcp`
- 鉴权：`Authorization: Bearer <会话令牌>`，令牌就是网页登录后的 `cn_session` 值（有效期与配置项 `session_days` 一致）；端点只认 Bearer，不认 Cookie
- 工具：`list_files`、`read_file`、`write_file`、`create_folder`、`rename_path`、`move_path`、`delete_path`、`create_share`、`list_shares`、`usage`
- 边界：单次写入上限 512 KiB，`read_file` 默认 64 KiB、最多 256 KiB；图片、视频等二进制文件仍用网页预览与下载
- 安全：删除只会移入回收站；覆盖已有文件必须显式传 `overwrite=true`；跨站来源（`Origin` 与 `Host` 不符）一律拒绝

客户端配置示例（Claude Desktop、Claude Code、Cursor 等）：

```json
{
  "mcpServers": {
    "cloudnest": {
      "type": "http",
      "url": "https://drive.example.com/mcp",
      "headers": { "Authorization": "Bearer <cn_session 的值>" }
    }
  }
}
```

获取令牌：登录网页后在开发者工具里复制 `cn_session` Cookie 的值，或用 curl 登录后读取 `Set-Cookie`：

```bash
curl -s -D - -o /dev/null \
  -d 'username=admin&password=你的密码' \
  https://drive.example.com/login | grep -i set-cookie
```

> 令牌等价于一次登录会话：泄露等同于密码泄露。撤销方式是网页退出登录，或删除数据库中对应的 `sessions` 行。自托管场景下这里用静态 Bearer，未实现 OAuth。

## 备份与恢复

备份前建议停止服务，确保 SQLite 数据库与文件一致：

```bash
sudo systemctl stop cloudnest.service
sudo /opt/cloudnest/cloudnest backup --output /var/backups/cloudnest-$(date +%F)
sudo systemctl start cloudnest.service
```

恢复（服务需停止）：

```bash
sudo systemctl stop cloudnest.service
sudo /opt/cloudnest/cloudnest restore --from /var/backups/cloudnest-2026-01-01
sudo systemctl start cloudnest.service
```

备份目录包含数据与数据库，可能含敏感信息，请设置严格权限并异地保存。详见 [docs/DEPLOY.md](docs/DEPLOY.md)。

## 更新

推荐方式：备份后重新执行安装脚本，脚本会替换二进制、保留现有配置并重启服务。

```bash
sudo /opt/cloudnest/cloudnest backup --output /var/backups/cloudnest-$(date +%F)
curl -fsSL https://github.com/katriyda/cloudnest/releases/latest/download/install.sh | sudo bash
```

也可执行 `cloudnest update`。使用安装脚本部署的 Linux 实例还支持网页一键更新：管理员在「站点设置 → 版本更新」中先检查版本，再点击「立即更新」；程序会备份数据库、校验 SHA256、替换二进制并原地重启，更新期间连接会短暂中断。非 Linux 运行方式只能检查版本，请使用发布包或 CLI 升级。

升级后如新增配置项，请对照 [packaging/config.toml.example](packaging/config.toml.example) 检查 `/etc/cloudnest/config.toml`。

每次发布都会重新计算前端资源的内容哈希，页面引用 `/static/v/<version>/…` 且自身 `no-store`，因此升级后不会继续使用旧 CSS/JS。若个别机器仍显示旧界面，先强制刷新或清除该站点缓存；代理与 CDN 的处理方式见 [docs/DEPLOY.md](docs/DEPLOY.md#82-升级后前端资源与缓存)。

## 卸载

```bash
sudo /opt/cloudnest/cloudnest uninstall           # 移除服务与程序，保留配置和数据
sudo /opt/cloudnest/cloudnest uninstall --purge   # 同时删除配置与数据（不可恢复）
```

如 CLI 不可用，可手动执行：

```bash
sudo systemctl disable --now cloudnest.service
sudo rm -f /etc/systemd/system/cloudnest.service
sudo systemctl daemon-reload
sudo rm -rf /opt/cloudnest /etc/cloudnest
# 确认不再需要数据后再执行：
# sudo rm -rf /var/lib/cloudnest
sudo userdel cloudnest
```

## 从源码构建

Rust 工具链要求以 `Cargo.toml` 的 `rust-version` 为准，另需 SQLite 静态链接能力（sqlx 的 `sqlite` feature 使用 bundled libsqlite3-sys，无需系统 SQLite）。

CI 使用 stable 工具链；升级依赖后请核对实际 MSRV 并同步 `Cargo.toml` 的 `rust-version`，本文档不单独记录版本号。

Windows 上使用 `x86_64-pc-windows-gnu` 目标时，需要把 mingw-w64（或 llvm-mingw）的 `bin` 目录加入 `PATH`，否则 rustc 找不到 `dlltool`/`as`，会链接出启动即崩溃的可执行文件。

```bash
cargo build --release
cargo test
```

本地运行：

```bash
mkdir -p /tmp/cloudnest-data
cat > /tmp/cloudnest.toml <<'EOF'
listen = "127.0.0.1:8080"
data_dir = "/tmp/cloudnest-data"
secure_cookies = false
EOF
cargo run --release -- serve --config /tmp/cloudnest.toml
```

静态 musl 构建（与发布产物一致）：

```bash
rustup target add x86_64-unknown-linux-musl
cargo build --release --target x86_64-unknown-linux-musl
```

aarch64 交叉编译可使用 `cross`：

```bash
cargo install cross --locked
cross build --release --target aarch64-unknown-linux-musl
```

CI 与发布流程位于 [.github/workflows/ci.yml](.github/workflows/ci.yml) 与 [.github/workflows/release.yml](.github/workflows/release.yml)。

## 测试

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
```

网页端到端测试用真实 Chromium 走一遍界面功能（上传、分享、回收站、后台、移动端等）：

```bash
cargo build
cd tests/e2e
npm install
npx playwright install chromium
node ui.mjs
```

脚本会自己拉起临时实例（临时数据目录 + 随机端口），不会碰现有数据。CI 也会运行这套测试，详见 [tests/e2e/README.md](tests/e2e/README.md)。

## 目录结构

```text
build.rs                        编译期计算静态资源哈希、生成版本化地址
src/assets.rs                   静态资源清单、缓存头与旧地址跳转
scripts/install.sh              一键安装脚本
packaging/cloudnest.service     systemd 单元
packaging/config.toml.example   配置示例
.github/workflows/              CI 与发布流程
tests/e2e/                      网页端到端测试（Playwright）
docs/DEPLOY.md                  部署、升级、备份恢复与故障排查
docs/SECURITY.md                安全设计与加固说明
THIRD_PARTY_NOTICES.md         第三方软件许可声明
```

## 更多文档

- [docs/DEPLOY.md](docs/DEPLOY.md)：部署、升级、备份恢复、故障排查
- [docs/SECURITY.md](docs/SECURITY.md)：安全设计、加固清单与漏洞报告
- [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)：第三方软件许可（htmx 4 采用 0BSD、Alpine.js 3.17.5 CSP 构建采用 MIT，字体采用 SIL OFL 1.1）
- [packaging/cloudnest.service](packaging/cloudnest.service)：systemd 服务单元