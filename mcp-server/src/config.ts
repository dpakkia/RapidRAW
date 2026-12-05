// Where the RapidRAW Agent API listens and which token it expects.
//
// Order: RAPIDRAW_AGENT_URL + RAPIDRAW_AGENT_TOKEN (or RAPIDRAW_AGENT_TOKEN_FILE) from the
// environment, else the `agent-api.json` the app writes at every start. That file is
// RAPIDRAW_AGENT_INFO_FILE when set (and nothing else is tried); otherwise the first usable one of
// "RapidRAW VF" (the daily build, `vf-release`) and "RapidRAW Agent" (the `agent-api` test build).
// The token changes at every app start, so the connection is resolved again before each request.

import { existsSync, readFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { join } from 'node:path';

/** Daily build ("RapidRAW VF", branch `vf-release`): tried first. */
export const VF_APP_IDENTIFIER = 'io.github.dpakkia.RapidRAW-vf';
/** Test build ("RapidRAW Agent", branch `agent-api`): fallback. */
export const AGENT_APP_IDENTIFIER = 'io.github.dpakkia.RapidRAW-agent';
/** Identifiers whose `agent-api.json` is looked for, in order of preference. */
export const APP_IDENTIFIERS = [VF_APP_IDENTIFIER, AGENT_APP_IDENTIFIER] as const;
export const DEFAULT_PORT = 17356;

export interface Connection {
  baseUrl: string;
  token: string;
  source: string;
}

export class ConfigError extends Error {}

export interface Platform {
  platform?: NodeJS.Platform;
  home?: string;
}

/** `agent-api.json` in the config dir of the app with this identifier. */
export function infoFileFor(
  identifier: string,
  platform: NodeJS.Platform = process.platform,
  home: string = homedir(),
  env: NodeJS.ProcessEnv = process.env,
): string {
  if (platform === 'darwin') return join(home, 'Library', 'Application Support', identifier, 'agent-api.json');
  if (platform === 'win32') {
    return join(env.APPDATA ?? join(home, 'AppData', 'Roaming'), identifier, 'agent-api.json');
  }
  return join(env.XDG_CONFIG_HOME ?? join(home, '.config'), identifier, 'agent-api.json');
}

/** Info files tried when RAPIDRAW_AGENT_INFO_FILE is not set: RapidRAW VF first, then RapidRAW Agent. */
export function defaultInfoFiles(
  platform: NodeJS.Platform = process.platform,
  home: string = homedir(),
  env: NodeJS.ProcessEnv = process.env,
): string[] {
  return APP_IDENTIFIERS.map((identifier) => infoFileFor(identifier, platform, home, env));
}

/**
 * Only `http://127.0.0.1:<port>`: the token must never leave the machine. `localhost` is refused on
 * purpose: Node may resolve it to `::1`, where the app does not listen and another local user could.
 */
export function checkLoopback(url: string): string {
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    throw new ConfigError(`Invalid agent API URL: ${url}`);
  }
  if (parsed.protocol !== 'http:' || parsed.hostname !== '127.0.0.1' || parsed.username || parsed.password) {
    throw new ConfigError(`The agent API URL must be http://127.0.0.1:<port> (got ${url}).`);
  }
  return `${parsed.protocol}//${parsed.host}`;
}

/** False when no process has this pid (the app wrote the info file, then quit or crashed). */
export function processAlive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch (err) {
    // EPERM: the process exists but belongs to another user.
    return (err as NodeJS.ErrnoException).code === 'EPERM';
  }
}

const readToken = (file: string) => {
  try {
    return readFileSync(file, 'utf8').trim();
  } catch (err) {
    throw new ConfigError(`Cannot read the agent API token at ${file}: ${(err as Error).message}`);
  }
};

type Info = { baseUrl?: string; port?: number; tokenFile?: string; pid?: unknown };

/** A real process id: a positive integer (0 and negative values address process groups in `kill`). */
const validPid = (pid: unknown): pid is number => typeof pid === 'number' && Number.isSafeInteger(pid) && pid > 0;

const readInfo = (file: string): Info | undefined => {
  try {
    return JSON.parse(readFileSync(file, 'utf8'));
  } catch {
    return undefined;
  }
};

const START_HINT =
  'Start RapidRAW VF (or RapidRAW Agent) with RAPIDRAW_AGENT_API=1, or set RAPIDRAW_AGENT_INFO_FILE, ' +
  'or RAPIDRAW_AGENT_URL and RAPIDRAW_AGENT_TOKEN.';

export function resolveConnection(
  env: NodeJS.ProcessEnv = process.env,
  isAlive: (pid: number) => boolean = processAlive,
  { platform = process.platform, home = homedir() }: Platform = {},
): Connection {
  if (env.RAPIDRAW_AGENT_URL || env.RAPIDRAW_AGENT_PORT) {
    const baseUrl = checkLoopback(env.RAPIDRAW_AGENT_URL ?? `http://127.0.0.1:${env.RAPIDRAW_AGENT_PORT}`);
    const token =
      env.RAPIDRAW_AGENT_TOKEN ?? (env.RAPIDRAW_AGENT_TOKEN_FILE && readToken(env.RAPIDRAW_AGENT_TOKEN_FILE));
    if (token) return { baseUrl, token, source: 'environment' };
  }

  // RAPIDRAW_AGENT_INFO_FILE always wins and is the only file tried; otherwise VF, then Agent.
  const candidates = env.RAPIDRAW_AGENT_INFO_FILE
    ? [env.RAPIDRAW_AGENT_INFO_FILE]
    : defaultInfoFiles(platform, home, env);
  const stale: string[] = [];
  let infoFile: string | undefined;
  let info: Info | undefined;
  for (const file of candidates) {
    if (!existsSync(file)) continue;
    const parsed = readInfo(file);
    if (!parsed) {
      stale.push(`${file} (unreadable)`);
      continue;
    }
    // The app always writes its pid. Without one there is no way to tell a live app from a file left
    // behind (or written by something else), so the file is not used.
    if (!validPid(parsed.pid)) {
      stale.push(`${file} (no valid pid)`);
      continue;
    }
    // A file left by a run that has ended: whatever listens on that port now is not RapidRAW, so
    // never send it the token nor trust its answers. Try the next app instead.
    if (!isAlive(parsed.pid)) {
      stale.push(`${file} (from process ${parsed.pid}, which has ended)`);
      continue;
    }
    infoFile = file;
    info = parsed;
    break;
  }

  if (!infoFile || !info) {
    if (stale.length) {
      throw new ConfigError(`RapidRAW is not running with the agent API: ${stale.join('; ')}. ${START_HINT}`);
    }
    throw new ConfigError(
      `RapidRAW is not running with the agent API (no agent-api.json; tried ${candidates.join(', ')}). ${START_HINT}`,
    );
  }

  const baseUrl = checkLoopback(
    env.RAPIDRAW_AGENT_URL ?? info.baseUrl ?? `http://127.0.0.1:${info.port ?? DEFAULT_PORT}`,
  );
  const token = env.RAPIDRAW_AGENT_TOKEN ?? readToken(env.RAPIDRAW_AGENT_TOKEN_FILE ?? info.tokenFile ?? '');
  return { baseUrl, token, source: infoFile };
}
