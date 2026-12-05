import { useEffect, useRef } from 'react';
import { emit, listen } from '@tauri-apps/api/event';

import { useAiMasking } from './useAiMasking';
import { AgentDeps, AgentError, handleAgentRequest, onModelDownload, startRevisionTracking } from '../agentApi/bridge';

// Bridge for the local agent API (src-tauri/src/integrations/agent_api). The Rust server emits
// `agent-api:request`; src/agentApi/bridge.ts acts through the stores and the existing handlers,
// and the answer goes back as `agent-api:response` with the same id. Without RAPIDRAW_AGENT_API=1
// nothing is ever emitted, so this hook only listens.

const REQUEST_EVENT = 'agent-api:request';
const RESPONSE_EVENT = 'agent-api:response';

interface AgentRequest {
  id: string;
  action: string;
  args?: Record<string, unknown>;
  /** Epoch ms after which Rust has already answered with a timeout. */
  deadline?: number;
}

type Navigation = Pick<AgentDeps, 'handleImageSelect' | 'handleSelectSubfolder'>;

export function useAgentApiBridge(navigation: Navigation) {
  const { handleGenerateAiSkyMask, handleGenerateAiForegroundMask, handleGenerateAiTextMask, handleGenerateAiMask } =
    useAiMasking();

  const depsRef = useRef<AgentDeps | null>(null);
  depsRef.current = {
    ...navigation,
    ai: {
      sky: handleGenerateAiSkyMask,
      foreground: handleGenerateAiForegroundMask,
      text: handleGenerateAiTextMask,
      subject: handleGenerateAiMask,
    },
  };

  useEffect(() => {
    const stopRevision = startRevisionTracking();
    const unlisteners: Array<Promise<() => void>> = [
      listen<AgentRequest>(REQUEST_EVENT, async (event) => {
        const { id, action, args, deadline } = event.payload;
        let response;
        if (deadline && Date.now() > deadline) {
          // The window was busy or frozen and the HTTP call already timed out: never apply it late.
          console.warn(`Agent API: dropped expired request "${action}"`);
          return;
        }
        try {
          response = { id, ok: true, data: await handleAgentRequest(depsRef.current!, action, args) };
        } catch (err) {
          const error =
            err instanceof AgentError
              ? { code: err.code, message: err.message }
              : { code: 'frontend_error', message: err instanceof Error ? err.message : String(err) };
          response = { id, ok: false, error };
        }
        emit(RESPONSE_EVENT, response).catch((err) => console.error('Agent API: could not answer', err));
      }),
      listen<string>('ai-model-download-start', (e) => onModelDownload.start(e.payload)),
      listen<{ name: string; current: number; total: number }>('ai-model-download-progress', (e) =>
        onModelDownload.progress(e.payload),
      ),
      listen<{ name: string; error: string | null }>('ai-model-download-finish', (e) =>
        onModelDownload.finish(e.payload),
      ),
    ];

    return () => {
      stopRevision();
      unlisteners.forEach((p) => p.then((fn) => fn()));
    };
  }, []);
}
