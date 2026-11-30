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
function request(path, cookie, body) {
  return fetch(origin + '/api/' + path, { method: body ? 'POST' : 'GET', headers: {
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
async function connect(cookie, email, branch = '') {
  const doc = new Y.Doc();
  class AuthenticatedSocket extends WebSocket {
    constructor(url) { super(url, { headers: { cookie, origin } }); }
  }
  const provider = new WebsocketProvider(origin.replace('http:', 'ws:') + '/api', 'live', doc, {
    WebSocketPolyfill: AuthenticatedSocket, params: {path:'Smoke.md', branch}, disableBc:true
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
  assert.equal((await request('invite', aCookie, {email:owner})).status, 409);
  assert.deepEqual(await directory(), { members:[owner], invitations:[] });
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
  assert.deepEqual(await directory(), {members:[owner, guest], invitations:[]});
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
  const secondSession = await login(guest);
  assert.equal((await request('logout',secondSession,{})).status,200);
  assert.equal((await request('admin/members/remove',aCookie,{email:guest})).status,200);
  assert.deepEqual(await directory(), {members:[owner], invitations:[]});
  b.text.insert(0, 'revoked edit ');
  await until(() => !b.provider.synced, 'revoked websocket disconnect');
  assert.equal((await request('file?path=Smoke.md',bCookie)).status,401);
  assert.equal((await (await request('file?path=Smoke.md',aCookie)).json()).text,expected);
  const position = Y.createRelativePositionFromTypeIndex(a.text, 6);
  await stop();
  await start();
  const reopened = await connect(aCookie, owner);
  assert.equal(reopened.text.toString(), expected);
  assert.equal(Y.createAbsolutePositionFromRelativePosition(position, reopened.doc)?.index, 6);
  console.log('Invitation redemption, concurrent edits, presence, branch isolation, session revocation and restart recovery passed.');
} finally {
  await stop();
  await rm(data, {recursive:true, force:true});
}
