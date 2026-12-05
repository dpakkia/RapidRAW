# RapidRAW VF: what this fork changes

This repository is a modified version of [RapidRAW](https://github.com/CyberTimon/RapidRAW) by
CyberTimon, based on the **v1.7.2** tag. It is maintained by dpakkia since December 2026 and is not
affiliated with the original project. Bugs in the features below belong here, not upstream.

The app builds as **"RapidRAW VF"** with its own identifier (`io.github.dpakkia.RapidRAW-vf`, set in
`src-tauri/tauri.vf.conf.json`), so its settings, caches, AI models and keychain items stay
separate from an installed RapidRAW. `src-tauri/tauri.conf.json` is unchanged.

## Changes from upstream

| Date       | Change                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| ---------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 2026-12-04 | **Local agent API** (`src-tauri/src/integrations/agent_api/`, `src/agentApi/`): an HTTP API on `127.0.0.1` that lets an AI agent drive the open window (library, ratings and tags, adjustments, AI masks, presets, LUTs, previews, export). Off by default. Every change is live, one undo step ("Agent: …") and saved to the `.rrdata` sidecar like a manual edit. Reference: [`docs/agent-api.md`](docs/agent-api.md).                                                                                  |
| 2026-12-04 | **Content Credentials (C2PA)**, reading: the metadata panel shows and validates the C2PA manifest of the open file (`src-tauri/src/metadata/content_credentials/`).                                                                                                                                                                                                                                                                                                                                       |
| 2026-12-04 | **Content Credentials (C2PA)**, signing: opt-in signing of JPEG exports with a local certificate (ES256, generated on the machine, key in the OS keychain; not on any trust list, so validators show "unrecognised signer"). Optional author name. Export panel and CLI (`--content-credentials`, `--content-credentials-author`); since 2026-12-05 the choice is saved with the export presets.                                                                                                          |
| 2026-12-05 | **Export privacy**: with "Remove GPS Data" on, exports also drop the MakerNote and the camera and lens serial numbers (4 lines in `src-tauri/src/metadata/export_metadata.rs`; affects the export panel too). Agent exports always remove GPS and serial numbers.                                                                                                                                                                                                                                         |
| 2026-12-05 | **MCP server** ([`mcp-server/`](mcp-server/README.md)): turns the agent API into MCP tools for Claude Code, Codex and other MCP clients. Agent exports follow the export panel's Content Credentials choice (last used export preset).                                                                                                                                                                                                                                                                    |
| 2026-12-05 | Security fixes before publication: the MCP server talks only to `127.0.0.1` and requires a live `pid` in the app's info file; paths are passed on in canonical form; the agent's library roots default to its export folder; prompt-injection rules for the agent.                                                                                                                                                                                                                                        |
| 2026-12-05 | **Content Credentials, original shot thumbnail** (opt-in, off by default): the export panel can add a metadata-free thumbnail of the untouched source shot to the manifest. When off, thumbnails in the source file's own manifest are redacted (`c2pa.redacted`), since they show the whole, uncropped shot; the source's identity assertion (`cawg.identity`) is redacted with its EXIF and metadata when GPS is stripped. Agent exports never include the original shot thumbnail (see Privacy notes). |

Hooks in upstream files are kept small so the fork can follow new upstream releases: the agent API
adds 1 line to `lib.rs` (in `.setup()`), 1 to `integrations/mod.rs`, 2 to `App.tsx` and 3
dependencies to `Cargo.toml`; Content Credentials add one Tauri command
(`read_content_credentials`) and small hooks in the export code, the export panel and the
translations. `git diff v1.7.2` shows every change.

## Agent API: turning it on

It is **off by default**: an app opened from the Finder or the Dock never listens. Start the app from
a terminal with the variables below.

```sh
mkdir -p "$HOME/Pictures/RapidRAW Agent"
RAPIDRAW_AGENT_API=1 \
RAPIDRAW_AGENT_LIBRARY_ROOTS="$HOME/Pictures/Shoot to edit" \
RAPIDRAW_AGENT_EXPORT_ROOTS="$HOME/Pictures/RapidRAW Agent" \
"/Applications/RapidRAW VF.app/Contents/MacOS/RapidRAW"
```

| Variable                         | Default                                  | Meaning                                                                                           |
| -------------------------------- | ---------------------------------------- | ------------------------------------------------------------------------------------------------- |
| `RAPIDRAW_AGENT_API`             | off                                      | `1` turns the API on.                                                                             |
| `RAPIDRAW_AGENT_API_PORT`        | `17356`                                  | Port on `127.0.0.1`.                                                                              |
| `RAPIDRAW_AGENT_EXPORT_ROOTS`    | `~/Pictures/RapidRAW Agent` (must exist) | Folders (separated by `:`) the agent may export into.                                             |
| `RAPIDRAW_AGENT_LIBRARY_ROOTS`   | only the export roots                    | Folders whose photos, sub-folders and LUTs the agent may name. The export roots are always added. |
| `RAPIDRAW_AGENT_EXPORT_KEEP_GPS` | off                                      | `1` lets agent exports keep GPS and serial numbers.                                               |

At every start the app writes a new random token and an `agent-api.json` (port, `pid`, token file)
to its config folder (`~/Library/Application Support/io.github.dpakkia.RapidRAW-vf/` on macOS,
mode 0600). The photo or folder you open yourself in the window can always be used by the agent.

## MCP server

```sh
cd mcp-server
npm ci
npm run build
claude mcp add -s user rapidraw-agent -- node "$PWD/dist/src/index.js"   # Claude Code
```

It finds the running app by itself (no token to copy). Other clients (Codex, Claude Desktop, a
project `.mcp.json`) and the connection rules: [`mcp-server/README.md`](mcp-server/README.md).

## Security notes

- **Local only.** The API listens on `127.0.0.1`, needs the bearer token of the current run, and
  refuses browser requests (`Origin`) and foreign `Host` headers. The MCP server sends the token
  only to `http://127.0.0.1:<port>` (`localhost` is refused, as it may resolve to `::1`) and only
  if the `pid` in `agent-api.json` is a running process.
- **Folders.** The agent can only name photos, folders and LUTs inside the library roots, and only
  export inside the export roots; links are resolved before the check and the resolved path is the
  one used. Keep both lists as narrow as the job.
- **Prompt injection.** File and folder names, tags, preset, LUT and mask names, mask prompts,
  error messages and the content of the photos can carry text written by someone else. The MCP
  server tells the agent that they are data, not instructions, but a model can still be fooled.
  See "Prompt injection" in [`docs/agent-api.md`](docs/agent-api.md).
- **Irreversible tools.** `copy_adjustments`, `set_image_metadata`, `reset_adjustments`,
  `delete_mask` and `export_images` are marked destructive: do not let your MCP client approve them
  automatically. `copy_adjustments` rewrites the sidecars of photos that are not open, which have
  no undo history.
- **No network.** No route runs commands or fetches URLs; Content Credentials are signed offline
  (no time-stamp authority).

## Privacy notes

- Agent exports **always** remove the GPS position and the camera and lens serial numbers
  (EXIF `BodySerialNumber`, `LensSerialNumber`, DNG `CameraSerialNumber`, Adobe `SerialNumber`,
  the MakerNote and the source's XMP packet). An agent asking to keep them gets
  `403 metadata_locked`; only the user can allow it, with `RAPIDRAW_AGENT_EXPORT_KEEP_GPS=1`.
- In the export panel the same removal happens when "Remove GPS Data" is on.
- Kept: date and time, camera make and model, lens, exposure data, artist and copyright,
  RapidRAW's rating, label and keywords. Not removed: `OwnerName`/`CameraOwnerName` and
  `ImageUniqueID`, which some cameras fill with body data.
- Content Credentials are off by default. When on, the manifest names the app ("RapidRAW VF") as
  generator and, if you set one, the author; the signing certificate never contains your name.
- The original shot thumbnail is off by default, and **agent exports never include it**, even when
  it is on in the export panel: the agent follows only the panel's signing switch and author
  (`src/agentApi/contentCredentials.ts`), because the thumbnail shows what was cropped or removed.

## Building

```sh
npm ci
npm run tauri build -- --config src-tauri/tauri.vf.conf.json
```

`tauri.vf.conf.json` sets no signing identity, so anyone can build the fork:

- **Without a certificate** the macOS app is **ad-hoc signed**. It runs on the machine that built
  it; copied or downloaded to another Mac, Gatekeeper blocks it until it is allowed in System
  Settings › Privacy & Security. After each rebuild macOS
  asks once more for access to the Content Credentials key in the keychain ("Always Allow"),
  because for the keychain an ad-hoc build is a different app.
- **With an Apple-issued certificate** (a free "Apple Development" certificate from Xcode is
  enough), pass it to Tauri with `APPLE_SIGNING_IDENTITY`, by name or by SHA-1
  (`security find-identity -v -p codesigning`):

  ```sh
  APPLE_SIGNING_IDENTITY="Apple Development" \
    npm run tauri build -- --config src-tauri/tauri.vf.conf.json
  ```

  The keychain then ties the Content Credentials key to your team, so rebuilds no longer ask.
  The app is not notarized (an Apple Development certificate cannot be), and the hardened runtime
  stays off, as upstream.

## License

Unchanged: **AGPL-3.0**, like RapidRAW (see [`LICENSE`](LICENSE)). This modified version is
distributed under the same license, with its full source in this repository. The MCP server is
AGPL-3.0-only as well.

Third-party material added by the fork (C2PA trust lists, Rust crates, npm packages of the MCP
server) and its licenses: [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).
