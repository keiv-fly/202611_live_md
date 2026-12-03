// Run after building the server and web app, with Playwright and its Chromium available.
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdtemp, mkdir, readFile, rename, rm, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';

const { chromium } = createRequire(import.meta.url)('playwright');
const root = fileURLToPath(new URL('../..', import.meta.url));
const data = await mkdtemp(join(tmpdir(), 'explorer-refresh-'));
const repo = join(data, 'repo');
const email = 'explorer@example.test';
const reserved = createServer();
reserved.listen(0, '127.0.0.1');
await once(reserved, 'listening');
const bind = '127.0.0.1:' + reserved.address().port;
await new Promise(resolve => reserved.close(resolve));
const env = { ...process.env, LIVE_MD_BIND: bind, LIVE_MD_ORIGIN: 'http://' + bind,
  LIVE_MD_DATA: data, LIVE_MD_WEB: join(root, 'web/dist'), LIVE_MD_DEV_MAIL: '1', LIVE_MD_OWNER: email };
delete env.LIVE_MD_REMOTE;
const server = spawn(process.env.LIVE_MD_TEST_BINARY || './target/debug/live-md-server', [], {
  cwd: root, stdio: ['ignore', 'ignore', 'pipe'],
  env,
});
let log = '';
server.stderr.on('data', chunk => { log += chunk; });
const exited = once(server, 'exit');
async function waitForLog(pattern) {
  for (let i = 0; i < 200; i++) {
    const match = pattern.exec(log);
    if (match) return match[1];
    if (server.exitCode !== null) break;
    await delay(50);
  }
  throw Error('Missing test server output: ' + pattern + '\n' + log);
}

let browser;
try {
  const origin = 'http://' + await waitForLog(/Listening on (127\.0\.0\.1:\d+)/);
  browser = await chromium.launch();
  const page = await browser.newPage();
  const request = page.context().request;
  const post = async (endpoint, data) => {
    const response = await request.post(origin + '/api/' + endpoint, { data, headers: { origin } });
    assert.equal(response.status(), 200, await response.text());
  };
  await post('login', { email });
  await post('verify', { email, code: await waitForLog(/Your sign-in code is (\d+)/) });
  await post('password', { password: 'explorer refresh test password' });
  await page.goto(origin + '/?workspace=default&branch=main');
  const file = path => page.locator('.file').and(page.getByTitle(path, {exact: true}));
  const button = name => page.getByRole('button', {name, exact: true});
  await file('Welcome.md').waitFor();
  await page.evaluate(() => { window.testDocument = document; });

  await mkdir(join(repo, 'meetings'));
  await rename(join(repo, 'Welcome.md'), join(repo, 'meetings/notes.md'));
  await writeFile(join(repo, 'meetings/transcript.md'), '# Transcript\n');
  const git = (...args) => execFileSync('git', ['-C', repo, ...args]);
  git('add', '-A');
  git('-c', 'user.name=Test', '-c', 'user.email=' + email, 'commit', '-qm', 'Organize meetings');

  // The visible page detects the external commit on its ordinary polling interval.
  const folder = page.locator('summary').filter({ hasText: 'meetings' });
  await folder.waitFor({ timeout: 25000 });
  await file('Welcome.md').waitFor({ state: 'detached' });
  await folder.click();
  for (const path of ['meetings/notes.md', 'meetings/transcript.md']) {
    await file(path).click();
    await page.waitForFunction(() => document.querySelector('.connection')?.textContent.startsWith('Live'));
  }
  const editor = await page.locator('.cm-content').elementHandle();
  await writeFile(join(repo, 'manual.md'), '# Manual\n');
  await button('Refresh files').click();
  await file('manual.md').waitFor();
  await file('meetings/transcript.md').waitFor();
  assert.ok(await editor.evaluate(node => node.isConnected));

  await button('Source Control').click();
  await button('manual.md').waitFor();
  await writeFile(join(repo, 'focus.md'), '# Focus\n');
  await button('Refresh Git status').click();
  await button('focus.md').waitFor();
  await button('Explorer').click();
  await file('focus.md').waitFor();
  await writeFile(join(repo, 'external.md'), '# External\n');
  await page.evaluate(() => window.dispatchEvent(new Event('focus')));
  await file('external.md').waitFor();
  assert.ok(await editor.evaluate(node => node.isConnected));
  await page.route('**/api/files?*', route => route.fulfill({ status: 503, body: 'Tree temporarily unavailable' }));
  await button('Refresh files').click();
  await page.getByText('Tree temporarily unavailable', {exact: true}).waitFor();
  await file('external.md').waitFor();
  await page.unroute('**/api/files?*');

  const remote = join(data, 'remote.git');
  const other = join(data, 'other');
  execFileSync('git', ['clone', '--quiet', '--bare', repo, remote]);
  git('remote', 'add', 'origin', remote);
  execFileSync('git', ['clone', '--quiet', remote, other]);
  await writeFile(join(other, 'pulled.md'), '# From the remote\n');
  execFileSync('git', ['-C', other, 'add', 'pulled.md']);
  execFileSync('git', ['-C', other, '-c', 'user.name=Test', '-c', 'user.email=' + email,
    'commit', '-qm', 'Add remote document']);
  execFileSync('git', ['-C', other, 'push', '--quiet']);
  await button('Source Control').click();
  for (const action of ['Pull', 'Push']) {
    const refreshed = endpoint => page.waitForResponse(response => {
      const url = new URL(response.url());
      if (url.pathname !== '/api/' + endpoint || response.status() !== 200) return false;
      assert.equal(url.searchParams.get('workspace'), 'default');
      assert.equal(url.searchParams.get('branch'), 'main');
      return endpoint === 'files' || response.request().postDataJSON().action === 'status';
    }, { timeout: 5000 });
    await Promise.all([refreshed('git'), refreshed('files'), button(action).click()]);
  }
  await button('Explorer').click();
  await file('pulled.md').waitFor();
  assert.ok(await editor.evaluate(node => node.isConnected));
  assert.ok(await page.evaluate(() => window.testDocument === document));
  await mkdir(join(repo, 'research'));
  await writeFile(join(repo, 'research/Report #1.HTML'), '<h1>Research findings</h1>');
  await writeFile(join(repo, 'research/LICENSE'), 'Research license');
  const binary = Buffer.from([0, 255, 7, 42]);
  await writeFile(join(repo, 'research/sample.unknown'), binary);
  await writeFile(join(repo, 'research/large.dat'), Buffer.alloc(4 * 1024 * 1024 + 1));
  await button('Refresh files').click();
  await page.locator('summary').filter({ hasText: 'research' }).click();
  await file('research/Report #1.HTML').click();
  await page.frameLocator('iframe').getByRole('heading', {name: 'Research findings'}).waitFor();
  assert.equal(await page.locator('iframe').getAttribute('sandbox'), '');
  await file('research/LICENSE').click();
  await page.getByText('Research license', {exact: true}).waitFor();
  await file('research/sample.unknown').click();
  await page.getByText('Binary file. Download it to open it.').waitFor();
  const link = page.getByRole('link', {name: 'Download'});
  const [download] = await Promise.all([page.waitForEvent('download'), link.click()]);
  assert.equal(download.suggestedFilename(), 'sample.unknown');
  assert.deepEqual(await readFile(await download.path()), binary);
  await file('research/large.dat').click();
  await page.getByText(/exceeds the 4 MiB preview limit/).waitFor();
  assert.equal((await request.get(await link.getAttribute('href'))).headers()['content-length'], '4194305');
  for (const path of ['.git/config', '../outside', 'research']) {
    assert.equal((await request.get(origin + '/api/download', {params: {path}})).status(), 400);
  }
  console.log('Explorer refresh, editor preservation, mixed-file previews and downloads passed');
} finally {
  await browser?.close();
  server.kill();
  await exited;
  await rm(data, {recursive: true, force: true});
}
