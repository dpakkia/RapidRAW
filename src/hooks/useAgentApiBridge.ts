import { useEffect } from 'react';
import { emit, listen } from '@tauri-apps/api/event';

import { debouncedSetHistory, useEditorStore } from '../store/useEditorStore';
import { Adjustments } from '../utils/adjustments';

// Bridge for the local agent API (src-tauri/src/integrations/agent_api). The Rust server emits
// `agent-api:request`; we act through the editor store, exactly like a slider would, so the change
// renders live, lands in the history (Cmd+Z) and is auto-saved to the sidecar. The answer goes
// back as `agent-api:response` with the same id. Without RAPIDRAW_AGENT_API=1 nothing is emitted.

const REQUEST_EVENT = 'agent-api:request';
const RESPONSE_EVENT = 'agent-api:response';

const NUMERIC_RANGES: Record<string, [number, number]> = { exposure: [-5, 5] };

type AgentArgs = { set?: Record<string, unknown>; delta?: Record<string, unknown> };

interface AgentRequest {
  id: string;
  action: string;
  args?: AgentArgs;
}

class AgentError extends Error {
  constructor(
    public code: string,
    message: string,
  ) {
    super(message);
  }
}

const round = (value: number) => Math.round(value * 1000) / 1000;

const clamp = (key: string, value: number) => {
  const [min, max] = NUMERIC_RANGES[key];
  return Math.min(max, Math.max(min, value));
};

const valueOf = (adjustments: Adjustments, key: string) => (adjustments as unknown as Record<string, unknown>)[key];

const pickNumeric = (adjustments: Adjustments) =>
  Object.fromEntries(Object.keys(NUMERIC_RANGES).map((key) => [key, valueOf(adjustments, key)]));

const editorStatus = () => {
  const { selectedImage, adjustments, historyIndex, history, historyLabels } = useEditorStore.getState();
  return {
    image: selectedImage
      ? {
          path: selectedImage.path,
          isReady: selectedImage.isReady,
          isRaw: selectedImage.isRaw,
          width: selectedImage.width,
          height: selectedImage.height,
        }
      : null,
    adjustments: selectedImage ? pickNumeric(adjustments) : null,
    historyIndex,
    historyLength: history.length,
    historyLabel: historyLabels[historyIndex] ?? '',
  };
};

const setAdjustments = (args: AgentArgs = {}) => {
  const { selectedImage } = useEditorStore.getState();
  if (!selectedImage) throw new AgentError('no_image', 'No image is open in the editor.');
  if (!selectedImage.isReady) throw new AgentError('image_not_ready', 'The image is still loading.');

  const set = args.set ?? {};
  const delta = args.delta ?? {};
  for (const [key, value] of [...Object.entries(set), ...Object.entries(delta)]) {
    if (!(key in NUMERIC_RANGES)) throw new AgentError('invalid_args', `Unknown adjustment "${key}".`);
    if (typeof value !== 'number' || !Number.isFinite(value)) {
      throw new AgentError('invalid_args', `"${key}" must be a number.`);
    }
  }

  const path = selectedImage.path;
  const before = useEditorStore.getState().adjustments;
  const changes: Record<string, number> = {};
  for (const [key, value] of Object.entries(set)) changes[key] = clamp(key, value as number);
  for (const [key, value] of Object.entries(delta)) {
    const current = valueOf(before, key);
    changes[key] = clamp(key, round((typeof current === 'number' ? current : 0) + (value as number)));
  }

  const changed = Object.entries(changes).some(([key, value]) => valueOf(before, key) !== value);
  if (changed) {
    const label = `Agent: ${Object.entries(changes)
      .map(([key, value]) => `${key} = ${value}`)
      .join(', ')}`;
    // Same steps as useEditorActions.setAdjustments with a label: its own history entry.
    debouncedSetHistory.flush();
    useEditorStore.getState().setEditor((state) => {
      const adjustments = { ...state.adjustments, ...changes };
      debouncedSetHistory(adjustments, label);
      return { adjustments, ...(state.showOriginal ? { showOriginal: false, previewOverride: null } : {}) };
    });
    debouncedSetHistory.flush();
  }

  const status = editorStatus();
  return {
    path,
    changed,
    before: pickNumeric(before),
    after: status.adjustments,
    historyIndex: status.historyIndex,
    historyLabel: status.historyLabel,
  };
};

const handleRequest = (action: string, args?: AgentArgs) => {
  switch (action) {
    case 'status':
      return editorStatus();
    case 'set_adjustments':
      return setAdjustments(args);
    default:
      throw new AgentError('unknown_action', `Unknown action "${action}".`);
  }
};

export function useAgentApiBridge() {
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let disposed = false;

    listen<AgentRequest>(REQUEST_EVENT, (event) => {
      const { id, action, args } = event.payload;
      let response;
      try {
        response = { id, ok: true, data: handleRequest(action, args) };
      } catch (err) {
        const error =
          err instanceof AgentError
            ? { code: err.code, message: err.message }
            : { code: 'frontend_error', message: String(err) };
        response = { id, ok: false, error };
      }
      emit(RESPONSE_EVENT, response).catch((err) => console.error('Agent API: could not answer', err));
    }).then((fn) => {
      if (disposed) fn();
      else unlisten = fn;
    });

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);
}
