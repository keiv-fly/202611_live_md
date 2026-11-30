use super::*;
use argon2::{
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use axum::Extension;
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;
use tokio::sync::Semaphore;

static HASH_SLOTS: Semaphore = Semaphore::const_new(4);

pub fn has_password(app: &App, email: &str) -> Result<bool> {
    Ok(app.identity_db.lock().unwrap().query_row(
        "SELECT EXISTS(SELECT 1 FROM passwords WHERE email=?)",
        [email],
        |r| r.get(0),
    )?)
}

pub async fn require_setup(
    State(app): State<App>,
    Extension(user): Extension<auth::User>,
    req: axum::extract::Request,
    next: Next,
) -> Result<Response> {
    if !has_password(&app, &user.email)? {
        return Err(Error(
            StatusCode::FORBIDDEN,
            "Set your initial password to open the workspace".into(),
        ));
    }
    Ok(next.run(req).await)
}

#[derive(Deserialize)]
pub struct Login {
    email: String,
    password: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    current_password: Option<String>,
    password: String,
}

fn wrong() -> Error {
    Error(
        StatusCode::UNAUTHORIZED,
        "Incorrect email or password".into(),
    )
}
fn busy() -> Error {
    Error(
        StatusCode::TOO_MANY_REQUESTS,
        "Too many attempts. Try again later.".into(),
    )
}
fn matches(encoded: &str, password: &str) -> bool {
    PasswordHash::new(encoded).is_ok_and(|hash| {
        Argon2::default()
            .verify_password(password.as_bytes(), &hash)
            .is_ok()
    })
}
// Reserve an attempt before releasing the database lock for the expensive verification.
fn reserve(app: &App, email: &str) -> Result<Option<String>> {
    let db = app.identity_db.lock().unwrap();
    let encoded = db
        .query_row(
            "SELECT encoded FROM passwords WHERE email=?",
            [email],
            |r| r.get(0),
        )
        .optional()?;
    if encoded.is_some() {
        let now = auth::now();
        if db.execute(
            "UPDATE passwords SET attempts=CASE WHEN window_start<=?2 THEN 1 ELSE attempts+1 END,
            window_start=CASE WHEN window_start<=?2 THEN ?3 ELSE window_start END
            WHERE email=?1 AND (window_start<=?2 OR attempts<10)",
            params![email, now - 300, now],
        )? == 0
        {
            return Err(busy());
        }
    }
    Ok(encoded)
}

pub async fn login(State(app): State<App>, Json(req): Json<Login>) -> Result<Response> {
    let email = auth::normalize(&req.email)?;
    if req.password.len() > 1024 {
        return Err(wrong());
    }
    let slot = HASH_SLOTS.try_acquire().map_err(|_| busy())?;
    run(move || {
        let _slot = slot;
        let encoded = reserve(&app, &email)?.ok_or_else(wrong)?;
        if !matches(&encoded, &req.password) {
            return Err(wrong());
        }
        let mut db = app.identity_db.lock().unwrap();
        let tx = db.transaction()?;
        if tx.execute(
            "UPDATE passwords SET attempts=0 WHERE email=? AND encoded=?",
            params![email, encoded],
        )? != 1
        {
            return Err(wrong());
        }
        auth::finish_login(&app, tx, email)
    })
    .await
}

pub async fn save(
    State(app): State<App>,
    Extension(user): Extension<auth::User>,
    Json(req): Json<Change>,
) -> Api {
    if req.password.chars().count() < 12 || req.password.len() > 1024 {
        return Err(Error::bad(
            "Use at least 12 characters and at most 1024 bytes for your password",
        ));
    }
    let slot = HASH_SLOTS.try_acquire().map_err(|_| busy())?;
    run(move || {
        let _slot = slot;
        let old = reserve(&app, &user.email)?;
        if let Some(encoded) = &old {
            if !req
                .current_password
                .as_deref()
                .is_some_and(|p| p.len() <= 1024 && matches(encoded, p))
            {
                return Err(Error(
                    StatusCode::FORBIDDEN,
                    "Current password is incorrect".into(),
                ));
            }
        }
        let salt =
            SaltString::encode_b64(uuid::Uuid::new_v4().as_bytes()).expect("valid salt length");
        let encoded = Argon2::default()
            .hash_password(req.password.as_bytes(), &salt)
            .map_err(|_| {
                Error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Could not save password".into(),
                )
            })?
            .to_string();
        let mut db = app.identity_db.lock().unwrap();
        let tx = db.transaction()?;
        let token = auth::hash(&user.token);
        let valid: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions WHERE email=? AND digest=? AND expires>?)",
            params![user.email, token, auth::now()],
            |r| r.get(0),
        )?;
        if !valid {
            return Err(Error::denied());
        }
        let changed = if let Some(old) = old {
            tx.execute(
                "UPDATE passwords SET encoded=?, attempts=0 WHERE email=? AND encoded=?",
                params![encoded, user.email, old],
            )?
        } else {
            tx.execute(
                "INSERT OR IGNORE INTO passwords(email,encoded) VALUES(?,?)",
                params![user.email, encoded],
            )?
        };
        if changed != 1 {
            return Err(Error::conflict("Your password has changed. Sign in again."));
        }
        tx.execute(
            "DELETE FROM sessions WHERE email=? AND digest<>?",
            params![user.email, token],
        )?;
        tx.commit()?;
        Ok(Json(json!({"ok":true})))
    })
    .await
}
