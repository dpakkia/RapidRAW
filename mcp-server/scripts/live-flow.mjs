#!/usr/bin/env node
// Live end-to-end check: talks MCP over stdio to dist/src/index.js, like Claude Code would, and
// drives the running RapidRAW Agent window through a small editing flow.
//
//   node scripts/live-flow.mjs <photo folder> <photo> <export folder> <screenshot folder>
//
// Optional: SHOT_CMD, a shell command run after each step with $SHOT set to the screenshot path.
import { execSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { Client } from '@modelcontextprotocol/sdk/client/index.js';
import { StdioClientTransport } from '@modelcontextprotocol/sdk/client/stdio.js';

const [folder, photo, exportFolder, shotDir] = process.argv.slice(2);
if (!shotDir) {
  console.error('usage: live-flow.mjs <photo folder> <photo> <export folder> <screenshot folder>');
  process.exit(2);
}
const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const log = [];
const note = (line) => {
  console.log(line);
  log.push(line);
};

const transport = new StdioClientTransport({
  command: process.execPath,
  args: [join(root, 'dist/src/index.js')],
  stderr: 'inherit',
});
const client = new Client({ name: 'live-flow', version: '1.0.0' });
await client.connect(transport);

let step = 0;
const shot = (name) => {
  if (!process.env.SHOT_CMD) return;
  const file = join(shotDir, `live-${String(step).padStart(2, '0')}-${name}.png`);
  execSync(process.env.SHOT_CMD, { env: { ...process.env, SHOT: file }, stdio: 'inherit' });
  note(`   screenshot: ${file}`);
};

async function tool(name, args = {}, { screenshot } = {}) {
  step += 1;
  const started = Date.now();
  const result = await client.callTool({ name, arguments: args }, undefined, { timeout: 700_000 });
  const ms = Date.now() - started;
  const text = result.content
    .filter((c) => c.type === 'text')
    .map((c) => c.text)
    .join('\n');
  const image = result.content.find((c) => c.type === 'image');
  note(`${step}. ${name} ${JSON.stringify(args)} → ${result.isError ? 'ERROR' : 'ok'} (${ms} ms)`);
  note(`   ${text.replace(/\s+/g, ' ').slice(0, 400)}`);
  if (result.isError) throw new Error(`${name} failed: ${text}`);
  if (screenshot) shot(screenshot);
  let json = null;
  try {
    json = JSON.parse(text);
  } catch {
    // image caption
  }
  return { json, image };
}

try {
  const { tools } = await client.listTools();
  note(`MCP server lists ${tools.length} tools`);

  const status = await tool('rapidraw_status');
  if (status.json.frontend !== 'ok') throw new Error('RapidRAW Agent window not reachable');

  await tool('open_folder', { folder }, { screenshot: 'folder' });
  await tool('list_images', {});
  await tool('set_image_metadata', { paths: [photo], rating: 5, flag: 'pick' }, { screenshot: 'rated' });
  await tool('select_image', { path: photo });
  const start = await tool('get_adjustments');
  // Start from the photo's defaults so the check is repeatable.
  await tool('reset_adjustments', { expected_revision: start.json.revision }, { screenshot: 'reset' });
  const before = await tool('render_preview', { max_size: 1600 });
  writeFileSync(join(shotDir, 'live-preview-before.jpg'), Buffer.from(before.image.data, 'base64'));

  const read = await tool('get_adjustments');
  await tool(
    'set_adjustments',
    {
      set: { exposure: 0.35 },
      delta: { contrast: 15 },
      expected_revision: read.json.revision,
      label: 'exposure and contrast',
    },
    { screenshot: 'exposure-contrast' },
  );
  const mask = await tool(
    'create_ai_mask',
    { kind: 'sky', name: 'Sky (agent)', set: { exposure: -0.7, saturation: 10 } },
    { screenshot: 'sky-mask' },
  );
  await tool('list_masks');
  const after = await tool('render_preview', { max_size: 1600 });
  writeFileSync(join(shotDir, 'live-preview-after.jpg'), Buffer.from(after.image.data, 'base64'));

  const exported = await tool(
    'export_images',
    { folder: exportFolder, format: 'jpeg', quality: 90, long_edge: 2400 },
    { screenshot: 'exported' },
  );
  note(`exported: ${JSON.stringify(exported.json?.started?.expectedFiles)} status=${exported.json?.result?.status}`);
  note(`sky mask id: ${mask.json.maskId}`);
  await tool('get_adjustments');
} finally {
  writeFileSync(join(shotDir, 'live-flow.log'), `${log.join('\n')}\n`);
  await client.close();
}
