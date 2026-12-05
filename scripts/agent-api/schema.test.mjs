// Tests of src/agentApi/schema.ts against the real defaults and the extracted slider ranges.
// Run: node --test scripts/agent-api/
import assert from 'node:assert/strict';
import { test } from 'node:test';

import defaults from '../../src/utils/defaultAdjustments.json' with { type: 'json' };
import ranges from '../../src/agentApi/adjustmentRanges.json' with { type: 'json' };
import {
  applyChanges,
  buildSchema,
  describeChanges,
  getPath,
  PatchError,
  readValues,
  validatePatch,
} from '../../src/agentApi/schema.ts';

const EXCLUDE = ['masks', 'aiPatches', 'crop', 'activeTools', 'whiteBalance', 'lutData', 'lutPath', 'lutName'];
const ENUMS = { toneMapper: ['agx', 'basic'], aiDenoiseMethod: ['ai', 'bm3d'] };
const schema = buildSchema(defaults, ranges, { exclude: EXCLUDE, enums: ENUMS });

test('every extracted range names a real adjustment', () => {
  const leaves = Object.keys(buildSchema(defaults, {}, {}));
  for (const key of Object.keys(ranges)) {
    const re = new RegExp(`^${key.replace(/\./g, '\\.').replace(/\*/g, '[^.]*')}$`);
    assert.ok(
      leaves.some((leaf) => re.test(leaf)),
      `range "${key}" matches no adjustment in defaultAdjustments.json`,
    );
  }
});

test('schema derives names, kinds and ranges from the defaults', () => {
  assert.deepEqual(schema.exposure, { kind: 'number', default: 0, min: -5, max: 5, step: 0.01 });
  assert.equal(schema.contrast.min, -100);
  assert.equal(schema['hsl.blues.saturation'].max, 100);
  assert.equal(schema['colorGrading.blending'].default, 50);
  assert.equal(schema.monochromeEnabled.kind, 'boolean');
  assert.deepEqual(schema.toneMapper.options, ['agx', 'basic']);
  assert.equal(schema.masks, undefined);
  assert.ok(!Object.keys(schema).some((k) => k.startsWith('crop') || k.startsWith('masks')));
  assert.equal(schema.temperature.min, -100);
});

test('mask schema uses the mask ranges', () => {
  const global = buildSchema(defaults, ranges, {});
  const mask = buildSchema(defaults, ranges, { forMask: true });
  assert.equal(global.lumaNoiseReduction.min, 0);
  assert.equal(mask.lumaNoiseReduction.min, -100);
});

test('absolute values are checked, deltas clamped', () => {
  const current = applyChanges(defaults, { exposure: 4.9, contrast: 10 });
  const { changes, clamped } = validatePatch(schema, current, { saturation: -20 }, { exposure: 1, contrast: -5 });
  assert.deepEqual(changes, { saturation: -20, exposure: 5, contrast: 5 });
  assert.deepEqual(clamped, ['exposure']);

  const code = (fn) => {
    try {
      fn();
    } catch (e) {
      assert.ok(e instanceof PatchError);
      return e.code;
    }
    return 'no error';
  };
  assert.equal(
    code(() => validatePatch(schema, current, { exposure: 6 })),
    'out_of_range',
  );
  assert.equal(
    code(() => validatePatch(schema, current, { exposure: '1' })),
    'invalid_args',
  );
  assert.equal(
    code(() => validatePatch(schema, current, { contrastt: 1 })),
    'unknown_adjustment',
  );
  assert.equal(
    code(() => validatePatch(schema, current, { masks: 1 })),
    'unknown_adjustment',
  );
  assert.equal(
    code(() => validatePatch(schema, current, { toneMapper: 'filmic' })),
    'invalid_args',
  );
  assert.equal(
    code(() => validatePatch(schema, current, { monochromeEnabled: 1 })),
    'invalid_args',
  );
  assert.equal(
    code(() => validatePatch(schema, current, {}, { toneMapper: 1 })),
    'invalid_args',
  );
  assert.equal(
    code(() => validatePatch(schema, current, {}, {})),
    'invalid_args',
  );
});

test('unknown names suggest close ones', () => {
  try {
    validatePatch(schema, defaults, { saturaton: 1 });
    assert.fail('should throw');
  } catch (e) {
    assert.match(e.message, /Unknown or read-only/);
  }
  try {
    validatePatch(schema, defaults, { 'hsl.blue.saturation': 1 });
  } catch (e) {
    assert.match(e.message, /hsl\.blues\.saturation/);
  }
});

test('nested changes are applied immutably', () => {
  const next = applyChanges(defaults, { 'hsl.blues.saturation': -30, exposure: 0.5 });
  assert.equal(getPath(next, 'hsl.blues.saturation'), -30);
  assert.equal(getPath(defaults, 'hsl.blues.saturation'), 0);
  assert.notEqual(next.hsl, defaults.hsl);
  assert.equal(next.hsl.reds, defaults.hsl.reds, 'untouched branches are shared');
});

test('readValues and labels', () => {
  const current = applyChanges(defaults, { exposure: 0.5, 'hsl.blues.saturation': -30 });
  assert.deepEqual(readValues(schema, current, true), { exposure: 0.5, 'hsl.blues.saturation': -30 });
  assert.ok(Object.keys(readValues(schema, current)).length > 100);
  assert.equal(describeChanges({ exposure: 0.5, contrast: 12 }, { contrast: 10 }), 'exposure 0.5, contrast +10');
  assert.equal(describeChanges({ a: 1, b: 2, c: 3 }, {}, 2), 'a 1, b 2 (+1)');
});

test('names inherited from Object.prototype are unknown adjustments', () => {
  // Regression: schema[key] returned Object.prototype members for these names.
  const current = { exposure: 0 };
  for (const key of ['constructor', 'toString', 'hasOwnProperty', 'valueOf', '__proto__']) {
    for (const call of [
      () => validatePatch(schema, current, { [key]: 1 }),
      () => validatePatch(schema, current, { [key]: 'x' }),
      () => validatePatch(schema, current, {}, { [key]: 1 }),
    ]) {
      // An object literal with a computed `__proto__` key defines an own property, as JSON.parse does.
      assert.throws(call, (e) => e instanceof PatchError && e.code === 'unknown_adjustment', key);
    }
  }
  assert.equal(Object.prototype.polluted, undefined);
});
