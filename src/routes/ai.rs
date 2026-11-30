use crate::auth::{self, CurrentUser};
use crate::error::AppError;
use crate::state::AppState;
use crate::util;
use crate::views::{AiPage, AiTemplate, AiTokenItem};
use axum::Form;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

const NAME_MAX_CHARS: usize = 40;
const TOKEN_SLOT_TTL: i64 = 600;
const TOKEN_PLACEHOLDER: &str = "<刚生成的令牌>";

#[derive(Deserialize, Default)]
pub struct AiQuery {
    #[serde(default)]
    pub ok: Option<String>,
    #[serde(default)]
    pub err: Option<String>,
    #[serde(default)]
    pub token: Option<String>,
}

#[derive(Deserialize)]
pub struct CreateTokenForm {
    pub csrf: String,
    pub name: String,
    pub expires: String,
}

#[derive(Deserialize)]
pub struct RevokeTokenForm {
    pub csrf: String,
    pub id: i64,
}

pub async fn index(
    State(state): State<AppState>,
    user: CurrentUser,
    headers: HeaderMap,
    Query(query): Query<AiQuery>,
) -> Result<Response, AppError> {
    let endpoint = endpoint_url(&state, &headers);
    let created = query
        .token
        .as_deref()
        .and_then(|key| take_token(&state, key));
    render_page(&state, &user.0, &endpoint, created, query.ok, query.err).await
}

pub async fn create(
    State(state): State<AppState>,
    user: CurrentUser,
    Form(form): Form<CreateTokenForm>,
) -> Result<Response, AppError> {
    auth::require_csrf(&user.0, &form.csrf)?;
    let name = clean_name(&form.name)?;
    let expires_at = expires_from(&form.expires)?;
    let (raw, _id) = auth::create_api_token(&state.pool, user.0.id, &name, expires_at).await?;
    let key = remember_token(&state, name, &raw, expires_text(expires_at));
    Ok(axum::response::Redirect::to(&format!("/ai?token={key}")).into_response())
}

pub async fn revoke(
    State(state): State<AppState>,
    user: CurrentUser,
    Form(form): Form<RevokeTokenForm>,
) -> Result<Response, AppError> {
    auth::require_csrf(&user.0, &form.csrf)?;
    if auth::revoke_api_token(&state.pool, user.0.id, form.id).await? {
        Ok(super::redirect_msg("/ai", "ok", "令牌已吊销").into_response())
    } else {
        Ok(super::redirect_msg("/ai", "err", "这个令牌不存在或已被吊销").into_response())
    }
}

async fn render_page(
    state: &AppState,
    user: &auth::SessionUser,
    endpoint: &str,
    created: Option<(String, String, String)>,
    ok: Option<String>,
    err: Option<String>,
) -> Result<Response, AppError> {
    let common =
        crate::views::build_common(state, user, "ai", ok.as_deref(), err.as_deref()).await?;
    let records = auth::list_api_tokens(&state.pool, user.id).await?;
    let now = util::now_ts();
    let tokens: Vec<AiTokenItem> = records
        .into_iter()
        .map(|record| AiTokenItem {
            id: record.id,
            name: record.name,
            prefix: record.prefix,
            created_text: util::format_date(record.created_at),
            expires_text: match record.expires_at {
                Some(ts) if ts <= now => format!("已过期（{}）", util::format_date(ts)),
                Some(ts) => util::format_date(ts),
                None => "长期有效".to_string(),
            },
            last_used_text: match record.last_used {
                Some(ts) => util::format_ts(ts),
                None => "从未使用".to_string(),
            },
        })
        .collect();
    let (created_visible, created_name, created_token, created_expires_text) = match created {
        Some((name, token, expires)) => (true, name, token, expires),
        None => (false, String::new(), String::new(), String::new()),
    };
    let shown = if created_visible {
        created_token.clone()
    } else {
        TOKEN_PLACEHOLDER.to_string()
    };
    let page = AiPage {
        common,
        endpoint: endpoint.to_string(),
        tokens,
        created_visible,
        created_name,
        created_token,
        created_expires_text,
        prompt: prompt_text(endpoint, &shown),
        config_json: config_text(endpoint, &shown),
        command: command_text(endpoint, &shown),
        max_tokens: auth::MAX_API_TOKENS,
    };
    super::render(&AiTemplate { page }, StatusCode::OK).await
}

fn clean_name(raw: &str) -> Result<String, AppError> {
    let name: String = raw
        .chars()
        .filter(|ch| !ch.is_control())
        .take(NAME_MAX_CHARS)
        .collect();
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err(AppError::BadRequest("请给令牌起个名字".to_string()));
    }
    Ok(name)
}

fn expires_from(raw: &str) -> Result<Option<i64>, AppError> {
    let days = match raw.trim() {
        "7" => 7,
        "30" => 30,
        "90" => 90,
        "365" => 365,
        "never" => return Ok(None),
        _ => return Err(AppError::BadRequest("有效期选项不正确".to_string())),
    };
    Ok(Some(util::now_ts() + days * 24 * 60 * 60))
}

fn remember_token(state: &AppState, name: String, token: &str, expires_text: String) -> String {
    let key = auth::random_token(16);
    let now = util::now_ts();
    let mut slots = state
        .created_tokens
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    slots.retain(|_, slot| now - slot.created_at < TOKEN_SLOT_TTL);
    slots.insert(
        key.clone(),
        crate::state::CreatedToken {
            name,
            token: token.to_string(),
            expires_text,
            created_at: now,
        },
    );
    key
}

fn take_token(state: &AppState, key: &str) -> Option<(String, String, String)> {
    let now = util::now_ts();
    let mut slots = state
        .created_tokens
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    slots.retain(|_, slot| now - slot.created_at < TOKEN_SLOT_TTL);
    slots
        .remove(key)
        .map(|slot| (slot.name, slot.token, slot.expires_text))
}

fn expires_text(expires_at: Option<i64>) -> String {
    match expires_at {
        Some(ts) => util::format_date(ts),
        None => "长期有效".to_string(),
    }
}

fn host_is_safe(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 255
        && host
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | ':' | '[' | ']'))
}

fn endpoint_url(state: &AppState, headers: &HeaderMap) -> String {
    let config = state.config();
    if let Some(public_url) = &config.public_url {
        return format!("{}/mcp", public_url.trim_end_matches('/'));
    }
    let host = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    if !host_is_safe(host) {
        return "/mcp".to_string();
    }
    let scheme = if headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.eq_ignore_ascii_case("https"))
    {
        "https"
    } else {
        "http"
    };
    format!("{scheme}://{host}/mcp")
}

fn prompt_text(endpoint: &str, token: &str) -> String {
    format!(
        "请帮我把下面这个 MCP 服务配置到你的工具里，然后验证可以正常调用。\n\
         服务名：cloudnest\n\
         地址：{endpoint}\n\
         传输方式：HTTP（Streamable HTTP，协议版本 2026-07-28）\n\
         请求头：Authorization: Bearer {token}\n\
         配置好以后调用 list_files（path 传 /）列出根目录，并把文件名告诉我。"
    )
}

fn config_text(endpoint: &str, token: &str) -> String {
    format!(
        "{{\n  \"mcpServers\": {{\n    \"cloudnest\": {{\n      \"type\": \"http\",\n      \"url\": \"{endpoint}\",\n      \"headers\": {{ \"Authorization\": \"Bearer {token}\" }}\n    }}\n  }}\n}}"
    )
}

fn command_text(endpoint: &str, token: &str) -> String {
    format!(
        "claude mcp add --transport http cloudnest {endpoint} --header \"Authorization: Bearer {token}\""
    )
}
