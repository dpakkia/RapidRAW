# C2PA trust lists

Embedded with `include_str!` in `../content_credentials/reader.rs`. The reader uses them to decide
whether a Content Credentials signer is trusted. They are never downloaded at runtime.

| File | Source | Retrieved | License | Modifications |
|---|---|---|---|---|
| `C2PA-TRUST-LIST.pem` | C2PA conformance program, <https://github.com/c2pa-org/conformance-public/blob/main/trust-list/C2PA-TRUST-LIST.pem> (repository commit `c68494b595`, 2026-11-26) | 2026-12-04 | [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/), © Coalition for Content Provenance and Authenticity (C2PA); see <https://github.com/c2pa-org/conformance-public/blob/main/LICENSE> | None |
| `C2PA-TSA-TRUST-LIST.pem` | Same repository, `trust-list/C2PA-TSA-TRUST-LIST.pem` (commit `64b3f9c8eb`, 2026-11-04) | 2026-12-04 | CC BY 4.0, © C2PA (as above) | None |
| `interim-anchors.pem` | Legacy Interim Trust List published by the Content Authenticity Initiative at <https://contentcredentials.org/trust/anchors.pem> (the URL also used by `c2patool init trust --legacy`) | 2026-12-04 | No license stated by the publisher | None |
| `interim-store.cfg` | Same publisher, <https://contentcredentials.org/trust/store.cfg> (EKU configuration for the interim list) | 2026-12-04 | No license stated by the publisher | None |

SHA-256 of the files as committed:

```
62673a9e68e30f953eda65b4171e980ee111e1f12385989b1230fdfe787bfae8  C2PA-TRUST-LIST.pem
eca8347ee71e31d226e00c85b15aca356116fefe6c26ed8c0ee1f954115b1990  C2PA-TSA-TRUST-LIST.pem
db57e50b9bd4e4c786cbb91f38fd85e2af6a9d5412438a8cddcc42688df07ae5  interim-anchors.pem
1044c30a906b0c9cbe28b4a4c0002ca56a718f0ae22b9af83238543a07d0e718  interim-store.cfg
```

## Notes on the Interim Trust List

- The Interim Trust List has been frozen since 2026-01-01: no certificates are added any more. It is
  kept here because camera vendors' C2PA roots (for example Sony, Nikon, Canon, Leica and Fujifilm)
  appear only in this list, not in the official C2PA trust list.
- As of 2026-12-05 the original URLs redirect to `c2pa.org`, which returns 404. The copy here is the
  last version that was published.
- The publisher states no license. The files contain only public CA certificates (public keys)
  and a list of extended key usage OIDs, which are factual data and are usually redistributed
  freely. Even so, whether they can be redistributed should be confirmed before a public release, or
  the files should be replaced with a user-supplied list.
