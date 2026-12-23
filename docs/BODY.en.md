# Request body

The body types are Postman's, with Postman's names, in Postman's menu
order. Pick one in the request's **Body** tab:

| Body type | Sends | `Content-Type` |
| --- | --- | --- |
| `none` | No body | — |
| `form-data` | Text and file fields mixed in one multipart request | `multipart/form-data` |
| `x-www-form-urlencoded` | Text key-values only | `application/x-www-form-urlencoded` |
| `raw` | Raw text: JSON, XML, text, HTML or JavaScript | follows the choice (below) |
| `binary` | One file as the whole body, streamed from disk | the file's MIME type, or `application/octet-stream` |
| `GraphQL` | A query and variables as JSON | `application/json` |

`{{variable}}` expansion from the active environment works in form
fields, the raw body, and the GraphQL query and variables, the same as
in the URL, params, headers and auth fields. Hover any `{{variable}}`
to see and edit its value. Every body editor is the
nyawit-editor-components editor in the app theme, with syntax
highlighting for the body's language.

## none

No body is sent. This is the default for a new request.

## form-data

`multipart/form-data` with text and file fields mixed in one request,
as in Postman. Each row is a key with either a text value or a picked
file; rows can be disabled without deleting them, and a disabled row
is not sent. A file field streams from its path at send time — the
bytes never enter memory whole, and never enter the saved request
file — so a giant upload needs only a small buffer, with progress and
cancel. Where the server supports it, an interrupted upload resumes
with tus.

## x-www-form-urlencoded

`application/x-www-form-urlencoded`: text key-values only, URL-encoded
on send. Rows can be disabled the same way as form-data. Use this for
classic HTML-form style endpoints and OAuth token calls; use
form-data when a file has to ride along.

## raw

Raw text in one of Postman's five choices, which is also the
`Content-Type` it sends:

| Choice | `Content-Type` |
| --- | --- |
| JSON | `application/json` |
| XML | `application/xml` |
| Text | `text/plain` |
| HTML | `text/html` |
| JavaScript | `application/javascript` |

The editor highlights the chosen language. Raw JSON may carry `//` and
`/* */` comments while you write it: they are stripped before
sending, as Postman sends it, so the server receives plain JSON.
Comment markers inside strings are data, not comments, and survive;
the whitespace a comment occupied stays, so line and column positions
in a server's error still point at the text you typed. The saved
request keeps your comments — only the wire copy loses them.

## binary

One file as the whole body. Pick the file and it streams from disk in
small reused chunks, so even a 100 GB upload needs little RAM, with
progress, cancel, an incremental checksum, and tus resume where the
server supports it. The `Content-Type` is the file's MIME type, or
`application/octet-stream` when none is known, unless a header row
names one. A small file picked the old way can also be carried inline
in the request; both read back as the same `binary` type, and which
storage the request holds decides how it sends.

## GraphQL

Separate **Query** and **Variables** panes split by a draggable
divider. The query is your GraphQL document (`query`, `mutation`, or a
named operation); Variables is a JSON object of variable values. They
are sent together as one `application/json` body. `{{environment}}`
expansion works in both panes.

Write a `subscription { … }` operation instead and hit **Subscribe**:
it runs over WebSocket against the same endpoint (`http(s)://` becomes
`ws(s)://`), speaking the modern `graphql-ws` or the legacy Apollo
`subscriptions-transport-ws` dialect (toggle beside the button).
Enabled header rows ride the handshake — an `Authorization` row also
goes in the `connection_init` payload — payloads stream into a feed
under the variables editor, and a dropped socket reconnects with
backoff (1 s doubling to 30 s, 10 attempts) until you hit **Stop**.
The GraphQL schema explorer (command palette → **Developer Tools**)
browses types and fields from the active tab's fetched schema or a
pasted introspection response and inserts a starter selection into the
query.

## Import and export

Postman collections import with their bodies intact — text and XML raw
bodies, URL-encoded and form-data bodies with file fields, and
disabled rows — and a collection exports back as Postman v2.1. cURL
import and export carry the body too (`-d`, `--data-raw`); anything
that cannot be imported, such as a `-d @file` body,
is listed in a note rather than dropped.
