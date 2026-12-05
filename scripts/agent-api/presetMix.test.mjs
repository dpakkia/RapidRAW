// Tests of src/agentApi/presetMix.ts (copy of the Presets panel's mixAdjustments). Run: node --test scripts/agent-api/
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

import { mixAdjustments } from '../../src/agentApi/presetMix.ts';

const defaults = {
  exposure: 0,
  contrast: 0,
  temperature: 0,
  toneMapper: 'agx',
  curves: {
    luma: [
      { x: 0, y: 0 },
      { x: 255, y: 255 },
    ],
  },
  hsl: { reds: { hue: 0, saturation: 0, luminance: 0 } },
};
const preset = {
  exposure: 1,
  contrast: 20,
  toneMapper: 'basic',
  curves: {
    luma: [
      { x: 0, y: 0 },
      { x: 128, y: 160 },
      { x: 255, y: 255 },
    ],
  },
  hsl: { reds: { hue: 10, saturation: -20, luminance: 0 } },
};

test('100 % is the preset as it is', () => {
  assert.deepEqual(mixAdjustments(preset, 100, defaults), preset);
});

test('50 % is half way from the defaults; 150 % goes past the preset', () => {
  const half = mixAdjustments(preset, 50, defaults);
  assert.equal(half.exposure, 0.5);
  assert.equal(half.contrast, 10);
  assert.deepEqual(half.hsl.reds, { hue: 5, saturation: -10, luminance: 0 });
  assert.equal(half.toneMapper, 'basic');
  assert.deepEqual(half.curves.luma, [
    { x: 0, y: 0 },
    { x: 128, y: 144 },
    { x: 255, y: 255 },
  ]);
  assert.ok(!('temperature' in half), 'keys missing from the preset stay untouched');

  const more = mixAdjustments(preset, 150, defaults);
  assert.equal(more.exposure, 1.5);
  assert.equal(more.hsl.reds.saturation, -30);
  assert.equal(more.curves.luma[1].y, 176);
});

test('0 % puts the preset keys back to the defaults; curves stay inside 0-255', () => {
  const zero = mixAdjustments(preset, 0, defaults);
  assert.equal(zero.exposure, 0);
  assert.equal(zero.toneMapper, 'agx');
  assert.deepEqual(zero.curves, defaults.curves);
  const steep = {
    curves: {
      luma: [
        { x: 0, y: 0 },
        { x: 128, y: 250 },
        { x: 255, y: 255 },
      ],
    },
  };
  assert.equal(mixAdjustments(steep, 200, defaults).curves.luma[1].y, 255);
});

test('a key missing from the defaults falls back to the initial adjustments', () => {
  assert.equal(mixAdjustments({ clarity: 40 }, 50, {}, { clarity: 0 }).clarity, 20);
  assert.equal(mixAdjustments({ clarity: 40 }, 50, {}).clarity, 40);
});

test('the copy matches the function in PresetsPanel.tsx (rebase check)', () => {
  // Compares the bodies with whitespace removed; the copy only adds the `fallback` parameter.
  const strip = (s) => s.replace(/\s+/g, '');
  const body = (src, start) => {
    const from = src.indexOf(start);
    assert.ok(from >= 0, `${start} not found`);
    const to = src.indexOf('\n};\n', from);
    return strip(src.slice(from, to));
  };
  const panel = readFileSync(new URL('../../src/components/panel/right/PresetsPanel.tsx', import.meta.url), 'utf8');
  const copy = readFileSync(new URL('../../src/agentApi/presetMix.ts', import.meta.url), 'utf8');
  assert.equal(body(copy, 'const evaluateCurveY'), body(panel, 'const evaluateCurveY'));
  const normalized = body(copy, 'export const mixAdjustments')
    .replace('export', '')
    .replace('initialObj:any={},fallback:any={}', 'initialObj:any=INITIAL_ADJUSTMENTS')
    .replace('initialObj[key]:fallback[key]', 'initialObj[key]:(INITIAL_ADJUSTMENTSasany)[key]')
    .replace('initialVal||{},fallback)', 'initialVal||{})');
  assert.equal(normalized, body(panel, 'const mixAdjustments'));
});
