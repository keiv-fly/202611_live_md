use super::*;
use axum::{
    extract::{
        ws::{CloseFrame, Message as Frame, WebSocket, WebSocketUpgrade},
        Query,
    },
    Extension,
};
use rusqlite::{params, OptionalExtension};
use std::collections::HashMap as Map;
use tokio::sync::broadcast;
use uuid::Uuid;
use yrs::sync::{Awareness, DefaultProtocol, Message, Protocol, SyncMessage};
use yrs::updates::{decoder::Decode, encoder::Encode};
use yrs::{
    ClientID, Doc, GetString, OffsetKind, Options, ReadTxn, StateVector, Text, Transact, Update,
};

pub struct Room {
    awareness: Awareness,
    pub events: broadcast::Sender<Vec<u8>>,
    owners: Map<ClientID, Uuid>,
    source: String,
    pub closed: bool,
}
impl Room {
    fn open(app: &App, name: &str) -> Result<Self> {
        let path = workspace::safe_path(&app.repo, name)?;
        workspace::recover_writes(&app.db.lock().unwrap(), &app.repo)?;
        let disk = workspace::read_text(&path)?;
        let snapshot = app
            .db
            .lock()
            .unwrap()
            .query_row("SELECT state FROM snapshots WHERE path=?", [name], |r| {
                r.get::<_, Vec<u8>>(0)
            })
            .optional()?;
        let doc = Doc::with_options(Options {
            offset_kind: OffsetKind::Utf16,
            ..Options::default()
        });
        let text = doc.get_or_insert_text("markdown");
        if let Some(bytes) = snapshot {
            let update = Update::decode_v1(&bytes)
                .map_err(|_| Error::bad("Invalid collaboration snapshot"))?;
            doc.transact_mut()
                .apply_update(update)
                .map_err(|_| Error::bad("Invalid collaboration state"))?;
        }
        let source = text.get_string(&doc.transact());
        let mut room = Self {
            awareness: Awareness::new(doc),
            events: broadcast::channel(128).0,
            owners: Map::new(),
            source,
            closed: false,
        };
        room.replace_text(&disk);
        // Persist the initial CRDT identities before any client receives them.
        room.save(app, name, None)?;
        Ok(room)
    }
    fn replace_text(&mut self, new: &str) {
        let doc = self.awareness.doc();
        let text = doc.get_or_insert_text("markdown");
        let old = &self.source;
        if old == new {
            return;
        }
        let prefix = old
            .chars()
            .zip(new.chars())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum::<usize>();
        let suffix = old[prefix..]
            .chars()
            .rev()
            .zip(new[prefix..].chars().rev())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum::<usize>();
        let at = old[..prefix].encode_utf16().count() as u32;
        let del = old[prefix..old.len() - suffix].encode_utf16().count() as u32;
        let mut tx = doc.transact_mut();
        if del > 0 {
            text.remove_range(&mut tx, at, del)
        }
        let insert = &new[prefix..new.len() - suffix];
        if !insert.is_empty() {
            text.insert(&mut tx, at, insert)
        }
        self.source = new.to_owned();
    }
    fn save(&mut self, app: &App, name: &str, author: Option<&str>) -> Result<()> {
        let doc = self.awareness.doc();
        let text = doc.get_or_insert_text("markdown");
        let txn = doc.transact();
        let source = text.get_string(&txn);
        let bytes = txn.encode_state_as_update_v1(&StateVector::default());
        if source.len() > workspace::MAX_DOC {
            return Err(Error::bad("Document exceeds 4 MiB"));
        }
        let db = app.db.lock().unwrap();
        let tx = db.unchecked_transaction()?;
        tx.execute(
            "INSERT OR REPLACE INTO snapshots VALUES(?,?,?)",
            params![name, source, bytes],
        )?;
        workspace::index(&tx, name, &source)?;
        let dirty = author.is_some() && source != self.source;
        if dirty {
            tx.execute(
                "INSERT INTO pending_writes(path,previous) VALUES(?,?)",
                params![name, self.source],
            )?;
        }
        tx.commit()?;
        if dirty {
            workspace::write_text(&workspace::safe_path(&app.repo, name)?, &source)?;
            db.execute("DELETE FROM pending_writes WHERE path=?", [name])?;
            workspace::auto_stage(app, author.unwrap(), name);
        }
        self.source = source;
        Ok(())
    }
    pub fn refresh(&mut self, app: &App, name: &str) -> Result<()> {
        let source = workspace::read_text(&workspace::safe_path(&app.repo, name)?)?;
        if self.source != source {
            let sv = self.awareness.doc().transact().state_vector();
            self.replace_text(&source);
            self.save(app, name, None)?;
            let update = self
                .awareness
                .doc()
                .transact()
                .encode_state_as_update_v1(&sv);
            let _ = self
                .events
                .send(Message::Sync(SyncMessage::Update(update)).encode_v1());
        }
        Ok(())
    }
    fn receive(
        &mut self,
        app: &App,
        name: &str,
        id: Uuid,
        email: &str,
        bytes: &[u8],
    ) -> Result<Option<Vec<u8>>> {
        let mut msg = Message::decode_v1(bytes).map_err(|_| Error::bad("Invalid sync message"))?;
        let mut broadcast = None;
        let mut changed = false;
        match &mut msg {
            Message::Sync(SyncMessage::SyncStep2(up) | SyncMessage::Update(up)) => {
                changed = true;
                broadcast = Some(Message::Sync(SyncMessage::Update(up.clone())).encode_v1());
            }
            Message::Awareness(update) => {
                // y-websocket echoes awareness changes from other peers. Only
                // accept presence this connection owns, including its removal.
                update
                    .clients
                    .retain(|key, entry| match self.owners.get(key) {
                        Some(owner) => *owner == id,
                        None if entry.json.as_ref() != "null"
                            && !self.owners.values().any(|owner| *owner == id) =>
                        {
                            self.owners.insert(*key, id);
                            true
                        }
                        None => false,
                    });
                if update.clients.is_empty() {
                    return Ok(None);
                }
                for entry in update.clients.values_mut() {
                    if entry.json.as_ref() == "null" {
                        continue;
                    }
                    if entry.json.len() > 16_384 {
                        return Err(Error::bad("Presence state exceeds 16 KiB"));
                    }
                    let mut state: Value = serde_json::from_str(&entry.json)
                        .map_err(|_| Error::bad("Invalid presence JSON"))?;
                    let fields = state
                        .as_object_mut()
                        .ok_or_else(|| Error::bad("Invalid presence state"))?;
                    let color = fields
                        .get("user")
                        .and_then(|v| v.get("color"))
                        .and_then(Value::as_str)
                        .filter(|c| {
                            c.len() == 7
                                && c.starts_with('#')
                                && c[1..].bytes().all(|b| b.is_ascii_hexdigit())
                        })
                        .unwrap_or("#398174")
                        .to_owned();
                    fields.insert(
                        "user".into(),
                        json!({"name":email,"color":color,"colorLight":format!("{color}33")}),
                    );
                    entry.json = state.to_string().into();
                }
                broadcast = Some(msg.encode_v1());
            }
            _ => {}
        }
        let reply = DefaultProtocol
            .handle_message(&mut self.awareness, msg)
            .map_err(|_| Error::bad("Invalid sync update"))?;
        if changed {
            if let Err(error) = self.save(app, name, Some(email)) {
                self.closed = true;
                let _ = self.events.send(Vec::new());
                return Err(error);
            }
        }
        if let Some(bytes) = broadcast {
            let _ = self.events.send(bytes);
        }
        Ok(reply.map(|r| r.encode_v1()))
    }
    fn leave(&mut self, id: Uuid) {
        let ids: Vec<_> = self
            .owners
            .iter()
            .filter_map(|(c, s)| (*s == id).then_some(*c))
            .collect();
        for c in &ids {
            self.awareness.remove_state(*c);
            self.owners.remove(c);
        }
        if let Ok(u) = self.awareness.update_with_clients(ids) {
            let _ = self.events.send(Message::Awareness(u).encode_v1());
        }
    }
}

pub async fn upgrade(
    branches::Branch(app): branches::Branch,
    Extension(user): Extension<auth::User>,
    Query(q): Query<workspace::FileQuery>,
    ws: WebSocketUpgrade,
) -> Result<Response> {
    if !q.path.ends_with(".md") {
        return Err(Error::bad("Expected a Markdown document"));
    }
    let name = q.path.clone();
    let state = app.clone();
    let (events, channel, hello) = run(move || {
        let mut rooms = state.workspace.lock().unwrap();
        if !rooms.contains_key(&name) {
            rooms.insert(name.clone(), Room::open(&state, &name)?);
        }
        let room = rooms.get_mut(&name).unwrap();
        if room.closed {
            return Err(Error(
                StatusCode::SERVICE_UNAVAILABLE,
                "Room is restarting".into(),
            ));
        }
        let sv = room.awareness.doc().transact().state_vector();
        let presence = room
            .awareness
            .update()
            .map_err(|_| Error::bad("Invalid awareness state"))?;
        Ok((
            room.events.subscribe(),
            room.events.downgrade(),
            vec![
                Message::Sync(SyncMessage::SyncStep1(sv)).encode_v1(),
                Message::Awareness(presence).encode_v1(),
            ],
        ))
    })
    .await?;
    Ok(ws
        .max_message_size(8 * 1024 * 1024)
        .on_upgrade(move |socket| session(socket, app, q.path, user, events, channel, hello)))
}
async fn session(
    mut socket: WebSocket,
    app: App,
    name: String,
    user: auth::User,
    mut events: broadcast::Receiver<Vec<u8>>,
    channel: broadcast::WeakSender<Vec<u8>>,
    hello: Vec<Vec<u8>>,
) {
    let id = Uuid::new_v4();
    for bytes in hello {
        if socket.send(Frame::Binary(bytes.into())).await.is_err() {
            return;
        }
    }
    let mut validate = tokio::time::interval(std::time::Duration::from_secs(20));
    loop {
        tokio::select! {
            _=validate.tick()=>{ if workspace_identity(&app,&user.token).is_err(){break} }
            msg=events.recv()=>match msg {
                Ok(bytes) if !bytes.is_empty() && workspace_identity(&app,&user.token).is_ok()=>if socket.send(Frame::Binary(bytes.into())).await.is_err(){break},
                _=>break,
            },
            frame=socket.recv()=>match frame{
                Some(Ok(Frame::Binary(bytes)))=>{
                    let state=app.clone();let path=name.clone(); let token=user.token.clone();
                    let channel=channel.clone();
                    let reply=run(move||{
                        let email=workspace_identity(&state,&token)?;
                        let mut rooms=state.workspace.lock().unwrap();
                        let room=rooms.get_mut(&path)
                            .filter(|room| channel.upgrade().is_some_and(|sender| sender.same_channel(&room.events)))
                            .ok_or_else(||Error::bad("Room closed"))?;
                        if room.closed{return Err(Error::bad("Room is restarting"))}
                        room.receive(&state,&path,id,&email,&bytes)
                    }).await;
                    match reply{
                        Ok(Some(bytes))=>if socket.send(Frame::Binary(bytes.into())).await.is_err(){break},
                        Ok(None)=>{},
                        Err(_)=>break
                    }
                },
                Some(Ok(Frame::Ping(_)|Frame::Pong(_)))=>{},
                _=>break
            }
        }
    }
    if channel.upgrade().is_none() {
        let _ = socket
            .send(Frame::Close(Some(CloseFrame {
                code: 4404,
                reason: "File removed".into(),
            })))
            .await;
    }
    drop(events);
    let mut rooms = app.workspace.lock().unwrap();
    if let Some(room) = rooms.get_mut(&name).filter(|room| {
        channel
            .upgrade()
            .is_some_and(|sender| sender.same_channel(&room.events))
    }) {
        room.leave(id);
        if room.events.receiver_count() == 0 {
            rooms.remove(&name);
        }
    }
}

fn workspace_identity(app: &App, token: &str) -> Result<String> {
    let email = auth::identity(app, token)?;
    spaces::check(app, &email)?;
    Ok(email)
}
