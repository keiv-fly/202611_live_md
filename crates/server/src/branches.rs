// Each checked-out branch has its own draft files, collaboration rooms, search index and staging areas.
use super::*;
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use sha2::{Digest, Sha256};
use std::process::Command;

pub struct Branch(pub App);
impl FromRequestParts<App> for Branch {
    type Rejection = Error;
    async fn from_request_parts(parts: &mut Parts, _root: &App) -> Result<Self> {
        let app = parts.extensions.get::<App>().ok_or_else(spaces::denied)?;
        let params = axum::extract::Query::<HashMap<String, String>>::try_from_uri(&parts.uri)
            .map_err(|_| Error::bad("Invalid branch"))?;
        let Some(name) = params.get("branch").filter(|n| !n.is_empty()).cloned() else {
            return Ok(Self(app.clone()));
        };
        let app = app.clone();
        run(move || select(&app, &name)).await.map(Self)
    }
}
fn git(app: &App, args: &[&str]) -> Result<String> {
    let output = Command::new("git")
        .current_dir(&app.repo)
        .args(["-c", "core.hooksPath=/dev/null"])
        .args(args)
        .output()?;
    if !output.status.success() {
        return Err(Error::bad("Cannot open branch"));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().into())
}
fn select(root: &App, name: &str) -> Result<App> {
    if name == root.default_branch {
        return Ok(root.clone());
    }
    let mut branches = root.branches.lock().unwrap();
    if let Some(app) = branches.get(name) {
        return Ok(app.clone());
    }
    if name.len() > 200
        || name.starts_with('-')
        || name.contains("..")
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b))
    {
        return Err(Error::bad("Invalid branch name"));
    }
    let data = root
        .data
        .join("branches")
        .join(format!("{:x}", Sha256::digest(name.as_bytes())));
    let repo = data.join("repo");
    fs::create_dir_all(&data)?;
    if !repo.join(".git").is_file() {
        let local = format!("refs/heads/{name}");
        let remote = format!("refs/remotes/origin/{name}");
        let path = repo
            .to_str()
            .ok_or_else(|| Error::bad("Invalid workspace path"))?;
        if git(root, &["show-ref", "--verify", "--quiet", &local]).is_ok() {
            git(root, &["worktree", "add", "--", path, name])?;
        } else if git(root, &["show-ref", "--verify", "--quiet", &remote]).is_ok() {
            git(
                root,
                &[
                    "worktree",
                    "add",
                    "--track",
                    "-b",
                    name,
                    path,
                    &format!("origin/{name}"),
                ],
            )?;
        } else {
            return Err(Error::bad("Unknown branch"));
        }
    }
    let db = Connection::open(data.join("workspace.sqlite"))?;
    workspace::init(&db, &repo)?;
    let app = Arc::new(Service {
        space: root.space.clone(),
        spaces: Mutex::default(),
        repo,
        data,
        db: Mutex::new(db),
        workspace: Mutex::new(HashMap::new()),
        origin: root.origin.clone(),
        mail: root.mail.clone(),
        admin: root.admin.clone(),
        identity_db: root.identity_db.clone(),
        default_branch: name.into(),
        branches: Mutex::new(HashMap::new()),
    });
    branches.insert(name.into(), app.clone());
    Ok(app)
}
pub async fn list(axum::Extension(app): axum::Extension<App>) -> Api {
    run(move || {
        let refs = git(
            &app,
            &[
                "for-each-ref",
                "--format=%(refname)",
                "refs/heads",
                "refs/remotes/origin",
            ],
        )?;
        let names: std::collections::BTreeSet<_> = refs
            .lines()
            .filter_map(|r| {
                r.strip_prefix("refs/heads/")
                    .or_else(|| r.strip_prefix("refs/remotes/origin/"))
            })
            .filter(|s| *s != "HEAD")
            .collect();
        Ok(Json(json!({"branches":names,"default":app.default_branch})))
    })
    .await
}
