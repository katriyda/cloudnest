# CloudNest

![CI](https://github.com/katriyda/cloudnest/actions/workflows/ci.yml/badge.svg) ![Release](https://img.shields.io/github/v/release/katriyda/cloudnest)

CloudNest 是一个给自己人用的个人云盘：一个程序文件加一个数据库文件，装完就能用。它适合放在家里的服务器、NAS 或者一台小型 VPS 上，存自己的照片和文档、给家人朋友开账号、把某个文件夹做成分享链接发出去。

不需要 Nginx 之外的额外组件，也没有外部数据库和常驻进程要维护；备份就是停服、拷一个目录。

- 项目主页 / 仓库：<https://github.com/katriyda/cloudnest>
- 许可证：MIT
- 版本以 Releases 页面与 [Cargo.toml](Cargo.toml) 的 `version` 为准

## 能做什么

- **存文件**：上传、下载、新建文件夹、重命名、移动、删除；列表与网格两种视图，可按名称、大小、时间排序和搜索。
- **大文件也不怕**：超大文件自动分片上传，断点续传，网络断了重来不用从头开始。
- **不误删**：删掉的东西先进回收站，随时翻回去恢复。
- **直接看**：图片、视频、音频、文本在线预览，不用先下载。
- **分享给别人**：文件或文件夹生成一条公开链接，可以设访问密码、有效期和下载次数上限。
- **多人共用**：管理员开账号、分配空间配额，每个人都能看到自己用了多少。
- **网页就能运维**：站点设置和版本更新都在后台点几下完成，不用登机器改文件。
- **给 AI 用**：内置 MCP 端点，AI 客户端拿着你发的令牌就能浏览、读写文件、创建分享。
- **界面舒服**：浅色/深色主题，手机上有单独的布局，日常当网盘用不别扭。

## 界面

### 文件管理

![文件列表](docs/screenshots/files-light.png)

### 网格视图

![网格视图](docs/screenshots/files-grid.png)

### 分享链接

![分享链接](docs/screenshots/shares-light.png)

### 访客看到的分享页

![访客分享页](docs/screenshots/share-public.png)

### 用户与存储

![用户与存储](docs/screenshots/admin-light.png)

### 站点设置

![站点设置](docs/screenshots/settings-light.png)

### 登录页

![登录页](docs/screenshots/login.png)

### 手机上的样子

![移动端文件列表](docs/screenshots/mobile-files.png)

## 安装

支持 Linux x86_64 / aarch64，需要 root 权限和 systemd：

```bash
curl -fsSL https://github.com/katriyda/cloudnest/releases/latest/download/install.sh | sudo bash
```

装完做三件事：

1. 编辑 `/etc/cloudnest/config.toml`，至少填上 `public_url`；走 HTTPS 就把 `secure_cookies` 设为 `true`；
2. `sudo systemctl restart cloudnest.service`；
3. 用浏览器打开 `public_url`，按页面提示创建管理员账号。

CloudNest 自己不处理 HTTPS，挂在 Caddy 或 Nginx 后面就好。离线安装、签名校验、反向代理配置、升级、备份恢复和排错都在 [docs/DEPLOY.md](docs/DEPLOY.md)。

## 配置

日常要动的字段就这几个，其余默认值一般不用管：

```toml
listen = "127.0.0.1:8080"
data_dir = "/var/lib/cloudnest"
public_url = "https://cloud.example.com"
secure_cookies = true
```

管理员也可以在网页「站点设置」里改，保存后大多数项目立即生效。全部字段见 [docs/DEPLOY.md](docs/DEPLOY.md) 与 [packaging/config.toml.example](packaging/config.toml.example)。

## 让 AI 接入

在网页的「AI 访问」页生成一个令牌，把下面这段加进 AI 客户端的配置里（Claude Desktop、Claude Code、Cursor 等）：

```json
{
  "mcpServers": {
    "cloudnest": {
      "type": "http",
      "url": "https://cloud.example.com/mcp",
      "headers": { "Authorization": "Bearer <令牌>" }
    }
  }
}
```

令牌等同于一次登录，可以随时在「AI 访问」页吊销。AI 能做哪些事、有哪些大小限制，以 `src/mcp.rs` 的当前实现为准。

## 更多文档

- [docs/DEPLOY.md](docs/DEPLOY.md)：安装、配置、反向代理、备份恢复、升级、卸载与故障排查
- [docs/SECURITY.md](docs/SECURITY.md)：安全设计、加固清单与漏洞报告
- [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)：第三方软件许可声明
- [AGENTS.md](AGENTS.md)：参与开发的约定与构建方式
