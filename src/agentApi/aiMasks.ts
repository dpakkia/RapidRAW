// AI masks for the agent API: the bridge calls the Rust commands itself, with the same arguments as
// the handlers of src/hooks/useAiMasking.ts, so it gets the real error (the handlers only show a
// toast) and can cancel the work when the HTTP call is about to time out.
// No imports: tested directly by scripts/agent-api/aiMasks.test.mjs, which also compares the
// command names, the argument names and getTransformAdjustments with useAiMasking.ts (rebase check).

/* eslint-disable @typescript-eslint/no-explicit-any */

export type AiMaskKind = 'sky' | 'subject' | 'foreground' | 'text';

/** Values of Invokes.GenerateAi*Mask in src/types/invokes.ts. */
export const AI_MASK_COMMANDS: Record<AiMaskKind, string> = {
  sky: 'generate_ai_sky_mask',
  subject: 'generate_ai_subject_mask',
  foreground: 'generate_ai_foreground_mask',
  text: 'generate_ai_text_mask',
};

// Copy of getTransformAdjustments in src/hooks/useAiMasking.ts (private there).
const getTransformAdjustments = (adj: any) => ({
  transformDistortion: adj.transformDistortion,
  transformVertical: adj.transformVertical,
  transformHorizontal: adj.transformHorizontal,
  transformRotate: adj.transformRotate,
  transformAspect: adj.transformAspect,
  transformScale: adj.transformScale,
  transformXOffset: adj.transformXOffset,
  transformYOffset: adj.transformYOffset,
  lensDistortionAmount: adj.lensDistortionAmount,
  lensVignetteAmount: adj.lensVignetteAmount,
  lensTcaAmount: adj.lensTcaAmount,
  lensCorrectionMode: adj.lensCorrectionMode,
  lensMaker: adj.lensMaker,
  lensModel: adj.lensModel,
  lensDistortionEnabled: adj.lensDistortionEnabled,
  lensTcaEnabled: adj.lensTcaEnabled,
  lensVignetteEnabled: adj.lensVignetteEnabled,
});

export interface AiMaskTarget {
  prompt?: string;
  /** Subject only: corners in pixels of the oriented, uncropped image. */
  startPoint?: { x: number; y: number };
  endPoint?: { x: number; y: number };
}

/** Arguments of the Rust command, as the matching useAiMasking handler builds them. */
export const aiMaskInvokeArgs = (
  kind: AiMaskKind,
  adjustments: any,
  path: string,
  taskId: string,
  target: AiMaskTarget = {},
): Record<string, unknown> => {
  const common = {
    jsAdjustments: getTransformAdjustments(adjustments),
    flipHorizontal: adjustments.flipHorizontal,
    flipVertical: adjustments.flipVertical,
    orientationSteps: adjustments.orientationSteps,
    rotation: adjustments.rotation,
    taskId,
  };
  switch (kind) {
    case 'sky':
      return { ...common, path };
    case 'foreground':
      // The foreground command works on the image loaded in the editor: no path, as in the handler.
      return common;
    case 'text':
      return { ...common, path, prompt: (target.prompt ?? '').trim() };
    case 'subject': {
      const start = target.startPoint ?? { x: 0, y: 0 };
      const end = target.endPoint ?? start;
      return {
        ...common,
        path,
        startPoint: [start.x, start.y],
        endPoint: [end.x, end.y],
        skipRefinement: false,
      };
    }
  }
};

/**
 * Error code for a failed AI mask, from the message of the Rust command (not translated, unlike
 * the toasts): missing or broken models → ai_unavailable, anything else → ai_failed.
 */
export const classifyAiError = (message: string, modelError: string | null = null): 'ai_unavailable' | 'ai_failed' =>
  modelError || /connector|model|onnx|download|not available|no such file/i.test(message)
    ? 'ai_unavailable'
    : 'ai_failed';

/** Milliseconds left before `deadline` minus a safety margin (so the window answers before Rust times out). */
export const timeLeft = (deadline: number | undefined, fallbackMs: number, now = Date.now(), marginMs = 3000) =>
  deadline ? Math.max(500, deadline - now - marginMs) : fallbackMs;
