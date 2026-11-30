# AGENTS.md

CloudNest：单二进制 + SQLite 的个人云盘。Rust（axum + askama）、htmx / Alpine.js 前端、SQLx 迁移，MIT 许可。

## 文件位置规范

- 根目录只放 Cargo 定义、`README.md`、`LICENSE`、第三方声明；日志、临时文件、备份一律不入根目录。
- Rust 代码放 `src/`，HTTP 路由按功能放 `src/routes/`；模板放 `templates/`；前端资源放 `static/`（由 `build.rs` 指纹嵌入二进制）。
- SQL 迁移放 `migrations/`；测试放 `tests/`（集成测试 `integration.rs`、网页端到端 `e2e/`）。
- 部署文件放 `packaging/`、`scripts/`；文档与截图放 `docs/`。
- 本地日志与运行时数据放 `.dev/`，会话日志放 `.agents/`，两者都不入库。

## 项目约定

- 版本只改 `Cargo.toml` 的 `version`，并同步 README 与更新说明。
- 改完跑 `cargo fmt`、`cargo clippy -- -D warnings`、`cargo test`；动前端再跑 `tests/e2e`。
- 不写注释：代码里不放 `//`、`///`、`//!`、`/* */`，HTML / CSS / JS / Shell 同样不加注释；语义靠命名与结构表达，文档写进 `README.md` 或 `docs/`。
- 提交信息、README 与 `docs/` 文档用简体中文；不提交 `*.log`、`target/`、`.dev/`、`node_modules/`。
