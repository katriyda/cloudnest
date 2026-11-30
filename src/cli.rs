use crate::config::Config;
use crate::state::AppState;
use clap::{Parser, Subcommand};
use sqlx::sqlite::SqlitePoolOptions;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command as ProcessCommand;
use tracing_subscriber::EnvFilter;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const REPO: &str = "katriyda/cloudnest";
const SERVICE_NAME: &str = "cloudnest.service";
const SERVICE_FILE: &str = "/etc/systemd/system/cloudnest.service";
const INSTALL_DIR: &str = "/opt/cloudnest";

#[derive(Debug)]
pub struct CliError(pub String);

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for CliError {}

fn fail(message: impl Into<String>) -> Box<dyn std::error::Error + Send + Sync> {
    Box::new(CliError(message.into()))
}

type CliResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Parser)]
#[command(name = "cloudnest", version, about = "CloudNest - 简单可靠的个人网盘")]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    #[command(about = "启动 Web 服务")]
    Serve {
        #[arg(long, short = 'c', help = "配置文件路径")]
        config: Option<PathBuf>,
        #[arg(long, help = "覆盖监听地址，例如 0.0.0.0:8080")]
        listen: Option<String>,
        #[arg(long, help = "覆盖数据目录")]
        data_dir: Option<PathBuf>,
    },
    #[command(about = "显示版本")]
    Version,
    #[command(about = "显示运行状态")]
    Status {
        #[arg(long, short = 'c', help = "配置文件路径")]
        config: Option<PathBuf>,
    },
    #[command(about = "检查并更新到最新正式版本")]
    Update,
    #[command(about = "卸载程序（默认保留用户数据）")]
    Uninstall {
        #[arg(long, help = "同时删除配置、数据库和用户文件")]
        purge: bool,
        #[arg(long, help = "跳过删除数据的交互确认")]
        yes: bool,
    },
    #[command(about = "备份数据库和用户文件")]
    Backup {
        #[arg(long, short = 'o', help = "备份输出目录")]
        output: Option<PathBuf>,
        #[arg(long, short = 'c', help = "配置文件路径")]
        config: Option<PathBuf>,
    },
    #[command(about = "从备份恢复数据（需先停止服务）")]
    Restore {
        #[arg(long, help = "备份目录")]
        from: PathBuf,
        #[arg(long, help = "覆盖现有数据（会先移动到 .bak 目录）")]
        force: bool,
        #[arg(long, short = 'c', help = "配置文件路径")]
        config: Option<PathBuf>,
    },
}

fn default_config_path() -> PathBuf {
    std::env::var("CLOUDNEST_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/etc/cloudnest/config.toml"))
}

fn resolve_config(config: Option<PathBuf>) -> PathBuf {
    config.unwrap_or_else(default_config_path)
}

pub async fn run() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let cli = Cli::parse();
    match cli.command.unwrap_or(Command::Serve {
        config: None,
        listen: None,
        data_dir: None,
    }) {
        Command::Serve {
            config,
            listen,
            data_dir,
        } => serve(config, listen, data_dir).await,
        Command::Version => {
            println!("CloudNest cloudnest {VERSION}");
            Ok(())
        }
        Command::Status { config } => status(resolve_config(config)).await,
        Command::Update => update().await,
        Command::Uninstall { purge, yes } => uninstall(purge, yes),
        Command::Backup { output, config } => {
            let output = output.unwrap_or_else(|| PathBuf::from("./cloudnest-backup"));
            backup(resolve_config(config), output).await
        }
        Command::Restore {
            from,
            force,
            config,
        } => restore(resolve_config(config), from, force).await,
    }
}

async fn serve(
    config: Option<PathBuf>,
    listen: Option<String>,
    data_dir: Option<PathBuf>,
) -> CliResult<()> {
    let config_path = resolve_config(config);
    let mut cfg = Config::load(&config_path)?;
    if let Some(listen) = listen {
        cfg.listen = listen;
    }
    if let Some(data_dir) = data_dir {
        cfg.data_dir = data_dir;
    }
    cfg.normalize();

    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("info,tower_http=info")),
        )
        .init();

    tracing::info!(
        "CloudNest cloudnest {} 启动，配置 {}，数据目录 {}，监听 {}",
        VERSION,
        config_path.display(),
        cfg.data_dir.display(),
        cfg.listen
    );
    let state = AppState::with_config_file(cfg, config_path).await?;
    let cleanup_state = state.clone();
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(15 * 60));
        loop {
            ticker.tick().await;
            let cutoff = crate::util::now_ts() - 24 * 60 * 60;
            if let Err(err) = crate::storage::cleanup_stale_uploads(&cleanup_state, cutoff).await {
                tracing::warn!("清理未完成上传失败: {err}");
            }
        }
    });
    let listen = state.config().listen.clone();
    let listener = tokio::net::TcpListener::bind(&listen)
        .await
        .map_err(|e| fail(format!("无法监听 {listen}: {e}")))?;
    tracing::info!("服务已就绪：http://{listen}");
    let app = crate::routes::router(state.clone());
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .map_err(|e| fail(format!("服务异常退出: {e}")))?;
    state.pool.close().await;
    tracing::info!("服务已停止");
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            signal.recv().await;
        }
    };
    #[cfg(unix)]
    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
    #[cfg(not(unix))]
    ctrl_c.await;
}

async fn status(config_path: PathBuf) -> CliResult<()> {
    let config = Config::load(&config_path)?;
    println!("CloudNest cloudnest {VERSION}");
    println!("配置文件: {}", config_path.display());
    println!("监听地址: {}", config.listen);
    println!("数据目录: {}", config.data_dir.display());
    println!(
        "数据库:   {}",
        config.data_dir.join("cloudnest.db").display()
    );

    #[cfg(target_os = "linux")]
    {
        let state = ProcessCommand::new("systemctl")
            .args(["is-active", SERVICE_NAME])
            .output();
        match state {
            Ok(output) => println!(
                "服务状态: {}",
                String::from_utf8_lossy(&output.stdout).trim()
            ),
            Err(_) => println!("服务状态: 未知（systemd 不可用）"),
        }
    }
    #[cfg(not(target_os = "linux"))]
    println!("服务状态: 当前平台不支持 systemd");

    let db_path = config.data_dir.join("cloudnest.db");
    if db_path.exists() {
        if let Ok(pool) = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                sqlx::sqlite::SqliteConnectOptions::new()
                    .filename(&db_path)
                    .read_only(true),
            )
            .await
        {
            let users: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
                .fetch_one(&pool)
                .await
                .unwrap_or(0);
            let files: i64 =
                sqlx::query_scalar("SELECT COUNT(*) FROM files WHERE deleted_at IS NULL")
                    .fetch_one(&pool)
                    .await
                    .unwrap_or(0);
            let bytes: i64 = sqlx::query_scalar(
                "SELECT COALESCE(SUM(size), 0) FROM files WHERE deleted_at IS NULL AND is_dir = 0",
            )
            .fetch_one(&pool)
            .await
            .unwrap_or(0);
            println!("账户数量: {users}");
            println!("文件数量: {files}");
            println!("已用空间: {}", crate::util::human_size(bytes));
            pool.close().await;
        }
    } else {
        println!("数据库尚未初始化");
    }
    Ok(())
}

async fn update() -> CliResult<()> {
    if !cfg!(target_os = "linux") {
        return Err(fail("自动更新仅支持 Linux"));
    }
    println!("当前版本: {VERSION}");
    let service = crate::update::UpdateService::new();
    let release = service.latest().map_err(|e| fail(e.to_string()))?;
    println!("最新版本: {}", release.tag_name);
    if !crate::update::is_newer(&release.tag_name, VERSION) {
        println!("已经是最新版本。");
        return Ok(());
    }
    let asset_name = crate::update::release_asset_name().map_err(|e| fail(e.to_string()))?;
    let temp = tempfile::TempDir::new().map_err(|e| fail(format!("创建临时目录失败: {e}")))?;
    println!("下载 {asset_name} …");
    let staged = crate::update::stage_release(&release, temp.path(), &service.api_base())
        .map_err(|e| fail(e.to_string()))?;

    let config = Config::load(&default_config_path())?;
    if let Some(path) = crate::update::backup_database(&config.data_dir)
        .await
        .map_err(|e| fail(e.to_string()))?
    {
        println!("已备份数据库到 {}", path.display());
    }

    let previous = crate::update::replace_exe(&staged.path).map_err(|e| fail(e.to_string()))?;
    println!("正在替换程序文件 …");

    if Path::new(SERVICE_FILE).exists() {
        println!("正在重启 systemd 服务…");
        let restart = ProcessCommand::new("systemctl")
            .args(["restart", SERVICE_NAME])
            .status();
        if !matches!(restart, Ok(status) if status.success()) {
            let _ = crate::update::restore_previous(&previous);
            let _ = ProcessCommand::new("systemctl")
                .args(["restart", SERVICE_NAME])
                .status();
            return Err(fail("服务重启失败，已回滚到旧版本"));
        }
    }
    println!("更新完成：{}", release.tag_name);
    Ok(())
}

fn uninstall(purge: bool, yes: bool) -> CliResult<()> {
    if !cfg!(target_os = "linux") {
        return Err(fail("卸载命令仅支持 Linux"));
    }
    if purge && !yes {
        println!("警告：--purge 将永久删除配置文件、数据库和全部用户文件。");
        print!("请输入 yes 继续: ");
        use std::io::Write;
        std::io::stdout().flush().ok();
        let mut input = String::new();
        std::io::stdin().read_line(&mut input)?;
        if input.trim() != "yes" {
            return Err(fail("已取消卸载，未删除任何数据"));
        }
    }
    let _ = ProcessCommand::new("systemctl")
        .args(["stop", SERVICE_NAME])
        .status();
    let _ = ProcessCommand::new("systemctl")
        .args(["disable", SERVICE_NAME])
        .status();
    let _ = std::fs::remove_file(SERVICE_FILE);
    let _ = ProcessCommand::new("systemctl")
        .arg("daemon-reload")
        .status();
    let _ = std::fs::remove_dir_all(INSTALL_DIR);
    println!("已停止服务并移除程序文件。");
    if purge {
        let config = Config::load(&default_config_path())?;
        let _ = std::fs::remove_dir_all(&config.data_dir);
        let _ = std::fs::remove_dir_all("/etc/cloudnest");
        println!("已删除配置和用户数据。");
    } else {
        println!("用户数据库和文件已保留在 /var/lib/cloudnest（默认配置路径）。");
        println!("确认不再需要时可手动删除，或使用 cloudnest uninstall --purge。");
    }
    Ok(())
}

fn copy_dir_all(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let target = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_all(&entry.path(), &target)?;
        } else if ty.is_file() {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

async fn backup(config_path: PathBuf, output: PathBuf) -> CliResult<()> {
    let config = Config::load(&config_path)?;
    let db_path = config.data_dir.join("cloudnest.db");
    if !db_path.exists() {
        return Err(fail(format!("数据库不存在：{}", db_path.display())));
    }
    if output.exists() && std::fs::read_dir(&output)?.next().is_some() {
        return Err(fail(format!(
            "备份目录 {} 已存在且不为空",
            output.display()
        )));
    }
    std::fs::create_dir_all(&output)?;
    let snapshot = output.join("cloudnest.db");
    let escaped = snapshot
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('\'', "''");
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(sqlx::sqlite::SqliteConnectOptions::new().filename(&db_path))
        .await?;
    sqlx::query(sqlx::AssertSqlSafe(format!("VACUUM INTO '{escaped}'")))
        .execute(&pool)
        .await
        .map_err(|e| fail(format!("数据库快照失败: {e}")))?;
    pool.close().await;
    let files_src = config.data_dir.join("files");
    if files_src.exists() {
        copy_dir_all(&files_src, &output.join("files"))
            .map_err(|e| fail(format!("复制用户文件失败: {e}")))?;
    }
    let manifest = serde_json::json!({
        "app": "CloudNest",
        "version": VERSION,
        "created_at": chrono::Local::now().to_rfc3339(),
        "format": 1
    });
    std::fs::write(
        output.join("manifest.json"),
        serde_json::to_vec_pretty(&manifest)?,
    )?;
    println!("备份完成：{}", output.display());
    println!("提示：强烈建议在低峰期或停止服务后执行备份，以获得文件与数据库的完全一致快照。");
    Ok(())
}

async fn restore(config_path: PathBuf, from: PathBuf, force: bool) -> CliResult<()> {
    let config = Config::load(&config_path)?;
    let backup_db = from.join("cloudnest.db");
    let backup_files = from.join("files");
    if !backup_db.exists() || !backup_files.exists() {
        return Err(fail(format!(
            "{} 不是有效的备份目录（需要 cloudnest.db 和 files/）",
            from.display()
        )));
    }
    #[cfg(target_os = "linux")]
    {
        let active = ProcessCommand::new("systemctl")
            .args(["is-active", SERVICE_NAME])
            .output()
            .map(|out| String::from_utf8_lossy(&out.stdout).trim() == "active")
            .unwrap_or(false);
        if active {
            return Err(fail(
                "服务正在运行，请先执行 systemctl stop cloudnest.service",
            ));
        }
    }
    if config.data_dir.exists() && std::fs::read_dir(&config.data_dir)?.next().is_some() && !force {
        return Err(fail(format!(
            "数据目录 {} 已存在。确认要覆盖时请加 --force（现有数据会移动到 .bak 目录）",
            config.data_dir.display()
        )));
    }
    if config.data_dir.exists() && std::fs::read_dir(&config.data_dir)?.next().is_some() {
        let backup_old = config.data_dir.with_extension(format!(
            "bak-{}",
            chrono::Local::now().format("%Y%m%d%H%M%S")
        ));
        std::fs::rename(&config.data_dir, &backup_old)
            .map_err(|e| fail(format!("移动现有数据目录失败: {e}")))?;
        println!("现有数据已移动到 {}", backup_old.display());
    }
    std::fs::create_dir_all(&config.data_dir)?;
    std::fs::copy(&backup_db, config.data_dir.join("cloudnest.db"))?;
    copy_dir_all(&backup_files, &config.data_dir.join("files"))
        .map_err(|e| fail(format!("恢复用户文件失败: {e}")))?;
    for wal in ["cloudnest.db-wal", "cloudnest.db-shm"] {
        let _ = std::fs::remove_file(config.data_dir.join(wal));
    }
    #[cfg(target_os = "linux")]
    {
        let _ = ProcessCommand::new("chown")
            .args(["-R", "cloudnest:cloudnest"])
            .arg(&config.data_dir)
            .status();
    }
    println!("恢复完成：{}", config.data_dir.display());
    println!("现在可以启动服务：systemctl start cloudnest.service");
    Ok(())
}
