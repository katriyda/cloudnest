# AGENTS.md

CloudNest：单二进制 + SQLite 的个人云盘。Rust（axum + askama）、htmx / Alpine.js、SQLx 迁移，MIT 许可。

## 约定

- **少写文档，专注功能**：文档只写使用者必须知道的（`README.md`）和部署运维（`docs/`）；实现细节、字段、命令以代码为准，不抄进文档。
- 不写注释：代码里不放 `//`、`///`、`//!`、`/* */`，HTML / CSS / JS / Shell 同样不加；语义靠命名与结构表达。
- 版本只改 `Cargo.toml` 的 `version`，并同步 `README.md` 的版本说明。
- 提交信息与文档用简体中文；不提交 `*.log`、`target/`、`.dev/`、`node_modules/`。

## 文件位置

- 根目录只放 Cargo 定义、`README.md`、`LICENSE`、第三方声明；日志、临时文件、备份不入根目录。
- `src/`：代码，HTTP 路由按功能放 `src/routes/`；`templates/`：模板；`static/`：前端资源。
- `migrations/`：SQL 迁移；`tests/`：集成测试 `integration.rs` 与网页端到端 `e2e/`。
- `packaging/`、`scripts/`：部署文件；`docs/`：部署与安全文档、截图。
- 运行时数据与日志放 `.dev/`，会话日志放 `.agents/`，两者都不入库。

## 构建与测试

- 工具链版本以 `Cargo.toml` 的 `rust-version` 为准，环境用 mise 管；本地起服务让 `data_dir` 指向 `.dev/`，`cargo run -- serve --config <配置>`。
- 静态资源由 `build.rs` 按内容哈希嵌入，页面引用 `/static/v/<version>/…`；新增资源要同时登记 `build.rs` 的 `ASSETS` 与 `src/assets.rs` 的 `Assets`。
- 改完跑 `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`；动前端再 `cargo build` 后跑 `tests/e2e`。
