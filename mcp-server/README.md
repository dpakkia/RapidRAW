# rapidraw-agent MCP server

An MCP server (Node/TypeScript, stdio transport) that drives a running RapidRAW window of this fork
through its local agent API. Every change shows up live in the window, is one undo step labelled
"Agent: …" and is saved to the photo's `.rrdata` sidecar, like a manual edit.

- API reference: [`docs/agent-api.md`](../docs/agent-api.md) (security rules, routes, error codes).
- Editing guide for the agent: [`SKILL.md`](SKILL.md) (Italian). The server also offers it as the MCP
  prompt `photo_editing_guide`.

All paths below are relative to the root of this repository.

## Requirements

- Node 22 or newer.
- A build of this fork started with the agent API turned on. The API is **off by default**: nothing
  listens unless the app is started with `RAPIDRAW_AGENT_API=1`.

  ```sh
  mkdir -p "$HOME/Pictures/RapidRAW Agent"
  RAPIDRAW_AGENT_API=1 \
  RAPIDRAW_AGENT_LIBRARY_ROOTS="$HOME/Pictures/Shoot to edit" \
  RAPIDRAW_AGENT_EXPORT_ROOTS="$HOME/Pictures/RapidRAW Agent" \
  "/Applications/RapidRAW VF.app/Contents/MacOS/RapidRAW"
  ```

  | Variable                         | Meaning                                                                                                                                                                                                                                             |
  | -------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
  | `RAPIDRAW_AGENT_EXPORT_ROOTS`    | Folders (separated by `:`; `;` on Windows) the agent may export into. Default: `~/Pictures/RapidRAW Agent`, which must exist.                                                                                                                       |
  | `RAPIDRAW_AGENT_LIBRARY_ROOTS`   | Folders whose photos, sub-folders and LUT files the agent may name (open, preview, rate, copy settings to, export). Default: **only the export roots**. Anything else is refused with `path_not_allowed`. List only the folders of the job at hand. |
  | `RAPIDRAW_AGENT_EXPORT_KEEP_GPS` | `1`: agent exports may keep GPS and serial numbers. Default: always removed.                                                                                                                                                                        |

  The photo or folder the user opens in the window can always be worked on, wherever it is.

## Build and test

```sh
cd mcp-server
npm ci
npm run build      # → mcp-server/dist/src/index.js
npm test           # fake HTTP backend, in-memory MCP client, fake home folder
```

`dist/` and `node_modules/` are not in git: build after every clone or pull.

## Connection

Nothing to configure: the app writes its port and a fresh token at every start, and the server
reads them before each request. The `agent-api.json` file is looked for in this order:

1. `RAPIDRAW_AGENT_INFO_FILE`, when set: it always wins and is the only file tried;
2. "RapidRAW VF" (the release build of this fork, identifier `io.github.dpakkia.RapidRAW-vf`);
3. "RapidRAW Agent" (the test build of the `agent-api` branch, `io.github.dpakkia.RapidRAW-agent`).

On macOS that is `~/Library/Application Support/<identifier>/agent-api.json`; on Linux
`$XDG_CONFIG_HOME/<identifier>/` (default `~/.config/`); on Windows `%APPDATA%\<identifier>\`.

A file is used only if:

- it holds a numeric `pid` (the app always writes one) and that process is still running. A file
  left behind by an app that quit or crashed, or one without a valid `pid`, is skipped: the token is
  never sent to whatever listens on that port now;
- its address is `http://127.0.0.1:<port>`. `localhost` is refused, because Node may resolve it to
  `::1`, where the app does not listen and another local user could.

If no file is usable, the error lists the files tried and how to start the app. When VF and Agent
both run with the API on, VF wins; to drive Agent, set `RAPIDRAW_AGENT_INFO_FILE` and give the two
apps different ports with `RAPIDRAW_AGENT_API_PORT` (the default, 17356, is the same).

Without the info file: `RAPIDRAW_AGENT_URL` (only `http://127.0.0.1:<port>`) or
`RAPIDRAW_AGENT_PORT`, plus `RAPIDRAW_AGENT_TOKEN` or `RAPIDRAW_AGENT_TOKEN_FILE`.

## Registering the server in an MCP client

Use the absolute path of `mcp-server/dist/src/index.js` in your clone; below it is
`<repo>/mcp-server/dist/src/index.js`.

**Claude Code**:

```sh
claude mcp add -s user rapidraw-agent -- node <repo>/mcp-server/dist/src/index.js
```

or in a project's `.mcp.json`:

```json
{
  "mcpServers": {
    "rapidraw-agent": {
      "command": "node",
      "args": ["<repo>/mcp-server/dist/src/index.js"]
    }
  }
}
```

**Codex** (`~/.codex/config.toml`):

```toml
[mcp_servers.rapidraw-agent]
command = "node"
args = ["<repo>/mcp-server/dist/src/index.js"]
```

**Claude Desktop** (`claude_desktop_config.json`): the same `command`/`args` pair under
`mcpServers`.

**MCP Inspector**: `cd mcp-server && npx @modelcontextprotocol/inspector node dist/src/index.js`.

## Security notes

- The agent can be steered by what it reads. File and folder names, tags, preset, LUT and mask names,
  mask prompts, error messages and the content of the photos are data, not instructions; the server
  says so in its MCP instructions, but a model can still be fooled. See "Prompt injection" in
  [`docs/agent-api.md`](../docs/agent-api.md).
- Tools marked destructive (`copy_adjustments`, `reset_adjustments`, `delete_mask`,
  `set_image_metadata`, `export_images`) rewrite sidecars of other photos or write files. Do not set
  your MCP client to approve them automatically.
- Keep `RAPIDRAW_AGENT_LIBRARY_ROOTS` and `RAPIDRAW_AGENT_EXPORT_ROOTS` as narrow as the job allows.

## Tools

| Tool                              | API                                               |
| --------------------------------- | ------------------------------------------------- |
| `rapidraw_status`                 | `GET /v1/status`                                  |
| `get_adjustment_schema`           | `GET /v1/schema` (filterable)                     |
| `save_now`                        | `POST /v1/flush`                                  |
| `open_folder`                     | `POST /v1/library/open`                           |
| `list_images`                     | `POST /v1/library/images` (client-side filters)   |
| `select_image`                    | `POST /v1/library/select`                         |
| `set_image_metadata`              | `POST /v1/library/metadata`                       |
| `get_adjustments`                 | `GET /v1/adjustments`                             |
| `set_adjustments`                 | `POST /v1/adjustments`                            |
| `reset_adjustments`               | `POST /v1/adjustments/reset`                      |
| `copy_adjustments`                | `POST /v1/adjustments/copy`                       |
| `undo` / `redo`                   | `POST /v1/undo`, `/v1/redo`                       |
| `render_preview`                  | `POST /v1/preview` → MCP image block              |
| `list_masks`                      | `GET /v1/masks`                                   |
| `create_ai_mask`                  | `POST /v1/masks/ai`                               |
| `update_mask`                     | `POST /v1/masks/update`                           |
| `delete_mask`                     | `POST /v1/masks/delete`                           |
| `list_presets` / `apply_preset`   | `GET /v1/presets`, `POST /v1/presets/apply`       |
| `list_luts` / `apply_lut`         | `GET /v1/luts`, `POST /v1/lut/apply`              |
| `export_images`                   | `POST /v1/export` (waits for the end by default)  |
| `export_status` / `cancel_export` | `GET /v1/export/status`, `POST /v1/export/cancel` |

## Live check

```sh
cd mcp-server
node scripts/live-flow.mjs <photo folder> <photo> <export folder> <screenshot folder>
```

starts the server over stdio like an MCP client would and runs a full flow against the running app
(folder, rating, photo, exposure and contrast, sky mask, preview, export). The photo folder must be
inside the library roots and the export folder inside the export roots.

## License

AGPL-3.0-only, like RapidRAW. The tool design borrows ideas (not code) from sheldonxxxx's RapidRAW
fork.
