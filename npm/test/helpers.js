'use strict';

const crypto = require('crypto');
const fs = require('fs');
const http = require('http');
const os = require('os');
const path = require('path');
const { execFileSync, spawn } = require('child_process');

function tmpDir(t) {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'skap-dist-')));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
}

/** A tar.gz holding a `skap` shell script, plus its SHA-256. */
function fakeArchive(t, script) {
  const dir = tmpDir(t);
  fs.writeFileSync(path.join(dir, 'skap'), `#!/bin/sh\n${script}\n`, { mode: 0o755 });
  const archive = execFileSync('tar', ['-C', dir, '-czf', '-', 'skap']);
  return { archive, hash: crypto.createHash('sha256').update(archive).digest('hex') };
}

/** Serves `routes` (path → Buffer | string | {redirect} | handler), 404 otherwise. */
async function serve(t, routes) {
  const requests = [];
  const server = http.createServer((req, res) => {
    requests.push(req.url);
    const route = routes[req.url];
    if (typeof route === 'function') return route(req, res);
    if (route === undefined) return res.writeHead(404).end('not found');
    if (route.redirect) {
      // The body is never finished, like a server that leaves the socket open.
      res.writeHead(302, { location: route.redirect });
      return res.write('moved');
    }
    return res.end(route);
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  return { base: `http://127.0.0.1:${server.address().port}`, requests };
}

/** Runs a command without blocking the event loop the fake server needs. */
function run(cmd, args, options) {
  return new Promise((resolve, reject) => {
    const child = spawn(cmd, args, { stdio: ['ignore', 'pipe', 'pipe'], ...options });
    let stdout = '';
    let stderr = '';
    child.stdout.on('data', (d) => (stdout += d));
    child.stderr.on('data', (d) => (stderr += d));
    child.on('error', reject);
    child.on('close', (code, signal) => resolve({ code, signal, stdout, stderr }));
  });
}

module.exports = { tmpDir, fakeArchive, serve, run };
