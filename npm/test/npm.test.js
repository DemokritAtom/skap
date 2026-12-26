'use strict';

const assert = require('assert');
const fs = require('fs');
const path = require('path');
const { spawn } = require('child_process');
const { test } = require('node:test');
const { VERSION, assetName } = require('../lib/download');
const { tmpDir, fakeArchive, serve, run } = require('./helpers');

const SOURCE = path.join(__dirname, '..');
const ASSET = assetName();
const ROUTE = `/v${VERSION}/${ASSET}`;

/** An unpacked copy of the package wired up to a fake release server. */
async function setup(t, { script = 'echo "ran $*"', routes, hash } = {}) {
  const root = tmpDir(t);
  const pkg = path.join(root, 'pkg');
  for (const entry of ['bin', 'lib', 'install.js', 'package.json']) {
    fs.cpSync(path.join(SOURCE, entry), path.join(pkg, entry), { recursive: true });
  }
  const fake = fakeArchive(t, script);
  fs.writeFileSync(path.join(pkg, 'SHA256SUMS'), `${hash || fake.hash}  ${ASSET}\n`);
  const server = await serve(t, routes ? routes(fake.archive) : { [ROUTE]: fake.archive });
  const env = {
    PATH: process.env.PATH,
    HOME: root,
    XDG_CACHE_HOME: path.join(root, 'cache'),
    SKAP_TEST_BASE_URL: server.base,
  };
  return {
    env,
    pkg,
    server,
    vendor: path.join(pkg, 'vendor', 'skap'),
    cached: path.join(root, 'cache', 'skap', VERSION, 'skap'),
    install: () => run(process.execPath, [path.join(pkg, 'install.js')], { env }),
    skap: (...args) => run(process.execPath, [path.join(pkg, 'bin', 'skap'), ...args], { env }),
  };
}

test('postinstall follows redirects and exits although the socket stays open', async (t) => {
  const s = await setup(t, {
    routes: (archive) => ({ [ROUTE]: { redirect: '/cdn' }, '/cdn': archive }),
  });
  const started = Date.now();
  const res = await s.install();
  assert.strictEqual(res.code, 0, res.stderr);
  assert.ok(fs.existsSync(s.vendor), res.stderr);
  assert.ok(Date.now() - started < 10000, 'installer hangs after the download');
  assert.strictEqual(res.stdout, '');

  const before = s.server.requests.length;
  assert.strictEqual((await s.skap('list')).stdout, 'ran list\n');
  assert.strictEqual(s.server.requests.length, before, 'must not download twice');
});

test('first start downloads the binary when postinstall was skipped', async (t) => {
  const s = await setup(t);
  const res = await s.skap('new', 'my app');
  assert.strictEqual(res.stdout, 'ran new my app\n', res.stderr);
  assert.match(res.stderr, /\[skap\] lade /);
  assert.deepStrictEqual(fs.readdirSync(path.dirname(s.vendor)), ['skap']);
});

test('falls back to the user cache when the package is not writable', async (t) => {
  const s = await setup(t);
  // A file in place of the directory fails for root as well, unlike chmod.
  fs.writeFileSync(path.dirname(s.vendor), '');
  assert.strictEqual((await s.skap('x')).stdout, 'ran x\n');
  assert.ok(fs.existsSync(s.cached));
  await s.skap('x');
  assert.strictEqual(s.server.requests.length, 1);
});

test('rejects a binary with the wrong checksum', async (t) => {
  const s = await setup(t, { hash: '0'.repeat(64) });
  const res = await s.skap('list');
  assert.strictEqual(res.code, 1);
  assert.match(res.stderr, /Prüfsumme/);
  assert.ok(!fs.existsSync(s.vendor) && !fs.existsSync(s.cached));
});

test('requires SHA256SUMS', async (t) => {
  const s = await setup(t);
  fs.unlinkSync(path.join(s.pkg, 'SHA256SUMS'));
  const res = await s.skap('list');
  assert.strictEqual(res.code, 1);
  assert.match(res.stderr, /SHA256SUMS/);
  assert.strictEqual(s.server.requests.length, 0);
});

test('a failed download does not fail npm install', async (t) => {
  const s = await setup(t, { routes: () => ({}) });
  const res = await s.install();
  assert.strictEqual(res.code, 0);
  assert.match(res.stderr, /HTTP 404/);
});

test('a truncated download is reported', async (t) => {
  const s = await setup(t, {
    routes: () => ({
      [ROUTE]: (req, res) => {
        res.writeHead(200, { 'content-length': 1000 });
        res.write('x', () => res.destroy());
      },
    }),
  });
  const res = await s.skap();
  assert.strictEqual(res.code, 1);
  assert.match(res.stderr, /Download fehlgeschlagen/);
});

test('stops after too many redirects', async (t) => {
  const s = await setup(t, { routes: () => ({ [ROUTE]: { redirect: ROUTE } }) });
  const res = await s.skap();
  assert.strictEqual(res.code, 1);
  assert.match(res.stderr, /zu viele Weiterleitungen/);
  assert.strictEqual(s.server.requests.length, 6);
});

test('refuses plain http, also as a redirect target or override', async (t) => {
  const s = await setup(t, {
    routes: () => ({ [ROUTE]: { redirect: 'http://example.invalid/skap' } }),
  });
  assert.match((await s.skap()).stderr, /unsichere URL abgelehnt/);
  s.env.SKAP_TEST_BASE_URL = 'https://example.invalid';
  assert.match((await s.skap()).stderr, /SKAP_TEST_BASE_URL/);
});

test('parallel first starts all succeed', async (t) => {
  const s = await setup(t);
  const results = await Promise.all(Array.from({ length: 6 }, () => s.skap('p')));
  for (const res of results) assert.strictEqual(res.stdout, 'ran p\n', res.stderr);
  assert.deepStrictEqual(fs.readdirSync(path.dirname(s.vendor)), ['skap']);
});

test('uses curl behind a proxy', async (t) => {
  const s = await setup(t);
  const archive = path.join(s.env.HOME, 'archive');
  const log = path.join(s.env.HOME, 'curl.log');
  const fake = fakeArchive(t, 'echo proxied');
  fs.writeFileSync(archive, fake.archive);
  fs.writeFileSync(path.join(s.pkg, 'SHA256SUMS'), `${fake.hash}  ${ASSET}\n`);
  const bin = path.join(s.env.HOME, 'bin');
  fs.mkdirSync(bin);
  fs.writeFileSync(path.join(bin, 'curl'), `#!/bin/sh\necho "$@" > "${log}"\ncat "${archive}"\n`, {
    mode: 0o755,
  });
  delete s.env.SKAP_TEST_BASE_URL;
  Object.assign(s.env, { PATH: `${bin}:${process.env.PATH}`, HTTPS_PROXY: 'http://127.0.0.1:1' });
  const res = await s.skap();
  assert.strictEqual(res.stdout, 'proxied\n', res.stderr);
  const args = fs.readFileSync(log, 'utf8');
  assert.match(args, /--proto =https /);
  assert.ok(args.includes(`https://github.com/DemokritAtom/skap/releases/download${ROUTE}`));
});

test('passes exit codes and signals through', async (t) => {
  const s = await setup(t, { script: 'case $1 in exit) exit 42;; *) kill -TERM $$;; esac' });
  assert.strictEqual((await s.skap('exit')).code, 42);
  assert.strictEqual((await s.skap('signal')).code, 128 + 15);
});

test('forwards SIGTERM to the binary', async (t) => {
  const s = await setup(t, {
    script: "trap 'echo stopped; exit 7' TERM; echo ready; while :; do sleep 0.1; done",
  });
  const child = spawn(process.execPath, [path.join(s.pkg, 'bin', 'skap')], {
    env: s.env,
    stdio: ['ignore', 'pipe', 'ignore'],
  });
  let out = '';
  child.stdout.on('data', (d) => {
    if (!out) child.kill('SIGTERM');
    out += d;
  });
  const code = await new Promise((resolve) => child.on('close', resolve));
  assert.strictEqual(out, 'ready\nstopped\n');
  assert.strictEqual(code, 7);
});
