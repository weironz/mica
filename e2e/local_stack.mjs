// The stack the browser suite needs, without Docker: the API binary, the web bundle
// served the way deploy/docker/nginx.conf serves it, and an object store in memory.
//   node e2e/local_stack.mjs --api BIN --web DIR --database URL -- SUITE ARGS...
// Runs e2e/suite.mjs against it, then stops everything it started.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createHash, createHmac, timingSafeEqual } from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import net from 'node:net';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';

const split = process.argv.indexOf('--');
const { values: o } = parseArgs({
  args: process.argv.slice(2, split < 0 ? undefined : split),
  options: { api: { type: 'string' }, web: { type: 'string' }, database: { type: 'string' } },
});
assert(o.api && o.web && o.database, 'Set --api, --web and --database');
const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(o.web);
const email = 'e2e@mica.test';
const password = 'E2ePassword123!';
const secret = 'local-only';

const listen = server => new Promise(done =>
  server.listen(0, '127.0.0.1', () => done(server.address().port)));
const freePort = async () => {
  const probe = net.createServer();
  const port = await listen(probe);
  await new Promise(done => probe.close(done));
  return port;
};

// ── Object store ────────────────────────────────────────────────────────────
// Presigned requests are checked (SigV4): the signed length is a limit of its own.
const signed = request => {
  const url = new URL(request.url, `http://${request.headers.host}`);
  const signature = url.searchParams.get('X-Amz-Signature');
  if (!signature) return true;
  const encode = s => encodeURIComponent(s).replace(/[!'()*]/g, c => `%${c.charCodeAt(0).toString(16).toUpperCase()}`);
  const query = [...url.searchParams].filter(([k]) => k !== 'X-Amz-Signature')
    .map(([k, v]) => `${encode(k)}=${encode(v)}`).sort().join('&');
  const names = url.searchParams.get('X-Amz-SignedHeaders');
  const headers = names.split(';').map(n => `${n}:${(request.headers[n] ?? '').trim()}\n`).join('');
  const canonical = [request.method, url.pathname, query, headers, names,
    url.searchParams.get('X-Amz-Content-Sha256') ?? 'UNSIGNED-PAYLOAD'].join('\n');
  const [, ...scope] = url.searchParams.get('X-Amz-Credential').split('/');
  const hmac = (key, text) => createHmac('sha256', key).update(text).digest();
  const key = scope.reduce(hmac, `AWS4${secret}`);
  const text = ['AWS4-HMAC-SHA256', url.searchParams.get('X-Amz-Date'), scope.join('/'),
    createHash('sha256').update(canonical).digest('hex')].join('\n');
  const expected = hmac(key, text);
  const given = Buffer.from(signature, 'hex');
  return given.length === expected.length && timingSafeEqual(given, expected);
};
const objects = new Map();
const store = http.createServer((q, r) => {
  const key = decodeURIComponent(q.url.split('?')[0]);
  const isObject = key.split('/').length > 2;
  const cors = {
    'access-control-allow-origin': '*', 'access-control-allow-methods': '*',
    'access-control-allow-headers': q.headers['access-control-request-headers'] || '*',
    'access-control-expose-headers': 'ETag',
  };
  const reply = (status, headers = {}, body) => { r.writeHead(status, { ...cors, ...headers }); r.end(body); };
  if (q.method === 'OPTIONS') return reply(200);
  if (!signed(q)) { q.resume(); return reply(403); }
  if (q.method === 'PUT') {
    const chunks = [];
    q.on('data', chunk => chunks.push(chunk));
    q.on('end', () => {
      const body = Buffer.concat(chunks);
      const etag = `"${createHash('md5').update(body).digest('hex')}"`;
      if (isObject) {
        objects.set(key, { body, headers: {
          'content-type': q.headers['content-type'] || 'application/octet-stream', etag,
          'x-amz-checksum-sha256': createHash('sha256').update(body).digest('base64'),
          'last-modified': new Date().toUTCString(),
        } });
      }
      reply(200, { etag });
    });
    return;
  }
  if (q.method === 'DELETE') { objects.delete(key); return reply(204); }
  const object = objects.get(key);
  if (!object) return reply(isObject ? 404 : 200);
  reply(200, { ...object.headers, 'content-length': object.body.length }, q.method === 'HEAD' ? undefined : object.body);
});

// ── Web bundle ──────────────────────────────────────────────────────────────
const nginx = fs.readFileSync(path.join(here, '../deploy/docker/nginx.conf'), 'utf8');
const csp = nginx.match(/default "(default-src [^"]+)";/)?.[1];
assert(csp, 'deploy/docker/nginx.conf no longer holds the page policy where this looks for it');
const types = {
  '.html': 'text/html; charset=utf-8', '.js': 'application/javascript', '.wasm': 'application/wasm',
  '.svg': 'image/svg+xml', '.json': 'application/json', '.css': 'text/css',
};
const serveWeb = api => {
  const site = http.createServer((q, r) => {
    const pathname = decodeURIComponent(q.url.split('?')[0]);
    if (/^\/(api|s|clipper|mcp|oauth)(\/|$)/.test(pathname)) {
      const up = http.request({ host: '127.0.0.1', port: api, path: q.url, method: q.method, headers: q.headers },
        u => { r.writeHead(u.statusCode, u.headers); u.pipe(r); });
      up.on('error', () => { if (!r.headersSent) r.writeHead(502); r.end(); });
      q.pipe(up);
      return;
    }
    let file = path.join(root, path.normalize(pathname));
    const found = file.startsWith(root) && fs.existsSync(file) && fs.statSync(file).isFile();
    if (!found && /\.(js|wasm)$/.test(pathname)) { r.writeHead(404); r.end(); return; }
    if (!found) file = path.join(root, 'index.html');
    r.writeHead(200, {
      'content-type': types[path.extname(file)] || 'application/octet-stream',
      'cache-control': 'no-cache', 'content-security-policy-report-only': csp,
    });
    fs.createReadStream(file).pipe(r);
  });
  site.on('upgrade', (q, client, head) => {
    const up = net.connect(api, '127.0.0.1', () => {
      const headers = q.rawHeaders.reduce((all, v, i) => all + (i % 2 ? `${v}\r\n` : `${v}: `), '');
      up.write(`${q.method} ${q.url} HTTP/1.1\r\n${headers}\r\n`);
      up.write(head);
      up.pipe(client);
      client.pipe(up);
    });
    up.on('error', () => client.destroy());
    client.on('error', () => up.destroy());
  });
  return site;
};

const apiPort = await freePort();
const storePort = await listen(store);
const site = serveWeb(apiPort);
const base = `http://127.0.0.1:${await listen(site)}`;
const log = path.join(here, '../target/web-e2e-api.log');
fs.mkdirSync(path.dirname(log), { recursive: true });
const api = spawn(path.resolve(o.api), [], {
  stdio: ['ignore', fs.openSync(log, 'w'), fs.openSync(log, 'a')],
  env: {
    ...process.env, APP_ENV: 'development', HTTP_ADDR: `127.0.0.1:${apiPort}`, DATABASE_URL: o.database,
    JWT_SECRET: 'local-e2e-only-secret-0123456789abcdef', MICA_APP_BASE_URL: base, MICA_ADMIN_EMAIL: email,
    MICA_REGISTRATION_ENABLED: 'true', AUTH_RATE_BURST: '100', AUTH_RATE_PER_MIN: '100',
    MICA_SEED_TEST_USER: `${email}:${password}`,
    S3_ENDPOINT: `http://127.0.0.1:${storePort}`, S3_BUCKET: 'mica', S3_REGION: 'us-east-1',
    S3_ACCESS_KEY_ID: 'x', S3_SECRET_ACCESS_KEY: secret, S3_FORCE_PATH_STYLE: 'true',
  },
});
let code = 1;
try {
  let ready = false;
  for (let i = 0; i < 120 && api.exitCode === null && !ready; i++) {
    ready = await fetch(`${base}/api/health`).then(r => r.ok, () => false);
    if (!ready) await new Promise(done => setTimeout(done, 500));
  }
  assert(ready, `the API did not start, see ${log}`);
  const suite = spawn(process.execPath, [path.join(here, 'suite.mjs'), '--base', base, '--email', email,
    '--password', password, ...(split < 0 ? [] : process.argv.slice(split + 1))], { stdio: 'inherit' });
  code = await new Promise(done => suite.on('exit', status => done(status ?? 1)));
  if (code) console.error(`API log: ${log}`);
} finally {
  api.kill();
}
process.exit(code);
