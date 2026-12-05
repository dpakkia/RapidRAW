// HTTP client of the RapidRAW Agent API (see docs/agent-api.md in the fork).

import { Connection, resolveConnection } from './config.js';

export class ApiError extends Error {
  constructor(
    readonly code: string,
    message: string,
    readonly status: number,
  ) {
    super(message);
  }
}

export interface Preview {
  bytes: Buffer;
  width: number;
  height: number;
  path: string | null;
}

type Resolve = () => Connection;

/** Untyped JSON from the agent API (its shapes are documented in docs/agent-api.md). */
// eslint-disable-next-line @typescript-eslint/no-explicit-any
export type Json = any;

export class AgentClient {
  constructor(private readonly resolve: Resolve = () => resolveConnection()) {}

  async get(path: string, timeoutMs = 15_000): Promise<Json> {
    return this.json('GET', path, undefined, timeoutMs);
  }

  async post(path: string, body: object = {}, timeoutMs = 15_000): Promise<Json> {
    return this.json('POST', path, body, timeoutMs);
  }

  async preview(body: object, timeoutMs = 120_000): Promise<Preview> {
    const response = await this.fetch('POST', '/v1/preview', body, timeoutMs);
    if (!response.headers.get('content-type')?.startsWith('image/jpeg')) {
      throw await this.failure(response);
    }
    return {
      bytes: Buffer.from(await response.arrayBuffer()),
      width: Number(response.headers.get('x-image-width')),
      height: Number(response.headers.get('x-image-height')),
      path: response.headers.get('x-image-path'),
    };
  }

  private async json(method: string, path: string, body: object | undefined, timeoutMs: number) {
    const response = await this.fetch(method, path, body, timeoutMs);
    const payload = (await response.json().catch(() => null)) as
      { ok: true; data: unknown } | { ok: false; error: { code: string; message: string } } | null;
    if (!payload) throw new ApiError('bad_response', `Unreadable response (HTTP ${response.status}).`, response.status);
    if (!payload.ok) throw new ApiError(payload.error.code, payload.error.message, response.status);
    return payload.data;
  }

  private async fetch(method: string, path: string, body: object | undefined, timeoutMs: number) {
    const connection = this.resolve();
    let response: Response;
    try {
      response = await fetch(`${connection.baseUrl}${path}`, {
        method,
        headers: {
          Authorization: `Bearer ${connection.token}`,
          ...(body ? { 'Content-Type': 'application/json' } : {}),
        },
        body: body ? JSON.stringify(body) : undefined,
        signal: AbortSignal.timeout(timeoutMs),
      });
    } catch (err) {
      const e = err as Error;
      if (e.name === 'TimeoutError') {
        throw new ApiError(
          'client_timeout',
          `No answer from RapidRAW within ${Math.round(timeoutMs / 1000)} s. A change may still have been applied: check status before retrying.`,
          0,
        );
      }
      throw new ApiError(
        'not_running',
        `Cannot reach RapidRAW at ${connection.baseUrl} (${e.message}). Is RapidRAW VF (or RapidRAW Agent) running with RAPIDRAW_AGENT_API=1?`,
        0,
      );
    }
    return response;
  }

  private async failure(response: Response) {
    const payload = (await response.json().catch(() => null)) as { error?: { code: string; message: string } } | null;
    return new ApiError(
      payload?.error?.code ?? 'bad_response',
      payload?.error?.message ?? `HTTP ${response.status}`,
      response.status,
    );
  }
}
