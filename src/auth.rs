use crate::error::AppError;
use crate::state::AppState;
use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use axum::extract::FromRequestParts;
use axum::http::HeaderMap;
use axum::http::header;
use axum::http::request::Parts;
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use std::sync::OnceLock;

pub const SESSION_COOKIE: &str = "cn_session";

#[derive(Debug, Clone)]
pub struct SessionUser {
    pub id: i64,
    pub username: String,
    pub role: String,
    pub is_admin: bool,
    pub quota_bytes: i64,
    pub csrf: String,
    pub session_token: String,
}

pub struct CurrentUser(pub SessionUser);

#[derive(Debug)]
pub struct AdminUser(pub SessionUser);

impl FromRequestParts<AppState> for CurrentUser {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let token = get_session_cookie(&parts.headers).ok_or(AppError::Unauthorized)?;
        load_session(&state.pool, &token).await
    }
}

impl FromRequestParts<AppState> for AdminUser {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let user = CurrentUser::from_request_parts(parts, state).await?.0;
        if !user.is_admin {
            return Err(AppError::Forbidden("需要管理员权限".to_string()));
        }
        Ok(AdminUser(user))
    }
}

pub(crate) async fn load_session(pool: &SqlitePool, token: &str) -> Result<CurrentUser, AppError> {
    let now = crate::util::now_ts();
    let row: Option<(i64, String, String, i64, i64, String, i64)> = sqlx::query_as(
        "SELECT u.id, u.username, u.role, u.disabled, u.quota_bytes, s.csrf, s.expires_at
         FROM sessions s JOIN users u ON u.id = s.user_id
         WHERE s.token = ?",
    )
    .bind(token)
    .fetch_optional(pool)
    .await?;
    let (id, username, role, disabled, quota_bytes, csrf, expires_at) =
        row.ok_or(AppError::Unauthorized)?;
    if expires_at <= now || disabled != 0 {
        let _ = sqlx::query("DELETE FROM sessions WHERE token = ?")
            .bind(token)
            .execute(pool)
            .await;
        return Err(AppError::Unauthorized);
    }
    let _ = sqlx::query("UPDATE sessions SET last_seen = ? WHERE token = ?")
        .bind(now)
        .bind(token)
        .execute(pool)
        .await;
    Ok(CurrentUser(SessionUser {
        id,
        username,
        role: role.clone(),
        is_admin: role == "admin",
        quota_bytes,
        csrf,
        session_token: token.to_string(),
    }))
}

pub const API_TOKEN_PREFIX: &str = "cnat_";
pub const MAX_API_TOKENS: i64 = 20;

#[derive(sqlx::FromRow)]
pub struct ApiTokenRecord {
    pub id: i64,
    pub name: String,
    pub prefix: String,
    pub created_at: i64,
    pub expires_at: Option<i64>,
    pub last_used: Option<i64>,
}

pub fn token_hash(token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    hex::encode(hasher.finalize())
}

pub(crate) async fn load_bearer(pool: &SqlitePool, token: &str) -> Result<CurrentUser, AppError> {
    if !token.starts_with(API_TOKEN_PREFIX) {
        return Err(AppError::Unauthorized);
    }
    load_api_token(pool, token).await
}

#[derive(sqlx::FromRow)]
struct BearerUserRow {
    id: i64,
    username: String,
    role: String,
    disabled: i64,
    quota_bytes: i64,
    expires_at: Option<i64>,
    last_used: Option<i64>,
}

async fn load_api_token(pool: &SqlitePool, token: &str) -> Result<CurrentUser, AppError> {
    let hash = token_hash(token);
    let now = crate::util::now_ts();
    let row: Option<BearerUserRow> = sqlx::query_as(
        "SELECT u.id, u.username, u.role, u.disabled, u.quota_bytes, t.expires_at, t.last_used
         FROM api_tokens t JOIN users u ON u.id = t.user_id
         WHERE t.token_hash = ?",
    )
    .bind(&hash)
    .fetch_optional(pool)
    .await?;
    let BearerUserRow {
        id,
        username,
        role,
        disabled,
        quota_bytes,
        expires_at,
        last_used,
    } = row.ok_or(AppError::Unauthorized)?;
    if disabled != 0 || expires_at.is_some_and(|expires| expires <= now) {
        return Err(AppError::Unauthorized);
    }
    if last_used.is_none_or(|seen| now - seen >= 60) {
        sqlx::query("UPDATE api_tokens SET last_used = ? WHERE token_hash = ?")
            .bind(now)
            .bind(&hash)
            .execute(pool)
            .await?;
    }
    Ok(CurrentUser(SessionUser {
        id,
        username,
        role: role.clone(),
        is_admin: role == "admin",
        quota_bytes,
        csrf: String::new(),
        session_token: String::new(),
    }))
}

pub async fn create_api_token(
    pool: &SqlitePool,
    user_id: i64,
    name: &str,
    expires_at: Option<i64>,
) -> Result<(String, i64), AppError> {
    let raw = format!("{API_TOKEN_PREFIX}{}", random_token(32));
    let prefix: String = raw.chars().take(API_TOKEN_PREFIX.len() + 6).collect();
    let now = crate::util::now_ts();
    let result = sqlx::query(
        "INSERT INTO api_tokens (user_id, name, token_hash, token_prefix, created_at, expires_at)
         SELECT ?, ?, ?, ?, ?, ?
         WHERE (SELECT COUNT(*) FROM api_tokens
                WHERE user_id = ? AND (expires_at IS NULL OR expires_at > ?)) < ?",
    )
    .bind(user_id)
    .bind(name)
    .bind(token_hash(&raw))
    .bind(&prefix)
    .bind(now)
    .bind(expires_at)
    .bind(user_id)
    .bind(now)
    .bind(MAX_API_TOKENS)
    .execute(pool)
    .await?;
    if result.rows_affected() == 0 {
        return Err(AppError::BadRequest(format!(
            "最多保留 {MAX_API_TOKENS} 个有效令牌，请先吊销不用的"
        )));
    }
    Ok((raw, result.last_insert_rowid()))
}

pub async fn list_api_tokens(
    pool: &SqlitePool,
    user_id: i64,
) -> Result<Vec<ApiTokenRecord>, AppError> {
    let rows: Vec<ApiTokenRecord> = sqlx::query_as(
        "SELECT id, name, token_prefix AS prefix, created_at, expires_at, last_used
         FROM api_tokens WHERE user_id = ? ORDER BY created_at DESC, id DESC LIMIT 50",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn revoke_api_token(pool: &SqlitePool, user_id: i64, id: i64) -> Result<bool, AppError> {
    let result = sqlx::query("DELETE FROM api_tokens WHERE id = ? AND user_id = ?")
        .bind(id)
        .bind(user_id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}

pub async fn create_session(
    pool: &SqlitePool,
    user_id: i64,
    secure: bool,
    lifetime_seconds: i64,
) -> Result<(String, String, String), AppError> {
    let now = crate::util::now_ts();
    let token = random_token(32);
    let csrf = random_token(24);
    let expires = now + lifetime_seconds.clamp(3600, 365 * 24 * 60 * 60);
    let _ = sqlx::query("DELETE FROM sessions WHERE expires_at <= ?")
        .bind(now)
        .execute(pool)
        .await;
    sqlx::query(
        "INSERT INTO sessions (token, user_id, csrf, created_at, expires_at, last_seen)
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(&token)
    .bind(user_id)
    .bind(&csrf)
    .bind(now)
    .bind(expires)
    .bind(now)
    .execute(pool)
    .await?;
    let cookie = cookie_header(SESSION_COOKIE, &token, expires - now, true, secure, "/");
    Ok((token, csrf, cookie))
}

pub async fn destroy_session(pool: &SqlitePool, token: &str) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM sessions WHERE token = ?")
        .bind(token)
        .execute(pool)
        .await?;
    Ok(())
}

pub fn clear_session_cookie(secure: bool) -> String {
    cookie_header(SESSION_COOKIE, "", 0, true, secure, "/")
}

pub fn cookie_header(
    name: &str,
    value: &str,
    max_age: i64,
    http_only: bool,
    secure: bool,
    path: &str,
) -> String {
    let mut cookie = format!("{name}={value}; Path={path}; SameSite=Lax");
    if max_age > 0 {
        cookie.push_str(&format!("; Max-Age={max_age}"));
    } else {
        cookie.push_str("; Max-Age=0; Expires=Thu, 01 Jan 1970 00:00:00 GMT");
    }
    if http_only {
        cookie.push_str("; HttpOnly");
    }
    if secure {
        cookie.push_str("; Secure");
    }
    cookie
}

pub fn get_session_cookie(headers: &HeaderMap) -> Option<String> {
    let header = headers.get(header::COOKIE)?.to_str().ok()?;
    let mut found: Option<String> = None;
    for pair in header.split(';') {
        let pair = pair.trim();
        if let Some((key, value)) = pair.split_once('=')
            && key == SESSION_COOKIE
        {
            match &found {
                Some(existing) if existing != value => {
                    tracing::warn!("检测到重复的会话 Cookie，已拒绝该请求");
                    return None;
                }
                Some(_) => {}
                None => found = Some(value.to_string()),
            }
        }
    }
    found
}

pub fn get_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    let header = headers.get(header::COOKIE)?.to_str().ok()?;
    for pair in header.split(';') {
        let pair = pair.trim();
        if let Some((key, value)) = pair.split_once('=')
            && key == name
        {
            return Some(value.to_string());
        }
    }
    None
}

pub fn random_token(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    rand::fill(&mut buf[..]);
    hex::encode(buf)
}

pub async fn hash_password(password: String) -> Result<String, AppError> {
    tokio::task::spawn_blocking(move || {
        let argon2 = Argon2::default();
        let hash = argon2
            .hash_password(password.as_bytes())
            .map_err(|e| AppError::Internal(format!("密码哈希失败: {e}")))?;
        Ok::<String, AppError>(hash.to_string())
    })
    .await
    .map_err(|e| AppError::Internal(format!("密码哈希任务失败: {e}")))?
}

pub async fn simulate_password_check(password: String) -> Result<(), AppError> {
    tokio::task::spawn_blocking(move || {
        let hash = dummy_password_hash();
        if let Ok(parsed) = PasswordHash::new(&hash) {
            let _ = Argon2::default().verify_password(password.as_bytes(), &parsed);
        }
    })
    .await
    .map_err(|e| AppError::Internal(format!("密码校验任务失败: {e}")))?;
    Ok(())
}

pub fn warm_password_dummy() {
    let _ = dummy_password_hash();
}

fn dummy_password_hash() -> String {
    static DUMMY: OnceLock<String> = OnceLock::new();
    DUMMY
        .get_or_init(|| {
            Argon2::default()
                .hash_password(b"cloudnest-dummy-password-never-used")
                .map(|hash| hash.to_string())
                .unwrap_or_default()
        })
        .clone()
}

pub async fn verify_password(password: String, hash: String) -> Result<bool, AppError> {
    tokio::task::spawn_blocking(move || {
        let parsed = match PasswordHash::new(&hash) {
            Ok(v) => v,
            Err(e) => {
                tracing::error!("存储的密码哈希无效: {e}");
                return false;
            }
        };
        Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok()
    })
    .await
    .map_err(|e| AppError::Internal(format!("密码校验任务失败: {e}")))
}

pub fn csrf_ok(expected: &str, supplied: &str) -> bool {
    if expected.len() != supplied.len() || expected.is_empty() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in expected.bytes().zip(supplied.bytes()) {
        diff |= a ^ b;
    }
    diff == 0
}

pub fn require_csrf(user: &SessionUser, token: &str) -> Result<(), AppError> {
    if !csrf_ok(&user.csrf, token.trim()) {
        return Err(AppError::BadRequest(
            "安全校验失败，请刷新页面后重试".to_string(),
        ));
    }
    Ok(())
}

pub async fn share_unlock_value(pool: &SqlitePool, token: &str, password_hash: &str) -> String {
    let secret = crate::db::server_secret(pool).await.unwrap_or_default();
    let mut hasher = Sha256::new();
    hasher.update(secret.as_bytes());
    hasher.update(b":share:");
    hasher.update(token.as_bytes());
    hasher.update(b":");
    hasher.update(password_hash.as_bytes());
    hex::encode(hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_unique() {
        let a = random_token(16);
        let b = random_token(16);
        assert_ne!(a, b);
        assert_eq!(a.len(), 32);
    }

    #[test]
    fn csrf_comparison() {
        assert!(csrf_ok("abc", "abc"));
        assert!(!csrf_ok("abc", "abd"));
        assert!(!csrf_ok("", ""));
    }
}
