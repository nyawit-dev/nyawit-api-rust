# gRPC in Nyawit API

Nyawit API has a native gRPC client: the schema is not compiled from
`.proto` files, but taken from the target server's *server reflection*.
The selected method is called dynamically — the request body is written
as JSON, encoded into a protobuf message according to the reflected
schema, and its response is displayed back as JSON.

## Getting started

- Create a gRPC tab from the "+" menu on the tab strip, the New menu in
  the sidebar, the command palette, or type a `grpc://host:port` URL —
  the panel switches mode. The protocol menu on the URL bar can also
  switch a tab between HTTP, WebSocket, SSE, and gRPC.
- Fill in the endpoint (`host:port`, or a full `http://`/`https://`),
  then run discovery: the application asks for the list of services and
  methods over Server Reflection and displays them for selection.
- Select a method, write the JSON body in the editor (the same editor
  as the HTTP body, themed with the application), fill in metadata if
  needed, then Call. An empty body is sent as an empty object `{}`.
- Metadata is ASCII text name/value pairs that become gRPC metadata
  headers, for example `authorization: Bearer <token>` — use an
  environment `{{variable}}` for secret values as usual.

## How it works

1. The application opens a channel to the endpoint (TLS with the
   operating system's trusted roots for `https://` or the TLS option).
2. Discovery uses the Server Reflection API `v1`: the list of services,
   then each service's descriptor, built into a schema pool.
3. A unary call encodes the JSON against the method's input message
   type, sends it, and decodes the reply against the output message
   type. There is no code generation; the message is a
   `DynamicMessage` from the reflected schema.

## Acknowledged limits

- **Unary only.** Streaming methods (client, server, or bidirectional)
  appear in the discovery list labelled `(streaming)`, but calling them
  is rejected with an explanation. Streaming support does not exist on
  this basis.
- **Reflection `v1` only.** Servers that only expose the old-named
  `v1alpha` reflection are not yet reachable.
- **Schema from the server only.** Loading `.proto` files or a manual
  descriptor set for servers without reflection is not yet supported;
  enable reflection on the server to use this feature.
- **ASCII text metadata only.** Binary metadata ending in `-bin` is not
  yet supported.
- **Default fields are not shown.** The JSON response omits fields the
  server left at their protobuf default values.
- **Standard TLS.** Verification against the operating system's trusted
  roots; there is no certificate pinning or per-request custom CA yet.

## Troubleshooting

- Discovery fails with a reflection message: make sure the server
  enables Server Reflection `v1` (in many frameworks this is a separate
  service that must be registered explicitly) and that the
  endpoint/port is correct.
- A method is visible but Call is rejected as streaming: that is the
  unary limit above, not a configuration error.
- JSON is rejected when encoding: field names must follow the protobuf
  schema (proto field names, not aliases), and enum values are written
  as their enum names.
