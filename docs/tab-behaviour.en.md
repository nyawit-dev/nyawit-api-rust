# Tab & pane behaviour — mapping Bruno / Postman → Nyawit API

This document is the result of a thorough analysis of tab behaviour in
Bruno and Postman, the decisions for mapping it onto Nyawit API, and
the rules that must stay consistent across every entry path (sidebar
click, context menu, shortcut, overflow menu, session restore). The
core rule in one sentence:

> **Clicking a request in the sidebar always opens its tab or focuses
> the tab that is already open. There is no state in which that click
> does nothing.**

## 1. Reference analysis

### Postman

- Clicking a request in the sidebar opens a *preview tab* that
  replaces the previous preview tab if it is not busy (not dirty, not
  being edited). A dirty/busy tab is not disturbed: the next click
  opens a new tab.
- The **"Always open request in new tab"** setting turns preview off:
  every click opens a new tab.
- Right-click a request → **Open in New Tab**; `Ctrl+Shift+click` and
  double-click in the sidebar also open a new tab.
- Closing a dirty tab raises a save prompt (Save / Don't Save /
  Cancel).
- Tab menu: Duplicate, Close, Close All but Current, Close All,
  Force Close (close without a prompt).
- Tabs can be dragged to reorder.
- A **recently closed** dropdown reopens closed tabs.
- `Ctrl+T` new tab, `Ctrl+W` close the active tab.

### Bruno

- Clicking a request calls `addTab`/`focusTab`: already open → focus
  that tab; not open yet → the tab is added and focused. There is no
  preview tab, and no tab is silently replaced.
- Tab context menu: New Tab, Clone Tab, Close Tab, Close Tabs to the
  Left, Close Tabs to the Right, Close All Tabs, Close Saved Tabs.
- Closing many tabs at once: unsaved tabs are auto-saved first before
  the batch close (no per-tab prompt).
- Special pages (e.g. settings/collection page) are hidden when a tab
  is added or focused — the user always lands on the request.
- An example tab opens its own read-only tab, one per example.

### Request/response panes (Bruno & Postman)

- Neither Bruno nor Postman has an eye icon for hiding a pane. Panes
  are closed/opened by **dragging the divider all the way to the
  edge**, and the split orientation is changed with the **standard
  split-layout icon** (vertical/horizontal two-pane in Postman, a
  layout toggle in Bruno).

## 2. Mapping decisions for Nyawit

The base model chosen is **Bruno** (click = open/focus, no preview tab
replacing another tab), plus the Postman completeness that does not
conflict with it. Why Postman's preview tab was rejected: a silently
replaced tab is a source of "tab lost / cannot be reopened" bugs, and
Nyawit's data model follows Bruno anyway.

| Behaviour | Bruno | Postman | Nyawit (implemented) |
|---|---|---|---|
| Sidebar click, not open yet | add tab + focus | preview tab | add tab + focus |
| Sidebar click, already open | focus that tab | focus / replace preview | focus that tab (no duplicate) |
| Sidebar click, dirty tab open | focus, dirty intact | dirty tab undisturbed | focus, dirty intact, never replaced |
| Close a tab, then click the same request | reopen | reopen | **reopen — always** (message-level regression test) |
| Sidebar right-click | context menu | Open in New Tab | context menu with **Open** + **Open in New Tab** at the top |
| `Ctrl+Shift+click` sidebar | — | new tab | new tab (a second copy, same `saved_as`) |
| Sidebar double-click | open/focus | new tab | **new tab (the Postman way)**. Not rename — rename is only the context menu / rename shortcut |
| Always open in new tab | — | setting | setting in Settings → General, off by default |
| Close the active tab | neighbouring tab activates | same | the tab to the right becomes active; at the right end, the tab to the left |
| Close an inactive tab | active unchanged | same | active unchanged |
| Close the last tab | empty/start tab | same | back to Start (one hidden pristine tab) |
| Close a dirty tab | prompt/auto-save | Save prompt | Save / Don't Save / Cancel prompt |
| Close others/right/left/all/saved | all present | others/all | all present; pinned survive except Close All/Saved* |
| Batch close with dirty tabs | auto-save first | prompt | **sequential prompt per dirty tab** (nothing is silently discarded, no silent auto-save) |
| Pinned | — (browser-style) | — | pinned group on the left; duplicating a pinned tab makes an unpinned draft **after** the pinned block |
| Duplicate tab | Clone Tab | Duplicate | a new draft without `saved_as` (saving asks where), active |
| Reopen closed | — | recently closed dropdown | `Ctrl+Shift+T` + a recently-closed list in the overflow menu; reopening one that is open again = focus, not an identity duplicate |
| Drag to reorder tabs | yes | yes | Move left/right in the context menu + overflow (no strip drag yet; see §5) |
| Tab overflow | scroll | scroll + menu | horizontally scrolling strip, edge fade, chevron menu holding every tab + recently closed + active-tab actions |
| Tab context menu (right-click a tab) | yes | yes | yes: pin, duplicate, move, close, close others/left/right/all/saved, reopen, new tab |
| `Ctrl+T` / `Ctrl+W` | yes | yes | yes (rebindable in Settings → Shortcuts) |
| Session restore | tabs restored | tabs restored | tabs + order + pinned + active tab restored; recently-closed is not restored |
| Example | its own read-only tab | — | same; click again to focus, close then click to reopen |
| Special page when opening a tab | hidden | — | the environment editor closes when navigating to a request |
| Close/open a pane | drag divider to the edge | drag divider + layout icon | **drag divider to the edge**; the split-layout icon in the title bar only changes orientation. **There is no pane eye icon anywhere** (the eye is only for show/hide password) |

\* Close All and Close Saved also close clean pinned tabs (as their
Bruno action names say); dirty tabs still go through the sequential
prompt. Close Others/Left/Right do not touch pinned tabs.

## 3. Root cause of the "closed tab cannot be reopened" bug

Two reinforcing causes, both fixed:

1. **Sidebar double-click started a rename, and the rename never
   finished when the user clicked elsewhere.** Clicking a request
   (tab open) then clicking again quickly — or double-clicking, as
   Postman users habitually do — turned the row into a rename field.
   Closing the tab did not end the rename, so the row stayed a text
   input forever: the next click went into the input instead of
   opening the tab. Fix: double-click opens a new tab like Postman
   (not rename), and an in-progress rename **finishes (is saved)**
   when the user presses another row, navigates tabs, or opens a
   context menu — like blur in Bruno/VS Code. Esc still cancels.
2. **The sidebar row's widget shape changed with state**
   (hover ↔ stack+popover when selected/menu open, and a plain row
   while dragging). In iced, changing the widget type in the same
   slot discards the `DragRow` gesture state (`press_origin`), so the
   release could be lost and the click never reached the handler.
   Fix: the row always has the same shape —
   `popover(hover(base, actions), panel)` — selected, menu open, or
   dragging. The drag threshold was also raised from 4px to 8px so
   click jitter does not turn into a drag that cancels the click.

A message-level regression test locks in the exact sequence from the
user's report: `ItemPressed` + `ItemDragEnd` (open) → `CloseTab` →
`ItemPressed` + `ItemDragEnd` again must open the same tab, including
rapid consecutive clicks and after a rename started from the menu.

## 4. Tab identity rules

- A request tab is bound to `(collection_id, request_id)` — not the id
  alone. Two collections may hold requests with the same id; a click
  opens the right one, and focus does not jump to another collection.
- Open in New Tab / `Ctrl+Shift+click` creates a second tab with the
  same `saved_as` (as in Postman). A plain sidebar click focuses the
  first matching tab.
- Duplicate creates a draft **without** `saved_as`: saving the copy
  asks where, and never silently overwrites the original file.
- Reopen closed: if its request has been opened again through the
  sidebar, reopen focuses that tab and discards the old snapshot,
  rather than creating a second tab with the same identity. A pinned
  snapshot returns to the pinned block.
- Pinned tabs are always a tight left block: pin/unpin/duplicate/
  reopen never insert an unpinned tab into the middle of the pinned
  block.

## 5. Acknowledged limits

- Dragging to reorder tabs in the strip does not exist yet; reorder
  through Move left/right (tab right-click context menu and the
  overflow menu), which respects the pinned block.
- Postman's preview tab is deliberately not adopted (see §2).
- Postman's Force Close is not adopted: Nyawit's dirty prompt already
  offers Don't Save, and a batch close never discards edits without a
  prompt.
