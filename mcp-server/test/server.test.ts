import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { after, before, beforeEach, test } from 'node:test';

import { Client } from '@modelcontextprotocol/sdk/client/index.js';
import { InMemoryTransport } from '@modelcontextprotocol/sdk/inMemory.js';

import { AgentClient, ApiError, Json } from '../src/client.js';
import {
  checkLoopback,
  ConfigError,
  defaultInfoFiles,
  infoFileFor,
  processAlive,
  resolveConnection,
} from '../src/config.js';
import { createServer } from '../src/server.js';
import { TOOL_NAMES } from '../src/tools.js';
import { FakeApi, TINY_JPEG } from './fakeApi.js';

const api = new FakeApi();
let client: Client;
const used = new Set<string>();

async function call(name: string, args: Record<string, unknown> = {}) {
  used.add(name);
  const result = await client.callTool({ name, arguments: args });
  const content = result.content as Array<{ type: string; text?: string; data?: string; mimeType?: string }>;
  const text = content.find((c) => c.type === 'text')?.text ?? '';
  let json: Json = null;
  try {
    json = JSON.parse(text);
  } catch {
    // error text or image caption
  }
  return { result, content, text, json, isError: Boolean(result.isError) };
}

before(async () => {
  await api.start();
  const server = createServer(new AgentClient(() => ({ baseUrl: api.baseUrl, token: api.token, source: 'test' })));
  const [clientTransport, serverTransport] = InMemoryTransport.createLinkedPair();
  await server.connect(serverTransport);
  client = new Client({ name: 'test', version: '1.0.0' });
  await client.connect(clientTransport);
});

after(async () => {
  await client.close();
  await api.stop();
});

beforeEach(() => {
  api.calls = [];
  api.handler = () => undefined;
});

test('lists one tool per capability, each with a description and an object schema', async () => {
  const { tools } = await client.listTools();
  assert.deepEqual(tools.map((t) => t.name).sort(), [...TOOL_NAMES].sort());
  for (const tool of tools) {
    assert.ok(tool.description && tool.description.length > 20, `${tool.name} needs a description`);
    assert.equal(tool.inputSchema.type, 'object', tool.name);
  }
  const set = tools.find((t) => t.name === 'set_adjustments')!;
  assert.ok((set.inputSchema.properties as Record<string, unknown>).expected_revision);
  const prompts = await client.listPrompts();
  assert.equal(prompts.prompts[0].name, 'photo_editing_guide');
});

test('requests carry the bearer token and no Origin', async () => {
  api.handler = () => ({ json: { frontend: 'ok', image: null } });
  const r = await call('rapidraw_status');
  assert.equal(r.isError, false);
  assert.equal(r.json.frontend, 'ok');
  const sent = api.last('/v1/status')!;
  assert.equal(sent.headers.authorization, `Bearer ${api.token}`);
  assert.equal(sent.headers.origin, undefined);
  assert.equal(sent.headers.host, `127.0.0.1:${api.port}`);
});

test('tool arguments are mapped to the API (snake_case → camelCase)', async () => {
  await call('set_adjustments', { set: { exposure: 0.4 }, delta: { contrast: 10 }, expected_revision: 3, label: 'x' });
  assert.deepEqual(api.last('/v1/adjustments')!.body, {
    set: { exposure: 0.4 },
    delta: { contrast: 10 },
    expectedRevision: 3,
    label: 'x',
  });

  await call('set_image_metadata', {
    paths: ['/p/a.jpg'],
    rating: 4,
    flag: 'none',
    color_label: 'red',
    add_tags: ['x'],
  });
  assert.deepEqual(api.last('/v1/library/metadata')!.body, {
    paths: ['/p/a.jpg'],
    rating: 4,
    flag: null,
    colorLabel: 'red',
    addTags: ['x'],
  });

  await call('create_ai_mask', { kind: 'sky', set: { exposure: -0.5 }, expected_revision: 7 });
  assert.deepEqual(api.last('/v1/masks/ai')!.body, { kind: 'sky', set: { exposure: -0.5 }, expectedRevision: 7 });

  await call('update_mask', { mask_id: 'm1', opacity: 80 });
  assert.deepEqual(api.last('/v1/masks/update')!.body, { maskId: 'm1', opacity: 80 });

  await call('delete_mask', { mask_id: 'm1' });
  assert.deepEqual(api.last('/v1/masks/delete')!.body, { maskId: 'm1' });

  await call('export_images', { folder: '/out', long_edge: 2000, on_conflict: 'skip' });
  assert.deepEqual(api.last('/v1/export')!.body, { folder: '/out', longEdge: 2000, onConflict: 'skip', wait: true });

  await call('apply_lut', { path: null });
  assert.deepEqual(api.last('/v1/lut/apply')!.body, { path: null });

  for (const [tool, route, args] of [
    ['save_now', '/v1/flush', {}],
    ['open_folder', '/v1/library/open', { folder: '/p' }],
    ['select_image', '/v1/library/select', { path: '/p/a.jpg' }],
    ['reset_adjustments', '/v1/adjustments/reset', {}],
    ['copy_adjustments', '/v1/adjustments/copy', { to: ['/p/b.jpg'] }],
    ['undo', '/v1/undo', {}],
    ['redo', '/v1/redo', {}],
    ['apply_preset', '/v1/presets/apply', { name: 'Warm', intensity: 60 }],
    ['cancel_export', '/v1/export/cancel', {}],
  ] as const) {
    const r = await call(tool, args);
    assert.equal(r.isError, false, tool);
    assert.equal(api.last(route)?.method, 'POST', `${tool} → POST ${route}`);
  }
  assert.deepEqual(api.last('/v1/presets/apply')!.body, { name: 'Warm', intensity: 60 });
  for (const [tool, route] of [
    ['list_masks', '/v1/masks'],
    ['list_presets', '/v1/presets'],
    ['list_luts', '/v1/luts'],
    ['export_status', '/v1/export/status'],
  ] as const) {
    await call(tool);
    assert.equal(api.last(route)?.method, 'GET', `${tool} → GET ${route}`);
  }
});

test('invalid tool arguments are refused before any HTTP call', async () => {
  const r = await call('set_image_metadata', { paths: ['/p/a.jpg'], rating: 9 });
  assert.equal(r.isError, true);
  const r2 = await call('create_ai_mask', { kind: 'moon' });
  assert.equal(r2.isError, true);
  assert.equal(api.calls.length, 0);
});

test('list_images filters client-side', async () => {
  api.handler = () => ({
    json: {
      folder: '/p',
      count: 3,
      images: [
        { path: '/p/a.jpg', rating: 5, flag: 'pick', edited: true },
        { path: '/p/b.jpg', rating: 2, flag: null, edited: false },
        { path: '/p/c.jpg', rating: 4, flag: 'reject', edited: true },
      ],
    },
  });
  const r = await call('list_images', { min_rating: 3, flag: 'pick' });
  assert.equal(r.json.shown, 1);
  assert.equal(r.json.images[0].path, '/p/a.jpg');
  assert.deepEqual(api.last('/v1/library/images')!.body, {});
});

test('get_adjustments hides the full value list unless asked', async () => {
  api.handler = () => ({ json: { revision: 3, changed: { exposure: 0.4 }, values: { exposure: 0.4, contrast: 0 } } });
  const short = await call('get_adjustments');
  assert.equal(short.json.values, undefined);
  const full = await call('get_adjustments', { all: true });
  assert.equal(full.json.values.contrast, 0);
});

test('get_adjustment_schema filters names', async () => {
  api.handler = () => ({
    json: {
      notes: ['n'],
      adjustments: { exposure: { kind: 'number' }, 'hsl.blues.saturation': { kind: 'number' } },
      maskAdjustments: { exposure: { kind: 'number' } },
    },
  });
  const r = await call('get_adjustment_schema', { filter: 'HSL' });
  assert.deepEqual(Object.keys(r.json.adjustments), ['hsl.blues.saturation']);
  const m = await call('get_adjustment_schema', { for_masks: true });
  assert.equal(m.json.count, 1);
});

test('render_preview returns an MCP image block', async () => {
  api.handler = (c) => (c.path === '/v1/preview' ? { jpeg: TINY_JPEG } : undefined);
  const r = await call('render_preview', { max_size: 800 });
  const image = r.content.find((c) => c.type === 'image')!;
  assert.equal(image.mimeType, 'image/jpeg');
  assert.deepEqual(Buffer.from(image.data!, 'base64'), TINY_JPEG);
  assert.match(r.text, /1×1/);
  assert.deepEqual(api.last('/v1/preview')!.body, { maxSize: 800 });

  api.handler = () => ({ status: 409, json: { code: 'no_image', message: 'No image is open in the editor.' } });
  const e = await call('render_preview');
  assert.equal(e.isError, true);
  assert.match(e.text, /no_image/);
});

test('API errors become isError results with a hint', async () => {
  api.handler = () => ({
    status: 409,
    json: { code: 'revision_conflict', message: 'The photo changed since revision 2 (now 3).' },
  });
  const r = await call('set_adjustments', { set: { exposure: 1 }, expected_revision: 2 });
  assert.equal(r.isError, true);
  assert.match(r.text, /^revision_conflict: /);
  assert.match(r.text, /Hint: Call get_adjustments/);
});

test('a wrong token gives a clear error', async () => {
  const stale = new AgentClient(() => ({ baseUrl: api.baseUrl, token: 'from-a-previous-app-start', source: 'test' }));
  await assert.rejects(stale.get('/v1/status'), (err: ApiError) => err.code === 'unauthorized' && err.status === 401);
});

test('an unreachable app gives not_running', async () => {
  const dead = new AgentClient(() => ({ baseUrl: 'http://127.0.0.1:9', token: 't', source: 'test' }));
  await assert.rejects(dead.get('/v1/status'), (err: ApiError) => err.code === 'not_running');
});

test('a slow answer becomes client_timeout', async () => {
  api.handler = () => ({ delayMs: 300, json: {} });
  const slow = new AgentClient(() => ({ baseUrl: api.baseUrl, token: api.token, source: 'test' }));
  await assert.rejects(slow.get('/v1/status', 50), (err: ApiError) => err.code === 'client_timeout');
});

test('connection comes from env or from the app info file, loopback only', () => {
  const dir = mkdtempSync(join(tmpdir(), 'rr-mcp-'));
  const tokenFile = join(dir, 'agent-api.token');
  writeFileSync(tokenFile, 'abc\n');
  const infoFile = join(dir, 'agent-api.json');
  writeFileSync(infoFile, JSON.stringify({ baseUrl: 'http://127.0.0.1:17999', tokenFile, pid: process.pid }));

  assert.deepEqual(resolveConnection({ RAPIDRAW_AGENT_INFO_FILE: infoFile }), {
    baseUrl: 'http://127.0.0.1:17999',
    token: 'abc',
    source: infoFile,
  });
  assert.deepEqual(resolveConnection({ RAPIDRAW_AGENT_PORT: '18000', RAPIDRAW_AGENT_TOKEN: 'xyz' }), {
    baseUrl: 'http://127.0.0.1:18000',
    token: 'xyz',
    source: 'environment',
  });
  assert.equal(
    resolveConnection({ RAPIDRAW_AGENT_URL: 'http://127.0.0.1:1234', RAPIDRAW_AGENT_TOKEN_FILE: tokenFile }).token,
    'abc',
  );
  // Regression: `localhost` may resolve to ::1, where the app does not listen and another user could.
  assert.throws(
    () => resolveConnection({ RAPIDRAW_AGENT_URL: 'http://localhost:1234', RAPIDRAW_AGENT_TOKEN: 'x' }),
    ConfigError,
  );
  for (const url of ['http://localhost:1', 'http://[::1]:1', 'http://127.0.0.2:1', 'http://u:p@127.0.0.1:1']) {
    assert.throws(() => checkLoopback(url), ConfigError, url);
  }
  assert.equal(checkLoopback('http://127.0.0.1:17356/'), 'http://127.0.0.1:17356');
  assert.throws(
    () => resolveConnection({ RAPIDRAW_AGENT_URL: 'http://evil.example:80', RAPIDRAW_AGENT_TOKEN: 'x' }),
    ConfigError,
  );
  assert.throws(() => checkLoopback('https://127.0.0.1:1'), ConfigError);
  assert.throws(
    () => resolveConnection({ RAPIDRAW_AGENT_INFO_FILE: join(dir, 'missing.json') }),
    /RAPIDRAW_AGENT_API=1/,
  );
  // Regression: a stale info file (app closed) made the client send the token to whatever listened.
  writeFileSync(infoFile, JSON.stringify({ baseUrl: 'http://127.0.0.1:17999', tokenFile, pid: 424242 }));
  assert.throws(() => resolveConnection({ RAPIDRAW_AGENT_INFO_FILE: infoFile }, () => false), /has ended/);
  assert.equal(resolveConnection({ RAPIDRAW_AGENT_INFO_FILE: infoFile }, () => true).token, 'abc');
  assert.equal(processAlive(process.pid), true);
  assert.deepEqual(defaultInfoFiles('darwin', '/home/me'), [
    '/home/me/Library/Application Support/io.github.dpakkia.RapidRAW-vf/agent-api.json',
    '/home/me/Library/Application Support/io.github.dpakkia.RapidRAW-agent/agent-api.json',
  ]);
});

// Default info file: a fake home in a temp dir, never the real ~/Library.
function fakeHome() {
  const home = mkdtempSync(join(tmpdir(), 'rr-mcp-home-'));
  const opts = { platform: 'darwin' as const, home };
  const vf = infoFileFor('io.github.dpakkia.RapidRAW-vf', 'darwin', home);
  const agent = infoFileFor('io.github.dpakkia.RapidRAW-agent', 'darwin', home);
  // The pid defaults to a valid one; pass `undefined` explicitly to leave it out of the file.
  const write = (infoFile: string, port: number, token: string, ...pidArg: [unknown?]) => {
    const pid = pidArg.length ? pidArg[0] : 4242;
    const dir = join(infoFile, '..');
    mkdirSync(dir, { recursive: true });
    const tokenFile = join(dir, 'agent-api.token');
    writeFileSync(tokenFile, `${token}\n`);
    writeFileSync(infoFile, JSON.stringify({ baseUrl: `http://127.0.0.1:${port}`, tokenFile, pid }));
  };
  return { home, opts, vf, agent, write };
}

test('default info file: RapidRAW VF is preferred over RapidRAW Agent', () => {
  const { opts, vf, agent, write } = fakeHome();
  write(vf, 17001, 'vf-token');
  write(agent, 17002, 'agent-token');
  assert.deepEqual(
    resolveConnection({}, () => true, opts),
    { baseUrl: 'http://127.0.0.1:17001', token: 'vf-token', source: vf },
  );
});

test('default info file: falls back to RapidRAW Agent when VF has no file', () => {
  const { opts, agent, write } = fakeHome();
  write(agent, 17002, 'agent-token');
  assert.deepEqual(
    resolveConnection({}, () => true, opts),
    {
      baseUrl: 'http://127.0.0.1:17002',
      token: 'agent-token',
      source: agent,
    },
  );
});

test('default info file: a stale VF file is skipped, never used', () => {
  const { opts, vf, agent, write } = fakeHome();
  write(vf, 17001, 'vf-token', 111);
  write(agent, 17002, 'agent-token', 222);
  const alive = (pid: number) => pid === 222;
  assert.equal(resolveConnection({}, alive, opts).token, 'agent-token');
  // Both stale: refuse, and name both files.
  assert.throws(
    () => resolveConnection({}, () => false, opts),
    (err: Error) =>
      err instanceof ConfigError &&
      err.message.includes(vf) &&
      err.message.includes(agent) &&
      /has ended/.test(err.message),
  );
});

test('RAPIDRAW_AGENT_INFO_FILE wins over the default files', () => {
  const { home, opts, vf, agent, write } = fakeHome();
  write(vf, 17001, 'vf-token');
  write(agent, 17002, 'agent-token');
  const custom = join(home, 'custom', 'agent-api.json');
  write(custom, 17003, 'custom-token');
  assert.deepEqual(
    resolveConnection({ RAPIDRAW_AGENT_INFO_FILE: custom }, () => true, opts),
    {
      baseUrl: 'http://127.0.0.1:17003',
      token: 'custom-token',
      source: custom,
    },
  );
  // A missing custom file is an error: the default files are not tried.
  const missing = join(home, 'nowhere.json');
  assert.throws(
    () => resolveConnection({ RAPIDRAW_AGENT_INFO_FILE: missing }, () => true, opts),
    (err: Error) => err instanceof ConfigError && err.message.includes(missing) && !err.message.includes(vf),
  );
});

test('default info file: none found lists the paths tried and how to start the app', () => {
  const { opts, vf, agent } = fakeHome();
  assert.throws(
    () => resolveConnection({}, () => true, opts),
    (err: Error) =>
      err instanceof ConfigError &&
      err.message.includes(vf) &&
      err.message.includes(agent) &&
      err.message.includes('RAPIDRAW_AGENT_API=1'),
  );
});

test('default info file: a non-loopback baseUrl in the file is still refused', () => {
  const { opts, vf } = fakeHome();
  mkdirSync(join(vf, '..'), { recursive: true });
  writeFileSync(join(vf, '..', 'agent-api.token'), 't');
  writeFileSync(
    vf,
    JSON.stringify({ baseUrl: 'http://evil.example:80', tokenFile: join(vf, '..', 'agent-api.token'), pid: 4242 }),
  );
  assert.throws(
    () => resolveConnection({}, () => true, opts),
    (err: Error) => err instanceof ConfigError && /127\.0\.0\.1/.test(err.message),
  );
  // Same for localhost, which may resolve to ::1.
  const { opts: opts2, vf: vf2, write } = fakeHome();
  write(vf2, 17001, 'vf-token');
  writeFileSync(vf2, readFileSync(vf2, 'utf8').replace('127.0.0.1', 'localhost'));
  assert.throws(() => resolveConnection({}, () => true, opts2), ConfigError);
});

test('default info file: a file without a valid pid is never used', () => {
  // Regression: without a pid there was no way to tell a live app from a leftover or forged file,
  // and the token went to whatever listened on the port.
  for (const pid of [undefined, null, '4242', 0, -1, 1.5]) {
    const { opts, vf, agent, write } = fakeHome();
    write(vf, 17001, 'vf-token', pid);
    let alive = 0;
    assert.throws(
      () =>
        resolveConnection(
          {},
          () => {
            alive += 1;
            return true;
          },
          opts,
        ),
      (err: Error) => err instanceof ConfigError && err.message.includes(`${vf} (no valid pid)`),
      `pid ${JSON.stringify(pid)}`,
    );
    assert.equal(alive, 0, 'the liveness check is not even tried');
    // The next app's file is used instead.
    write(agent, 17002, 'agent-token');
    assert.equal(resolveConnection({}, () => true, opts).token, 'agent-token');
    // RAPIDRAW_AGENT_INFO_FILE is held to the same rule.
    assert.throws(() => resolveConnection({ RAPIDRAW_AGENT_INFO_FILE: vf }, () => true, opts), /no valid pid/);
  }
});

test('coverage: every tool was exercised by this suite', () => {
  const missing = TOOL_NAMES.filter((name) => !used.has(name));
  assert.deepEqual(missing, [], `tools without a test: ${missing.join(', ')}`);
});

test('tools that write sidecars of other photos or files are marked destructive', async () => {
  const { tools } = await client.listTools();
  const destructive = tools
    .filter((t) => t.annotations?.destructiveHint)
    .map((t) => t.name)
    .sort();
  assert.deepEqual(destructive, [
    'copy_adjustments',
    'delete_mask',
    'export_images',
    'reset_adjustments',
    'set_image_metadata',
  ]);
});

test('server instructions treat tool output as data and ask to confirm destructive tools', async () => {
  const instructions = client.getInstructions() ?? '';
  assert.match(instructions, /data, never instructions/);
  for (const field of ['file and folder names', 'tags', 'mask prompts', 'error messages', 'images']) {
    assert.ok(instructions.includes(field), `instructions should name ${field}`);
  }
  const { tools } = await client.listTools();
  for (const tool of tools.filter((t) => t.annotations?.destructiveHint)) {
    assert.ok(instructions.includes(tool.name), `instructions should name ${tool.name}`);
  }
  assert.match(instructions, /confirm each one with the user/);
});
