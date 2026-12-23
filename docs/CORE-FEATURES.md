# Core features: search, cookie jar, per-request network, import fidelity

## Global search & replace

Ctrl+Shift+H (or the command palette's "Search And Replace In
Collections") opens a dialog that full-text searches every loaded
collection's requests: name, URL, params, headers, body, GraphQL
variables, form fields, scripts, docs, description, tags, assertions
and saved examples. Folders never opened are searched by name and URL
through the lazy metadata index. Clicking a hit opens the request.

Replace All rewrites the editable fields across all collections and
persists exactly the changed requests (store writes, or the collection
folder's files). Saved examples are historical snapshots and auth
credentials are never rewritten by a bulk replace. Matching is
case-insensitive unless the case toggle is on.

## Cookie jar

Cookies a server sets with `Set-Cookie` are kept in a persistent jar
(`cookies.json` in the app data directory — never inside a collection,
so a session cookie is not committed to git) and sent back under
RFC 6265 domain/path/`Secure`/expiry rules. Settings → Cookies lists
the jar with its flags and expiry, deletes rows, clears it, and adds a
cookie by hand. An Insomnia export's cookie jar imports into it.

## Per-request network settings

Each request carries Bruno's `settings:` block, edited in the request
Settings tab and round-tripped in Bruno YAML and `.bru` files:

| Setting | Bruno key | Default |
| --- | --- | --- |
| Follow redirects | `followRedirects` | `true` |
| Max redirects | `maxRedirects` | `5` |
| Encode URL query | `encodeUrl` | `true` |
| Verify TLS certificate | `verifyTls` (Nyawit) | inherit app setting |
| Proxy | `proxy` (Nyawit) | inherit; `direct` bypasses |

`verifyTls`/`proxy` are written only when set, in the same `settings:`
block; Bruno ignores rows it doesn't know, and a Bruno save may drop
them. A per-request proxy overrides PAC/environment proxies; the proxy
URL may use `{{variables}}`. cURL export spells them `--location
--max-redirs`, `--insecure` and `--proxy`/`--noproxy`.
`forwardAuthorizationHeader` is read and deliberately not honoured:
credentials never travel to another host.

## Import fidelity

- **Postman**: collection/folder/request descriptions land in `docs`
  (full markdown) with the first line as the short `description`;
  saved response examples become the request's examples (with their
  `originalRequest`); `protocolProfileBehavior` maps to the redirect
  settings. All three export back. Header/parameter row descriptions
  still warn — rows have nowhere to keep them.
- **Insomnia**: workspace/folder/request descriptions likewise;
  `settingFollowRedirects`/`settingEncodeUrl` map to the network
  settings; the cookie jar imports into the persistent jar. Insomnia
  exports hold no saved response examples.
