use super::*;
use axum::{extract::Query, Extension};
use rusqlite::params;
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    path::{Component, Path},
    process::Command,
};
use uuid::Uuid;

pub const MAX_DOC: usize = 4 * 1024 * 1024;
pub fn init_repo(repo: &Path, remote: Option<&str>) -> anyhow::Result<()> {
    if repo.join(".git").is_dir() {
        return Ok(());
    }
    fs::create_dir_all(repo)?;
    anyhow::ensure!(
        fs::read_dir(repo)?.next().is_none(),
        "LIVE_MD_DATA/repo must be empty or a Git repository"
    );
    let git = |args: &[&str]| -> anyhow::Result<()> {
        let status = Command::new("git")
            .current_dir(repo)
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "user.name=Live Markdown",
                "-c",
                "user.email=workspace@localhost",
            ])
            .args(args)
            .status()?;
        anyhow::ensure!(status.success(), "Git initialization failed");
        Ok(())
    };
    if let Some(remote) = remote {
        anyhow::ensure!(
            remote.starts_with("https://github.com/"),
            "LIVE_MD_REMOTE must be a GitHub HTTPS URL"
        );
        git(&["clone", "--", &remote, "."])?;
        if Command::new("git")
            .current_dir(repo)
            .args(["rev-parse", "--verify", "--quiet", "HEAD"])
            .output()?
            .status
            .success()
        {
            return Ok(());
        }
    } else {
        git(&["init", "-b", "main"])?;
    }
    fs::write(repo.join("Welcome.md"),"# Workspace notes\n\n## Agenda {.stage}\n\nCapture the topics for your next meeting.\n\n## Decisions {.stage}\n\nRecord the decisions you make together.\n")?;
    git(&["add", "Welcome.md"])?;
    git(&["commit", "-m", "Create workspace"])
}
pub fn safe_path(repo: &Path, name: &str) -> Result<PathBuf> {
    if !(name.ends_with(".md") || name.ends_with(".comments.json")) {
        return Err(Error::bad("Invalid document path"));
    }
    safe_entry(repo, name)
}
fn safe_entry(repo: &Path, name: &str) -> Result<PathBuf> {
    if name.is_empty()
        || name.len() > 512
        || name.starts_with('/')
        || name.contains('\\')
        || name.chars().any(char::is_control)
    {
        return Err(Error::bad("Invalid document path"));
    }
    let mut out = repo.to_owned();
    for part in name.split('/') {
        if part.is_empty()
            || part.starts_with('.')
            || !matches!(
                Path::new(part).components().next(),
                Some(Component::Normal(_))
            )
        {
            return Err(Error::bad("Invalid document path"));
        }
        out.push(part);
        match fs::symlink_metadata(&out) {
            Ok(meta) if meta.is_symlink() || !(meta.is_file() || meta.is_dir()) => {
                return Err(Error::bad("Unsupported file type"))
            }
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Ok(out)
}
fn list_markdown(repo: &Path, dir: &Path) -> Result<Vec<String>> {
    let mut files = vec![];
    walk(repo, dir, &mut files, &mut Vec::new())?;
    files.retain(|name| name.ends_with(".md"));
    files.sort();
    Ok(files)
}
fn walk(repo: &Path, dir: &Path, files: &mut Vec<String>, folders: &mut Vec<String>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let p = entry.path();
        let ty = entry.file_type()?;
        if entry.file_name().to_string_lossy().starts_with('.') || ty.is_symlink() {
            continue;
        }
        if ty.is_dir() {
            folders.push(p.strip_prefix(repo).unwrap().to_string_lossy().into_owned());
            walk(repo, &p, files, folders)?;
        } else if ty.is_file() {
            let name = p.strip_prefix(repo).unwrap().to_string_lossy().to_string();
            if safe_entry(repo, &name).is_ok() {
                files.push(name)
            }
        }
    }
    Ok(())
}
pub fn read_text(path: &Path) -> Result<String> {
    let meta = fs::metadata(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            Error(StatusCode::NOT_FOUND, "File not found".into())
        } else {
            e.into()
        }
    })?;
    if !meta.is_file() || meta.len() > MAX_DOC as u64 {
        return Err(Error::bad("Document must be a regular file under 4 MiB"));
    }
    Ok(fs::read_to_string(path)?)
}
pub fn write_text(path: &Path, text: &str) -> Result<()> {
    if text.len() > MAX_DOC {
        return Err(Error::bad("Document exceeds 4 MiB"));
    }
    fs::create_dir_all(path.parent().unwrap())?;
    let temp = path.with_file_name(format!(".write-{}", Uuid::new_v4()));
    use std::io::Write;
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temp)?;
    if let Err(e) = file
        .write_all(text.as_bytes())
        .and_then(|_| file.sync_all())
    {
        let _ = fs::remove_file(&temp);
        return Err(e.into());
    }
    drop(file);
    if let Err(e) = fs::rename(&temp, path) {
        let _ = fs::remove_file(temp);
        return Err(e.into());
    }
    #[cfg(unix)]
    fs::File::open(path.parent().unwrap())?.sync_all()?;
    Ok(())
}

// A snapshot and its intended working-tree write commit in the same SQLite
// transaction. Finish interrupted writes before admitting new room sessions.
pub fn recover_writes(db: &Connection, repo: &Path) -> Result<()> {
    let mut query = db.prepare(
        "SELECT path,previous,s.source FROM pending_writes JOIN snapshots s USING(path)",
    )?;
    let rows = query.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
        ))
    })?;
    for row in rows.collect::<rusqlite::Result<Vec<_>>>()? {
        let (name, previous, source) = row;
        let path = safe_path(repo, &name)?;
        let disk = read_text(&path)?;
        if disk == previous {
            write_text(&path, &source)?;
        } else if disk != source {
            return Err(Error::conflict(format!("Local recovery found an independent edit to {name}. Restore the draft from the workspace database before retrying.")));
        }
        db.execute("DELETE FROM pending_writes WHERE path=?", [name])?;
    }
    Ok(())
}

pub fn init(db: &Connection, repo: &Path) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS snapshots(path TEXT PRIMARY KEY,source TEXT NOT NULL, state BLOB NOT NULL); CREATE TABLE IF NOT EXISTS pending_writes(path TEXT PRIMARY KEY,previous TEXT NOT NULL); CREATE VIRTUAL TABLE IF NOT EXISTS search_index USING fts5(path,heading,body,line UNINDEXED);")?;
    recover_writes(db, repo)?;
    reindex(db, repo)
}
fn reindex(db: &Connection, repo: &Path) -> Result<()> {
    let tx = db.unchecked_transaction()?;
    tx.execute("DELETE FROM search_index", [])?;
    for path in list_markdown(repo, repo)? {
        if let Ok(source) = read_text(&repo.join(&path)) {
            index(&tx, &path, &source)?;
        }
    }
    tx.commit()?;
    Ok(())
}
pub fn index(db: &Connection, path: &str, source: &str) -> Result<()> {
    db.execute("DELETE FROM search_index WHERE path=?", [path])?;
    let mut hierarchy: Vec<(u8, String)> = Vec::new();
    let mut start = 0;
    let mut scanned = 0;
    let mut body = String::new();
    let mut insert =
        db.prepare("INSERT INTO search_index(path,heading,body,line) VALUES(?,?,?,?)")?;
    for block in live_document::analyze_document(source, &[]).blocks {
        if block.level > 0 {
            if !body.is_empty() {
                insert.execute(params![
                    path,
                    hierarchy
                        .iter()
                        .map(|(_, s)| s.as_str())
                        .collect::<Vec<_>>()
                        .join(" / "),
                    body,
                    start + 1
                ])?;
                body.clear();
            }
            hierarchy.retain(|(level, _)| *level < block.level);
            hierarchy.push((block.level, block.text.clone()));
            start += source[scanned..block.start]
                .bytes()
                .filter(|b| *b == b'\n')
                .count();
            scanned = block.start;
        }
        body.push_str(&block.text);
        body.push('\n');
    }
    insert.execute(params![
        path,
        hierarchy
            .iter()
            .map(|(_, s)| s.as_str())
            .collect::<Vec<_>>()
            .join(" / "),
        body,
        start + 1
    ])?;
    Ok(())
}

#[derive(Deserialize)]
pub struct FileQuery {
    pub path: String,
}
#[derive(Deserialize)]
pub struct FileWrite {
    path: String,
    text: String,
    previous: Option<String>,
}
#[derive(Deserialize)]
pub struct Search {
    q: String,
}
pub async fn files(branches::Branch(app): branches::Branch) -> Api {
    run(move || {
        let _guard = app.workspace.lock().unwrap();
        let (mut files, mut folders) = (vec![], vec![]);
        walk(&app.repo, &app.repo, &mut files, &mut folders)?;
        files.sort();
        folders.sort();
        Ok(Json(json!({"files":files,"folders":folders})))
    })
    .await
}
pub async fn folder(
    branches::Branch(app): branches::Branch,
    Extension(user): Extension<auth::User>,
    Json(req): Json<FileQuery>,
) -> Api {
    run(move || {
        let _guard = app.workspace.lock().unwrap();
        let dir = safe_entry(&app.repo, &req.path)?;
        if dir.exists() {
            return Err(Error::conflict("This path already exists"));
        }
        fs::create_dir_all(&dir)?;
        write_text(&dir.join(".gitkeep"), "")?;
        auto_stage(&app, &user.email, &format!("{}/.gitkeep", req.path));
        Ok(Json(json!({"ok":true})))
    })
    .await
}
pub fn auto_stage(app: &App, email: &str, path: &str) {
    let req = git::GitRequest {
        action: "auto_stage".into(),
        source_branch: None,
        path: Some(path.into()),
        remote: None,
        message: None,
        revision: None,
        staged: None,
    };
    if let Err(error) = git::execute(&app.repo, &app.data.join("indexes"), email, req) {
        eprintln!("Automatic staging failed: {error}");
    }
}
pub async fn read(branches::Branch(app): branches::Branch, Query(q): Query<FileQuery>) -> Api {
    run(move || {
        let _guard = app.workspace.lock().unwrap();
        Ok(Json(
            json!({"text":read_text(&safe_path(&app.repo,&q.path)?)?}),
        ))
    })
    .await
}
#[derive(Deserialize)]
pub struct DownloadQuery {
    path: String,
    #[serde(default)]
    preview: bool,
}
pub async fn download(
    branches::Branch(app): branches::Branch,
    Query(q): Query<DownloadQuery>,
) -> Result<Response> {
    let (file, size) = run(move || {
        let _guard = app.workspace.lock().unwrap();
        let path = safe_entry(&app.repo, &q.path)?;
        let file = fs::File::open(path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                Error(StatusCode::NOT_FOUND, "File not found".into())
            } else {
                error.into()
            }
        })?;
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(Error::bad("Expected a regular file"));
        }
        if q.preview && meta.len() > MAX_DOC as u64 {
            return Err(Error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "File exceeds the 4 MiB preview limit".into(),
            ));
        }
        Ok((file, meta.len()))
    })
    .await?;
    let stream = tokio_util::io::ReaderStream::new(tokio::fs::File::from_std(file));
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream"),
            (header::CONTENT_DISPOSITION, "attachment"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::CONTENT_LENGTH, &size.to_string()),
        ],
        axum::body::Body::from_stream(stream),
    )
        .into_response())
}
pub async fn create(
    branches::Branch(app): branches::Branch,
    Extension(user): Extension<auth::User>,
    Json(req): Json<FileWrite>,
) -> Api {
    run(move || {
        let _guard = app.workspace.lock().unwrap();
        let p = safe_path(&app.repo, &req.path)?;
        if !req.path.ends_with(".md") {
            return Err(Error::bad("Use a Markdown file name"));
        }
        if p.exists() {
            return Err(Error::conflict("A file already exists at this path"));
        }
        write_text(&p, &req.text)?;
        index(&app.db.lock().unwrap(), &req.path, &req.text)?;
        auto_stage(&app, &user.email, &req.path);
        Ok(Json(json!({"ok":true})))
    })
    .await
}
pub async fn update(
    branches::Branch(app): branches::Branch,
    Extension(user): Extension<auth::User>,
    Json(req): Json<FileWrite>,
) -> Api {
    run(move || {
        let _guard = app.workspace.lock().unwrap();
        let md = req
            .path
            .strip_suffix(".comments.json")
            .ok_or_else(|| Error::bad("Use live editing for Markdown"))?
            .to_owned()
            + ".md";
        let p = safe_path(&app.repo, &req.path)?;
        let source_path = safe_path(&app.repo, &md)?;
        read_text(&source_path)?;
        let prev = if p.exists() {
            Some(read_text(&p)?)
        } else {
            None
        };
        if req.previous != prev {
            return Err(Error::conflict("Discussion changed. Reload before saving."));
        }
        let text = live_document::normalize_sidecar(&req.text).map_err(Error::bad)?;
        // Preserve the source blob even when a discussion is saved before the
        // first checkpoint. Recovery can then diff an uncommitted draft, too.
        let stored = Command::new("git")
            .current_dir(&app.repo)
            .args(["hash-object", "-w", "--no-filters", "--"])
            .arg(&source_path)
            .output()?;
        if !stored.status.success() {
            return Err(Error::conflict(
                "Could not preserve the comment's source revision",
            ));
        }
        write_text(&p, &text)?;
        auto_stage(&app, &user.email, &req.path);
        Ok(Json(json!({"text":text})))
    })
    .await
}
pub async fn delete(
    branches::Branch(app): branches::Branch,
    Extension(user): Extension<auth::User>,
    Json(req): Json<FileQuery>,
) -> Api {
    run(move || {
        let mut rooms = app.workspace.lock().unwrap();
        let stem = req
            .path
            .strip_suffix(".md")
            .ok_or_else(|| Error::bad("Expected a Markdown file"))?;
        let side_name = format!("{stem}.comments.json");
        let doc = safe_path(&app.repo, &req.path)?;
        let side = doc.with_extension("comments.json");
        let db = app.db.lock().unwrap();
        recover_writes(&db, &app.repo)?;
        if doc.is_dir() {
            return Err(Error::bad("Expected a regular file"));
        }
        if !doc.is_file() {
            return Err(Error(StatusCode::NOT_FOUND, "File not found".into()));
        }
        let has_side = match fs::symlink_metadata(&side) {
            Ok(meta) if meta.is_file() => true,
            Ok(_) => return Err(Error::bad("Expected a regular discussion file")),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::InvalidFilename
                ) =>
            {
                false
            }
            Err(error) => return Err(error.into()),
        };

        let tx = db.unchecked_transaction()?;
        tx.execute("DELETE FROM snapshots WHERE path=?", [&req.path])?;
        tx.execute("DELETE FROM search_index WHERE path=?", [&req.path])?;

        // Keep both files available for rollback until the database changes commit.
        let backup = doc.with_file_name(format!(".delete-{}", Uuid::new_v4()));
        fs::create_dir(&backup)?;
        let mut moved = Vec::new();
        let result = (|| -> Result<()> {
            for (file, name) in [(&doc, "document"), (&side, "discussion")] {
                if file == &side && !has_side {
                    continue;
                }
                let saved = backup.join(name);
                fs::rename(file, &saved)?;
                moved.push((file, saved));
            }
            tx.commit()?;
            Ok(())
        })();
        if let Err(error) = result {
            for (file, saved) in moved.into_iter().rev() {
                fs::rename(saved, file)?;
            }
            fs::remove_dir(&backup)?;
            return Err(error);
        }
        rooms.remove(&req.path);
        if let Err(error) = fs::remove_dir_all(&backup) {
            eprintln!("Could not clean up deleted document backup: {error}");
        }

        let warning = git::stage_deletion(
            &app.repo,
            &app.data.join("indexes"),
            &user.email,
            &[&req.path, &side_name],
        )
        .err()
        .map(|error| {
            eprintln!("Automatic staging failed: {error}");
            "File deleted. Stage the deletion in Source Control before committing."
        });
        Ok(Json(json!({"ok":true,"warning":warning})))
    })
    .await
}
pub async fn search(branches::Branch(app): branches::Branch, Query(q): Query<Search>) -> Api {
    run(move||{
        let query=q.q.split_whitespace().take(24).map(|s|format!("\"{}\"*",s.replace('"',"\"\""))).collect::<Vec<_>>().join(" AND ");
        if query.is_empty(){return Ok(Json(json!({"results":[]})))}
        let db=app.db.lock().unwrap();
        let mut stmt=db.prepare("SELECT path,line,heading,snippet(search_index,2,'','',' … ',18) FROM search_index WHERE search_index MATCH ? ORDER BY bm25(search_index,4,3,1,0) LIMIT 100")?;
        let rows=stmt.query_map([query],|r|Ok(json!({"path":r.get::<_,String>(0)?,"line":r.get::<_,i64>(1)?,"heading":r.get::<_,String>(2)?,"text":r.get::<_,String>(3)?})))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(Json(json!({"results":rows})))
    }).await
}
fn read_blob(repo: &Path, id: &str) -> Option<String> {
    if id.len() != 40 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let git = |args: &[&str]| {
        Command::new("git")
            .current_dir(repo)
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| String::from_utf8(o.stdout).ok())
    };
    if git(&["cat-file", "-s", id])?.trim().parse::<usize>().ok()? > MAX_DOC {
        return None;
    }
    git(&["cat-file", "blob", id])
}
#[derive(Deserialize)]
pub struct Blob {
    id: String,
}
pub async fn blob(branches::Branch(app): branches::Branch, Query(q): Query<Blob>) -> Api {
    run(move||Ok(Json(json!({"text":read_blob(&app.repo,&q.id).ok_or_else(||Error(StatusCode::NOT_FOUND,"Blob unavailable".into()))?})))).await
}
fn repair(app: &App, name: &str) -> Result<()> {
    let side = safe_path(&app.repo, name)?;
    if !side.exists() {
        return Ok(());
    }
    let md = name
        .strip_suffix(".comments.json")
        .ok_or_else(|| Error::bad("Expected a sidecar"))?
        .to_owned()
        + ".md";
    let source = read_text(&safe_path(&app.repo, &md)?)?;
    let mut data: live_document::Sidecar =
        serde_json::from_str(&read_text(&side)?).map_err(|_| Error::bad("Invalid sidecar"))?;
    if live_document::repair_sidecar(&mut data, &source, |id| read_blob(&app.repo, id)) {
        write_text(
            &side,
            &live_document::serialize_sidecar(&data).map_err(Error::bad)?,
        )?;
    }
    Ok(())
}
pub async fn git(
    branches::Branch(app): branches::Branch,
    Extension(user): Extension<auth::User>,
    Json(req): Json<git::GitRequest>,
) -> Api {
    run(move || {
        let mut rooms = app.workspace.lock().unwrap();
        recover_writes(&app.db.lock().unwrap(), &app.repo)?;
        if let Some(path) = req.path.as_deref().filter(|s| !s.is_empty()) {
            if let Some(parent) = path.strip_suffix("/.gitkeep") {
                let marker = safe_entry(&app.repo, parent)?.join(".gitkeep");
                if marker.symlink_metadata().is_ok_and(|m| !m.is_file()) {
                    return Err(Error::bad("Invalid folder marker"));
                }
            } else {
                safe_path(&app.repo, path)?;
            }
            if req.action == "stage_pair" {
                let side = path
                    .strip_suffix(".md")
                    .ok_or_else(|| Error::bad("Expected Markdown file"))?
                    .to_owned()
                    + ".comments.json";
                repair(&app, &side)?;
            }
            if req.action == "stage" && path.ends_with(".comments.json") {
                repair(&app, path)?;
            }
        }
        let refresh = matches!(req.action.as_str(), "pull" | "merge");
        let result = git::execute(&app.repo, &app.data.join("indexes"), &user.email, req)
            .map_err(Error::conflict);
        if refresh && result.is_ok() {
            let paths = list_markdown(&app.repo, &app.repo)?
                .into_iter()
                .collect::<BTreeSet<_>>();
            for (name, room) in rooms.iter_mut() {
                if paths.contains(name) {
                    room.refresh(&app, name)?;
                } else {
                    room.closed = true;
                    let _ = room.events.send(Vec::new());
                }
            }
            rooms.retain(|_, r| !r.closed);
            reindex(&app.db.lock().unwrap(), &app.repo)?;
            let conflicts = result.as_ref().ok().and_then(|v| v["conflicts"].as_array());
            for name in paths {
                let side = name.strip_suffix(".md").unwrap().to_owned() + ".comments.json";
                if conflicts.is_some_and(|files| files.iter().any(|p| p == &name || p == &side)) {
                    continue;
                }
                repair(&app, &side)?;
            }
        }
        Ok(Json(result?))
    })
    .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rename {
    path: String,
    new_path: String,
}
pub async fn rename(
    branches::Branch(app): branches::Branch,
    Extension(user): Extension<auth::User>,
    Json(req): Json<Rename>,
) -> Api {
    run(move || {
        let mut rooms = app.workspace.lock().unwrap();
        let old = safe_path(&app.repo, &req.path)?;
        let new = safe_path(&app.repo, &req.new_path)?;
        let side = |s: &str| {
            s.strip_suffix(".md")
                .map(|x| format!("{x}.comments.json"))
                .ok_or_else(|| Error::bad("Expected a Markdown file"))
        };
        let old_side = safe_path(&app.repo, &side(&req.path)?)?;
        let new_side = safe_path(&app.repo, &side(&req.new_path)?)?;
        let source = read_text(&old)?;
        if new.exists() || new_side.exists() {
            return Err(Error::conflict("A file already exists at the destination"));
        }
        if rooms
            .get(&req.path)
            .is_some_and(|r| r.events.receiver_count() > 0)
        {
            return Err(Error::conflict(
                "Close open editors for this file before renaming it",
            ));
        }
        let db = app.db.lock().unwrap();
        let tx = db.unchecked_transaction()?;
        tx.execute("DELETE FROM snapshots WHERE path=?", [&req.new_path])?;
        tx.execute(
            "UPDATE snapshots SET path=? WHERE path=?",
            params![req.new_path, req.path],
        )?;
        tx.execute("DELETE FROM search_index WHERE path=?", [&req.path])?;
        index(&tx, &req.new_path, &source)?;
        fs::create_dir_all(new.parent().unwrap())?;
        let has_side = old_side.exists();
        fs::rename(&old, &new)?;
        if has_side {
            if let Err(e) = fs::rename(&old_side, &new_side) {
                fs::rename(&new, &old)?;
                return Err(e.into());
            }
        }
        if let Err(e) = tx.commit() {
            fs::rename(&new, &old)?;
            if has_side {
                fs::rename(&new_side, &old_side)?
            }
            return Err(e.into());
        }
        auto_stage(&app, &user.email, &req.path);
        auto_stage(&app, &user.email, &req.new_path);
        if has_side {
            auto_stage(&app, &user.email, &side(&req.path)?);
            auto_stage(&app, &user.email, &side(&req.new_path)?);
        }
        rooms.remove(&req.path);
        Ok(Json(json!({"path":req.new_path})))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn completes_interrupted_write_without_overwriting_an_external_edit() {
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        fs::create_dir(&dir).unwrap();
        let path = dir.join("draft.md");
        fs::write(&path, "initial").unwrap();
        let db = Connection::open_in_memory().unwrap();
        init(&db, &dir).unwrap();
        db.execute("INSERT INTO snapshots VALUES('draft.md','updated',x'')", [])
            .unwrap();
        db.execute(
            "INSERT INTO pending_writes VALUES('draft.md','initial')",
            [],
        )
        .unwrap();
        recover_writes(&db, &dir).unwrap();
        assert_eq!(read_text(&path).unwrap(), "updated");
        db.execute(
            "INSERT INTO pending_writes VALUES('draft.md','initial')",
            [],
        )
        .unwrap();
        fs::write(&path, "external").unwrap();
        assert!(recover_writes(&db, &dir).is_err());
        assert_eq!(read_text(&path).unwrap(), "external");
        fs::remove_dir_all(dir).unwrap();
    }
}
