'use strict';

const assert = require('assert');
const fs = require('fs');
const path = require('path');
const { execFileSync } = require('child_process');
const { test } = require('node:test');
const { tmpDir, fakeArchive, serve, run } = require('./helpers');

const SCRIPT = path.join(__dirname, '..', '..', 'install.sh');
const VERSION = '9.9.9';

function available(cmd) {
  try {
    execFileSync('sh', ['-c', `command -v ${cmd}`], { stdio: 'ignore' });
    return true;
  } catch (_) {
    return false;
  }
}

const SHELLS = [['sh'], ['dash'], ['busybox', 'sh'], ['bash', '--posix']].filter(([cmd]) => available(cmd));

/** A fake release server and a runner with a faked `uname`. */
async function setup(t, options = {}) {
  const {
    version = VERSION,
    system = 'Linux',
    machine = 'x86_64',
    target = 'x86_64-unknown-linux-musl',
    script = 'echo "skap test"',
    sums = (hash, asset) => `${'0'.repeat(64)}  other.tar.gz\n${hash}  ${asset}\n`,
  } = options;
  const root = tmpDir(t);
  const bin = path.join(root, 'fakebin');
  const dest = path.join(root, 'install dir');
  fs.mkdirSync(bin);
  const uname = `#!/bin/sh\ncase $1 in -s) echo ${system};; -m) echo ${machine};; esac\n`;
  fs.writeFileSync(path.join(bin, 'uname'), uname, { mode: 0o755 });

  const { archive, hash } = fakeArchive(t, script);
  const asset = `skap-v${version}-${target}.tar.gz`;
  const dir = `/releases/download/v${version}`;
  const routes = {
    '/releases/latest': (req, res) => res.writeHead(302, { location: `/releases/tag/v${version}` }).end(),
    [`/releases/tag/v${version}`]: 'page',
    [`${dir}/${asset}`]: archive,
  };
  if (sums) routes[`${dir}/SHA256SUMS`] = sums(hash, asset);
  const server = await serve(t, routes);
  const env = {
    PATH: `${bin}:${process.env.PATH}`,
    HOME: root,
    SKAP_INSTALL_DIR: dest,
    SKAP_TEST_BASE_URL: server.base,
  };
  return {
    env,
    dest,
    server,
    install: (shell = ['sh']) => run(shell[0], [...shell.slice(1), SCRIPT], { env }),
  };
}

function assertNothingInstalled(s) {
  assert.deepStrictEqual(fs.existsSync(s.dest) ? fs.readdirSync(s.dest) : [], []);
}

for (const shell of SHELLS) {
  test(`installs the latest version with ${shell.join(' ')}`, async (t) => {
    const s = await setup(t);
    const res = await s.install(shell);
    assert.strictEqual(res.code, 0, res.stderr);
    assert.deepStrictEqual(fs.readdirSync(s.dest), ['skap']);
    assert.match(execFileSync(path.join(s.dest, 'skap'), { encoding: 'utf8' }), /skap test/);
    assert.match(res.stdout, /nicht im PATH/);
  });
}

const PLATFORMS = [
  ['Linux', 'amd64', 'x86_64-unknown-linux-musl'],
  ['Linux', 'aarch64', 'aarch64-unknown-linux-musl'],
  ['Linux', 'arm64', 'aarch64-unknown-linux-musl'],
  ['Darwin', 'x86_64', 'x86_64-apple-darwin'],
  ['Darwin', 'arm64', 'aarch64-apple-darwin'],
];
for (const [system, machine, target] of PLATFORMS) {
  test(`${system} ${machine} installs ${target}`, async (t) => {
    const s = await setup(t, { system, machine, target });
    const res = await s.install();
    assert.strictEqual(res.code, 0, res.stderr);
  });
}

test('rejects unsupported platforms', async (t) => {
  const s = await setup(t, { machine: 'riscv64' });
  const res = await s.install();
  assert.strictEqual(res.code, 1);
  assert.match(res.stderr, /nicht unterstützte Plattform: Linux riscv64/);
});

test('SKAP_VERSION accepts a version with and without v', async (t) => {
  const s = await setup(t);
  for (const version of [VERSION, `v${VERSION}`]) {
    s.env.SKAP_VERSION = version;
    assert.strictEqual((await s.install()).code, 0);
  }
  assert.ok(!s.server.requests.includes('/releases/latest'));
  s.env.SKAP_VERSION = '1.2.3/../../evil';
  assert.match((await s.install()).stderr, /ungültige Version/);
});

test('releases up to 0.1.4 use the gnu build without checksum', async (t) => {
  const s = await setup(t, { version: '0.1.4', target: 'x86_64-unknown-linux-gnu', sums: null });
  const res = await s.install();
  assert.strictEqual(res.code, 0, res.stderr);
  assert.match(res.stderr, /Prüfsumme nicht geprüft/);
});

test('newer releases must have SHA256SUMS', async (t) => {
  const s = await setup(t, { sums: null });
  const res = await s.install();
  assert.strictEqual(res.code, 1);
  assert.match(res.stderr, /SHA256SUMS/);
  assertNothingInstalled(s);
});

test('aborts on a wrong or missing checksum', async (t) => {
  const wrong = await setup(t, { sums: (hash, asset) => `${'0'.repeat(64)}  ${asset}\n` });
  assert.match((await wrong.install()).stderr, /stimmt nicht/);
  assertNothingInstalled(wrong);
  const missing = await setup(t, { sums: (hash) => `${hash}  other.tar.gz\n` });
  assert.match((await missing.install()).stderr, /keinen Eintrag/);
  assertNothingInstalled(missing);
});

test('keeps the existing binary when the new one does not run', async (t) => {
  const s = await setup(t, { script: 'exit 1' });
  fs.mkdirSync(s.dest);
  fs.writeFileSync(path.join(s.dest, 'skap'), 'old');
  const res = await s.install();
  assert.strictEqual(res.code, 1);
  assert.deepStrictEqual(fs.readdirSync(s.dest), ['skap']);
  assert.strictEqual(fs.readFileSync(path.join(s.dest, 'skap'), 'utf8'), 'old');
});

test('reports a failed download', async (t) => {
  const s = await setup(t, { target: 'other' });
  const res = await s.install();
  assert.strictEqual(res.code, 1);
  assert.match(res.stderr, /Download fehlgeschlagen/);
  assertNothingInstalled(s);
});

test('the test server override only accepts loopback', async (t) => {
  const s = await setup(t);
  for (const url of ['http://example.invalid', 'http://127.0.0.1:1@example.invalid', 'https://x']) {
    s.env.SKAP_TEST_BASE_URL = url;
    assert.match((await s.install()).stderr, /SKAP_TEST_BASE_URL/);
  }
});

test('a truncated script does nothing', async (t) => {
  const s = await setup(t);
  const text = fs.readFileSync(SCRIPT, 'utf8');
  const cut = path.join(s.env.HOME, 'cut.sh');
  fs.writeFileSync(cut, text.slice(0, text.lastIndexOf('main "$@"')));
  await run('sh', [cut], { env: s.env });
  assert.strictEqual(s.server.requests.length, 0);
});
