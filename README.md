# Live Markdown

A browser workspace for collaborative Markdown, meeting notes, process documents, and customer journeys. The browser UI uses TypeScript and CodeMirror. A Rust server handles live editing, email access, Git, and search. The document library runs natively and as WebAssembly.

## Run locally

Install Git, Rust, Node.js 22.12+ and pnpm. From the project root:

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.129 --locked
./scripts/build-web.sh
LIVE_MD_OWNER=owner@example.com LIVE_MD_DEV_MAIL=1 cargo run -p live-md-server
```

Open http://127.0.0.1:3000, choose **Sign in with an email code**, and enter the owner's email. After verifying the code or accepting an invitation, set your initial password. For later visits, sign in with your password or an email code. Open **Settings → Account** to change your password. In loopback development mode the sign-in code appears in the server terminal. The configured owner is the global admin. In **Settings → Global admin**, use **New workspace** to create a separate repository and **Assign role** or **Send invitation** to grant access to the selected workspace. A directly added member can request a sign-in code. Admins and Contributors can edit and commit documents. Only Admins can configure their workspace’s remotes. Removing someone’s role blocks that workspace, including live editors, while preserving their other workspace assignments.

Switch workspaces using the toolbar. In Explorer, use the **New folder** or **New file** icon at the root or inside a folder. New folders are tracked in Git even while empty. To remove a document and its discussions, hover over or focus the file row, select its trash icon, and confirm. Saved edits, discussions, renames, and deletions are automatically staged in the editor’s private staging index. Review the staged changes in **Source Control**, enter a message, and select **Commit staged changes**. Push is a separate action. During a merge, review and stage the resolved files manually.

**Source Control → Commit graph** displays up to 100 commits across local and remote-tracking branches. Select a commit to inspect its changed-file summary and patch. Merge commits show changes relative to their first parent.

Use the buttons or type one of these commands under **Git commands**. Each sends a structured request to `POST /api/git` in the active workspace and branch.

| Command | Request fields | Effect |
| --- | --- | --- |
| `git pull [remote]` | `action: "pull"`, optional `remote` | Fetch the configured upstream branch (or the same branch name on the selected remote), then fast-forward or merge into the active branch. |
| `git merge <local-branch>` | `action: "merge"`, required `source_branch` | Merge the tip of an existing local branch into the active branch. |
| `git push [remote]` | `action: "push"`, optional `remote` | Publish the active tip to its destination branch. An existing remote tip must be an ancestor of the new tip. |

Omitting the remote in the command box uses the panel selection. Commit or unstage your snapshot before pulling or merging. If a push encounters divergent history, pull, resolve and stage any conflicts, commit the merge if needed, then push again. The command box accepts only the listed forms. To enforce the same history policy on other Git clients, protect the destination branch against force pushes and deletion at the remote.

Click the moon or sun button on the sign-in screen or workspace toolbar to switch between light and dark. The browser remembers your choice.

## Production deployment on md.olsi.cc

Point `md.olsi.cc` at the Caddy host. From a checkout on that host, build as your regular SSH user and run the installer as root.

```sh
./scripts/build-web.sh
cargo build --locked --release -p live-md-server
sudo ./scripts/deploy-production.sh --owner owner@example.com
```

The installer manages only `md.olsi.cc` in `/etc/caddy/md.olsi.cc.caddy`. On the first upgrade from the shared configuration, it removes the original trailing `md.olsi.cc` block from `/etc/caddy/live-md.caddy`, preserving the existing `olsi.cc` configuration and its import. If that block has been customized, the installer stops for manual separation.

The installer starts a dedicated systemd service on `127.0.0.1:4327`. It validates Caddy before reloading and checks the app before switching public traffic. It keeps release directories and configuration backups under `/opt/live-md`. On failure it restores the previous release and configuration. Documents, Git metadata, and identity state live in `/var/lib/live-md`, outside the release. Back up that directory before manual changes.

The initial configuration is in `/etc/live-md/production.env`. Configure an authenticated SMTP relay with a sendmail-compatible executable such as `msmtp`. Set `LIVE_MD_SENDMAIL` to its absolute path and `LIVE_MD_MAIL_FROM` to the relay's verified sender address. Make the relay configuration readable by the `live-md` service user and keep credentials outside the repository. Restart the service after changing its environment file.

Generate a one-time owner registration link over SSH. It expires after 24 hours and grants access to the configured owner. A new link invalidates the previous unused link.

```sh
sudo ./scripts/deploy-production.sh --owner-link
```

## Workspace configuration

The server keeps its dedicated repository, local collaboration state, search index, and private staging indexes under `LIVE_MD_DATA` (default `.live-md`). Back up the entire directory to preserve uncommitted drafts. To start from GitHub, set `LIVE_MD_REMOTE` before the first launch and configure Git credentials for the service account. To connect an existing workspace, open **Source Control → Configure remotes** as a workspace Admin. Enter a name such as `origin` and the GitHub HTTPS URL of your documents repository. Then return to Source Control and select that remote. A workspace admin can save, replace, or remove a fine-grained GitHub personal access token under **Settings → Workspace admin → Git credentials**. Choose the remote and paste a token limited to its repository, with Contents read access for Pull or read and write access for Push. Members use the saved token across branches. The service stores it in a mode-0600 file in the repository’s private Git metadata. Protect backups of this directory. To revoke the token itself, revoke it on GitHub. Remotes without a saved token use the existing service account configuration. The Source Control panel operates on this dedicated repository. A commit saves a local checkpoint, and Push sends it to the configured remote.

For email delivery, configure a sendmail-compatible executable with `LIVE_MD_SENDMAIL` and disable development mail. For deployment, configure an HTTPS reverse proxy that forwards WebSockets, set `LIVE_MD_ORIGIN` to its public origin, and set `LIVE_MD_BIND` to the listening address. `LIVE_MD_WEB` selects the built static asset directory.

## Document format

A classed heading such as `## Discover {.stage}` becomes a column when the stage filter is active. A sibling `name.comments.json` stores thread messages, quoted passages, contextual anchors, and source ranges. Both files can be staged in Git. See [Implementation spec](design/20261130_spec1.md).

## Checks

```sh
cargo test --workspace
pnpm --dir web run check
```

After building both targets, check native/WebAssembly parity and collaboration across a server restart:

```sh
cargo run -q -p live-document --example parity_fixture | node crates/document/tests/wasm-parity.mjs
cargo build -p live-md-server
node web/tests/live-smoke.mjs
```

The live test uses Node.js 24+, a temporary workspace, and two independent authenticated WebSocket clients. LLM text completion is deferred.
