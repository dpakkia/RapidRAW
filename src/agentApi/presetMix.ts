// Preset intensity for the agent API. Copy of `evaluateCurveY` and `mixAdjustments` in
// src/components/panel/right/PresetsPanel.tsx (private there; v1.7.2), so the agent's
// "preset at N %" gives the same values as the Amount slider of the Presets panel.
// No imports: tested directly by scripts/agent-api/presetMix.test.mjs.
// On a rebase: diff these two functions against PresetsPanel.tsx and copy any change.

/* eslint-disable @typescript-eslint/no-explicit-any */

const evaluateCurveY = (curve: Array<{ x: number; y: number }>, targetX: number): number => {
  const len = curve.length;
  if (len === 1) return curve[0].y;
  if (targetX <= curve[0].x) return curve[0].y;
  if (targetX >= curve[len - 1].x) return curve[len - 1].y;

  for (let i = 0; i < len - 1; i++) {
    const p2 = curve[i + 1];
    if (targetX <= p2.x) {
      const p1 = curve[i];
      const range = p2.x - p1.x;
      return range === 0 ? p1.y : p1.y + ((targetX - p1.x) / range) * (p2.y - p1.y);
    }
  }
  return targetX;
};

/**
 * Blends `presetObj` with `initialObj` (the develop defaults of the photo): 0 gives the defaults,
 * 100 the preset, 200 twice the preset's distance from the defaults. Numbers and curves are
 * interpolated; strings, booleans and other arrays switch to the preset above 0.
 * `fallback` plays the part of INITIAL_ADJUSTMENTS in the panel (also for nested objects, as there).
 */
export const mixAdjustments = (presetObj: any, intensity: number, initialObj: any = {}, fallback: any = {}): any => {
  const fraction = intensity / 100;

  if (fraction === 1) return { ...presetObj };

  const result: any = {};
  const keys = Object.keys(presetObj);

  for (let i = 0; i < keys.length; i++) {
    const key = keys[i];
    const presetVal = presetObj[key];
    const initialVal = initialObj[key] !== undefined ? initialObj[key] : fallback[key];

    if (fraction === 0) {
      result[key] = initialVal;
    } else if (typeof presetVal === 'number') {
      result[key] = typeof initialVal === 'number' ? initialVal + (presetVal - initialVal) * fraction : presetVal;
    } else if (Array.isArray(presetVal)) {
      if (!Array.isArray(initialVal)) {
        result[key] = fraction > 0 ? presetVal : initialVal;
        continue;
      }

      if (presetVal.length > 0 && presetVal[0].x !== undefined && presetVal[0].y !== undefined) {
        const xVals: number[] = [];
        let p1 = 0,
          p2 = 0;
        const len1 = initialVal.length,
          len2 = presetVal.length;

        while (p1 < len1 && p2 < len2) {
          const x1 = initialVal[p1].x,
            x2 = presetVal[p2].x;
          if (x1 < x2) {
            xVals.push(x1);
            p1++;
          } else if (x1 > x2) {
            xVals.push(x2);
            p2++;
          } else {
            xVals.push(x1);
            p1++;
            p2++;
          }
        }
        while (p1 < len1) xVals.push(initialVal[p1++].x);
        while (p2 < len2) xVals.push(presetVal[p2++].x);

        const newCurve = new Array(xVals.length);

        for (let j = 0; j < xVals.length; j++) {
          const x = xVals[j];
          const yInit = evaluateCurveY(initialVal, x);
          const yPreset = evaluateCurveY(presetVal, x);
          const yInterp = yInit + (yPreset - yInit) * fraction;

          newCurve[j] = {
            x,
            y: yInterp < 0 ? 0 : yInterp > 255 ? 255 : yInterp,
          };
        }
        result[key] = newCurve;
      } else {
        result[key] = fraction > 0 ? presetVal : initialVal;
      }
    } else if (presetVal !== null && typeof presetVal === 'object') {
      result[key] = mixAdjustments(presetVal, intensity, initialVal || {}, fallback);
    } else {
      result[key] = fraction > 0 ? presetVal : initialVal;
    }
  }
  return result;
};
