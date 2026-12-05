# Third-party notices (RapidRAW VF fork)

This file lists the third-party material that **this fork adds** to RapidRAW v1.7.2. Everything
RapidRAW itself ships with is covered by the upstream project; see [`LICENSE`](LICENSE) and the
upstream repository. The fork's own code is AGPL-3.0, like RapidRAW (see [`FORK.md`](FORK.md)).

## C2PA trust lists

Embedded in the app with `include_str!` (`src-tauri/src/metadata/content_credentials/reader.rs`)
and used only to decide whether the signer of a Content Credentials manifest is trusted. They are
never downloaded at runtime. Details and SHA-256 hashes:
[`src-tauri/src/metadata/c2pa_trust/README.md`](src-tauri/src/metadata/c2pa_trust/README.md).

### C2PA Trust List and C2PA TSA Trust List

| File (in `src-tauri/src/metadata/c2pa_trust/`) | Source                                                                                                                                     | Retrieved  |
| ---------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------ | ---------- |
| `C2PA-TRUST-LIST.pem`                          | <https://github.com/c2pa-org/conformance-public/blob/main/trust-list/C2PA-TRUST-LIST.pem> (repository commit `c68494b595`, 2026-11-26)     | 2026-12-04 |
| `C2PA-TSA-TRUST-LIST.pem`                      | <https://github.com/c2pa-org/conformance-public/blob/main/trust-list/C2PA-TSA-TRUST-LIST.pem> (repository commit `64b3f9c8eb`, 2026-11-04) | 2026-12-04 |

© Coalition for Content Provenance and Authenticity (C2PA). Licensed under
[Creative Commons Attribution 4.0 International (CC BY 4.0)](https://creativecommons.org/licenses/by/4.0/);
see <https://github.com/c2pa-org/conformance-public/blob/main/LICENSE>. **Not modified**: the files
are redistributed exactly as published.

<!-- Interim Trust List: self-contained section, can be removed together with the two files. -->

### Interim Trust List (Content Authenticity Initiative)

| File (in `src-tauri/src/metadata/c2pa_trust/`) | Source                                                                                                   | Retrieved  |
| ---------------------------------------------- | -------------------------------------------------------------------------------------------------------- | ---------- |
| `interim-anchors.pem`                          | <https://contentcredentials.org/trust/anchors.pem> (the URL also used by `c2patool init trust --legacy`) | 2026-12-04 |
| `interim-store.cfg`                            | <https://contentcredentials.org/trust/store.cfg> (EKU configuration for the interim list)                | 2026-12-04 |

Legacy Interim Trust List published by the Content Authenticity Initiative. **Not modified.**

No license is stated by the publisher. The files contain only public CA certificates (public keys)
and a list of extended key usage OIDs, which are factual data. The list has been frozen since
2026-01-01; it is kept because camera vendors' C2PA roots (for example Sony, Nikon, Canon, Leica and
Fujifilm) appear only in this list. As of 2026-12-05 the original URLs redirect to `c2pa.org`,
which returns 404; the copy here is the last version that was published.

<!-- End of the Interim Trust List section. -->

## Rust crates added by the fork

Direct dependencies added to `src-tauri/Cargo.toml` (versions from `Cargo.lock`):

| Crate            | Version | License           | Used for                                            | Source                                   |
| ---------------- | ------- | ----------------- | --------------------------------------------------- | ---------------------------------------- |
| `c2pa`           | 0.92.5  | MIT OR Apache-2.0 | reading, validating and signing Content Credentials | <https://github.com/contentauth/c2pa-rs> |
| `rcgen`          | 0.14.10 | MIT OR Apache-2.0 | the local C2PA signing certificate                  | <https://github.com/rustls/rcgen>        |
| `hyper`          | 1.11.0  | MIT               | the agent API's HTTP server on `127.0.0.1`          | <https://github.com/hyperium/hyper>      |
| `hyper-util`     | 0.1.20  | MIT               | the agent API's HTTP server                         | <https://github.com/hyperium/hyper-util> |
| `http-body-util` | 0.1.5   | MIT               | the agent API's HTTP server                         | <https://github.com/hyperium/http-body>  |

`hyper`, `hyper-util` and `http-body-util` were already in upstream's `Cargo.lock` (through other
dependencies); the fork uses them directly. Through these crates (mostly `c2pa`) 122 more crates
enter `Cargo.lock`, all under permissive licenses: MIT, Apache-2.0, BSD-3-Clause or Zlib, most of
them dual MIT/Apache-2.0. `cargo metadata` in `src-tauri/` lists each one with its license.

## npm packages added by the fork

The app's `package.json` is unchanged. The MCP server ([`mcp-server/`](mcp-server/README.md)) is a
separate Node package with its own lock file:

| Package                     | Version | License | Source                                                   |
| --------------------------- | ------- | ------- | -------------------------------------------------------- |
| `@modelcontextprotocol/sdk` | 1.32.2  | MIT     | <https://github.com/modelcontextprotocol/typescript-sdk> |
| `zod`                       | 4.6.7   | MIT     | <https://github.com/colinhacks/zod>                      |

With their dependencies, 95 runtime packages are installed: MIT, ISC, BSD-2-Clause and
BSD-3-Clause. Development only: `typescript` (Apache-2.0) and `@types/node` (MIT).
