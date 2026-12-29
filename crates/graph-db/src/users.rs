//! Пользователи, сессии и личные токены MCP. Пароль и сессия хранятся только хешами.
//! Сам секрет сюда не приходит: его хеширует вызывающий код.

use crate::Error;
use serde::Serialize;
use serde_json::{Value, json};
use tokio_postgres::GenericClient;
use uuid::Uuid;

pub const LOGIN_PATTERN: &str = r"^[A-Za-z0-9_.@-]{1,64}$";

pub fn valid_login(login: &str) -> bool {
    let bytes = login.as_bytes();
    (1..=64).contains(&bytes.len())
        && bytes.iter().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'@' | b'-'))
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Account {
    pub login: String,
    pub display_name: String,
    pub is_admin: bool,
    pub is_active: bool,
    pub has_password: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct UserRow {
    pub login: String,
    pub display_name: String,
    pub is_admin: bool,
    pub is_active: bool,
    pub has_password: bool,
    pub last_login_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct GrantRow {
    pub workspace: String,
    pub login: String,
    pub role: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct TokenRow {
    pub id: i64,
    pub workspace: String,
    pub label: String,
    pub principal: String,
    pub revoked: bool,
    pub created_at: String,
}

fn account_from(row: &tokio_postgres::Row, with_password: bool) -> Account {
    Account {
        login: row.get(0),
        display_name: row.get(1),
        is_admin: row.get(2),
        is_active: row.get(3),
        has_password: if with_password { row.get(4) } else { true },
    }
}

pub async fn admin_count(client: &impl GenericClient) -> Result<i64, Error> {
    Ok(client.query_one(include_str!("../sql/users/count_admins.sql"), &[]).await?.get(0))
}

pub async fn by_login(client: &impl GenericClient, login: &str) -> Result<Option<Account>, Error> {
    Ok(client
        .query_opt(include_str!("../sql/users/by_login.sql"), &[&login])
        .await?
        .as_ref()
        .map(|row| account_from(row, true)))
}

pub async fn password_hash(client: &impl GenericClient, login: &str) -> Result<Option<String>, Error> {
    Ok(client
        .query_opt(include_str!("../sql/users/password_hash.sql"), &[&login])
        .await?
        .and_then(|row| row.get(0)))
}

pub async fn touch_login(client: &impl GenericClient, login: &str) -> Result<(), Error> {
    client.execute(include_str!("../sql/users/touch_login.sql"), &[&login]).await?;
    Ok(())
}

pub async fn list_users(client: &impl GenericClient) -> Result<Vec<UserRow>, Error> {
    let rows = client.query(include_str!("../sql/users/list_users.sql"), &[]).await?;
    Ok(rows
        .iter()
        .map(|row| UserRow {
            login: row.get(0),
            display_name: row.get(1),
            is_admin: row.get(2),
            is_active: row.get(3),
            has_password: row.get(4),
            last_login_at: row.get(5),
        })
        .collect())
}

pub async fn create_user(
    client: &impl GenericClient,
    login: &str,
    display_name: &str,
    password_hash: &str,
    is_admin: bool,
) -> Result<(), Error> {
    if !valid_login(login) {
        return Err(Error::Rejected("логин: до 64 символов, латиница, цифры и _ . @ -".into()));
    }
    let name = display_name.trim();
    if name.is_empty() || name.chars().count() > 200 {
        return Err(Error::Rejected("имя пользователя должно быть от 1 до 200 символов".into()));
    }
    client
        .execute(include_str!("../sql/users/insert_user.sql"), &[&login, &name, &password_hash, &is_admin])
        .await?;
    Ok(())
}

pub async fn set_password(client: &impl GenericClient, login: &str, password_hash: &str) -> Result<(), Error> {
    let n = client.execute(include_str!("../sql/users/set_password.sql"), &[&login, &password_hash]).await?;
    if n == 0 {
        return Err(Error::Rejected("пользователь не найден".into()));
    }
    client.execute(include_str!("../sql/users/delete_sessions.sql"), &[&login]).await?;
    Ok(())
}

/// Тот же отбор, что в `count_admins.sql`: убрать можно того, кто в счёт не входит.
fn counts_as_admin(account: &Account) -> bool {
    account.is_admin && account.is_active && account.has_password
}

/// Проверка числа администраторов и само изменение идут в одной транзакции под общей
/// блокировкой: два встречных выключения не увидят оба «администраторов двое».
async fn admins_locked(client: &mut tokio_postgres::Client) -> Result<tokio_postgres::Transaction<'_>, Error> {
    let tx = client.transaction().await?;
    tx.execute(include_str!("../sql/users/admins_lock.sql"), &[]).await?;
    Ok(tx)
}

/// Первый администратор создаётся только пока в базе нет ни одного действующего.
pub async fn create_first_admin(
    client: &mut tokio_postgres::Client,
    login: &str,
    display_name: &str,
    password_hash: &str,
) -> Result<(), Error> {
    let tx = admins_locked(client).await?;
    if admin_count(&tx).await? > 0 {
        return Err(Error::Rejected("администратор уже создан".into()));
    }
    create_user(&tx, login, display_name, password_hash, true).await?;
    tx.commit().await?;
    Ok(())
}

pub async fn reset_admin_password(client: &impl GenericClient, login: &str, password_hash: &str) -> Result<(), Error> {
    let account = by_login(client, login).await?.ok_or_else(|| Error::Rejected("пользователь не найден".into()))?;
    if !account.is_admin {
        return Err(Error::Rejected("это не администратор".into()));
    }
    set_password(client, login, password_hash).await
}

/// Выключение гасит сессии и токены. Последнего действующего администратора выключить нельзя.
pub async fn set_active(client: &mut tokio_postgres::Client, login: &str, active: bool) -> Result<(), Error> {
    let tx = admins_locked(client).await?;
    if !active {
        let account = by_login(&tx, login).await?.ok_or_else(|| Error::Rejected("пользователь не найден".into()))?;
        if counts_as_admin(&account) && admin_count(&tx).await? <= 1 {
            return Err(Error::Rejected("нельзя выключить последнего администратора".into()));
        }
    }
    let n = tx.execute(include_str!("../sql/users/set_active.sql"), &[&login, &active]).await?;
    if n == 0 {
        return Err(Error::Rejected("пользователь не найден".into()));
    }
    if !active {
        close_user(&tx, login).await?;
    }
    tx.commit().await?;
    Ok(())
}

pub async fn delete_user(client: &mut tokio_postgres::Client, login: &str) -> Result<(), Error> {
    let tx = admins_locked(client).await?;
    let account = by_login(&tx, login).await?.ok_or_else(|| Error::Rejected("пользователь не найден".into()))?;
    if counts_as_admin(&account) && admin_count(&tx).await? <= 1 {
        return Err(Error::Rejected("нельзя удалить последнего администратора".into()));
    }
    close_user(&tx, login).await?;
    tx.execute(include_str!("../sql/users/delete_user.sql"), &[&login]).await?;
    tx.commit().await?;
    Ok(())
}

async fn close_user(client: &impl GenericClient, login: &str) -> Result<(), Error> {
    client.execute(include_str!("../sql/users/delete_sessions.sql"), &[&login]).await?;
    client.execute(include_str!("../sql/users/revoke_principal.sql"), &[&login]).await?;
    Ok(())
}

pub async fn list_grants(client: &impl GenericClient) -> Result<Vec<GrantRow>, Error> {
    let rows = client.query(include_str!("../sql/users/list_grants.sql"), &[]).await?;
    Ok(rows
        .iter()
        .map(|row| GrantRow { workspace: row.get(0), login: row.get(1), role: row.get(2) })
        .collect())
}

pub async fn open_session(client: &impl GenericClient, token_hash: &str, login: &str, hours: i32) -> Result<(), Error> {
    client
        .execute(include_str!("../sql/users/open_session.sql"), &[&token_hash, &login, &hours])
        .await?;
    Ok(())
}

pub async fn session(client: &impl GenericClient, token_hash: &str) -> Result<Option<Account>, Error> {
    Ok(client
        .query_opt(include_str!("../sql/users/session.sql"), &[&token_hash])
        .await?
        .as_ref()
        .map(|row| account_from(row, false)))
}

pub async fn close_session(client: &impl GenericClient, token_hash: &str) -> Result<(), Error> {
    client.execute(include_str!("../sql/users/close_session.sql"), &[&token_hash]).await?;
    Ok(())
}

pub async fn list_tokens(client: &impl GenericClient, principal: Option<&str>) -> Result<Vec<TokenRow>, Error> {
    let rows = client.query(include_str!("../sql/users/list_tokens.sql"), &[&principal]).await?;
    Ok(rows
        .iter()
        .map(|row| TokenRow {
            id: row.get(0),
            workspace: row.get(1),
            label: row.get(2),
            principal: row.get(3),
            revoked: row.get(4),
            created_at: row.get(5),
        })
        .collect())
}

pub async fn insert_token(
    client: &impl GenericClient,
    workspace: Uuid,
    token_hash: &str,
    principal: &str,
    label: &str,
    ttl_sec: Option<i32>,
) -> Result<(), Error> {
    if principal != "local" {
        let account = by_login(client, principal).await?.ok_or_else(|| Error::Rejected("пользователь не найден".into()))?;
        if !account.is_active {
            return Err(Error::Rejected("учётная запись выключена".into()));
        }
        if !account.is_admin {
            let allowed = crate::release::grant_allows(client, principal, workspace, "read_only").await?;
            if !allowed {
                return Err(Error::Rejected("нет права на этот проект".into()));
            }
        }
    }
    client
        .execute(
            include_str!("../sql/users/insert_token.sql"),
            &[&workspace, &token_hash, &principal, &label, &ttl_sec],
        )
        .await?;
    Ok(())
}

pub async fn access_audit(client: &impl GenericClient) -> Result<Vec<Value>, Error> {
    let rows = client.query(include_str!("../sql/users/access_audit.sql"), &[]).await?;
    Ok(rows
        .iter()
        .map(|row| {
            json!({
                "id": row.get::<_, i64>(0),
                "login": row.get::<_, String>(1),
                "workspace": row.get::<_, Option<String>>(2),
                "action": row.get::<_, String>(3),
                "created_at": row.get::<_, String>(4),
            })
        })
        .collect())
}

pub async fn pg_audit(client: &impl GenericClient) -> Result<Vec<Value>, Error> {
    let rows = client.query(include_str!("../sql/users/pg_audit.sql"), &[]).await?;
    Ok(rows
        .iter()
        .map(|row| {
            json!({
                "id": row.get::<_, i64>(0),
                "table": row.get::<_, String>(1),
                "action": row.get::<_, String>(2),
                "confirmed": row.get::<_, bool>(3),
                "detail": row.get::<_, Value>(4),
                "created_at": row.get::<_, String>(5),
            })
        })
        .collect())
}

pub async fn revoke_token(client: &impl GenericClient, id: i64, principal: Option<&str>) -> Result<(), Error> {
    let n = client.execute(include_str!("../sql/users/revoke_token.sql"), &[&id, &principal]).await?;
    if n == 0 {
        return Err(Error::Rejected("токен не найден или уже отозван".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_allows_letters_digits_and_a_few_marks() {
        assert!(valid_login("ivan"));
        assert!(valid_login("a.b_c@d-e"));
        assert!(!valid_login(""));
        assert!(!valid_login("иван"));
        assert!(!valid_login("a b"));
        assert!(!valid_login(&"a".repeat(65)));
    }
}
