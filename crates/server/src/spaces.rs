use super::*;
use axum::{extract::Query, Extension};
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;

pub const DEFAULT: &str = "default";

pub fn init(db: &Connection, owner: &str) -> rusqlite::Result<()> {
    let tx = db.unchecked_transaction()?;
    tx.execute_batch("CREATE TABLE IF NOT EXISTS spaces(id TEXT PRIMARY KEY,name TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS space_invites(space TEXT NOT NULL,email TEXT NOT NULL,role TEXT NOT NULL,expires INTEGER NOT NULL,digest TEXT UNIQUE NOT NULL,PRIMARY KEY(space,email));
        CREATE TABLE IF NOT EXISTS roles(space TEXT NOT NULL,email TEXT NOT NULL,role TEXT NOT NULL CHECK(role IN ('Admin','Contributor')),PRIMARY KEY(space,email));")?;
    if tx.execute(
        "INSERT OR IGNORE INTO spaces VALUES('default','Приказчик')",
        [],
    )? == 1
    {
        tx.execute("INSERT INTO roles SELECT 'default', email, CASE WHEN email=? THEN 'Admin' ELSE 'Contributor' END FROM members", [owner])?;
        tx.execute(
            "INSERT INTO space_invites SELECT 'default', email, CASE WHEN email=? THEN 'Admin' ELSE 'Contributor' END, expires, digest FROM invites JOIN invitation_tokens USING(email)",
            [owner],
        )?;
        tx.execute_batch("DELETE FROM invitation_tokens; DELETE FROM invites;")?;
    } else {
        tx.execute(
            "UPDATE spaces SET name='Приказчик' WHERE id='default' AND name='Workspace'",
            [],
        )?;
    }
    tx.commit()
}
pub fn role(db: &Connection, space: &str, email: &str) -> rusqlite::Result<Option<String>> {
    db.query_row(
        "SELECT role FROM roles WHERE space=? AND email=?",
        params![space, email],
        |r| r.get(0),
    )
    .optional()
}
pub fn denied() -> Error {
    Error(StatusCode::FORBIDDEN, "No access to this workspace".into())
}
pub fn check(app: &App, email: &str) -> Result<()> {
    role(&app.identity_db.lock().unwrap(), &app.space, email)?.ok_or_else(denied)?;
    Ok(())
}
pub fn admin(app: &App, user: &auth::User) -> Result<()> {
    if role(&app.identity_db.lock().unwrap(), &app.space, &user.email)?.as_deref() != Some("Admin")
    {
        return Err(Error(
            StatusCode::FORBIDDEN,
            "Workspace admin access required".into(),
        ));
    }
    Ok(())
}
fn open(root: &App, id: &str) -> Result<App> {
    if id == DEFAULT {
        return Ok(root.clone());
    }
    let mut cache = root.spaces.lock().unwrap();
    if let Some(app) = cache.get(id) {
        return Ok(app.clone());
    }
    let data = root.data.join("workspaces").join(id);
    let repo = data.join("repo");
    workspace::init_repo(&repo, None).map_err(|e| Error::conflict(e.to_string()))?;
    let db = Connection::open(data.join("workspace.sqlite"))?;
    workspace::init(&db, &repo)?;
    let app = Arc::new(Service {
        space: id.into(),
        spaces: Mutex::default(),
        repo,
        data,
        db: Mutex::new(db),
        workspace: Mutex::default(),
        branches: Mutex::default(),
        default_branch: "main".into(),
        origin: root.origin.clone(),
        mail: root.mail.clone(),
        admin: root.admin.clone(),
        identity_db: root.identity_db.clone(),
    });
    cache.insert(id.into(), app.clone());
    Ok(app)
}
#[derive(Deserialize)]
pub struct Selection {
    workspace: Option<String>,
}
pub async fn scope(
    State(root): State<App>,
    Extension(user): Extension<auth::User>,
    Query(q): Query<Selection>,
    mut req: axum::extract::Request,
    next: Next,
) -> Result<Response> {
    let id = q.workspace.unwrap_or_else(|| DEFAULT.into());
    let selected = run(move || {
        role(&root.identity_db.lock().unwrap(), &id, &user.email)?.ok_or_else(denied)?;
        open(&root, &id)
    })
    .await?;
    req.extensions_mut().insert(selected);
    Ok(next.run(req).await)
}
pub async fn list(State(root): State<App>, Extension(user): Extension<auth::User>) -> Api {
    let db = root.identity_db.lock().unwrap();
    let mut query = db.prepare(
        "SELECT id,name,role FROM spaces JOIN roles ON space=id WHERE email=? ORDER BY name,id",
    )?;
    let spaces=query.query_map([user.email],|r|Ok(json!({"id":r.get::<_,String>(0)?,"name":r.get::<_,String>(1)?,"role":r.get::<_,String>(2)?})))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Json(json!({"workspaces":spaces})))
}
#[derive(Deserialize)]
pub struct NewSpace {
    name: String,
}
pub async fn create(
    State(root): State<App>,
    Extension(user): Extension<auth::User>,
    Json(req): Json<NewSpace>,
) -> Api {
    root.admin.authorize(&user)?;
    let name = req.name.trim();
    if name.is_empty() || name.len() > 100 {
        return Err(Error::bad("Enter a workspace name of up to 100 bytes"));
    }
    let id = uuid::Uuid::new_v4().to_string();
    let db = root.identity_db.lock().unwrap();
    let tx = db.unchecked_transaction()?;
    tx.execute("INSERT INTO spaces VALUES(?,?)", params![id, name])?;
    tx.execute(
        "INSERT INTO roles VALUES(?,?,'Admin')",
        params![id, user.email],
    )?;
    tx.commit()?;
    Ok(Json(json!({"id":id})))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn migration_preserves_existing_roles_and_invitations_only_once() {
        let db = Connection::open_in_memory().unwrap();
        let owner = "owner@example.test";
        auth::init(&db, owner).unwrap();
        db.execute("INSERT INTO members VALUES('member@example.test')", [])
            .unwrap();
        db.execute(
            "INSERT INTO invites VALUES('invite@example.test',2000000000)",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO invitation_tokens VALUES('invite@example.test','old-digest')",
            [],
        )
        .unwrap();
        init(&db, owner).unwrap();
        assert_eq!(role(&db, DEFAULT, owner).unwrap().as_deref(), Some("Admin"));
        assert_eq!(
            role(&db, DEFAULT, "member@example.test")
                .unwrap()
                .as_deref(),
            Some("Contributor")
        );
        assert_eq!(role(&db, DEFAULT, "invite@example.test").unwrap(), None);
        let pending: String = db
            .query_row(
                "SELECT role FROM space_invites WHERE space='default' AND digest='old-digest'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(pending, "Contributor");
        db.execute("DELETE FROM roles WHERE email='member@example.test'", [])
            .unwrap();
        init(&db, owner).unwrap();
        assert_eq!(role(&db, DEFAULT, "member@example.test").unwrap(), None);
    }
}
