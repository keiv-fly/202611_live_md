mod admin;
mod auth;
mod branches;
mod git;
mod live;
mod passwords;
mod spaces;
mod workspace;

use axum::{
    extract::{DefaultBodyLimit, State},
    http::{header, HeaderMap, Method, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    env, fs,
    net::SocketAddr,
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tower_http::services::{ServeDir, ServeFile};

#[derive(Debug)]
struct Error(StatusCode, String);
impl Error {
    fn bad(message: impl Into<String>) -> Self {
        Self(StatusCode::BAD_REQUEST, message.into())
    }
    fn conflict(message: impl Into<String>) -> Self {
        Self(StatusCode::CONFLICT, message.into())
    }
    fn denied() -> Self {
        Self(StatusCode::UNAUTHORIZED, "Sign in required".into())
    }
}
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error":self.1}))).into_response()
    }
}
macro_rules! internal_error {
    ($($t:ty),* ) => {$(
        impl From<$t> for Error {
            fn from(e:$t)->Self { eprintln!("Workspace operation failed: {e}"); Self(StatusCode::INTERNAL_SERVER_ERROR, "Workspace operation failed".into()) }
        }
    )*};
}
internal_error!(std::io::Error, rusqlite::Error, tokio::task::JoinError);
type Result<T> = std::result::Result<T, Error>;
type Api = Result<Json<Value>>;
type App = Arc<Service>;

struct Service {
    space: String,
    spaces: Mutex<HashMap<String, App>>,
    admin: Arc<admin::Admin>,
    identity_db: Arc<Mutex<Connection>>,
    default_branch: String,
    branches: Mutex<HashMap<String, App>>,
    repo: PathBuf,
    data: PathBuf,
    origin: String,
    mail: auth::Mail,
    db: Mutex<Connection>,
    workspace: Mutex<HashMap<String, live::Room>>,
}

async fn run<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f).await?
}

async fn same_origin(
    State(app): State<App>,
    req: axum::extract::Request,
    next: Next,
) -> Result<Response> {
    let headers = req.headers();
    let origin = headers.get(header::ORIGIN).and_then(|h| h.to_str().ok());
    if origin.is_some_and(|value| value != app.origin)
        || (req.method() != Method::GET
            && origin.is_none()
            && headers
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.split(';').next())
                != Some("application/json"))
    {
        return Err(Error(StatusCode::FORBIDDEN, "Cross-origin request".into()));
    }
    let mut response = next.run(req).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    Ok(response)
}

async fn authorized(
    State(app): State<App>,
    mut req: axum::extract::Request,
    next: Next,
) -> Result<Response> {
    let token = auth::cookie(req.headers()).ok_or_else(Error::denied)?;
    let email = auth::identity(&app, &token)?;
    req.extensions_mut().insert(auth::User { email, token });
    Ok(next.run(req).await)
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let data = PathBuf::from(env::var("LIVE_MD_DATA").unwrap_or_else(|_| ".live-md".into()));
    let bind: SocketAddr = env::var("LIVE_MD_BIND")
        .unwrap_or_else(|_| "127.0.0.1:3000".into())
        .parse()?;
    let origin = env::var("LIVE_MD_ORIGIN")
        .unwrap_or_else(|_| format!("http://{bind}"))
        .trim_end_matches('/')
        .to_owned();
    let owner = auth::normalize(
        &env::var("LIVE_MD_OWNER")
            .map_err(|_| anyhow::anyhow!("Set LIVE_MD_OWNER to the workspace owner's email"))?,
    )
    .map_err(|e| anyhow::anyhow!(e.1))?;
    if let Some(command) = env::args().nth(1) {
        anyhow::ensure!(
            command == "owner-link" && env::args().len() == 2,
            "Expected owner-link"
        );
        anyhow::ensure!(
            origin.starts_with("https://"),
            "Set the public HTTPS origin"
        );
        let mut identity_db = Connection::open_with_flags(
            data.join("identity.sqlite"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
        )?;
        identity_db.busy_timeout(std::time::Duration::from_secs(5))?;
        let is_member: bool = identity_db.query_row(
            "SELECT EXISTS(SELECT 1 FROM members WHERE email=?)",
            [&owner],
            |row| row.get(0),
        )?;
        anyhow::ensure!(
            is_member,
            "Start the service with the configured owner first"
        );
        let token = auth::issue_invitation(&mut identity_db, &owner, 86400)?;
        println!("{origin}/#invite={token}");
        return Ok(());
    }
    let mail = auth::Mail::new(bind.ip().is_loopback())?;
    if !bind.ip().is_loopback() && !origin.starts_with("https://") {
        anyhow::bail!("Set an HTTPS LIVE_MD_ORIGIN for non-loopback deployments");
    }
    fs::create_dir_all(&data)?;
    let data = data.canonicalize()?;
    let repo = data.join("repo");
    workspace::init_repo(&repo, env::var("LIVE_MD_REMOTE").ok().as_deref())?;
    let db = Connection::open(data.join("workspace.sqlite"))?;
    db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;")?;
    let identity_db = Connection::open(data.join("identity.sqlite"))?;
    auth::init(&identity_db, &owner)?;
    spaces::init(&identity_db, &owner)?;
    let branch = std::process::Command::new("git")
        .current_dir(&repo)
        .args(["branch", "--show-current"])
        .output()?;
    let default_branch = String::from_utf8(branch.stdout)?.trim().to_owned();
    workspace::init(&db, &repo).map_err(|e| anyhow::anyhow!(e.1))?;
    let app = Arc::new(Service {
        space: spaces::DEFAULT.into(),
        spaces: Mutex::default(),
        admin: Arc::new(admin::Admin::new(owner)),
        identity_db: Arc::new(Mutex::new(identity_db)),
        default_branch,
        branches: Mutex::new(HashMap::new()),
        data,
        repo,
        origin,
        mail,
        db: Mutex::new(db),
        workspace: Mutex::new(HashMap::new()),
    });
    let protected = Router::new()
        .route("/branches", get(branches::list))
        .route("/invite", post(admin::invite))
        .route("/admin/users", get(admin::users))
        .route("/admin/members/add", post(admin::add_member))
        .route(
            "/admin/remotes",
            get(admin::remotes).post(admin::add_remote),
        )
        .route("/admin/remotes/credential", post(admin::set_credential))
        .route("/admin/members/remove", post(admin::remove_member))
        .route("/admin/invitations/revoke", post(admin::revoke))
        .route("/folders", post(workspace::folder))
        .route("/files", get(workspace::files).post(workspace::create))
        .route(
            "/file",
            get(workspace::read)
                .put(workspace::update)
                .delete(workspace::delete),
        )
        .route("/download", get(workspace::download))
        .route("/rename", post(workspace::rename))
        .route("/blob", get(workspace::blob))
        .route("/search", get(workspace::search))
        .route("/live", get(live::upgrade))
        .route("/git", post(workspace::git))
        .route_layer(middleware::from_fn_with_state(app.clone(), spaces::scope))
        .route("/workspaces", get(spaces::list).post(spaces::create))
        .route_layer(middleware::from_fn_with_state(
            app.clone(),
            passwords::require_setup,
        ))
        .route("/me", get(auth::me))
        .route("/logout", post(auth::logout))
        .route("/password", post(passwords::save))
        .route_layer(middleware::from_fn_with_state(app.clone(), authorized));
    let api = Router::new()
        .merge(protected)
        .route("/password/login", post(passwords::login))
        .route("/login", post(auth::login))
        .route("/redeem", post(auth::redeem))
        .route("/verify", post(auth::verify))
        .layer(middleware::from_fn_with_state(app.clone(), same_origin));
    let web = env::var("LIVE_MD_WEB").unwrap_or_else(|_| "web/dist".into());
    let router = Router::new()
        .nest("/api", api)
        .route_service(
            "/admin",
            ServeFile::new(PathBuf::from(&web).join("index.html")),
        )
        .route_service(
            "/settings",
            ServeFile::new(PathBuf::from(&web).join("index.html")),
        )
        .fallback_service(ServeDir::new(web))
        .layer(DefaultBodyLimit::max(8 * 1024 * 1024))
        .with_state(app);
    let listener = tokio::net::TcpListener::bind(bind).await?;
    eprintln!("Listening on {bind}");
    axum::serve(listener, router).await?;
    Ok(())
}
