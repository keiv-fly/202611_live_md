use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Component, Path, PathBuf},
    process::{Command, Output},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GitRequest {
    pub action: String,
    pub path: Option<String>,
    pub staged: Option<bool>,
    pub message: Option<String>,
    pub revision: Option<String>,
    pub remote: Option<String>,
    pub source_branch: Option<String>,
}

struct Git<'a> {
    repo: &'a Path,
    index: PathBuf,
    email: &'a str,
}
struct RemoteTarget {
    remotes: Vec<String>,
    remote: String,
    branch: String,
    source: String,
    tracking: String,
}
impl Git<'_> {
    fn command(&self) -> Command {
        let mut cmd = Command::new("git");
        cmd.current_dir(self.repo)
            .env("GIT_INDEX_FILE", &self.index)
            .env("GIT_LITERAL_PATHSPECS", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_EDITOR", "true")
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "diff.external=",
            ]);
        cmd
    }
    fn run(&self, args: &[&str]) -> Result<String, String> {
        checked(
            self.command()
                .args(args)
                .output()
                .map_err(|e| e.to_string())?,
        )
    }
    fn transfer(&self, remote: &str, args: &[&str]) -> Result<String, String> {
        let common = self.run(&["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
        let file = credential_file(Path::new(common.trim_end()), remote);
        let record = match fs::read_to_string(&file) {
            Ok(record) => record,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return self.run(args),
            Err(e) => return Err(e.to_string()),
        };
        let (token, destination) = record
            .trim_end()
            .strip_prefix("https://x-access-token:")
            .and_then(|record| record.split_once('@'))
            .filter(|(token, _)| !token.is_empty())
            .ok_or("Invalid saved Git credential. Replace the token in Admin.")?;
        let expected = format!("https://{destination}");
        let mut lookup = vec!["remote", "get-url", "--all"];
        if args.first() == Some(&"push") {
            lookup.push("--push");
        }
        lookup.extend(["--", remote]);
        if self.run(&lookup)?.trim_end() != expected {
            return Err(
                "The remote URL differs from the repository configured for this token.".into(),
            );
        }
        let out = self
            .command()
            .env("GIT_TRACE_CURL", "0")
            .env("GIT_CURL_VERBOSE", "0")
            .env("GIT_TRACE_REDACT", "1")
            .env("GIT_ALLOW_PROTOCOL", "https")
            .env("LIVE_MD_CREDENTIAL_FILE", file)
            .args([
                "-c",
                "submodule.recurse=false",
                "-c",
                "fetch.recurseSubmodules=false",
                "-c",
                "credential.helper=",
                "-c",
                CREDENTIAL_HELPER,
                "-c",
                "credential.useHttpPath=true",
                "-c",
                "http.followRedirects=false",
            ])
            .args(args)
            .output()
            .map_err(|e| e.to_string())?;
        checked(out)
            .map(|text| text.replace(token, "[redacted]"))
            .map_err(|text| text.replace(token, "[redacted]"))
    }
    fn remote_target(&self, requested: Option<&str>, status: bool) -> Result<RemoteTarget, String> {
        let remotes: Vec<String> = self.run(&["remote"])?.lines().map(str::to_owned).collect();
        let branch = self.run(&["branch", "--show-current"])?.trim().to_owned();
        let local_ref = format!("refs/heads/{branch}");
        let info = self.run(&[
            "for-each-ref",
            "--count=1",
            "--format=%(upstream:remotename)%00%(upstream:remoteref)%00%(upstream)",
            &local_ref,
        ])?;
        let mut fields = info.trim_end().split('\0');
        let upstream_remote = fields.next().unwrap_or("");
        let upstream_source = fields.next().unwrap_or("");
        let upstream_ref = fields.next().unwrap_or("");
        let configured = |name: &str| remotes.iter().any(|r| r == name);
        if !status && requested.is_some_and(|name| !configured(name)) {
            return Err("Unknown Git remote".into());
        }
        let remote = requested
            .filter(|name| configured(name))
            .or_else(|| configured(upstream_remote).then_some(upstream_remote))
            .or_else(|| configured("origin").then_some("origin"))
            .or_else(|| remotes.first().map(String::as_str))
            .unwrap_or("")
            .to_owned();
        if !status && remote.is_empty() {
            return Err("No Git remote configured".into());
        }
        let (source, tracking) = if remote == upstream_remote && !upstream_source.is_empty() {
            (upstream_source.to_owned(), upstream_ref.to_owned())
        } else {
            (local_ref, format!("refs/remotes/{remote}/{branch}"))
        };
        if !status && (branch.is_empty() || !source.starts_with("refs/heads/")) {
            return Err("Synchronization requires a local branch and a remote branch".into());
        }
        Ok(RemoteTarget {
            remotes,
            remote,
            branch,
            source,
            tracking,
        })
    }
    fn files(&self, args: &[&str]) -> Result<Vec<String>, String> {
        Ok(self
            .run(args)?
            .split_terminator('\0')
            .filter(|s| supported(s))
            .map(str::to_owned)
            .collect())
    }
}

// Only answer lookups. A rejected or concurrent request must not erase a rotated token.
const CREDENTIAL_HELPER: &str = r#"credential.helper=!f() { if test "$1" = get; then git credential-store --file "$LIVE_MD_CREDENTIAL_FILE" get; fi; }; f"#;

pub fn credential_file(common_dir: &Path, remote: &str) -> PathBuf {
    use sha2::{Digest, Sha256};
    common_dir.join(format!(
        "live-md-credential-{:x}",
        Sha256::digest(remote.as_bytes())
    ))
}

pub fn remove_credential(file: &Path) -> std::io::Result<()> {
    match fs::remove_file(file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

pub fn save_credential(file: &Path, path: &str, token: &str) -> std::io::Result<()> {
    let tmp = file.with_extension(uuid::Uuid::new_v4().to_string());
    let mut output = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    let result = writeln!(output, "https://x-access-token:{token}@github.com/{path}")
        .and_then(|_| output.sync_all())
        .and_then(|_| fs::rename(&tmp, file));
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

fn checked(out: Output) -> Result<String, String> {
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let mut log = format!("Git operation failed ({})", out.status);
        for (label, output) in [("stderr", out.stderr), ("stdout", out.stdout)] {
            if !output.is_empty() {
                log.push_str(&format!(
                    "\n\n{label}:\n{}",
                    String::from_utf8_lossy(&output)
                ));
            }
        }
        Err(log)
    }
}
fn supported(s: &str) -> bool {
    s.ends_with(".md") || s.ends_with(".comments.json") || s.ends_with("/.gitkeep")
}
fn valid_path(p: &str) -> bool {
    supported(p)
        && Path::new(p.strip_suffix("/.gitkeep").unwrap_or(p))
            .components()
            .all(|c| matches!(c, Component::Normal(v) if !v.to_string_lossy().starts_with('.')))
}
fn write(path: &Path, text: &str) -> Result<(), String> {
    let tmp = path.with_file_name(format!(".write-{}", uuid::Uuid::new_v4()));
    fs::write(&tmp, text)
        .and_then(|_| fs::rename(tmp, path))
        .map_err(|e| e.to_string())
}

/// Caller serializes operations with all workspace writes. Repository has an initial commit.
pub fn execute(
    repo: &Path,
    index_dir: &Path,
    user_email: &str,
    req: GitRequest,
) -> Result<Value, String> {
    execute_inner(repo, index_dir, user_email, req, &[])
}

pub fn stage_deletion(
    repo: &Path,
    index_dir: &Path,
    user_email: &str,
    paths: &[&str],
) -> Result<(), String> {
    let req = GitRequest {
        action: "auto_stage_delete".into(),
        path: None,
        staged: None,
        message: None,
        revision: None,
        source_branch: None,
        remote: None,
    };
    execute_inner(repo, index_dir, user_email, req, paths).map(|_| ())
}

fn execute_inner(
    repo: &Path,
    index_dir: &Path,
    user_email: &str,
    req: GitRequest,
    deleted_paths: &[&str],
) -> Result<Value, String> {
    use sha2::{Digest, Sha256};
    let key = format!("{:x}", Sha256::digest(user_email.as_bytes()));
    let dir = index_dir.join(key);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let git = Git {
        repo,
        index: dir.canonicalize().map_err(|e| e.to_string())?.join("index"),
        email: user_email,
    };
    let head = git.run(&["rev-parse", "HEAD"])?.trim().to_owned();
    let base_file = dir.join("base");
    let mut base = fs::read_to_string(&base_file).unwrap_or_default();
    if !git.index.exists()
        || base.is_empty()
        || (base != head && git.run(&["diff", "--cached", "--quiet", &base]).is_ok())
    {
        git.run(&["read-tree", &head])?;
        write(&base_file, &head)?;
        base = head.clone();
    }
    if matches!(req.action.as_str(), "pull" | "push" | "merge")
        && (req.path.is_some()
            || req.staged.is_some()
            || req.revision.is_some()
            || req.message.is_some()
            || (req.action == "merge" && req.remote.is_some())
            || (req.action != "merge" && req.source_branch.is_some()))
    {
        return Err("Unexpected parameter for Git synchronization".into());
    }
    let path = req.path.as_deref().unwrap_or("");
    if !path.is_empty() && !valid_path(path) {
        return Err("Invalid document path".into());
    }
    let merging = git.run(&["rev-parse", "--verify", "MERGE_HEAD"]).is_ok();
    let owner_file = index_dir.join("merge-owner");
    if merging
        && fs::read_to_string(&owner_file).unwrap_or_default() != user_email
        && matches!(
            req.action.as_str(),
            "stage" | "stage_pair" | "unstage" | "commit" | "pull" | "merge" | "push"
        )
    {
        return Err("Another member is resolving a merge".into());
    }
    let text = match req.action.as_str() {
        "conflict" if !path.is_empty() => {
            let content = |stage| git.run(&["show", &format!(":{stage}:{path}")]).ok();
            return Ok(json!({"base":content(1),"current":content(2),"incoming":content(3)}));
        }
        "status" => {
            let mut changes = git.files(&["diff", "--name-only", "--no-renames", "-z"])?;
            changes.extend(git.files(&["ls-files", "--others", "--exclude-standard", "-z"])?);
            changes.sort();
            changes.dedup();
            let paired: Vec<_> = changes
                .iter()
                .filter(|path| {
                    path.strip_suffix(".md")
                        .is_some_and(|stem| repo.join(format!("{stem}.comments.json")).is_file())
                })
                .collect();
            let target = git.remote_target(req.remote.as_deref(), true)?;
            let counts = git
                .run(&[
                    "rev-list",
                    "--left-right",
                    "--count",
                    &format!("HEAD...{}", target.tracking),
                ])
                .unwrap_or_default();
            let mut nums = counts
                .split_whitespace()
                .filter_map(|s| s.parse::<u64>().ok());
            return Ok(
                json!({"branch":target.branch,"remotes":target.remotes,"remote":target.remote,"staged":git.files(&["diff","--cached","--name-only","--no-renames","-z",&base])?,"changes":changes,"paired":paired,"conflicts":git.files(&["diff","--name-only","--diff-filter=U","-z"])?,"ahead":nums.next(),"behind":nums.next(),"stale":base!=head}),
            );
        }
        "auto_stage" if !path.is_empty() => {
            // Keep merge resolution explicit. A stale snapshot still requires review before committing.
            if merging {
                return Ok(json!({"text":""}));
            }
            if !repo.join(path).exists()
                && git
                    .run(&["ls-files", "--error-unmatch", "--", path])
                    .is_err()
            {
                return Ok(json!({"text":""}));
            }
            git.run(&["add", "-A", "--", path])?
        }
        "auto_stage_delete" if !deleted_paths.is_empty() => {
            if merging {
                return Ok(json!({"text":""}));
            }
            let mut args = vec!["update-index", "--force-remove", "--"];
            args.extend_from_slice(deleted_paths);
            git.run(&args)?
        }
        "stage" | "stage_pair" if !path.is_empty() => {
            if base != head {
                return Err(
                    "Branch advanced. Unstage previous changes and review before staging again."
                        .into(),
                );
            }
            if req.action == "stage_pair" {
                let side = path
                    .strip_suffix(".md")
                    .ok_or("Expected Markdown file")?
                    .to_owned()
                    + ".comments.json";
                git.run(&["add", "--", path, &side])?
            } else {
                git.run(&["add", "--", path])?
            }
        }
        "unstage" if !path.is_empty() => git.run(&["reset", "-q", &base, "--", path])?,
        "diff" => {
            let mut args = vec!["diff", "--no-ext-diff", "--no-textconv"];
            if let Some(rev) = req.revision.as_deref() {
                if rev.len() != 40 || !rev.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err("Invalid revision".into());
                }
                args = vec![
                    "show",
                    "--format=",
                    "--diff-merges=first-parent",
                    "--stat",
                    "--patch",
                    "--no-ext-diff",
                    "--no-textconv",
                    rev,
                ];
            } else if req.staged == Some(true) {
                args.extend(["--cached", &base])
            }
            args.push("--");
            if !path.is_empty() {
                args.push(path)
            }
            if !path.is_empty()
                && req.revision.is_none()
                && req.staged != Some(true)
                && git
                    .run(&["ls-files", "--error-unmatch", "--", path])
                    .is_err()
            {
                let f = repo.join(path).canonicalize().map_err(|e| e.to_string())?;
                if !f.starts_with(repo.canonicalize().map_err(|e| e.to_string())?) {
                    return Err("Outside workspace".into());
                }
                fs::read_to_string(f)
                    .map_err(|e| e.to_string())?
                    .lines()
                    .map(|l| format!("+{l}\n"))
                    .collect()
            } else {
                git.run(&args)?
            }
        }
        "commit" => {
            let msg = req.message.as_deref().unwrap_or("").trim();
            if msg.is_empty() {
                return Err("Enter a commit message".into());
            }
            if head != base {
                return Err("Branch advanced. Unstage, review and stage again.".into());
            }
            if !merging && git.run(&["diff", "--cached", "--quiet", &base]).is_ok() {
                return Err("Stage a change first".into());
            }
            let tree = git.run(&["write-tree"])?;
            let name = format!("user.name={}", git.email);
            let email = format!("user.email={}", git.email);
            let mut args = vec![
                "-c",
                &name,
                "-c",
                &email,
                "commit-tree",
                tree.trim(),
                "-p",
                &base,
                "-m",
                msg,
            ];
            let merge_parent;
            if merging {
                merge_parent = git.run(&["rev-parse", "MERGE_HEAD"])?;
                args.extend(["-p", merge_parent.trim()]);
            }
            let oid = git.run(&args)?;
            git.run(&["update-ref", "-m", msg, "HEAD", oid.trim(), &base])?;
            write(&base_file, oid.trim())?;
            // Keep the dedicated checkout's ordinary index aligned with the published local head.
            checked(
                Command::new("git")
                    .current_dir(repo)
                    .args(["read-tree", oid.trim()])
                    .output()
                    .map_err(|e| e.to_string())?,
            )?;
            if merging {
                git.run(&["merge", "--quit"])?;
            }
            oid
        }
        "history" => git.run(&["log", "-100", "--format=%H %as %an %s", "--name-only"])?,
        "graph" => {
            let log = git.run(&[
                "log",
                "--topo-order",
                "-100",
                "-z",
                "--format=%H%x00%P%x00%s%x00%an%x00%as%x00%D",
                "--decorate=short",
                "HEAD",
                "--branches",
                "--remotes",
                "--",
            ])?;
            let fields: Vec<_> = log.split_terminator('\0').collect();
            let commits: Vec<_> = fields
                .chunks_exact(6)
                .map(|row| {
                    json!({
                        "id":row[0], "parents":row[1].split_whitespace().collect::<Vec<_>>(),
                        "subject":row[2], "author":row[3], "date":row[4], "refs":row[5]
                    })
                })
                .collect();
            let refs = git.run(&[
                "for-each-ref",
                "--format=%(refname:lstrip=2)",
                "refs/heads/",
            ])?;
            return Ok(json!({"commits":commits,"branches":refs.lines().collect::<Vec<_>>()}));
        }
        "push" => {
            let target = git.remote_target(req.remote.as_deref(), false)?;
            if merging {
                return Err("Resolve and commit the current merge before pushing".into());
            }
            if git
                .run(&[
                    "config",
                    "--bool",
                    "--get",
                    &format!("remote.{}.mirror", target.remote),
                ])
                .is_ok_and(|value| value.trim() == "true")
            {
                return Err("Mirror pushes are disabled".into());
            }
            git.transfer(
                &target.remote,
                &[
                    "push",
                    "--no-force",
                    "--no-follow-tags",
                    "--recurse-submodules=no",
                    "--set-upstream",
                    "--",
                    &target.remote,
                    &format!("HEAD:{}", target.source),
                ],
            )?
        }
        "pull" | "merge" => {
            if merging {
                return Err("Resolve the current merge first".into());
            }
            if base != head || git.run(&["diff", "--cached", "--quiet", &base]).is_err() {
                return Err("Commit or unstage your snapshot before merging".into());
            }
            let incoming = if req.action == "pull" {
                let target = git.remote_target(req.remote.as_deref(), false)?;
                let tracking = format!(
                    "refs/remotes/{}/{}",
                    target.remote,
                    target
                        .source
                        .strip_prefix("refs/heads/")
                        .ok_or("Invalid upstream branch")?
                );
                let refspec = format!("{}:{tracking}", target.source);
                git.transfer(
                    &target.remote,
                    &[
                        "fetch",
                        "--no-tags",
                        "--no-prune",
                        "--no-recurse-submodules",
                        "--refmap=",
                        "--",
                        &target.remote,
                        &refspec,
                    ],
                )?;
                git.run(&["rev-parse", "--verify", "FETCH_HEAD^{commit}"])?
            } else {
                let branch = req
                    .source_branch
                    .as_deref()
                    .ok_or("Choose a local source branch")?;
                let reference = format!("refs/heads/{branch}");
                git.run(&["check-ref-format", &reference])?;
                git.run(&["show-ref", "--verify", "--hash", &reference])
                    .map_err(|_| "Unknown local source branch")?
            };
            write(&owner_file, user_email)?;
            let name = format!("user.name={user_email}");
            let email = format!("user.email={user_email}");
            let merged = git.run(&[
                "-c",
                &name,
                "-c",
                &email,
                "-c",
                "merge.conflictStyle=diff3",
                "merge",
                "--no-edit",
                "--ff",
                "--no-squash",
                "--commit",
                "--",
                incoming.trim(),
            ]);
            let out = match merged {
                Err(log) if git.run(&["rev-parse", "--verify", "MERGE_HEAD"]).is_ok() => {
                    merge_independent_threads(&git)?;
                    return Ok(
                        json!({"text":"Review the merge, resolve conflicting passages, stage the result, and commit.","log":log,"conflicts":git.files(&["diff","--name-only","--diff-filter=U","-z"])?}),
                    );
                }
                result => result?,
            };
            checked(
                Command::new("git")
                    .current_dir(repo)
                    .args(["read-tree", "HEAD"])
                    .output()
                    .map_err(|e| e.to_string())?,
            )?;
            let tip = git.run(&["rev-parse", "HEAD"])?;
            git.run(&["read-tree", tip.trim()])?;
            write(&base_file, tip.trim())?;
            out
        }
        _ => return Err("Unknown operation or missing path".into()),
    };
    Ok(json!({"text":text.trim_end()}))
}

// Merge each JSON object key independently. Arrays of messages are keyed by ID.
fn merge_value(
    base: Option<&Value>,
    left: Option<&Value>,
    right: Option<&Value>,
) -> Result<Option<Value>, ()> {
    if left == right || right == base {
        return Ok(left.cloned());
    }
    if left == base {
        return Ok(right.cloned());
    }
    let (Some(left), Some(right)) = (left, right) else {
        return Err(());
    };
    if let (Some(l), Some(r)) = (left.as_object(), right.as_object()) {
        let mut result = serde_json::Map::new();
        let b = base.and_then(Value::as_object);
        let keys = l
            .keys()
            .chain(r.keys())
            .collect::<std::collections::BTreeSet<_>>();
        for key in keys {
            if key == "anchor"
                && l.get(key) != r.get(key)
                && l.get(key) != b.and_then(|o| o.get(key))
                && r.get(key) != b.and_then(|o| o.get(key))
            {
                return Err(());
            }
            if let Some(v) = merge_value(b.and_then(|obj| obj.get(key)), l.get(key), r.get(key))? {
                result.insert(key.clone(), v);
            }
        }
        return Ok(Some(Value::Object(result)));
    }
    fn by_id(value: &Value) -> Result<Value, ()> {
        let mut obj = serde_json::Map::new();
        for msg in value.as_array().ok_or(())? {
            let id = msg.get("id").and_then(Value::as_str).ok_or(())?;
            if obj.insert(id.into(), msg.clone()).is_some() {
                return Err(());
            }
        }
        Ok(Value::Object(obj))
    }
    if left.is_array() && right.is_array() {
        let b = base.map(by_id).transpose()?;
        let merged =
            merge_value(b.as_ref(), Some(&by_id(left)?), Some(&by_id(right)?))?.ok_or(())?;
        let mut values: Vec<_> = merged.as_object().ok_or(())?.values().cloned().collect();
        values.sort_by(|a, b| a["timestamp"].as_str().cmp(&b["timestamp"].as_str()));
        return Ok(Some(Value::Array(values)));
    }
    Err(())
}
fn merge_independent_threads(git: &Git<'_>) -> Result<(), String> {
    for path in git.files(&["diff", "--name-only", "--diff-filter=U", "-z"])? {
        if !path.ends_with(".comments.json") {
            continue;
        }
        let stage = |n| {
            git.run(&["show", &format!(":{n}:{path}")])
                .ok()
                .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        };
        if let Ok(Some(result)) =
            merge_value(stage(1).as_ref(), stage(2).as_ref(), stage(3).as_ref())
        {
            let data = serde_json::to_string_pretty(&result).map_err(|e| e.to_string())? + "\n";
            write(&git.repo.join(&path), &data)?;
            git.run(&["add", "--", &path])?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn credential_lookup_matches_repository_and_survives_rejection() {
        use std::{os::unix::fs::PermissionsExt, process::Stdio};
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&dir).unwrap();
        let file = credential_file(&dir, "origin");
        let lookup = |action: &str, url: &str| {
            let mut child = Command::new("git")
                .current_dir(&dir)
                .env("HOME", &dir)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_TERMINAL_PROMPT", "0")
                .env("LIVE_MD_CREDENTIAL_FILE", &file)
                .args([
                    "-c",
                    "credential.helper=",
                    "-c",
                    CREDENTIAL_HELPER,
                    "-c",
                    "credential.useHttpPath=true",
                    "credential",
                    action,
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            writeln!(child.stdin.take().unwrap(), "url={url}\n").unwrap();
            child.wait_with_output().unwrap()
        };
        let url = "https://github.com/team/notes.git";
        save_credential(&file, "team/notes.git", "github_pat_example").unwrap();
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let result = lookup("fill", url);
        assert!(result.status.success());
        assert!(String::from_utf8(result.stdout)
            .unwrap()
            .contains("password=github_pat_example"));
        assert!(!lookup("fill", "https://github.com/team/other.git")
            .status
            .success());
        assert!(!lookup("fill", "https://example.org/team/notes.git")
            .status
            .success());
        save_credential(&file, "team/notes.git", "github_pat_rotated").unwrap();
        assert!(lookup("reject", url).status.success());
        assert!(String::from_utf8(lookup("fill", url).stdout)
            .unwrap()
            .contains("password=github_pat_rotated"));
        remove_credential(&file).unwrap();
        assert!(!lookup("fill", url).status.success());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn push_pull_and_resolve_diverged_history() {
        let tmp = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&tmp).unwrap();
        let run = |cwd: &Path, args: &[&str]| {
            checked(
                Command::new("git")
                    .current_dir(cwd)
                    .args([
                        "-c",
                        "user.name=Reviewer",
                        "-c",
                        "user.email=review@example.test",
                    ])
                    .args(args)
                    .output()
                    .unwrap(),
            )
            .unwrap()
        };
        run(&tmp, &["init", "--bare", "-b", "main", "origin"]);
        run(&tmp, &["clone", "origin", "workspace"]);
        let repo = tmp.join("workspace");
        fs::write(repo.join("policy.md"), "original").unwrap();
        run(&repo, &["add", "."]);
        run(&repo, &["commit", "-m", "Start"]);
        run(&repo, &["push", "-u", "origin", "main"]);
        let origin_tip = run(&repo, &["rev-parse", "origin/main"]);
        run(&tmp, &["clone", "--bare", "origin", "review"]);
        run(&repo, &["remote", "add", "review", "../review"]);
        run(&tmp, &["clone", "review", "external"]);
        let other = tmp.join("external");
        let app = |action: &str, path: Option<&str>| {
            execute(
                &repo,
                &tmp.join("indexes"),
                "editor@example.test",
                GitRequest {
                    action: action.into(),
                    path: path.map(str::to_owned),
                    message: (action == "commit").then(|| "Review".into()),
                    staged: None,
                    revision: None,
                    source_branch: None,
                    remote: Some("review".into()),
                },
            )
            .unwrap()
        };
        fs::write(repo.join("policy.md"), "editor version").unwrap();
        app("stage", Some("policy.md"));
        app("commit", None);
        fs::write(other.join("policy.md"), "external version").unwrap();
        run(&other, &["commit", "-am", "External edit"]);
        run(&other, &["push"]);
        run(&repo, &["fetch", "review"]);
        let status = app("status", None);
        assert_eq!(status["remotes"], json!(["origin", "review"]));
        assert_eq!(status["remote"], "review");
        assert_eq!(
            (status["ahead"].as_u64(), status["behind"].as_u64()),
            (Some(1), Some(1))
        );
        let sync = |request: Value| {
            execute(
                &repo,
                &tmp.join("indexes"),
                "editor@example.test",
                serde_json::from_value(request).unwrap(),
            )
        };
        let remote_tip = run(&other, &["rev-parse", "HEAD"]);
        assert!(sync(json!({"action":"push","remote":"review"})).is_err());
        assert_eq!(run(&tmp.join("review"), &["rev-parse", "main"]), remote_tip);
        assert!(
            serde_json::from_value::<GitRequest>(json!({"action":"push","force":true})).is_err()
        );
        assert!(sync(json!({"action":"merge","source_branch":"HEAD~1"})).is_err());
        let pull = app("pull", None);
        assert!(pull["log"].as_str().unwrap().contains("policy.md"));
        assert_eq!(app("status", None)["conflicts"], json!(["policy.md"]));
        let sides = app("conflict", Some("policy.md"));
        assert_eq!(sides["base"], "original");
        assert_eq!(sides["incoming"], "external version");
        fs::write(repo.join("policy.md"), "agreed version").unwrap();
        app("stage", Some("policy.md"));
        app("commit", None);
        app("push", None);
        assert_eq!(run(&tmp.join("origin"), &["rev-parse", "main"]), origin_tip);
        run(&other, &["pull", "--ff-only"]);
        assert_eq!(
            fs::read_to_string(other.join("policy.md")).unwrap(),
            "agreed version"
        );
        assert_eq!(
            run(&repo, &["rev-list", "--parents", "-1", "HEAD"])
                .split_whitespace()
                .count(),
            3
        );
        let parent = run(&repo, &["rev-parse", "HEAD"]);
        run(&repo, &["switch", "-c", "edits"]);
        run(&repo, &["commit", "--allow-empty", "-m", "Branch edit"]);
        let incoming = run(&repo, &["rev-parse", "HEAD"]);
        run(&repo, &["switch", "main"]);
        run(&repo, &["commit", "--allow-empty", "-m", "Parallel edit"]);
        let current = run(&repo, &["rev-parse", "HEAD"]);
        sync(json!({"action":"merge","source_branch":"edits"})).unwrap();
        let graph = sync(json!({"action":"graph"})).unwrap();
        let tip = &graph["commits"][0];
        assert_eq!(tip["parents"], json!([current.trim(), incoming.trim()]));
        assert!(tip["refs"].as_str().unwrap().contains("main"));
        assert!(graph["commits"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["id"] == parent.trim()));
        assert_eq!(run(&repo, &["rev-parse", "edits"]), incoming);
        run(&repo, &["remote", "set-url", "review", "../missing-remote"]);
        for action in ["pull", "push"] {
            let request =
                serde_json::from_value(json!({"action":action,"remote":"review"})).unwrap();
            let log =
                execute(&repo, &tmp.join("indexes"), "editor@example.test", request).unwrap_err();
            assert!(
                log.contains("128") && log.contains("stderr:\n") && log.contains("missing-remote"),
                "{log}"
            );
        }
        fs::remove_dir_all(tmp).unwrap();
    }
    #[test]
    fn stage_keeps_original_snapshot_across_users_and_edits() {
        let tmp = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let repo = tmp.join("repo");
        fs::create_dir_all(&repo).unwrap();
        for args in [
            vec!["init", "-q"],
            vec![
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.org",
                "commit",
                "--allow-empty",
                "-qm",
                "init",
            ],
        ] {
            assert!(Command::new("git")
                .current_dir(&repo)
                .args(args)
                .status()
                .unwrap()
                .success());
        }
        let call = |user, action: &str, path: Option<&str>, msg: Option<&str>| {
            execute(
                &repo,
                &tmp.join("indexes"),
                user,
                GitRequest {
                    action: action.into(),
                    path: path.map(str::to_owned),
                    staged: None,
                    message: msg.map(str::to_owned),
                    revision: None,
                    source_branch: None,
                    remote: None,
                },
            )
            .unwrap()
        };
        let doc = repo.join("a.md");
        fs::write(&doc, "snapshot").unwrap();
        call("one", "stage", Some("a.md"), None);
        assert_eq!(call("two", "status", None, None)["staged"], json!([]));
        fs::write(&doc, "later").unwrap();
        call("one", "commit", None, Some("first"));
        let result = Command::new("git")
            .current_dir(&repo)
            .args(["show", "HEAD:a.md"])
            .output()
            .unwrap();
        assert_eq!(result.stdout, b"snapshot");
        assert_eq!(
            call("two", "status", None, None)["changes"],
            json!(["a.md"])
        );
        fs::remove_dir_all(tmp).unwrap();
    }
}
