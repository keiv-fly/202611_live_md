use super::*;
use axum::Extension;
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    io::Write,
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

#[derive(Clone)]
pub struct Mail {
    local: bool,
    command: String,
    from: Option<String>,
}
impl Mail {
    pub fn new(loopback: bool) -> anyhow::Result<Self> {
        let local = env::var("LIVE_MD_DEV_MAIL").as_deref() == Ok("1");
        if local && !loopback {
            anyhow::bail!("Development mail requires a loopback bind");
        }
        Ok(Self {
            local,
            command: env::var("LIVE_MD_SENDMAIL").unwrap_or_else(|_| "/usr/sbin/sendmail".into()),
            from: env::var("LIVE_MD_MAIL_FROM")
                .ok()
                .map(|email| normalize(&email).map_err(|e| anyhow::anyhow!(e.1)))
                .transpose()?,
        })
    }
    pub fn deliver(&self, to: &str, subject: &str, body: &str) -> Result<()> {
        if self.local {
            eprintln!("[development mail] To: {to}\n{subject}\n{body}");
            return Ok(());
        }
        if !std::path::Path::new(&self.command).is_file() {
            return Err(Error(
                StatusCode::SERVICE_UNAVAILABLE,
                "Email delivery is not configured".into(),
            ));
        }
        let mut child = Command::new(&self.command)
            .args(["-i", "-t"])
            .stdin(Stdio::piped())
            .spawn()?;
        let mut stdin = child.stdin.take().unwrap();
        let written = (|| {
            if let Some(from) = &self.from {
                writeln!(stdin, "From: {from}")?;
            }
            write!(
                stdin,
                "To: {to}\nSubject: {subject}\nContent-Type: text/plain; charset=UTF-8\n\n{body}"
            )
        })();
        drop(stdin);
        let status = child.wait()?;
        written?;
        if !status.success() {
            return Err(Error(
                StatusCode::BAD_GATEWAY,
                "Email delivery failed".into(),
            ));
        }
        Ok(())
    }
}
pub fn normalize(value: &str) -> Result<String> {
    let s = value.trim().to_ascii_lowercase();
    let (a, b) = s
        .split_once('@')
        .ok_or_else(|| Error::bad("Enter a valid email"))?;
    if s.len() > 254
        || a.is_empty()
        || !b.contains('.')
        || !a
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".!#$%&'*+-/=?^_{}~".contains(&c))
        || !b
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-".contains(&c))
    {
        return Err(Error::bad("Enter a valid email"));
    }
    Ok(s)
}
pub(super) fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}
pub(super) fn hash(s: &str) -> String {
    format!("{:x}", Sha256::digest(s.as_bytes()))
}
pub fn init(db: &Connection, owner: &str) -> rusqlite::Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS members(email TEXT PRIMARY KEY);
CREATE TABLE IF NOT EXISTS passwords(email TEXT PRIMARY KEY, encoded TEXT NOT NULL, attempts INTEGER NOT NULL DEFAULT 0, window_start INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS invites(email TEXT PRIMARY KEY,expires INTEGER);
CREATE TABLE IF NOT EXISTS invitation_tokens(email TEXT PRIMARY KEY,digest TEXT NOT NULL UNIQUE);
CREATE TABLE IF NOT EXISTS codes(email TEXT PRIMARY KEY,digest TEXT NOT NULL, issued INTEGER NOT NULL, attempts INTEGER DEFAULT 0);
CREATE TABLE IF NOT EXISTS sessions(digest TEXT PRIMARY KEY,email TEXT NOT NULL,expires INTEGER NOT NULL);")?;
    db.execute("INSERT OR IGNORE INTO members VALUES(?)", [owner])?;
    Ok(())
}
pub fn cookie(headers: &HeaderMap) -> Option<String> {
    headers
        .get(header::COOKIE)?
        .to_str()
        .ok()?
        .split(';')
        .find_map(|s| s.trim().strip_prefix("livemd_session=").map(str::to_owned))
}
pub fn identity(app: &App, token: &str) -> Result<String> {
    app.identity_db
        .lock()
        .unwrap()
        .query_row(
            "SELECT email FROM sessions JOIN members USING(email) WHERE digest=? AND expires>?",
            params![hash(token), now()],
            |r| r.get(0),
        )
        .optional()?
        .ok_or_else(Error::denied)
}
#[derive(Clone)]
pub struct User {
    pub email: String,
    pub token: String,
}
#[derive(Deserialize)]
pub struct Address {
    pub email: String,
}
#[derive(Deserialize)]
pub struct Verify {
    email: String,
    code: String,
}
pub async fn me(State(app): State<App>, Extension(user): Extension<User>) -> Api {
    Ok(Json(
        json!({"email":user.email, "isAdmin":user.email == app.admin.owner, "needsPassword": !passwords::has_password(&app, &user.email)?}),
    ))
}

pub fn issue_invitation(
    db: &mut Connection,
    email: &str,
    lifetime_seconds: i64,
) -> rusqlite::Result<String> {
    let token = Uuid::new_v4().simple().to_string();
    let tx = db.transaction()?;
    write_invitation(
        &tx,
        spaces::DEFAULT,
        email,
        "Admin",
        &token,
        lifetime_seconds,
    )?;
    tx.commit()?;
    Ok(token)
}
pub fn write_invitation(
    tx: &rusqlite::Transaction,
    space: &str,
    email: &str,
    role: &str,
    token: &str,
    lifetime: i64,
) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT OR REPLACE INTO space_invites(space,email,role,expires,digest) VALUES(?,?,?,?,?)",
        params![space, email, role, now() + lifetime, hash(token)],
    )?;
    Ok(())
}
pub async fn login(State(app): State<App>, Json(req): Json<Address>) -> Api {
    let email = normalize(&req.email)?;
    run(move||{
        let random=Uuid::new_v4().as_u128() as u64;
        let code=format!("{:08}",random%100_000_000);
        let issue={
            let db=app.identity_db.lock().unwrap();
            let allowed:bool=db.query_row("SELECT EXISTS(SELECT email FROM members WHERE email=?1 UNION SELECT email FROM space_invites WHERE email=?1 AND expires>?2)",params![email,now()],|r|r.get(0))?;
            allowed && db.execute("INSERT INTO codes VALUES(?,?,?,0) ON CONFLICT(email) DO UPDATE SET digest=excluded.digest,issued=excluded.issued,attempts=0 WHERE issued < excluded.issued-30",params![email,hash(&code),now()])?>0
        };
        if issue{app.mail.deliver(&email,"Your Live Markdown sign-in code",&format!("Your sign-in code is {code}. It expires in ten minutes."))?;}
        Ok(Json(json!({"ok":true})))
    }).await
}
pub async fn verify(State(app): State<App>, Json(req): Json<Verify>) -> Result<Response> {
    let email = normalize(&req.email)?;
    let mut db = app.identity_db.lock().unwrap();
    let tx = db.transaction()?;
    let digest: Option<String> = tx
        .query_row(
            "SELECT digest FROM codes WHERE email=? AND attempts<5 AND issued>?",
            params![email, now() - 600],
            |r| r.get(0),
        )
        .optional()?;
    if digest.as_ref() != Some(&hash(req.code.trim())) {
        tx.execute(
            "UPDATE codes SET attempts=attempts+1 WHERE email=?",
            [&email],
        )?;
        tx.commit()?;
        return Err(Error(
            StatusCode::UNAUTHORIZED,
            "Invalid or expired code".into(),
        ));
    }
    tx.execute("INSERT OR IGNORE INTO roles SELECT space,email,role FROM space_invites WHERE email=? AND expires>?",params![email,now()])?;
    tx.execute("DELETE FROM space_invites WHERE email=?", [&email])?;
    finish_login(&app, tx, email)
}

#[derive(Deserialize)]
pub struct InviteToken {
    token: String,
}
pub async fn redeem(State(app): State<App>, Json(req): Json<InviteToken>) -> Result<Response> {
    let mut db = app.identity_db.lock().unwrap();
    let tx = db.transaction()?;
    let digest = hash(&req.token);
    let email: String = tx
        .query_row(
            "SELECT email FROM space_invites WHERE digest=? AND expires>?",
            params![digest, now()],
            |row| row.get(0),
        )
        .optional()?
        .ok_or_else(|| {
            Error(
                StatusCode::UNAUTHORIZED,
                "Invalid or expired invitation".into(),
            )
        })?;
    tx.execute(
        "INSERT OR IGNORE INTO roles SELECT space,email,role FROM space_invites WHERE digest=?",
        [&digest],
    )?;
    tx.execute("DELETE FROM space_invites WHERE digest=?", [digest])?;
    finish_login(&app, tx, email)
}

pub(super) fn finish_login(
    app: &App,
    tx: rusqlite::Transaction<'_>,
    email: String,
) -> Result<Response> {
    tx.execute(
        "INSERT OR IGNORE INTO members SELECT email FROM roles WHERE email=?",
        [&email],
    )?;
    let member: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM members WHERE email=?)",
        [&email],
        |r| r.get(0),
    )?;
    if !member {
        return Err(Error::denied());
    }
    tx.execute("DELETE FROM invites WHERE email=?", [&email])?;
    tx.execute("DELETE FROM invitation_tokens WHERE email=?", [&email])?;
    tx.execute("DELETE FROM codes WHERE email=?", [&email])?;
    let token = Uuid::new_v4().simple().to_string();
    tx.execute("DELETE FROM sessions WHERE expires<=?", [now()])?;
    tx.execute(
        "INSERT INTO sessions VALUES(?,?,?)",
        params![hash(&token), email, now() + 7 * 86400],
    )?;
    tx.commit()?;
    let secure = if app.origin.starts_with("https://") {
        "; Secure"
    } else {
        ""
    };
    Ok((
        [(
            header::SET_COOKIE,
            format!(
                "livemd_session={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age=604800{secure}"
            ),
        )],
        Json(json!({"email":email})),
    )
        .into_response())
}
pub async fn logout(State(app): State<App>, Extension(user): Extension<User>) -> Result<Response> {
    app.identity_db
        .lock()
        .unwrap()
        .execute("DELETE FROM sessions WHERE digest=?", [hash(&user.token)])?;
    Ok((
        [(
            header::SET_COOKIE,
            "livemd_session=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0",
        )],
        Json(json!({"ok":true})),
    )
        .into_response())
}
