//! MCP（Model Context Protocol）服务端，协议版本 2026-07-28。
//!
//! 这一版协议是无状态的：没有 `initialize` 握手、没有 `Mcp-Session-Id`，
//! 每个请求自带协议版本与客户端能力（`params._meta`），所以这里只需要一个
//! 纯函数式的 POST handler。服务端只用单个 JSON 响应，不实现 SSE 与长连接订阅。
//!
//! 鉴权用 `Authorization: Bearer <会话令牌>`（复用网页登录的 sessions 表），
//! 自托管场景不实现 OAuth。

use crate::auth;
use crate::error::AppError;
use crate::routes::shares;
use crate::state::AppState;
use crate::storage;
use crate::util;
use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use sqlx::Row;
use tokio::io::AsyncReadExt;

pub const PROTOCOL_VERSION: &str = "2026-07-28";

/// 单次写入的正文上限；请求体本身受 1 MiB 的通用限制约束。
const MAX_WRITE_BYTES: usize = 512 * 1024;
const READ_DEFAULT_BYTES: usize = 64 * 1024;
const READ_MAX_BYTES: usize = 256 * 1024;

const TOOL_NAMES: [&str; 10] = [
    "list_files",
    "read_file",
    "write_file",
    "create_folder",
    "rename_path",
    "move_path",
    "delete_path",
    "create_share",
    "list_shares",
    "usage",
];

struct Entry {
    id: i64,
    parent_id: i64,
    name: String,
    is_dir: bool,
    size: i64,
    mime: Option<String>,
    storage_key: Option<String>,
    updated_at: i64,
}

pub async fn handle(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    if !origin_allowed(&headers) {
        return json_body(
            StatusCode::FORBIDDEN,
            rpc_error(&Value::Null, -32000, "请求来源不被允许"),
        );
    }

    let user = match authenticate(&state, &headers).await {
        Ok(user) => user,
        Err(response) => return response,
    };

    let request: Value = match serde_json::from_slice(&body) {
        Ok(value) => value,
        Err(_) => {
            return json_body(
                StatusCode::BAD_REQUEST,
                rpc_error(&Value::Null, -32700, "请求体不是合法的 JSON"),
            );
        }
    };

    let id = request.get("id").cloned().unwrap_or(Value::Null);
    let Some(method) = request.get("method").and_then(Value::as_str) else {
        return json_body(
            StatusCode::BAD_REQUEST,
            rpc_error(&id, -32600, "缺少 method"),
        );
    };
    let params = request.get("params").cloned().unwrap_or_else(|| json!({}));

    // 本协议没有客户端通知；收到通知时只确认，不返回结果体。
    if id.is_null() {
        return StatusCode::ACCEPTED.into_response();
    }

    if let Some(response) = validate_headers(&headers, &id, method, &params) {
        return response;
    }

    match method {
        "server/discover" => json_body(StatusCode::OK, rpc_result(&id, discover())),
        "tools/list" => json_body(StatusCode::OK, rpc_result(&id, tools_list())),
        "tools/call" => call_tool(&state, &user, &headers, &id, &params).await,
        _ => json_body(
            StatusCode::NOT_FOUND,
            rpc_error(&id, -32601, "服务端没有实现这个方法"),
        ),
    }
}

fn json_body(status: StatusCode, payload: Value) -> Response {
    (status, Json(payload)).into_response()
}

fn rpc_result(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn rpc_error(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// 挡住浏览器发起的跨站请求（DNS rebinding）；MCP 客户端一般不带 Origin。
fn origin_allowed(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) else {
        return true;
    };
    let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let origin_host = origin
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(origin);
    origin_host == host
}

fn bearer_token(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }
    let token = token.trim();
    (!token.is_empty()).then(|| token.to_string())
}

async fn authenticate(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<auth::SessionUser, Response> {
    let token = bearer_token(headers).ok_or_else(unauthorized)?;
    match auth::load_session(&state.pool, &token).await {
        Ok(auth::CurrentUser(user)) => Ok(user),
        Err(_) => Err(unauthorized()),
    }
}

fn unauthorized() -> Response {
    let mut response = json_body(
        StatusCode::UNAUTHORIZED,
        rpc_error(&Value::Null, -32001, "需要 Bearer 访问令牌"),
    );
    response.headers_mut().insert(
        header::WWW_AUTHENTICATE,
        HeaderValue::from_static("Bearer realm=\"cloudnest\""),
    );
    response
}

/// 校验 MCP-Protocol-Version / Mcp-Method / Mcp-Name 与请求体一致。
fn validate_headers(
    headers: &HeaderMap,
    id: &Value,
    method: &str,
    params: &Value,
) -> Option<Response> {
    let header_version = headers
        .get(HeaderName::from_static("mcp-protocol-version"))
        .and_then(|v| v.to_str().ok());
    let body_version = params
        .get("_meta")
        .and_then(|meta| meta.get("io.modelcontextprotocol/protocolVersion"))
        .and_then(Value::as_str);

    let (Some(header_version), Some(body_version)) = (header_version, body_version) else {
        return Some(json_body(
            StatusCode::BAD_REQUEST,
            rpc_error(id, -32020, "缺少 MCP-Protocol-Version 头或协议版本元数据"),
        ));
    };
    if header_version != body_version {
        return Some(json_body(
            StatusCode::BAD_REQUEST,
            rpc_error(id, -32020, "MCP-Protocol-Version 与请求体不一致"),
        ));
    }
    if header_version != PROTOCOL_VERSION {
        return Some(json_body(
            StatusCode::BAD_REQUEST,
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {
                    "code": -32022,
                    "message": "不支持的协议版本",
                    "data": {"requested": header_version, "supported": [PROTOCOL_VERSION]},
                },
            }),
        ));
    }

    let header_method = headers
        .get(HeaderName::from_static("mcp-method"))
        .and_then(|v| v.to_str().ok());
    if header_method != Some(method) {
        return Some(json_body(
            StatusCode::BAD_REQUEST,
            rpc_error(id, -32020, "Mcp-Method 与请求体不一致"),
        ));
    }

    if method == "tools/call" {
        let header_name = headers
            .get(HeaderName::from_static("mcp-name"))
            .and_then(|v| v.to_str().ok());
        let body_name = params.get("name").and_then(Value::as_str);
        if header_name.is_none() || body_name != header_name {
            return Some(json_body(
                StatusCode::BAD_REQUEST,
                rpc_error(id, -32020, "Mcp-Name 与请求体不一致"),
            ));
        }
    }

    None
}

fn discover() -> Value {
    json!({
        "resultType": "complete",
        "supportedVersions": [PROTOCOL_VERSION],
        "capabilities": {"tools": {}},
        "cacheScope": "private",
        "ttlMs": 0,
        "instructions": "CloudNest 个人云盘。路径以 / 开头，例如 /docs/notes.md；写操作直接改动真实文件，删除会进入回收站。",
        "_meta": {
            "io.modelcontextprotocol/serverInfo": {
                "name": "cloudnest",
                "version": crate::cli::VERSION,
                "description": "CloudNest 个人云盘：浏览、读写文件与创建分享链接",
            },
        },
    })
}

fn tools_list() -> Value {
    json!({
        "resultType": "complete",
        "cacheScope": "private",
        "ttlMs": 0,
        "tools": [
            {
                "name": "list_files",
                "title": "列出文件",
                "description": "列出某个文件夹下的文件与子文件夹。path 形如 / 或 /docs；query 在该文件夹内按名称过滤。",
                "annotations": {"readOnlyHint": true},
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "path": {"type": "string", "description": "文件夹路径，默认 /"},
                        "query": {"type": "string", "description": "可选的名称过滤关键词"},
                    },
                },
            },
            {
                "name": "read_file",
                "title": "读取文本文件",
                "description": "读取文本/代码文件内容，超过 max_bytes 时截断。图片、视频、PDF 等二进制文件请用网页下载。",
                "annotations": {"readOnlyHint": true},
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "path": {"type": "string", "description": "文件完整路径，例如 /docs/notes.md"},
                        "max_bytes": {"type": "integer", "description": "最多读取的字节数，默认 65536，上限 262144"},
                    },
                    "required": ["path"],
                },
            },
            {
                "name": "write_file",
                "title": "写入文本文件",
                "description": "创建或覆盖文本文件；缺失的父文件夹会自动创建。已存在同名文件时必须显式 overwrite=true。",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "path": {"type": "string", "description": "文件完整路径，例如 /docs/notes.md"},
                        "content": {"type": "string", "description": "文件内容（UTF-8 文本）"},
                        "overwrite": {"type": "boolean", "description": "是否覆盖已存在的同名文件，默认 false"},
                    },
                    "required": ["path", "content"],
                },
            },
            {
                "name": "create_folder",
                "title": "新建文件夹",
                "description": "在指定路径创建文件夹，缺失的父级会自动创建。",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "path": {"type": "string", "description": "文件夹路径，例如 /docs/archive"},
                    },
                    "required": ["path"],
                },
            },
            {
                "name": "rename_path",
                "title": "重命名",
                "description": "重命名文件或文件夹（只改名称，不移动位置）。",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "path": {"type": "string", "description": "当前完整路径"},
                        "new_name": {"type": "string", "description": "新的名称"},
                    },
                    "required": ["path", "new_name"],
                },
            },
            {
                "name": "move_path",
                "title": "移动",
                "description": "把文件或文件夹移动到另一个文件夹。",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "path": {"type": "string", "description": "要移动的项目完整路径"},
                        "to": {"type": "string", "description": "目标文件夹路径，例如 /archive"},
                    },
                    "required": ["path", "to"],
                },
            },
            {
                "name": "delete_path",
                "title": "删除到回收站",
                "description": "把文件或文件夹移入回收站，可在网页端恢复。",
                "annotations": {"destructiveHint": true},
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "path": {"type": "string", "description": "要删除的项目完整路径"},
                    },
                    "required": ["path"],
                },
            },
            {
                "name": "create_share",
                "title": "创建分享链接",
                "description": "为文件或文件夹创建公开分享链接，返回可访问的 URL。",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "path": {"type": "string", "description": "要分享的项目完整路径"},
                        "password": {"type": "string", "description": "可选的提取密码，至少 6 个字符"},
                        "expires_days": {"type": "integer", "description": "可选的有效天数"},
                        "max_downloads": {"type": "integer", "description": "可选的下载次数上限"},
                    },
                    "required": ["path"],
                },
                "outputSchema": {
                    "type": "object",
                    "properties": {
                        "url": {"type": "string"},
                        "token": {"type": "string"},
                        "expires_at": {"type": ["integer", "null"]},
                        "max_downloads": {"type": ["integer", "null"]},
                    },
                },
            },
            {
                "name": "list_shares",
                "title": "列出分享",
                "description": "列出当前账号已创建的分享链接及其状态。",
                "annotations": {"readOnlyHint": true},
                "inputSchema": {"type": "object", "properties": {}},
            },
            {
                "name": "usage",
                "title": "查看空间用量",
                "description": "查看当前账号的存储配额、已用空间与文件/分享数量。",
                "annotations": {"readOnlyHint": true},
                "inputSchema": {"type": "object", "properties": {}},
            },
        ],
    })
}

async fn call_tool(
    state: &AppState,
    user: &auth::SessionUser,
    headers: &HeaderMap,
    id: &Value,
    params: &Value,
) -> Response {
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return json_body(
            StatusCode::BAD_REQUEST,
            rpc_error(id, -32602, "缺少工具名称"),
        );
    };
    if !TOOL_NAMES.contains(&name) {
        return json_body(StatusCode::BAD_REQUEST, rpc_error(id, -32602, "未知工具"));
    }
    let arguments = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    tracing::info!(user = %user.username, tool = name, "MCP 工具调用");

    match dispatch(state, user, headers, name, &arguments).await {
        Ok(data) => json_body(
            StatusCode::OK,
            rpc_result(
                id,
                json!({
                    "resultType": "complete",
                    "content": [{"type": "text", "text": data.to_string()}],
                    "structuredContent": data,
                }),
            ),
        ),
        // 工具自身的失败（文件不存在、配额不足等）按 isError 返回，模型能看到并可自我纠正。
        Err(err) => json_body(
            StatusCode::OK,
            rpc_result(
                id,
                json!({
                    "resultType": "complete",
                    "content": [{"type": "text", "text": err.to_string()}],
                    "isError": true,
                }),
            ),
        ),
    }
}

async fn dispatch(
    state: &AppState,
    user: &auth::SessionUser,
    headers: &HeaderMap,
    name: &str,
    args: &Value,
) -> Result<Value, AppError> {
    match name {
        "list_files" => tool_list_files(state, user, args).await,
        "read_file" => tool_read_file(state, user, args).await,
        "write_file" => tool_write_file(state, user, args).await,
        "create_folder" => tool_create_folder(state, user, args).await,
        "rename_path" => tool_rename_path(state, user, args).await,
        "move_path" => tool_move_path(state, user, args).await,
        "delete_path" => tool_delete_path(state, user, args).await,
        "create_share" => tool_create_share(state, user, headers, args).await,
        "list_shares" => tool_list_shares(state, user, headers).await,
        "usage" => tool_usage(state, user).await,
        _ => Err(AppError::NotFound("未知工具".to_string())),
    }
}

fn arg_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

fn split_path(args: &Value, key: &str) -> Result<Vec<String>, AppError> {
    util::sanitize_relative_components(arg_str(args, key).unwrap_or("/"))
}

fn display_path(components: &[String]) -> String {
    if components.is_empty() {
        "/".to_string()
    } else {
        format!("/{}", components.join("/"))
    }
}

fn child_path(prefix: &str, name: &str) -> String {
    if prefix == "/" {
        format!("/{name}")
    } else {
        format!("{prefix}/{name}")
    }
}

fn parent_bind(parent_id: i64) -> Option<i64> {
    (parent_id != 0).then_some(parent_id)
}

fn entry_from_row(row: &sqlx::sqlite::SqliteRow) -> Entry {
    let parent: Option<i64> = row.get("parent_id");
    Entry {
        id: row.get("id"),
        parent_id: parent.unwrap_or(0),
        name: row.get("name"),
        is_dir: row.get::<i64, _>("is_dir") != 0,
        size: row.get("size"),
        mime: row.get("mime"),
        storage_key: row.get("storage_key"),
        updated_at: row.get("updated_at"),
    }
}

async fn query_child(
    state: &AppState,
    owner_id: i64,
    parent_id: i64,
    name: &str,
) -> Result<Option<Entry>, AppError> {
    let row = sqlx::query(
        "SELECT id, parent_id, name, is_dir, size, mime, storage_key, updated_at
         FROM files WHERE owner_id = ? AND parent_id IS ? AND name = ? AND deleted_at IS NULL",
    )
    .bind(owner_id)
    .bind(parent_bind(parent_id))
    .bind(name)
    .fetch_optional(&state.pool)
    .await?;
    Ok(row.as_ref().map(entry_from_row))
}

async fn resolve_dir(
    state: &AppState,
    owner_id: i64,
    components: &[String],
) -> Result<i64, AppError> {
    let mut parent = 0i64;
    for name in components {
        let entry = query_child(state, owner_id, parent, name)
            .await?
            .ok_or_else(|| AppError::NotFound(format!("文件夹不存在：{name}")))?;
        if !entry.is_dir {
            return Err(AppError::BadRequest(format!("“{name}”不是文件夹")));
        }
        parent = entry.id;
    }
    Ok(parent)
}

async fn resolve_entry(
    state: &AppState,
    owner_id: i64,
    components: &[String],
) -> Result<Entry, AppError> {
    let Some((name, dirs)) = components.split_last() else {
        return Err(AppError::BadRequest(
            "路径必须指向一个文件或文件夹".to_string(),
        ));
    };
    let parent_id = resolve_dir(state, owner_id, dirs).await?;
    query_child(state, owner_id, parent_id, name)
        .await?
        .ok_or_else(|| AppError::NotFound("文件或文件夹不存在".to_string()))
}

fn escape_like(value: &str) -> String {
    format!(
        "%{}%",
        value
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    )
}

async fn list_children(
    state: &AppState,
    owner_id: i64,
    parent_id: i64,
    query: Option<String>,
) -> Result<Vec<Entry>, AppError> {
    let pattern = query.map(|value| escape_like(&value));
    let rows = match pattern {
        Some(pattern) => {
            sqlx::query(
                "SELECT id, parent_id, name, is_dir, size, mime, storage_key, updated_at
                 FROM files WHERE owner_id = ? AND parent_id IS ? AND deleted_at IS NULL
                 AND name LIKE ? ESCAPE '\\'
                 ORDER BY is_dir DESC, name COLLATE NOCASE ASC LIMIT 500",
            )
            .bind(owner_id)
            .bind(parent_bind(parent_id))
            .bind(pattern)
            .fetch_all(&state.pool)
            .await?
        }
        None => {
            sqlx::query(
                "SELECT id, parent_id, name, is_dir, size, mime, storage_key, updated_at
                 FROM files WHERE owner_id = ? AND parent_id IS ? AND deleted_at IS NULL
                 ORDER BY is_dir DESC, name COLLATE NOCASE ASC LIMIT 500",
            )
            .bind(owner_id)
            .bind(parent_bind(parent_id))
            .fetch_all(&state.pool)
            .await?
        }
    };
    Ok(rows.iter().map(entry_from_row).collect())
}

async fn tool_list_files(
    state: &AppState,
    user: &auth::SessionUser,
    args: &Value,
) -> Result<Value, AppError> {
    let components = split_path(args, "path")?;
    let parent_id = resolve_dir(state, user.id, &components).await?;
    let query = arg_str(args, "query")
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let entries = list_children(state, user.id, parent_id, query.map(str::to_string)).await?;
    let prefix = display_path(&components);
    let items: Vec<Value> = entries
        .iter()
        .map(|entry| {
            json!({
                "name": entry.name,
                "path": child_path(&prefix, &entry.name),
                "is_dir": entry.is_dir,
                "size": entry.size,
                "modified": util::format_ts(entry.updated_at),
            })
        })
        .collect();
    Ok(json!({"path": prefix, "count": items.len(), "entries": items}))
}

async fn tool_read_file(
    state: &AppState,
    user: &auth::SessionUser,
    args: &Value,
) -> Result<Value, AppError> {
    let components = split_path(args, "path")?;
    let entry = resolve_entry(state, user.id, &components).await?;
    if entry.is_dir {
        return Err(AppError::BadRequest(
            "这是文件夹，请用 list_files 查看内容".to_string(),
        ));
    }
    if util::preview_kind(&entry.name, entry.mime.as_deref()) != "text" {
        return Err(AppError::BadRequest(format!(
            "“{}”不是文本文件，请用网页下载：/files/{}/download",
            entry.name, entry.id
        )));
    }
    let key = entry
        .storage_key
        .as_deref()
        .ok_or_else(|| AppError::Internal("文件存储信息缺失".to_string()))?;
    let path = state.stored_file_path(user.id, key);
    let size = tokio::fs::metadata(&path)
        .await
        .map_err(|err| {
            tracing::error!("读取文件元数据失败 {}: {err}", path.display());
            AppError::NotFound("文件内容已丢失".to_string())
        })?
        .len();
    let limit = args
        .get("max_bytes")
        .and_then(Value::as_i64)
        .map(|value| value.clamp(1, READ_MAX_BYTES as i64) as usize)
        .unwrap_or(READ_DEFAULT_BYTES);
    let file = tokio::fs::File::open(&path).await?;
    let mut buf = Vec::with_capacity(size.min(limit as u64) as usize);
    file.take(limit as u64).read_to_end(&mut buf).await?;
    let truncated = size > limit as u64;
    Ok(json!({
        "path": display_path(&components),
        "size": size,
        "truncated": truncated,
        "content": String::from_utf8_lossy(&buf),
    }))
}

async fn tool_write_file(
    state: &AppState,
    user: &auth::SessionUser,
    args: &Value,
) -> Result<Value, AppError> {
    let components = split_path(args, "path")?;
    let Some((file_name, dirs)) = components.split_last() else {
        return Err(AppError::BadRequest("路径必须包含文件名".to_string()));
    };
    let content =
        arg_str(args, "content").ok_or_else(|| AppError::BadRequest("缺少 content".to_string()))?;
    let size = content.len();
    if size > MAX_WRITE_BYTES {
        return Err(AppError::BadRequest(format!(
            "内容过大（{size} 字节），上限 {MAX_WRITE_BYTES} 字节"
        )));
    }
    let overwrite = args
        .get("overwrite")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let parent_id = storage::ensure_folder_path(state, user.id, 0, dirs).await?;
    storage::ensure_quota(&state.pool, user.id, user.quota_bytes, size as i64).await?;

    match query_child(state, user.id, parent_id, file_name).await? {
        Some(entry) if entry.is_dir => Err(AppError::BadRequest(
            "同名文件夹已存在，不能写入同名文件".to_string(),
        )),
        Some(_entry) if !overwrite => Err(AppError::BadRequest(
            "同名文件已存在；如需覆盖请传 overwrite=true".to_string(),
        )),
        Some(entry) => {
            let key = entry
                .storage_key
                .as_deref()
                .ok_or_else(|| AppError::Internal("文件存储信息缺失".to_string()))?;
            tokio::fs::write(state.stored_file_path(user.id, key), content.as_bytes()).await?;
            let now = util::now_ts();
            sqlx::query(
                "UPDATE files SET size = ?, mime = ?, updated_at = ? WHERE id = ? AND owner_id = ?",
            )
            .bind(size as i64)
            .bind(util::guess_mime(&entry.name))
            .bind(now)
            .bind(entry.id)
            .bind(user.id)
            .execute(&state.pool)
            .await?;
            Ok(json!({
                "path": display_path(&components),
                "id": entry.id,
                "size": size,
                "created": false,
            }))
        }
        None => {
            let tmp_path = state.tmp_dir.join(auth::random_token(16));
            tokio::fs::write(&tmp_path, content.as_bytes()).await?;
            let id = match storage::store_temp_file(
                state,
                user.id,
                parent_id,
                &[],
                file_name,
                &tmp_path,
                size as i64,
            )
            .await
            {
                Ok(id) => id,
                Err(err) => {
                    let _ = tokio::fs::remove_file(&tmp_path).await;
                    return Err(err);
                }
            };
            Ok(json!({
                "path": display_path(&components),
                "id": id,
                "size": size,
                "created": true,
            }))
        }
    }
}

async fn tool_create_folder(
    state: &AppState,
    user: &auth::SessionUser,
    args: &Value,
) -> Result<Value, AppError> {
    let components = split_path(args, "path")?;
    if components.is_empty() {
        return Err(AppError::BadRequest("需要文件夹路径".to_string()));
    }
    let id = storage::ensure_folder_path(state, user.id, 0, &components).await?;
    Ok(json!({"path": display_path(&components), "id": id}))
}

async fn tool_rename_path(
    state: &AppState,
    user: &auth::SessionUser,
    args: &Value,
) -> Result<Value, AppError> {
    let components = split_path(args, "path")?;
    let entry = resolve_entry(state, user.id, &components).await?;
    let new_name = arg_str(args, "new_name")
        .ok_or_else(|| AppError::BadRequest("缺少 new_name".to_string()))
        .and_then(util::sanitize_filename)?;
    if new_name == entry.name {
        return Ok(json!({"path": display_path(&components), "id": entry.id, "unchanged": true}));
    }
    if query_child(state, user.id, entry.parent_id, &new_name)
        .await?
        .is_some()
    {
        return Err(AppError::BadRequest("目标名称已存在".to_string()));
    }
    let now = util::now_ts();
    sqlx::query("UPDATE files SET name = ?, updated_at = ? WHERE id = ? AND owner_id = ?")
        .bind(&new_name)
        .bind(now)
        .bind(entry.id)
        .bind(user.id)
        .execute(&state.pool)
        .await?;
    let mut updated = components.clone();
    if let Some(last) = updated.last_mut() {
        *last = new_name;
    }
    Ok(json!({"path": display_path(&updated), "id": entry.id}))
}

async fn tool_move_path(
    state: &AppState,
    user: &auth::SessionUser,
    args: &Value,
) -> Result<Value, AppError> {
    let components = split_path(args, "path")?;
    let entry = resolve_entry(state, user.id, &components).await?;
    let target = split_path(args, "to")?;
    let target_id = resolve_dir(state, user.id, &target).await?;
    if target_id == entry.id {
        return Err(AppError::BadRequest("不能移动到自身".to_string()));
    }
    if entry.is_dir && target_id != 0 {
        let inside: i64 = sqlx::query_scalar(
            "WITH RECURSIVE subtree(id) AS (
                SELECT id FROM files WHERE id = ? AND owner_id = ?
                UNION ALL
                SELECT f.id FROM files f JOIN subtree s ON f.parent_id = s.id
                WHERE f.owner_id = ?
             ) SELECT COUNT(*) FROM subtree WHERE id = ?",
        )
        .bind(entry.id)
        .bind(user.id)
        .bind(user.id)
        .bind(target_id)
        .fetch_one(&state.pool)
        .await?;
        if inside > 0 {
            return Err(AppError::BadRequest("不能移动到自己的子文件夹".to_string()));
        }
    }
    if query_child(state, user.id, target_id, &entry.name)
        .await?
        .is_some()
    {
        return Err(AppError::BadRequest("目标文件夹已有同名项目".to_string()));
    }
    let now = util::now_ts();
    sqlx::query("UPDATE files SET parent_id = ?, updated_at = ? WHERE id = ? AND owner_id = ?")
        .bind(parent_bind(target_id))
        .bind(now)
        .bind(entry.id)
        .bind(user.id)
        .execute(&state.pool)
        .await?;
    Ok(json!({
        "path": child_path(&display_path(&target), &entry.name),
        "id": entry.id,
    }))
}

async fn tool_delete_path(
    state: &AppState,
    user: &auth::SessionUser,
    args: &Value,
) -> Result<Value, AppError> {
    let components = split_path(args, "path")?;
    let entry = resolve_entry(state, user.id, &components).await?;
    let group = auth::random_token(16);
    let now = util::now_ts();
    sqlx::query(
        "WITH RECURSIVE subtree(id) AS (
            SELECT id FROM files WHERE id = ? AND owner_id = ?
            UNION ALL
            SELECT f.id FROM files f JOIN subtree s ON f.parent_id = s.id
            WHERE f.owner_id = ?
         )
         UPDATE files SET deleted_at = ?, trash_group = ?,
             orig_parent_id = CASE WHEN id = ? THEN parent_id ELSE orig_parent_id END,
             orig_name = CASE WHEN id = ? THEN name ELSE orig_name END
         WHERE id IN (SELECT id FROM subtree) AND deleted_at IS NULL",
    )
    .bind(entry.id)
    .bind(user.id)
    .bind(user.id)
    .bind(now)
    .bind(&group)
    .bind(entry.id)
    .bind(entry.id)
    .execute(&state.pool)
    .await?;
    Ok(json!({"path": display_path(&components), "trash_group": group}))
}

async fn tool_create_share(
    state: &AppState,
    user: &auth::SessionUser,
    headers: &HeaderMap,
    args: &Value,
) -> Result<Value, AppError> {
    let components = split_path(args, "path")?;
    let entry = resolve_entry(state, user.id, &components).await?;
    let password_hash = match arg_str(args, "password")
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(password) => {
            util::share_password_valid(password)?;
            Some(auth::hash_password(password.to_string()).await?)
        }
        None => None,
    };
    let expires_at = match args.get("expires_days").and_then(Value::as_i64) {
        Some(days) if days > 0 && days <= 3650 => Some(util::now_ts() + days * 86400),
        Some(_) => {
            return Err(AppError::BadRequest(
                "expires_days 必须在 1 到 3650 之间".to_string(),
            ));
        }
        None => None,
    };
    let max_downloads = match args.get("max_downloads").and_then(Value::as_i64) {
        Some(max) if max > 0 => Some(max),
        Some(_) => {
            return Err(AppError::BadRequest("max_downloads 必须大于 0".to_string()));
        }
        None => None,
    };

    let token = auth::random_token(32);
    sqlx::query(
        "INSERT INTO shares (token, owner_id, file_id, password_hash, expires_at, max_downloads, download_count, created_at)
         VALUES (?, ?, ?, ?, ?, ?, 0, ?)",
    )
    .bind(&token)
    .bind(user.id)
    .bind(entry.id)
    .bind(&password_hash)
    .bind(expires_at)
    .bind(max_downloads)
    .bind(util::now_ts())
    .execute(&state.pool)
    .await?;

    Ok(json!({
        "url": shares::share_url(state, headers, &token),
        "token": token,
        "path": display_path(&components),
        "password_protected": password_hash.is_some(),
        "expires_at": expires_at,
        "max_downloads": max_downloads,
    }))
}

async fn tool_list_shares(
    state: &AppState,
    user: &auth::SessionUser,
    headers: &HeaderMap,
) -> Result<Value, AppError> {
    let rows = sqlx::query(
        "SELECT s.token, s.created_at, s.expires_at, s.max_downloads, s.download_count,
                f.name AS file_name, f.id AS file_id, f.deleted_at AS file_deleted_at
         FROM shares s JOIN files f ON f.id = s.file_id
         WHERE s.owner_id = ? ORDER BY s.created_at DESC LIMIT 200",
    )
    .bind(user.id)
    .fetch_all(&state.pool)
    .await?;
    let now = util::now_ts();
    let items: Vec<Value> = rows
        .iter()
        .map(|row| {
            let token: String = row.get("token");
            let expires_at: Option<i64> = row.get("expires_at");
            let max_downloads: Option<i64> = row.get("max_downloads");
            let download_count: i64 = row.get("download_count");
            let file_deleted_at: Option<i64> = row.get("file_deleted_at");
            let active = file_deleted_at.is_none()
                && expires_at.is_none_or(|ts| ts > now)
                && max_downloads.is_none_or(|max| download_count < max);
            json!({
                "url": shares::share_url(state, headers, &token),
                "file_id": row.get::<i64, _>("file_id"),
                "file_name": row.get::<String, _>("file_name"),
                "downloads": download_count,
                "max_downloads": max_downloads,
                "expires_at": expires_at,
                "active": active,
            })
        })
        .collect();
    Ok(json!({"count": items.len(), "shares": items}))
}

async fn tool_usage(state: &AppState, user: &auth::SessionUser) -> Result<Value, AppError> {
    let used = storage::usage_bytes(&state.pool, user.id).await?;
    let file_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM files WHERE owner_id = ? AND is_dir = 0 AND deleted_at IS NULL",
    )
    .bind(user.id)
    .fetch_one(&state.pool)
    .await?;
    let share_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM shares WHERE owner_id = ?")
        .bind(user.id)
        .fetch_one(&state.pool)
        .await?;
    let quota = user.quota_bytes;
    Ok(json!({
        "username": user.username,
        "role": user.role,
        "quota_bytes": quota,
        "used_bytes": used,
        "free_bytes": if quota > 0 { Some((quota - used).max(0)) } else { None },
        "file_count": file_count,
        "share_count": share_count,
    }))
}
