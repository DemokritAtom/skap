/**
 * Locates, downloads and verifies the native `skap` binary.
 *
 * Shared by the postinstall hook (install.js) and the launcher (bin/skap):
 * npm 12 and `--ignore-scripts` skip postinstall, so the launcher has to be
 * able to fetch the binary on first start.
 */
'use strict';

const crypto = require('crypto');
const fs = require('fs');
const http = require('http');
const https = require('https');
const os = require('os');
const path = require('path');
const { execFile, execFileSync } = require('child_process');

const PKG_DIR = path.join(__dirname, '..');
const VERSION = require('../package.json').version;
const RELEASES = 'https://github.com/DemokritAtom/skap/releases/download';
const MAX_REDIRECTS = 5;
const TIMEOUT_MS = 30000;
const MAX_BYTES = 200 * 1024 * 1024;
const LOOPBACK = ['localhost', '127.0.0.1'];

const TARGETS = {
  'linux-x64': 'x86_64-unknown-linux-musl',
  'linux-arm64': 'aarch64-unknown-linux-musl',
  'darwin-x64': 'x86_64-apple-darwin',
  'darwin-arm64': 'aarch64-apple-darwin',
};

function assetName() {
  const key = `${os.platform()}-${os.arch()}`;
  const target = TARGETS[key];
  if (!target) throw new Error(`Plattform ${key} wird nicht unterstützt`);
  return `skap-v${VERSION}-${target}.tar.gz`;
}

/** SKAP_TEST_BASE_URL exists for the tests only and never leaves this machine. */
function baseUrl() {
  const override = process.env.SKAP_TEST_BASE_URL;
  if (!override) return RELEASES;
  if (!isLoopback(new URL(override))) {
    throw new Error('SKAP_TEST_BASE_URL darf nur auf http://localhost zeigen');
  }
  return override;
}

function isLoopback(url) {
  return url.protocol === 'http:' && LOOPBACK.includes(url.hostname);
}

/** Install locations in order of preference; the cache serves `sudo npm i -g`. */
function binaryCandidates() {
  const xdg = process.env.XDG_CACHE_HOME;
  const cache = xdg && path.isAbsolute(xdg) ? xdg : path.join(os.homedir(), '.cache');
  return [path.join(PKG_DIR, 'vendor', 'skap'), path.join(cache, 'skap', VERSION, 'skap')];
}

function findBinary() {
  return binaryCandidates().find((file) => {
    try {
      fs.accessSync(file, fs.constants.X_OK);
      return fs.statSync(file).isFile();
    } catch (_) {
      return false;
    }
  });
}

/** The release workflow ships the release's SHA256SUMS inside the package. */
function expectedHash(asset) {
  let sums;
  try {
    sums = fs.readFileSync(path.join(PKG_DIR, 'SHA256SUMS'), 'utf8');
  } catch (_) {
    throw new Error('SHA256SUMS fehlt im npm-Paket');
  }
  for (const line of sums.split('\n')) {
    const match = /^([0-9a-f]{64}) [ *](.+)$/.exec(line.trim());
    if (match && match[2] === asset) return match[1];
  }
  throw new Error(`SHA256SUMS enthält keinen Eintrag für ${asset}`);
}

function get(url, redirects = MAX_REDIRECTS) {
  return new Promise((resolve, reject) => {
    const parsed = new URL(url);
    // Loopback is only acceptable as the test server, never as a redirect target.
    const local = isLoopback(parsed) && Boolean(process.env.SKAP_TEST_BASE_URL);
    if (parsed.protocol !== 'https:' && !local) {
      reject(new Error(`unsichere URL abgelehnt: ${url}`));
      return;
    }
    const options = { headers: { 'User-Agent': 'skap-npm-installer' }, agent: false };
    const req = (local ? http : https).get(parsed, options, (res) => {
      const { statusCode, headers } = res;
      if (statusCode >= 300 && statusCode < 400 && headers.location) {
        // An unread response keeps its socket open and npm waiting for minutes.
        res.destroy();
        if (redirects === 0) {
          reject(new Error(`zu viele Weiterleitungen für ${url}`));
        } else {
          resolve(get(new URL(headers.location, parsed).href, redirects - 1));
        }
        return;
      }
      if (statusCode !== 200) {
        res.destroy();
        reject(new Error(`HTTP ${statusCode} für ${url}`));
        return;
      }
      const chunks = [];
      let size = 0;
      res.on('data', (chunk) => {
        size += chunk.length;
        if (size > MAX_BYTES) req.destroy(new Error(`Antwort zu groß: ${url}`));
        else chunks.push(chunk);
      });
      res.on('end', () => {
        if (res.complete) resolve(Buffer.concat(chunks));
      });
      res.on('aborted', () => reject(new Error(`Verbindung abgebrochen: ${url}`)));
      res.on('error', reject);
    });
    req.setTimeout(TIMEOUT_MS, () => {
      req.destroy(new Error(`Zeitüberschreitung bei ${url}`));
    });
    req.on('error', reject);
  });
}

/** Node's https ignores HTTPS_PROXY; curl handles proxies, auth and NO_PROXY. */
function getViaCurl(url) {
  const seconds = String(TIMEOUT_MS / 1000);
  const args = ['-fsSL', '--proto', '=https', '--max-redirs', String(MAX_REDIRECTS)];
  args.push('--connect-timeout', seconds, '--speed-limit', '1', '--speed-time', seconds, url);
  return new Promise((resolve, reject) => {
    execFile('curl', args, { encoding: 'buffer', maxBuffer: MAX_BYTES }, (err, stdout, stderr) => {
      if (!err) resolve(stdout);
      else if (err.code === 'ENOENT') reject(new Error('für Downloads über einen Proxy wird curl benötigt'));
      else reject(new Error(`curl: ${stderr.toString().trim() || err.message}`));
    });
  });
}

function download(url) {
  const { env } = process;
  const proxy = env.https_proxy || env.HTTPS_PROXY || env.all_proxy || env.ALL_PROXY;
  return proxy && url.startsWith('https:') ? getViaCurl(url) : get(url);
}

/** Unpacks next to `dest` and renames, so parallel first starts never see half a file. */
function unpack(archive, dest) {
  const dir = path.dirname(dest);
  fs.mkdirSync(dir, { recursive: true });
  const staging = fs.mkdtempSync(path.join(dir, '.tmp-'));
  try {
    // -o: when run as root, do not take over the archive's owner.
    execFileSync('tar', ['-xzof', '-', '-C', staging, 'skap'], {
      input: archive,
      stdio: ['pipe', 'ignore', 'pipe'],
    });
    const file = path.join(staging, 'skap');
    fs.chmodSync(file, 0o755);
    fs.renameSync(file, dest);
  } finally {
    // rmdir/unlink instead of fs.rmSync, which Node 14.0 lacks.
    for (const name of fs.readdirSync(staging)) fs.unlinkSync(path.join(staging, name));
    fs.rmdirSync(staging);
  }
}

/** Downloads the binary and returns its path. Progress goes to stderr. */
async function install() {
  const asset = assetName();
  const expected = expectedHash(asset);
  const url = `${baseUrl()}/v${VERSION}/${asset}`;

  console.error(`[skap] lade ${url}`);
  const archive = await download(url);
  const actual = crypto.createHash('sha256').update(archive).digest('hex');
  if (actual !== expected) throw new Error(`Prüfsumme von ${asset} stimmt nicht`);

  const errors = [];
  for (const dest of binaryCandidates()) {
    try {
      unpack(archive, dest);
      console.error(`[skap] installiert: ${dest}`);
      return dest;
    } catch (err) {
      errors.push(err.message);
    }
  }
  throw new Error(`Binary konnte nicht abgelegt werden: ${errors.join('; ')}`);
}

module.exports = { VERSION, TARGETS, assetName, binaryCandidates, findBinary, get, install };
