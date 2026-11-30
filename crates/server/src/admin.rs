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
            tx.execute("DELETE FROM passwords WHERE email=?", [&email])?;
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

pub async fn add_member(
    State(app): State<App>,
    Extension(user): Extension<User>,
    Json(req): Json<Address>,
) -> Api {
    app.admin.authorize(&user)?;
    let email = auth::normalize(&req.email)?;
    run(move || {
        let _guard = app.admin.changes.lock().unwrap();
        let mut db = app.identity_db.lock().unwrap();
        let tx = db.transaction()?;
        if tx.execute("INSERT OR IGNORE INTO members(email) VALUES(?)", [&email])? == 0 {
            return Err(Error::conflict("This person is already a member"));
        }
        tx.execute("DELETE FROM invites WHERE email=?", [&email])?;
        tx.execute("DELETE FROM invitation_tokens WHERE email=?", [&email])?;
        tx.commit()?;
        Ok(Json(json!({"ok":true})))
    })
    .await
}

#[derive(serde::Deserialize)]
pub struct Remote {
    name: String,
    url: String,
}

fn git_remote(app: &App, args: &[&str]) -> Result<String> {
    let result = std::process::Command::new("git")
        .current_dir(&app.repo)
        .arg("remote")
        .args(args)
        .output()?;
    if !result.status.success() {
        return Err(Error::conflict(
            "Could not configure this remote. Check the name is available.",
        ));
    }
    Ok(String::from_utf8_lossy(&result.stdout).into_owned())
}
pub async fn remotes(State(app): State<App>, Extension(user): Extension<User>) -> Api {
    app.admin.authorize(&user)?;
    run(move || {
        Ok(Json(
            json!({"remotes":git_remote(&app,&[])?.lines().collect::<Vec<_>>()}),
        ))
    })
    .await
}
pub async fn add_remote(
    State(app): State<App>,
    Extension(user): Extension<User>,
    Json(req): Json<Remote>,
) -> Api {
    app.admin.authorize(&user)?;
    let name = req.name.trim();
    if name.is_empty()
        || name.len() > 80
        || !name.as_bytes()[0].is_ascii_alphanumeric()
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    {
        return Err(Error::bad("Use a remote name such as origin or team-repo"));
    }
    let url = req.url.trim().trim_end_matches('/');
    let valid_part = |s: &str| {
        !s.is_empty()
            && s.len() <= 100
            && s != "."
            && s != ".."
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    };
    if !url
        .strip_prefix("https://github.com/")
        .and_then(|path| path.split_once('/'))
        .is_some_and(|(owner, repo)| valid_part(owner) && valid_part(repo.trim_end_matches(".git")))
    {
        return Err(Error::bad(
            "Enter a GitHub HTTPS repository URL such as https://github.com/team/notes.git",
        ));
    }
    let (name, url) = (name.to_owned(), url.to_owned());
    run(move || {
        let _guard = app.admin.changes.lock().unwrap();
        git_remote(&app, &["add", "--", &name, &url])?;
        Ok(Json(json!({"ok":true})))
    })
    .await
}
