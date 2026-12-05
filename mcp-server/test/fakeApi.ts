// A fake RapidRAW agent API over real HTTP, for the MCP server tests.
import { createServer, IncomingMessage, Server } from 'node:http';
import { AddressInfo } from 'node:net';

import type { Json } from '../src/client.js';

export interface Call {
  method: string;
  path: string;
  body: Json;
  headers: IncomingMessage['headers'];
}

export type Handler = (call: Call) => { status?: number; json?: unknown; jpeg?: Buffer; delayMs?: number } | undefined;

// A 1×1 JPEG.
export const TINY_JPEG = Buffer.from(
  '/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAgGBgcGBQgHBwcJCQgKDBQNDAsLDBkSEw8UHRofHh0aHBwgJC4nICIsIxwcKDcpLDAxNDQ0Hyc5PTgyPC4zNDL/wAALCAABAAEBAREA/8QAFAABAAAAAAAAAAAAAAAAAAAACf/EABQQAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQEAAD8AKp//2Q==',
  'base64',
);

export class FakeApi {
  calls: Call[] = [];
  token = 'test-token';
  handler: Handler = () => undefined;
  private server!: Server;
  port = 0;

  async start() {
    this.server = createServer(async (req, res) => {
      const chunks: Buffer[] = [];
      for await (const chunk of req) chunks.push(chunk as Buffer);
      const raw = Buffer.concat(chunks).toString('utf8');
      const call: Call = {
        method: req.method ?? '',
        path: req.url ?? '',
        body: raw ? JSON.parse(raw) : undefined,
        headers: req.headers,
      };
      this.calls.push(call);
      if (req.headers.authorization !== `Bearer ${this.token}`) {
        res.writeHead(401, { 'content-type': 'application/json' });
        res.end(
          JSON.stringify({ ok: false, error: { code: 'unauthorized', message: 'Missing or wrong bearer token.' } }),
        );
        return;
      }
      const answer = this.handler(call) ?? { json: { echo: call.body ?? null, path: call.path } };
      if (answer.delayMs) await new Promise((r) => setTimeout(r, answer.delayMs));
      if (answer.jpeg) {
        res.writeHead(200, {
          'content-type': 'image/jpeg',
          'x-image-width': '1',
          'x-image-height': '1',
          'x-image-path': '/photos/a.jpg',
        });
        res.end(answer.jpeg);
        return;
      }
      const status = answer.status ?? 200;
      res.writeHead(status, { 'content-type': 'application/json' });
      res.end(JSON.stringify(status === 200 ? { ok: true, data: answer.json } : { ok: false, error: answer.json }));
    });
    await new Promise<void>((resolve) => this.server.listen(0, '127.0.0.1', resolve));
    this.port = (this.server.address() as AddressInfo).port;
    return this;
  }

  get baseUrl() {
    return `http://127.0.0.1:${this.port}`;
  }

  last(path: string) {
    return [...this.calls].reverse().find((c) => c.path === path);
  }

  async stop() {
    await new Promise<void>((resolve) => this.server.close(() => resolve()));
  }
}
