# Chain, favourites/pins/tags, bulk edit, and faker

The **Chain** panel in the Collections header opens four tabs in one
dialog.

## Requests: favourites, pins, tag filter

- Search by name, URL, or tag; filter by one tag through a chip or the
  tag column; restrict to favourites only and/or pins only.
- Pinned requests appear at the very top, then favourites, then name
  order.
- Favourites, pins, and the chain are local application session data.
  They are not written to Bruno/OpenCollection collection files, so file
  interoperability does not change and there is no Nyawit-specific field
  in the project.
- Tick requests for bulk edit or to add several requests to the chain at
  once (the order follows the filtered list).

## Chain: visual request chaining

1. Add requests from the Request tab (`+ Chain` or selected at once).
2. Reorder with the ↑/↓ buttons, enable/disable per step.
3. Fill in the optional extraction per step: the variable name and its
   source — a JSON path (`$.data.token`, `$.items[0].id`),
   `header:X-Request-Id`, or `$status`.
4. Run it. Steps run in sequence; extracted values are available as
   `{{variable}}` in the next steps and override the environment. Each
   step still uses its collection-scoped environment and the
   global/request scripts just like a normal send.
5. An extraction that is not found or a transport error stops the
   chain. Per-step results are shown; secret variable values
   (token/password/secret/etc.) are shown masked, the original values
   still flow to the next steps.

Limits: one active chain per session (there are no multiple named
chains yet), and the supported JSON path is the `$.a.b[0].c` subset —
not full JSONPath (filter/wildcard).

## Bulk editing requests

For the selected requests, in one application:

- add/remove tags (separate with commas),
- upsert headers (case-insensitive) and/or remove headers,
- replace URL text literally (e.g. old host → new host),
- change the method (empty = unchanged).

Empty fields change nothing and applying the same edit twice does not
duplicate tags/headers. Changes are saved to the store and the
collection folder files. Clean open tabs follow the result; tabs with
unsaved edits stay dirty and are not overwritten.

## Dynamic variables and faker

Tokens are generated fresh at every reference and win over an
environment of the same name, in the URL, params, headers, auth, body,
form, and GraphQL. Besides `$guid`, `$uuid`, `$timestamp`,
`$timestampMs`, `$randomInt`, and `$randomString`, there are
`$isoTimestamp`, `$randomBoolean`, `$randomFirstName`,
`$randomLastName`, `$randomFullName`, `$randomEmail`,
`$randomUserName`, `$randomPhoneNumber`, `$randomCity`,
`$randomCountry`, `$randomCompanyName`, `$randomJobTitle`,
`$randomWord`, `$randomLoremSentence`, `$randomIP`, `$randomUrl`,
`$randomColor`, `$randomPrice`, `$randomDate`, `$randomHex`, plus the
aliases `$faker.name`, `$faker.email`, `$faker.phone`, `$faker.city`,
`$faker.company`, `$faker.word`, and `$faker.sentence`. The sample data
has an Indonesian flavour and emails are always `@example.com`. The
Faker tab shows a preview and inserts a token into the active tab's
URL.
