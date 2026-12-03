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
    pub fn authorize(&self, user: &User) -> Result<()> {
        if user.email != self.owner {
            return Err(Error(
                StatusCode::FORBIDDEN,
                "Workspace owner access required".into(),
            ));
        }
        Ok(())
    }
}

pub async fn users(Extension(app): Extension<App>, Extension(user): Extension<User>) -> Api {
    app.admin.authorize(&user)?;
    let db = app.identity_db.lock().unwrap();
    let mut query = db.prepare("SELECT email,role FROM members JOIN roles USING(email) WHERE space=? ORDER BY email != ?2,email")?;
    let roles = query
        .query_map(rusqlite::params![app.space, app.admin.owner], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let members: Vec<_> = roles.iter().map(|(email, _)| email).collect();
    let mut query =
        db.prepare("SELECT email, expires, role FROM space_invites WHERE space=? ORDER BY email")?;
    let invitations = query
        .query_map([&app.space], |r| {
            let email: String = r.get(0)?;
            let expires: i64 = r.get(1)?;
            Ok(json!({"email":email, "expires":expires,"role":r.get::<_,String>(2)?}))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Json(
        json!({"members":members, "invitations":invitations,"roles":roles.iter().cloned().collect::<HashMap<_,_>>()}),
    ))
}

#[derive(serde::Deserialize)]
pub struct Assignment {
    email: String,
    role: Option<String>,
}
impl Assignment {
    fn role(&self) -> Result<&str> {
        match self.role.as_deref().unwrap_or("Contributor") {
            r @ ("Admin" | "Contributor") => Ok(r),
            _ => Err(Error::bad("Choose Admin or Contributor")),
        }
    }
}
pub async fn invite(
    Extension(app): Extension<App>,
    Extension(user): Extension<User>,
    Json(req): Json<Assignment>,
) -> Api {
    app.admin.authorize(&user)?;
    let email = auth::normalize(&req.email)?;
    let role = req.role()?.to_owned();
    run(move || {
        let _guard = app.admin.changes.lock().unwrap();
        if email == app.admin.owner {
            return Err(Error::conflict("The workspace owner already has access"));
        }
        if spaces::role(&app.identity_db.lock().unwrap(), &app.space, &email)?.is_some() {
            app.mail.deliver(
                &email,
                "Invitation to Live Markdown",
                &format!(
                    "You have access to this Live Markdown workspace. Open {}/?workspace={} and sign in as {email}. For your first sign-in, choose “Sign in with an email code”.",
                    app.origin, app.space
                ),
            )?;
            return Ok(Json(json!({"ok":true})));
        }
        let token = Uuid::new_v4().simple().to_string();
        app.mail.deliver(&email, "Invitation to Live Markdown",
            &format!("Open {}/?workspace={}#invite={token} to join as {email}. This invitation expires in seven days.", app.origin,app.space))?;
        let mut db = app.identity_db.lock().unwrap();
        let tx=db.transaction()?;
        if spaces::role(&tx,&app.space,&email)?.is_none() {
            auth::write_invitation(&tx,&app.space,&email,&role,&token,7*86400)?;
        }
        tx.commit()?;
        Ok(Json(json!({"ok":true})))
    }).await
}

pub async fn remove_member(
    Extension(app): Extension<App>,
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
    Extension(app): Extension<App>,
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
        let table = if member { "roles" } else { "space_invites" };
        if tx.execute(
            &format!("DELETE FROM {table} WHERE space=? AND email=?"),
            rusqlite::params![app.space, email],
        )? == 0
        {
            return Err(Error::conflict("Workspace access has already changed"));
        }
        let remaining: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM roles WHERE email=?)",
            [&email],
            |r| r.get(0),
        )?;
        if member && !remaining {
            for table in [
                "members",
                "sessions",
                "passwords",
                "codes",
                "invites",
                "invitation_tokens",
            ] {
                tx.execute(&format!("DELETE FROM {table} WHERE email=?"), [&email])?;
            }
        }
        tx.commit()?;
        Ok(Json(json!({"ok":true})))
    })
    .await
}

pub async fn add_member(
    Extension(app): Extension<App>,
    Extension(user): Extension<User>,
    Json(req): Json<Assignment>,
) -> Api {
    app.admin.authorize(&user)?;
    let email = auth::normalize(&req.email)?;
    let role = req.role()?.to_owned();
    if email == app.admin.owner {
        return Err(Error::conflict(
            "Global admin retains workspace administration",
        ));
    }
    run(move || {
        let _guard = app.admin.changes.lock().unwrap();
        let mut db = app.identity_db.lock().unwrap();
        let tx = db.transaction()?;
        tx.execute("INSERT OR IGNORE INTO members(email) VALUES(?)", [&email])?;
        tx.execute(
            "INSERT OR REPLACE INTO roles VALUES(?,?,?)",
            rusqlite::params![app.space, email, role],
        )?;
        tx.execute(
            "DELETE FROM space_invites WHERE space=? AND email=?",
            rusqlite::params![app.space, email],
        )?;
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
fn github_url(url: &str) -> bool {
    let valid_part = |s: &str| {
        !s.is_empty()
            && s.len() <= 100
            && s != "."
            && s != ".."
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    };
    url.strip_prefix("https://github.com/")
        .and_then(|path| path.split_once('/'))
        .is_some_and(|(owner, repo)| valid_part(owner) && valid_part(repo.trim_end_matches(".git")))
}

pub async fn remotes(Extension(app): Extension<App>, Extension(user): Extension<User>) -> Api {
    spaces::admin(&app, &user)?;
    run(move || {
        let _guard = app.admin.changes.lock().unwrap();
        let names = git_remote(&app, &[])?;
        let mut credentials = Vec::new();
        for name in names.lines() {
            let url = git_remote(&app, &["get-url", "--", name])?;
            let url = url.trim_end();
            if github_url(url) {
                let file = git::credential_file(&app.repo.join(".git"), name);
                credentials
                    .push(json!({"name": name, "url": url, "configured": file.try_exists()?}));
            }
        }
        Ok(Json(
            json!({"remotes":names.lines().collect::<Vec<_>>(), "credentials":credentials}),
        ))
    })
    .await
}
pub async fn add_remote(
    Extension(app): Extension<App>,
    Extension(user): Extension<User>,
    Json(req): Json<Remote>,
) -> Api {
    spaces::admin(&app, &user)?;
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
    if !github_url(url) {
        return Err(Error::bad(
            "Enter a GitHub HTTPS repository URL such as https://github.com/team/notes.git",
        ));
    }
    let (name, url) = (name.to_owned(), url.to_owned());
    run(move || {
        let _guard = app.admin.changes.lock().unwrap();
        let exists = git_remote(&app, &[])?.lines().any(|remote| remote == name);
        if exists && git_remote(&app, &["get-url", "--", &name])?.trim_end() != url {
            git::remove_credential(&git::credential_file(&app.repo.join(".git"), &name))?;
        }
        git_remote(
            &app,
            &[if exists { "set-url" } else { "add" }, "--", &name, &url],
        )?;
        Ok(Json(json!({"ok":true})))
    })
    .await
}

#[derive(serde::Deserialize)]
pub struct RemoteCredential {
    name: String,
    url: String,
    token: Option<String>,
}

pub async fn set_credential(
    Extension(app): Extension<App>,
    Extension(user): Extension<User>,
    Json(req): Json<RemoteCredential>,
) -> Api {
    spaces::admin(&app, &user)?;
    let path = req
        .url
        .strip_prefix("https://github.com/")
        .filter(|_| github_url(&req.url))
        .ok_or_else(|| Error::bad("Select a GitHub HTTPS remote"))?
        .to_owned();
    if let Some(token) = &req.token {
        if token.len() > 512
            || !token.strip_prefix("github_pat_").is_some_and(|rest| {
                !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            })
        {
            return Err(Error::bad(
                "Enter a fine-grained GitHub personal access token",
            ));
        }
    }
    run(move || {
        let _guard = app.admin.changes.lock().unwrap();
        if git_remote(&app, &["get-url", "--", &req.name])?.trim_end() != req.url {
            return Err(Error::conflict(
                "Remote changed. Reload the admin page and try again.",
            ));
        }
        let file = git::credential_file(&app.repo.join(".git"), &req.name);
        if let Some(token) = req.token {
            git::save_credential(&file, &path, &token)?;
        } else {
            git::remove_credential(&file)?;
        }
        Ok(Json(json!({"ok":true})))
    })
    .await
}
