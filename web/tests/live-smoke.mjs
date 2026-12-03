// Run after cargo build -p live-md-server and pnpm --dir web install.
// This test needs Node 24+ and permission to bind a loopback socket.
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { once } from 'node:events';
import { access, mkdtemp, rm } from 'node:fs/promises';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import * as Y from 'yjs';
import { WebsocketProvider } from 'y-websocket';

const root = fileURLToPath(new URL('../..', import.meta.url));
const binary = resolve(root, process.env.CARGO_TARGET_DIR || 'target', 'debug/live-md-server');
await access(binary);
const data = await mkdtemp(join(tmpdir(), 'live-md-test-'));
const owner = 'owner@example.test';
const guest = 'guest@example.test';
const clients = new Set();
let child, exit, log, origin;

async function until(condition, label) {
  const deadline = Date.now() + 12000;
  while (Date.now() < deadline) {
    if (await condition()) return;
    await delay(25);
  }
  throw Error('Timed out waiting for ' + label);
}
async function start() {
  const reserved = createServer();
  reserved.listen(0, '127.0.0.1');
  await once(reserved, 'listening');
  const bind = '127.0.0.1:' + reserved.address().port;
  await new Promise((resolve) => reserved.close(resolve));
  origin = 'http://' + bind;
  log = '';
  const env = { ...process.env, LIVE_MD_DATA: data, LIVE_MD_OWNER: owner,
    LIVE_MD_DEV_MAIL: '1', LIVE_MD_BIND: bind, LIVE_MD_ORIGIN: origin };
  delete env.LIVE_MD_REMOTE;
  child = spawn(binary, [], { cwd: root, env, stdio: ['ignore', 'ignore', 'pipe'] });
  exit = once(child, 'exit');
  child.stderr.setEncoding('utf8').on('data', chunk => { log += chunk; });
  await until(() => log.includes('Listening on'), 'local server');
}
async function stop() {
  for (const client of clients) {
    client.provider.destroy();
    client.doc.destroy();
  }
  clients.clear();
  if (child) {
    child.kill('SIGTERM');
    await exit;
    child = undefined;
  }
}
function request(path, cookie, body, method = body ? 'POST' : 'GET') {
  return fetch(origin + '/api/' + path, { method, headers: {
    origin, ...(cookie && { cookie }), 'content-type': 'application/json'
  }, body: body && JSON.stringify(body) });
}
async function login(email) {
  const offset = log.length;
  assert.equal((await request('login', '', {email})).status, 200);
  const code = () => /Your sign-in code is (\d+)\./.exec(log.slice(offset))?.[1];
  await until(code, 'development mail');
  const res = await request('verify', '', {email, code: code()});
  assert.equal(res.status, 200);
  return res.headers.get('set-cookie').split(';')[0];
}
async function connect(cookie, email, branch = '', workspace='default') {
  const doc = new Y.Doc();
  class AuthenticatedSocket extends WebSocket {
    constructor(url) { super(url, { headers: { cookie, origin } }); }
  }
  const provider = new WebsocketProvider(origin.replace('http:', 'ws:') + '/api', 'live', doc, {
    WebSocketPolyfill: AuthenticatedSocket, params: {path:'Smoke.md', branch,workspace}, disableBc:true
  });
  const client = { doc, provider, text: doc.getText('markdown') };
  clients.add(client);
  provider.awareness.setLocalStateField('user', {name:email});
  await until(() => provider.synced, 'WebSocket synchronization');
  return client;
}
try {
  await start();
  const aCookie = await login(owner);
  const firstPassword = 'first smoke test password';
  const newPassword = 'changed smoke test password';
  async function setup(cookie) {
    assert.equal((await request('files', cookie)).status, 403);
    assert.equal((await (await request('me', cookie)).json()).needsPassword, true);
    assert.equal((await request('password', cookie, {password:firstPassword})).status, 200);
  }
  await setup(aCookie);
  const directory = async () => (await request('admin/users', aCookie)).json();
  assert.equal((await (await request('me', aCookie)).json()).isAdmin, true);
  assert.equal((await request('admin/users', '')).status, 401);
  assert.equal((await request('admin/members/remove', aCookie, {email:owner})).status, 409);
  const ownerMailOffset = log.length;
  assert.equal((await request('invite', aCookie, {email:owner})).status, 200);
  await until(() => log.slice(ownerMailOffset).includes('Invitation to Live Markdown'), 'owner test invitation');
  assert.ok(log.slice(ownerMailOffset).includes('To: ' + owner));
  assert.ok(log.slice(ownerMailOffset).includes(origin + '/?workspace=default'));
  assert.ok(!log.slice(ownerMailOffset).includes('#invite='));
  assert.deepEqual(await directory(), { members:[owner], roles:{[owner]:"Admin"}, invitations:[] });
  const direct = 'added@example.test';
  assert.equal((await request('admin/members/add',aCookie,{email:direct})).status,200);
  assert.ok((await directory()).members.includes(direct));
  await setup(await login(direct));
  assert.equal((await request('admin/members/remove',aCookie,{email:direct})).status,200);
  const remote = {name:'origin', url:'https://github.com/example/notes.git'};
  assert.equal((await request('admin/remotes',aCookie,remote)).status,200);
  assert.deepEqual((await (await request('git',aCookie,{action:'status'})).json()).remotes,['origin']);
  assert.equal((await request('invite', aCookie, {email:guest})).status, 200);
  const token = /#invite=([a-f0-9]{32})/.exec(log)?.[1];
  assert.ok(token, 'invitation contains a one-time token');
  assert.equal((await directory()).invitations[0].email, guest);
  async function reinvite() {
    const offset = log.length;
    assert.equal((await request('invite', aCookie, {email:guest})).status, 200);
    const next = /#invite=([a-f0-9]{32})/.exec(log.slice(offset))?.[1];
    assert.ok(next);
    return next;
  }
  const replacement = await reinvite();
  assert.equal((await request('redeem', '', {token})).status, 401);
  assert.equal((await request('admin/invitations/revoke', aCookie, {email:guest})).status, 200);
  assert.equal((await request('redeem', '', {token:replacement})).status, 401);
  const accepted = await request('redeem', '', {token:await reinvite()});
  assert.equal(accepted.status, 200);
  const bCookie = accepted.headers.get('set-cookie').split(';')[0];
  assert.equal((await request('redeem', '', {token})).status, 401);
  await setup(bCookie);
  assert.deepEqual(await (await request('me', bCookie)).json(), {email:guest, isAdmin:false, needsPassword:false});
  assert.equal((await request('admin/remotes',bCookie,remote)).status,403);
  const passwordLogin = password => request('password/login','',{email:guest,password});
  const oldLogin = await passwordLogin(firstPassword);
  assert.equal(oldLogin.status,200);
  assert.equal((await request('password',bCookie,{currentPassword:'incorrect',password:newPassword})).status,403);
  assert.equal((await request('password',bCookie,{currentPassword:firstPassword,password:newPassword})).status,200);
  assert.equal((await request('me',oldLogin.headers.get('set-cookie').split(';')[0])).status,401);
  assert.equal((await passwordLogin(firstPassword)).status,401);
  assert.equal((await passwordLogin(newPassword)).status,200);
  assert.deepEqual(await directory(), {members:[owner, guest], roles:{[owner]:"Admin",[guest]:"Contributor"}, invitations:[]});
  for (const endpoint of ['admin/users', 'invite', 'admin/members/remove', 'admin/invitations/revoke']) {
    assert.equal((await request(endpoint, bCookie, endpoint === 'admin/users' ? undefined : {email:owner})).status, 403);
  }
  assert.equal((await request('admin/invitations/revoke', aCookie, {email:guest})).status, 409);
  assert.equal((await request('files', aCookie, {path:'Smoke.md',text:'hello 🌱'})).status, 200);
  const a = await connect(aCookie, owner);
  const b = await connect(bCookie, guest);
  await until(() => a.text.toString() === 'hello 🌱' && b.text.toString() === a.text.toString(), 'initial text');
  await until(() => [...a.provider.awareness.getStates().values()].some(s => s.user?.name === guest), 'peer presence');
  // Both operations are issued in one turn, before either socket can receive the other edit.
  a.text.insert(0, 'first ');
  b.text.insert(b.text.length, ' last');
  const expected = 'first hello 🌱 last';
  await until(() => a.text.toString() === expected && b.text.toString() === expected, 'concurrent edit merge');
  await until(async() => (await (await request('file?path=Smoke.md', aCookie)).json()).text === expected, 'persisted workspace text');
  execFileSync('git', ['branch', 'review'], {cwd:join(data, 'repo')});
  const branches = await (await request('branches', aCookie)).json();
  assert.deepEqual(branches.branches, ['main','review']);
  assert.equal((await request('file?branch=review&path=Smoke.md', aCookie)).status, 404);
  assert.equal((await request('files?branch=review', aCookie, {path:'Smoke.md',text:'separate branch'})).status, 200);
  const review = await connect(aCookie, owner, 'review');
  review.text.insert(review.text.length, ' isolated');
  await until(async () => (await (await request('search?branch=review&q=isolated',aCookie)).json()).results.length > 0, 'branch search');
  assert.deepEqual((await (await request('search?q=isolated',aCookie)).json()).results, []);
  assert.equal(a.text.toString(), expected);
  const defaultStatus=await (await request('git',bCookie,{action:'status'})).json();
  assert.ok(defaultStatus.staged.includes('Smoke.md'),'collaborative edits automatically staged for their author');
  assert.equal((await request('workspaces',bCookie,{name:'Forbidden'})).status,403);
  const created=await request('workspaces',aCookie,{name:'Research'});
  assert.equal(created.status,200);
  const {id}=await created.json();
  const scoped=(path,cookie,body)=>request(path+(path.includes('?')?'&':'?')+'workspace='+id,cookie,body);
  assert.equal((await scoped('branches',bCookie)).status,403);
  assert.equal((await scoped('files',bCookie)).status,403);
  assert.equal((await scoped('admin/members/add',aCookie,{email:guest,role:'Admin'})).status,200);
  for (const body of [{email:guest}, {email:guest, role:'Contributor'}]) {
    const offset = log.length;
    assert.equal((await scoped('invite', aCookie, body)).status, 200);
    await until(() => log.slice(offset).includes(origin + '/?workspace=' + id), 'member invitation email');
    assert.ok(log.slice(offset).includes('To: ' + guest));
  }
  const memberDirectory = await (await scoped('admin/users', aCookie)).json();
  assert.equal(memberDirectory.roles[guest], 'Admin');
  assert.deepEqual(memberDirectory.invitations, []);
  assert.equal((await scoped('admin/members/add',bCookie,{email:direct,role:'Admin'})).status,403);
  assert.equal((await scoped('file?path=Smoke.md',bCookie)).status,404);
  assert.equal((await scoped('admin/remotes',bCookie,remote)).status,200);
  const newURL='https://github.com/example/research.git';
  assert.equal((await scoped('admin/remotes',bCookie,{...remote,url:newURL})).status,200);
  assert.equal(execFileSync('git',['remote','get-url','origin'],{cwd:join(data,'workspaces',id,'repo'),encoding:'utf8'}).trim(),newURL);
  assert.equal((await request('admin/remotes',bCookie,remote)).status,403);
  assert.equal((await scoped('folders',bCookie,{path:'Research/Drafts'})).status,200);
  assert.equal((await scoped('folders',bCookie,{path:'../outside'})).status,400);
  assert.equal((await scoped('files',bCookie,{path:'Research/Drafts/Notes.md',text:'notes'})).status,200);
  assert.deepEqual((await (await scoped('files',bCookie)).json()).folders,['Research','Research/Drafts']);
  const beforeCommit=await (await scoped('git',bCookie,{action:'status'})).json();
  assert.deepEqual(beforeCommit.staged,['Research/Drafts/.gitkeep','Research/Drafts/Notes.md']);
  assert.equal((await scoped('git',bCookie,{action:'commit',message:'Create research folder'})).status,200);
  assert.equal((await scoped('files',bCookie,{path:'Smoke.md',text:'workspace two'})).status,200);
  const scopedEditor=await connect(bCookie,guest,'',id);
  assert.equal(scopedEditor.text.toString(),'workspace two');
  assert.equal((await scoped('admin/members/add',aCookie,{email:guest,role:'Contributor'})).status,200);
  assert.equal((await scoped('admin/remotes',bCookie,remote)).status,403);
  assert.equal((await scoped('admin/members/remove',aCookie,{email:guest})).status,200);
  scopedEditor.text.insert(0,'revoked');
  await until(()=>!scopedEditor.provider.synced,'workspace revocation');
  assert.equal((await scoped('files',bCookie)).status,403);
  assert.equal((await request('files',bCookie)).status,200);
  assert.equal((await (await scoped('file?path=Smoke.md',aCookie)).json()).text,'workspace two');
  const secondSession = await login(guest);
  assert.equal((await request('logout',secondSession,{})).status,200);
  assert.equal((await request('admin/members/remove',aCookie,{email:guest})).status,200);
  assert.deepEqual(await directory(), {members:[owner], roles:{[owner]:"Admin"}, invitations:[]});
  b.text.insert(0, 'revoked edit ');
  await until(() => !b.provider.synced, 'revoked websocket disconnect');
  assert.equal((await request('file?path=Smoke.md',bCookie)).status,401);
  assert.equal((await (await request('file?path=Smoke.md',aCookie)).json()).text,expected);
  const position = Y.createRelativePositionFromTypeIndex(a.text, 6);
  await stop();
  await start();
  assert.deepEqual((await (await scoped('files',aCookie)).json()).folders,['Research','Research/Drafts']);
  const reopened = await connect(aCookie, owner);
  assert.equal(reopened.text.toString(), expected);
  assert.equal(Y.createAbsolutePositionFromRelativePosition(position, reopened.doc)?.index, 6);

  const discussion = 'Smoke.comments.json';
  const sidecar = {version:1, documentId:'smoke', threads:{}};
  assert.equal((await request('file', aCookie, {path:discussion, text:JSON.stringify(sidecar)}, 'PUT')).status, 200);
  const git = async (action, options = {}) => {
    const response = await request('git', aCookie, {action, ...options});
    const result = await response.json();
    assert.equal(response.status, 200, result.error);
    return result;
  };
  const deleteFile = (path, cookie = aCookie) => request('file', cookie, {path}, 'DELETE');
  await git('commit', {message:'Save smoke document and discussions'});
  assert.equal((await deleteFile('Smoke.md', '')).status, 401);
  assert.equal((await deleteFile(discussion)).status, 400);
  const closed = new Promise((resolve) => reopened.provider.once('closed', resolve));
  const deletion = await deleteFile('Smoke.md');
  assert.equal(deletion.status, 200, await deletion.clone().text());
  assert.deepEqual(await deletion.json(), {ok:true, warning:null});
  await until(() => !reopened.provider.shouldConnect, 'deleted document websocket close');
  assert.equal((await closed).code, 4404);
  assert.equal((await deleteFile('Smoke.md')).status, 404);
  assert.ok(!(await (await request('files', aCookie)).json()).files.includes('Smoke.md'));
  assert.deepEqual((await (await request('search?q=hello', aCookie)).json()).results, []);
  assert.equal((await request('file?path=' + discussion, aCookie)).status, 404);
  assert.equal((await request('file?path=Smoke.md&branch=review', aCookie)).status, 200);
  assert.deepEqual((await git('status')).staged, [discussion, 'Smoke.md']);
  assert.match((await git('diff', {path:'Smoke.md', staged:true})).text, /deleted file mode/);
  await git('unstage', {path:discussion});
  await git('stage', {path:discussion});
  await git('commit', {message:'Delete smoke document and discussions'});
  assert.equal(execFileSync('git', ['diff-tree', '--no-commit-id', '--name-status', '-r', 'HEAD'], {
    cwd:join(data, 'repo'), encoding:'utf8'
  }).trim(), `D\t${discussion}\nD\tSmoke.md`);

  const draft = 'a'.repeat(252) + '.md';
  assert.equal((await request('files', aCookie, {path:draft, text:'uncommitted draft'})).status, 200);
  const draftDeletion = await deleteFile(draft);
  assert.equal(draftDeletion.status, 200, await draftDeletion.text());
  assert.deepEqual((await git('status')).staged, []);
  console.log('Invitation redemption, concurrent edits, presence, branch isolation, session revocation, restart recovery, and file deletion passed.');
} finally {
  await stop();
  await rm(data, {recursive:true, force:true});
}
