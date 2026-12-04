# Agent API (fork `agent-api`)

A local HTTP API that lets an AI agent (through an MCP server) drive the RapidRAW editor.
Changes go through the editor store, so they render live in the window, land in the history
(Cmd+Z undoes them) and are auto-saved to the `.rrdata` sidecar like a manual edit.

Status: minimal proof (status + exposure). Code: `src-tauri/src/integrations/agent_api/`,
`src/hooks/useAgentApiBridge.ts`.

## Turning it on

Off by default. Start the app with the environment variable set:

```sh
RAPIDRAW_AGENT_API=1 "/path/to/RapidRAW Agent.app/Contents/MacOS/rapidraw"
# optional: RAPIDRAW_AGENT_API_PORT=17356 (default)
```

Without the variable nothing listens on the port.

At every start the app writes, in its config dir (`~/Library/Application Support/<identifier>/`
on macOS, mode 0600):

- `agent-api.token`: a new random 256-bit token (hex);
- `agent-api.json`: `{ baseUrl, port, pid, tokenFile, version, apiVersion }`.

## Security

- Binds to `127.0.0.1` only.
- Every request needs `Authorization: Bearer <token>`.
- Requests with an `Origin` header (browsers) are refused with 403.
- `Host` must be `127.0.0.1:<port>` or `localhost:<port>` (DNS rebinding guard), else 403.
- No CORS headers, JSON bodies only (`Content-Type: application/json`), body limit 64 KiB.

## Routes

All responses: `{ "ok": true, "data": ... }` or `{ "ok": false, "error": { "code", "message" } }`.

### `GET /v1/status`

App version, API state and the image open in the editor (`image: null` when none).
`frontend` is `ok`, or `unreachable` when the window did not answer within 2 s.

### `POST /v1/adjustments`

```json
{ "exposure": 0.7 }
{ "delta": { "exposure": -0.3 } }
```

Exposure range -5…5 (like the slider); a delta result is clamped to that range.
Answers only after the window applied the change (timeout 5 s):
`{ path, changed, before: { exposure }, after: { exposure }, historyIndex, historyLabel }`.
The history entry is labelled `Agent: exposure = 0.7`.

| HTTP | code | when |
|---|---|---|
| 400 | `invalid_args`, `invalid_json` | unknown key, not a number, out of range |
| 401 | `unauthorized` | missing or wrong token |
| 403 | `origin_not_allowed`, `bad_host` | browser request, foreign Host |
| 409 | `no_image`, `image_not_ready` | nothing open in the editor, or still loading |
| 413 / 415 | `body_too_large` / `unsupported_media_type` | |
| 504 | `frontend_timeout` | the window did not answer within 5 s |

## Example

```sh
DIR="$HOME/Library/Application Support/io.github.dpakkia.RapidRAW-agent"
TOKEN=$(cat "$DIR/agent-api.token")
curl -s -H "Authorization: Bearer $TOKEN" http://127.0.0.1:17356/v1/status
curl -s -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -d '{"exposure":0.7}' http://127.0.0.1:17356/v1/adjustments
```

## Building the fork with its own identifier

`src-tauri/tauri.agent.conf.json` changes the identifier (`io.github.dpakkia.RapidRAW-agent`) and the
product name, so settings, caches and models stay separate from an installed RapidRAW:

```sh
npx tauri build --debug --bundles app --config src-tauri/tauri.agent.conf.json
```
