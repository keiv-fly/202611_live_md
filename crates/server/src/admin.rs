use super::*;
use auth::{Address, User};
use axum::Extension;
use uuid::Uuid;

pub struct Admin {
    pub owner: String,
    // Serialize owner actions while leaving sign-in and live sessions responsive during SMTP.
    changes: Mutex<()>,
}
impl Admin {
    pub fn new(owner: String) -> Self {
        Self {
            owner,
            changes: Mutex::new(()),
        }
    }
    fn authorize(&self, user: &User) -> Result<()> {
        if user.email != self.owner {
            return Err(Error(
                StatusCode::FORBIDDEN,
                "Workspace owner access required".into(),
            ));
        }
        Ok(())
    }
}

pub async fn users(State(app): State<App>, Extension(user): Extension<User>) -> Api {
    app.admin.authorize(&user)?;
    let db = app.identity_db.lock().unwrap();
    let mut query = db.prepare("SELECT email FROM members ORDER BY email != ?1, email")?;
    let members = query
        .query_map([&app.admin.owner], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut query = db.prepare("SELECT email, expires FROM invites WHERE email NOT IN (SELECT email FROM members) ORDER BY email")?;
    let invitations = query
        .query_map([], |r| {
            let email: String = r.get(0)?;
            let expires: i64 = r.get(1)?;
            Ok(json!({"email":email, "expires":expires}))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Json(json!({"members":members, "invitations":invitations})))
}

fn is_member(db: &Connection, email: &str) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM members WHERE email=?)",
        [email],
        |r| r.get(0),
    )
}

pub async fn invite(
    State(app): State<App>,
    Extension(user): Extension<User>,
    Json(req): Json<Address>,
) -> Api {
    app.admin.authorize(&user)?;
    let email = auth::normalize(&req.email)?;
    run(move || {
        let _guard = app.admin.changes.lock().unwrap();
        if is_member(&app.identity_db.lock().unwrap(), &email)? {
            return Err(Error::conflict("This person is already a member"));
        }
        let token = Uuid::new_v4().simple().to_string();
        app.mail.deliver(&email, "Invitation to Live Markdown",
            &format!("Open {}/#invite={token} to join as {email}. This invitation expires in seven days.", app.origin))?;
        let mut db = app.identity_db.lock().unwrap();
        // A pending invite can be accepted while a replacement email is in transit.
        if !is_member(&db, &email)? {
            auth::save_invitation(&mut db, &email, &token, 7 * 86400)?;
        }
        Ok(Json(json!({"ok":true})))
    }).await
}

pub async fn remove_member(
    State(app): State<App>,
    Extension(user): Extension<User>,
    Json(req): Json<Address>,
) -> Api {
    app.admin.authorize(&user)?;
    let email = auth::normalize(&req.email)?;
    if email == app.admin.owner {
        return Err(Error::conflict("The workspace owner must retain access"));
    }
    remove(app, email, true).await
}

pub async fn revoke(
    State(app): State<App>,
    Extension(user): Extension<User>,
    Json(req): Json<Address>,
) -> Api {
    app.admin.authorize(&user)?;
    remove(app, auth::normalize(&req.email)?, false).await
}

async fn remove(app: App, email: String, member: bool) -> Api {
    run(move || {
        let _guard = app.admin.changes.lock().unwrap();
        let mut db = app.identity_db.lock().unwrap();
        let tx = db.transaction()?;
        if member {
            if tx.execute("DELETE FROM members WHERE email=?", [&email])? == 0 {
                return Err(Error::conflict("This person is no longer a member"));
            }
            tx.execute("DELETE FROM sessions WHERE email=?", [&email])?;
        } else if is_member(&tx, &email)? {
            return Err(Error::conflict("This person is already a member"));
        }
        let removed = tx.execute("DELETE FROM invites WHERE email=?", [&email])?;
        if !member && removed == 0 {
            return Err(Error::conflict("This invitation no longer exists"));
        }
        tx.execute("DELETE FROM invitation_tokens WHERE email=?", [&email])?;
        tx.execute("DELETE FROM codes WHERE email=?", [&email])?;
        tx.commit()?;
        Ok(Json(json!({"ok":true})))
    })
    .await
}
