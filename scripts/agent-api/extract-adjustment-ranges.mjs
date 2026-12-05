#!/usr/bin/env node
// Extracts the slider ranges of the adjustment panels for the agent API.
//
// The UI keeps each slider's range in JSX (`<Slider resetKey="contrast" min={-100} max={100} step={1} />`).
// The key is `resetKey` (the canonical path of the value in the adjustments object), or else
// `speedEditId={Enum.Member}` resolved through the enums of src/utils/adjustments.ts.
// Template keys such as `hsl.${color}.${property}` become glob patterns (`hsl.*.*`).
// Range expressions may be literals, constants (`RELATIVE_RANGE`, a local `const tintRange = …`) or
// ternaries: `isForMask ? a : b` gives a global range (b) and a mask range (a); any other ternary
// takes its else branch (for white balance that is the relative ±100 mode the agent uses).
//
// Run after every upstream rebase:  node scripts/agent-api/extract-adjustment-ranges.mjs
// Check mode (exit 1 when the committed JSON is stale): add --check

import { readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { dirname, join, relative } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
const componentsDir = join(root, 'src', 'components', 'adjustments');
const utilsDir = join(root, 'src', 'utils');
const output = join(root, 'src', 'agentApi', 'adjustmentRanges.json');

const readTs = (dir) =>
  readdirSync(dir)
    .filter((name) => /\.tsx?$/.test(name))
    .map((name) => join(dir, name));

// `export enum BasicAdjustment { Exposure = 'exposure', … }` → { 'BasicAdjustment.Exposure': 'exposure' }
const enumMembers = {};
for (const match of readFileSync(join(utilsDir, 'adjustments.ts'), 'utf8').matchAll(
  /export enum (\w+) \{([\s\S]*?)\}/g,
)) {
  for (const member of match[2].matchAll(/(\S+?)\s*=\s*'([^']+)'/g)) {
    enumMembers[`${match[1]}.${member[1]}`] = member[2];
  }
}

// `export const NAME = <expr>;` in src/utils/*.ts
const constantsIn = (source, exported) => {
  const found = {};
  const pattern = exported ? /export const (\w+) = ([^;\n]+);/g : /\bconst (\w+) = ([^;\n]+);/g;
  for (const match of source.matchAll(pattern)) found[match[1]] = match[2].trim();
  return found;
};
const globalConstants = Object.assign({}, ...readTs(utilsDir).map((f) => constantsIn(readFileSync(f, 'utf8'), true)));

// Returns { value, mask? } or null.
const evaluate = (expr, locals, depth = 0) => {
  if (depth > 5) return null;
  const text = expr.trim();
  const ternary = text.match(/^([\w.!?\s]+?)\s*\?\s*([^:]+?)\s*:\s*(.+)$/);
  if (ternary) {
    const whenTrue = evaluate(ternary[2], locals, depth + 1);
    const whenFalse = evaluate(ternary[3], locals, depth + 1);
    if (!whenTrue || !whenFalse) return null;
    return ternary[1].trim() === 'isForMask'
      ? { value: whenFalse.value, mask: whenTrue.value }
      : { value: whenFalse.value };
  }
  if (/^-?\d+(?:\.\d+)?$/.test(text)) return { value: Number(text) };
  if (text.startsWith('-')) {
    const inner = evaluate(text.slice(1), locals, depth + 1);
    return inner ? { value: -inner.value, ...(inner.mask !== undefined ? { mask: -inner.mask } : {}) } : null;
  }
  if (/^\w+$/.test(text)) {
    const definition = locals[text] ?? globalConstants[text];
    return definition ? evaluate(definition, locals, depth + 1) : null;
  }
  return null;
};

const attr = (block, name, locals) => {
  const match = block.match(new RegExp(String.raw`\b${name}=\{([^{}]+)\}`));
  return match ? evaluate(match[1], locals) : null;
};

const keyOf = (block) => {
  const plain = block.match(/\bresetKey="([^"]+)"/);
  if (plain) return plain[1];
  const template = block.match(/\bresetKey=\{`([^`]+)`\}/);
  if (template) return template[1].replace(/\$\{[^}]+\}/g, '*');
  const speedEdit = block.match(/\bspeedEditId=\{(\w+\.\w+)\}/);
  if (speedEdit) return enumMembers[speedEdit[1]] ?? null;
  return null;
};

export const extractRanges = (files) => {
  const ranges = {};
  for (const file of files) {
    const source = readFileSync(file, 'utf8');
    const locals = constantsIn(source, false);
    for (const block of source.match(/<Slider\b[\s\S]*?\/>/g) ?? []) {
      const key = keyOf(block);
      const min = attr(block, 'min', locals);
      const max = attr(block, 'max', locals);
      if (!key || !min || !max) continue;
      const entry = { min: min.value, max: max.value, step: attr(block, 'step', locals)?.value ?? null };
      if (min.mask !== undefined || max.mask !== undefined) {
        entry.maskMin = min.mask ?? min.value;
        entry.maskMax = max.mask ?? max.value;
      }
      const previous = ranges[key];
      // The same key rendered by two sliders (e.g. exposure with and without the tone mapper, or
      // two template keys that collapse to one pattern): keep the widest range.
      ranges[key] = previous
        ? { ...previous, min: Math.min(previous.min, entry.min), max: Math.max(previous.max, entry.max) }
        : { ...entry, source: relative(root, file) };
    }
  }
  return Object.fromEntries(Object.entries(ranges).sort(([a], [b]) => a.localeCompare(b)));
};

const json = `${JSON.stringify(extractRanges(readTs(componentsDir)), null, 2)}\n`;

if (process.argv.includes('--check')) {
  let current = '';
  try {
    current = readFileSync(output, 'utf8');
  } catch {
    // a missing file counts as stale
  }
  if (current !== json) {
    console.error(`${relative(root, output)} is stale: run node scripts/agent-api/extract-adjustment-ranges.mjs`);
    process.exit(1);
  }
  console.log('adjustment ranges up to date');
} else {
  writeFileSync(output, json);
  console.log(`wrote ${Object.keys(JSON.parse(json)).length} ranges to ${relative(root, output)}`);
}
