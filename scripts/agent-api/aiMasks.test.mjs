// Tests of src/agentApi/aiMasks.ts. Run: node --test scripts/agent-api/
// The last tests compare it with src/hooks/useAiMasking.ts and src/types/invokes.ts, so a rebase
// that changes a command or its arguments fails here instead of breaking the agent's AI masks.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

import { AI_MASK_COMMANDS, aiMaskInvokeArgs, classifyAiError, timeLeft } from '../../src/agentApi/aiMasks.ts';

const read = (path) => readFileSync(new URL(`../../${path}`, import.meta.url), 'utf8');
const adjustments = { transformRotate: 2, flipHorizontal: true, flipVertical: false, orientationSteps: 1, rotation: 0 };

test('arguments per kind', () => {
  const sky = aiMaskInvokeArgs('sky', adjustments, '/p/a.nef', 't1');
  assert.equal(sky.path, '/p/a.nef');
  assert.equal(sky.taskId, 't1');
  assert.equal(sky.orientationSteps, 1);
  assert.equal(sky.jsAdjustments.transformRotate, 2);
  assert.ok(!('path' in aiMaskInvokeArgs('foreground', adjustments, '/p/a.nef', 't1')));
  assert.equal(aiMaskInvokeArgs('text', adjustments, '/p/a.nef', 't1', { prompt: '  water ' }).prompt, 'water');
  const subject = aiMaskInvokeArgs('subject', adjustments, '/p/a.nef', 't1', {
    startPoint: { x: 10, y: 20 },
    endPoint: { x: 30, y: 40 },
  });
  assert.deepEqual([subject.startPoint, subject.endPoint, subject.skipRefinement], [[10, 20], [30, 40], false]);
});

test('errors from the command are classified without toasts', () => {
  assert.equal(classifyAiError('Failed to download model sam_vit_b'), 'ai_unavailable');
  assert.equal(classifyAiError('No such file or directory (os error 2)'), 'ai_unavailable');
  assert.equal(classifyAiError('mask decoder returned an empty mask'), 'ai_failed');
  assert.equal(classifyAiError('anything', 'HTTP 404'), 'ai_unavailable');
});

test('time left keeps a margin before the deadline', () => {
  assert.equal(timeLeft(undefined, 60_000), 60_000);
  assert.equal(timeLeft(100_000, 60_000, 40_000), 57_000);
  assert.equal(timeLeft(100_000, 60_000, 99_000), 500);
});

test('command names match src/types/invokes.ts', () => {
  const invokes = read('src/types/invokes.ts');
  const names = { sky: 'Sky', subject: 'Subject', foreground: 'Foreground', text: 'Text' };
  for (const [kind, name] of Object.entries(names)) {
    assert.match(invokes, new RegExp(`GenerateAi${name}Mask = '${AI_MASK_COMMANDS[kind]}'`), kind);
  }
});

test('argument names match the useAiMasking handlers (rebase check)', () => {
  const hook = read('src/hooks/useAiMasking.ts');
  const handlers = {
    sky: 'handleGenerateAiSkyMask',
    subject: 'handleGenerateAiMask',
    foreground: 'handleGenerateAiForegroundMask',
    text: 'handleGenerateAiTextMask',
  };
  for (const [kind, handler] of Object.entries(handlers)) {
    const from = hook.indexOf(`const ${handler} = `);
    assert.ok(from >= 0, `${handler} not found`);
    const call = hook.indexOf('invoke<', from);
    const body = hook.slice(hook.indexOf('{', hook.indexOf('(Invokes.', call)), hook.indexOf('});', call));
    const keys = [...body.matchAll(/^\s*(\w+)(?=[:,])/gm)].map((m) => m[1]).sort();
    const ours = Object.keys(aiMaskInvokeArgs(kind, adjustments, '/p', 't')).sort();
    assert.deepEqual(ours, keys, `${kind}: arguments of ${handler} changed`);
  }
});

test('getTransformAdjustments matches useAiMasking.ts (rebase check)', () => {
  const body = (src) => {
    const from = src.indexOf('const getTransformAdjustments');
    return src.slice(src.indexOf('({', from), src.indexOf('});', from)).replace(/\s+/g, '');
  };
  assert.equal(body(read('src/agentApi/aiMasks.ts')), body(read('src/hooks/useAiMasking.ts')));
});
