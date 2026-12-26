import { createServer } from 'node:http';
import { createHash, randomUUID } from 'node:crypto';
import {
  existsSync, lstatSync, readFileSync, realpathSync, renameSync, rmSync, statSync, writeFileSync,
} from 'node:fs';
import { basename, dirname, isAbsolute, join, relative, resolve, sep } from 'node:path';
import { execFile } from 'node:child_process';
import { parseArgs, promisify } from 'node:util';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const engine = resolve(here, '../..');
const { values, positionals } = parseArgs({
  options: {
    port: { type: 'string', default: '4319' },
    index: { type: 'string' },
    help: { type: 'boolean' },
  },
  allowPositionals: true,
});
if (values.help || positionals.length !== 1) {
  console.log('Usage: node tools/level-editor/server.mjs PROJECT [--port 4319] [--index levels/index.json]');
  process.exit(values.help ? 0 : 1);
}

const root = realpathSync(positionals[0]);
const fallbackIndexes = ['levels/index.json', 'project.levels.json'];
const indexFile = values.index ?? fallbackIndexes.find(path => existsSync(join(root, path))) ?? fallbackIndexes[0];
const port = Number(values.port);
if (!Number.isInteger(port) || port < 1 || port > 65535 || !statSync(root).isDirectory()) {
  throw new Error('Supply a project directory and a TCP port from 1 to 65535.');
}
const host = `127.0.0.1:${port}`;
const origin = `http://${host}`;
const run = promisify(execFile);
const maxFileSize = 8 * 1024 * 1024;
let commandRunning = false;

function failure(status, message) {
  return Object.assign(new Error(message), { status });
}

function localPath(path) {
  if (typeof path !== 'string' || path.split('/').some(part => !part || part === '.' || part === '..') ||
      /[\\:\u0000]/u.test(path)) {
    throw failure(400, 'Expected a project-relative path.');
  }
  const requested = resolve(root, path);
  const canonical = realpathSync(requested);
  const inside = relative(root, canonical);
  if (!inside || inside === '..' || inside.startsWith(`..${sep}`) || isAbsolute(inside) || canonical !== requested) {
    throw failure(400, `Path is outside the project or uses a symlink: ${path}`);
  }
  return canonical;
}

function indexedPath(path) {
  if (typeof path !== 'string' || !path || path.startsWith('/')) {
    throw failure(400, 'Index entry requires a relative path.');
  }
  const folder = indexFile.split('/').slice(0, -1);
  return [...folder, path].join('/');
}

function revision(content) {
  return createHash('sha256').update(content).digest('hex');
}

function parseDocument(text) {
  return JSON.parse(text, (field, value, context) => {
    if (typeof value === 'number' && (!Number.isFinite(value) ||
        (/^-?\d+$/u.test(context?.source ?? '') && !Number.isSafeInteger(value)))) {
      throw failure(400, `Field ${field} has a number outside the editor’s supported precision.`);
    }
    return value;
  });
}

function readDocument(path) {
  try {
    const file = localPath(path);
    const stat = lstatSync(file);
    if (!stat.isFile() || stat.size > maxFileSize) throw failure(400, 'Expected a regular JSON file up to 8 MiB.');
    const bytes = readFileSync(file);
    return { file: path, revision: revision(bytes), data: parseDocument(bytes.toString('utf8')) };
  } catch (error) {
    return { file: path, error: error.message };
  }
}

function assetStamp(path) {
  try {
    const stats = statSync(localPath(path), { bigint: true });
    return stats.isFile() ? `${stats.size}:${stats.mtimeNs}:${stats.ctimeNs}` : 'not a file';
  } catch (error) {
    return error.code === 'ENOENT' ? 'missing' : error.message;
  }
}

function documents(entries) {
  return (Array.isArray(entries) ? entries : []).map(entry => {
    try {
      return { id: entry.id, ...readDocument(indexedPath(entry.path)) };
    } catch (error) {
      return { id: entry?.id, file: entry?.path, error: error.message };
    }
  });
}

function assetRecords(entries) {
  return (Array.isArray(entries) ? entries : []).map(entry => {
    try {
      const path = indexedPath(entry.path);
      const source = entry.source ? indexedPath(entry.source) : null;
      const environment = entry.environment?.path ? indexedPath(entry.environment.path) : null;
      return {
        id: entry.id,
        path,
        artifactStamp: assetStamp(path),
        source,
        sourceStamp: source && assetStamp(source),
        environment,
        environmentStamp: environment && assetStamp(environment),
      };
    } catch (error) {
      return { id: entry?.id, path: entry?.path, error: error.message };
    }
  });
}

function projectState() {
  const index = readDocument(indexFile);
  return {
    name: basename(root),
    index,
    scenes: documents(index.data?.scenes),
    prefabs: documents(index.data?.prefabs),
    assets: assetRecords(index.data?.assets),
  };
}

async function body(req) {
  let size = 0;
  const chunks = [];
  for await (const chunk of req) {
    size += chunk.length;
    if (size > maxFileSize) throw failure(413, 'Scene exceeds the 8 MiB save limit.');
    chunks.push(chunk);
  }
  try {
    return parseDocument(Buffer.concat(chunks).toString('utf8'));
  } catch (error) {
    throw error.status ? error : failure(400, 'Expected a JSON request.');
  }
}

function saveScene({ id, file, expectedRevision, scene } = {}) {
  if (commandRunning) throw failure(409, 'Wait for validation or reimport to finish.');
  if (!scene || typeof scene !== 'object' || Array.isArray(scene)) throw failure(400, 'Expected a scene object.');
  const index = readDocument(indexFile);
  const scenes = index.data?.scenes;
  const entry = Array.isArray(scenes) ? scenes.find(entry => entry?.id === id) : null;
  if (!entry || indexedPath(entry.path) !== file || file === indexFile) {
    throw failure(409, 'The scene index has changed. Reload before saving.');
  }
  const declaredReadOnly = [index.data.prefabs, index.data.assets].some(entries =>
    Array.isArray(entries) && entries.some(entry => [entry?.path, entry?.source, entry?.environment?.path].some(path => {
      try { return indexedPath(path) === file; } catch { return false; }
    })),
  );
  if (declaredReadOnly) throw failure(409, 'The scene path also belongs to a prefab or asset.');
  const output = localPath(file);
  const stats = statSync(output);
  if (!stats.isFile() || stats.size > maxFileSize) throw failure(400, 'Expected a regular scene file.');
  let bytes = readFileSync(output);
  if (revision(bytes) !== expectedRevision) throw failure(409, 'The scene changed on disk. Reload before saving.');
  const text = JSON.stringify(scene, null, 2) + '\n';
  if (Buffer.byteLength(text) > maxFileSize) throw failure(413, 'Scene exceeds the 8 MiB save limit.');
  const temporary = join(dirname(output), `.${basename(output)}.${randomUUID()}.tmp`);
  try {
    writeFileSync(temporary, text, { flag: 'wx', mode: stats.mode & 0o777 });
    bytes = readFileSync(localPath(file));
    if (revision(bytes) !== expectedRevision) throw failure(409, 'The scene changed on disk. Reload before saving.');
    renameSync(temporary, output);
  } finally {
    rmSync(temporary, { force: true });
  }
  return { revision: revision(text) };
}

async function levelCommand(command) {
  if (commandRunning) throw failure(409, 'A level command is already running.');
  const configured = process.env.RELAY_LEVEL_EDITOR_CLI;
  const args = ['level', command, '--project', root, '--json', '--index', indexFile];
  const windows = process.platform === 'win32';
  const executable = configured || (windows ? 'cargo' : join(engine, 'engine'));
  const prefix = !configured && windows
    ? ['run', '--quiet', '--locked', '--manifest-path', join(engine, 'Cargo.toml'), '-p', 'engine-cli', '--']
    : [];
  commandRunning = true;
  try {
    let stdout, stderr;
    try {
      ({ stdout, stderr } = await run(executable, [...prefix, ...args], { timeout: 180_000, maxBuffer: maxFileSize }));
    } catch (error) {
      ({ stdout = '', stderr = error.message } = error);
    }
    try {
      return JSON.parse(stdout);
    } catch {
      return {
        passed: false,
        diagnostics: [{ file: indexFile, field: command, message: stderr.trim() || 'The engine command returned no JSON report.' }],
      };
    }
  } finally {
    commandRunning = false;
  }
}

const staticFiles = new Map([
  ['/', ['index.html', 'text/html; charset=utf-8']],
  ['/editor.css', ['editor.css', 'text/css; charset=utf-8']],
  ['/editor.js', ['editor.js', 'text/javascript; charset=utf-8']],
  ['/preview.js', ['preview.js', 'text/javascript; charset=utf-8']],
]);

localPath(indexFile);
const server = createServer(async (req, res) => {
  res.setHeader('Cache-Control', 'no-store');
  res.setHeader('X-Content-Type-Options', 'nosniff');
  res.setHeader('Referrer-Policy', 'no-referrer');
  res.setHeader('Content-Security-Policy',
    "default-src 'self'; style-src 'self' 'unsafe-inline'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'");
  const send = (status, value) => {
    res.writeHead(status, { 'Content-Type': 'application/json; charset=utf-8' });
    res.end(JSON.stringify(value));
  };
  try {
    if (req.headers.host !== host || (req.headers.origin && req.headers.origin !== origin) ||
        req.headers['sec-fetch-site'] === 'cross-site') throw failure(403, 'Open the editor at its loopback address.');
    const path = new URL(req.url, origin).pathname;
    if (req.method === 'GET') {
      const page = staticFiles.get(path);
      if (page) {
        res.writeHead(200, { 'Content-Type': page[1] });
        res.end(readFileSync(join(here, page[0])));
        return;
      }
      if (path === '/api/project') {
        send(200, projectState());
        return;
      }
    }
    if (req.method === 'POST' && req.headers.origin === origin &&
        String(req.headers['content-type']).split(';')[0] === 'application/json') {
      if (path === '/api/scene') {
        send(200, saveScene(await body(req)));
        return;
      }
      if (path === '/api/check' || path === '/api/reimport') {
        send(200, await levelCommand(path.slice(5)));
        return;
      }
    }
    send(404, { error: 'Route not found.' });
  } catch (error) {
    send(error.status || (error.code === 'ENOENT' ? 404 : 500), { error: error.message });
  }
});
server.listen(port, '127.0.0.1', () => console.log(`Relay Level Editor: ${origin} (${root})`));
