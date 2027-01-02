# Control protocol

> **Last updated:** 2026-12-06 · **Change:** without the suite's `AI-MCP` flag the window serves agents while *Let AI agents use this window* and Allow Agent Control are on in Preferences › AI Integrations ([Agents in the open window](#agents-in-the-open-window)); previously: the window serves agents while the ArtCraft Launcher's AI agents switch names VectorCraft ([Agents in the open window](#agents-in-the-open-window)); previously: #5804 native-picked raster editor merged with main; scores and estimates unchanged; previously: completed the `ui.resize` and `ui.focus` entries and removed a duplicate `ui.render` row; previously: text style commands take a feature with a value (`"features": ["salt=2"]`), the font's alternate number, and shape runs that differ only in features as one piece of text; previously: Confining file access refuses a `:` in a name after the drive on Windows, an NTFS alternate data stream such as `x.svg:evil` (#3604); previously: Object → Expand… dimmed while the selection has an appearance Expand Appearance expands (`object.expand.info`'s `appearance`, #3089); previously: brush library panels (`window.brushLibrary`, `window.brushLibrary.other`, `ui.saveBrushLibrary`); previously: Transform Each opens on the values it was last confirmed with; its Copy button confirms with `copy: true` (#1732); previously: panel docking on craft-ui's layout: `ui.docking`, the parameters of `window.panel.float` and `window.panel.dock`; previously: `ui.screenshot`'s 64 MiB inline-PNG cap and its path-plus-data downgrade; symbol library panels (`window.symbolLibrary`, `window.symbolLibrary.other`, `ui.saveSymbolLibrary`); synthetic input budgets (#1709); bounded transport waits (#1726).

`vectorcraft --control <port> --automation-read-root <dir> --automation-write-root <dir>` starts the loopback-only
control server. It needs both folders, or neither while the person lets agents use files outside their folders
([Confining file access](#confining-file-access)). For an explicit connection,
choose a fixed port from 1 to 65535 and connect to `127.0.0.1:<port>`. Each connection must authenticate
with the app's control token before it can send commands. See the
[MCP setup guide](mcp.md#explicit-loopback-connection-deprecated) to share a token file between the app and the CLI.

The CLI handles authentication. A direct loopback client can send this JSON line first, with the
app's 64-digit hexadecimal control token in `params.token`:

```json
{"id":"auth","method":"auth","params":{"token":"<control token>"}}
```

With the correct token, the app replies `{"id":"auth","ok":true,"result":{"authenticated":true}}`.
With an incorrect token, it replies `{"id":"auth","ok":false,"error":"authentication required"}`
and closes the connection. Authenticate once on each new connection.

After authentication, send one JSON request per line:
`{"id": 1, "method": "ui.inspect", "params": {}}` → `{"id": 1, "ok": true, "result": {...}}` or `{"id":1,"ok":false,"error":"..."}`.

Set `VECTORCRAFT_CONFIG_DIR` to a dedicated directory for an isolated native test profile. Preferences,
logs, recovery and user libraries then use that root, without importing the legacy DrawCraft profile.
An unset override preserves the usual platform paths and legacy migration; an explicitly empty override
disables those paths. `VECTORCRAFT_NO_PREFS` continues to disable preference reads and writes.
Without the override, a `portable.txt` or `VectorCraft.portable` file beside the executable (as in the
Windows portable zip) puts that root in `VectorCraftData` next to the executable; on macOS the marker
and the folder sit next to `VectorCraft.app`, for an AppImage next to the `.AppImage` file, and a
Flatpak install has neither. `VECTORCRAFT_NO_PREFS` never looks for the marker or creates the folder.

**Only requests are read.** Every line must be a JSON object with a string `method` (`id` and `params`
are optional; blank lines are skipped). Anything else gets one error reply
(`{"ok": false, "error": "… closing the connection"}`) and the server **closes the connection**, so
nothing sent after it on that connection runs. That covers text that isn't JSON, a JSON array or number,
an object without `method`, invalid UTF-8, and a line longer than 4 MiB. An HTTP request (for example a
web page's cross-origin `fetch` to `127.0.0.1:<port>`) therefore can't smuggle a command in its body:
its request line is rejected first. At most 16 connections are served at once; further ones get an error
line and are closed. Clients that get an error reply should reconnect and authenticate again. Keep
the control token private and enable the port only while you use it. Authenticate within 10 seconds
of connecting. After authentication, each socket read or write has a 30-second timeout. A timeout
closes the connection and frees its slot. Clients can reuse a live connection. After a socket timeout,
reconnect and authenticate again before sending another request. The app has a separate 60-second wait
for command processing.
Transport: the `craft-automation` server in Craft Libs.

## Agents in the open window

While the person lets agents use VectorCraft, the window serves this protocol without `--control`, on a
loopback port of its own, and publishes the port, its process id and the token file in
`agent-connection.json` in the settings folder. Agents may use it while *Edit › Preferences › AI Integrations*
has **Let AI agents use this window** and **Allow Agent Control** on; it listens on **Control Port** (0 picks a free port).
With the suite's `AI-MCP` flag, the ArtCraft Launcher's *Settings › AI agents* switch decides instead. The window stops and removes the file when agents may no longer use it. A running script that a request
started then stops at its next step, and the documents go back to their state before it. Files that it has written stay. Each connection must
authenticate before anything else is answered, with the token in `agent-control.token` there (readable by
the user only): `auth.challenge {clientNonce}` and then `auth {proof}`, which `vectorcraft-cli mcp` uses so the
token never crosses the wire, or `auth {token}`. Every request on it runs inside the agent folders of
Preferences › AI Integrations, as with `--automation-read-root` and `--automation-write-root`, and
`prefs.agents` refuses to change them from there. While *Let agents use files outside their folders* is on, a request sent
as `agent.anyFile {method, params}` runs `method` with any file instead; while it is off, the answer is an error and
nothing runs, except `engine.execute` with `edit.undoGroup.end`, which still closes an open undo group. An app started with
`--control` runs it in its own folders, or with any file when it was started without folders. See [Agents in the open window](mcp.md#agents-in-the-open-window).

## AppleScript

On macOS, AppleScript and other programs that send Apple events control the open window with these commands:

| Command | What it does |
|---|---|
| `open artwork` *file* | Opens a file, or a list of files, and gives the document or documents. |
| `save` *document* `in` *file* | Saves the document. With `in`, that file becomes the document's file. A document that was never saved needs `in`. |
| `close` *document* `saving` `yes`, `no` or `ask`, `saving in` *file* | Closes the document. With unsaved changes it needs `saving yes`, `saving no` or `saving in`. |
| `export` *document* `to` *file* `as` *format* | Writes a copy in the format of the file's extension, or in the one `as` names, such as `"pdf"`. |
| `do script` *text or file* | Runs a JavaScript script as `script.run` does, waits until it ends, and gives the lines it wrote to the Script Console. |
| `count`, `exists`, `get` | Work on documents, on the application's `name` and `version`, and on a document's `name`, `id`, `modified` and `file`. |

```applescript
tell application "VectorCraft"
	set art to open artwork POSIX file "/Users/me/Documents/ArtCraft/Agents/VectorCraft/logo.svg"
	export art to POSIX file "/Users/me/Documents/ArtCraft/Agents/VectorCraft/logo.pdf"
	close art saving no
end tell
```

`document 1` is the document that is in front when the command starts, and the others follow in the order of their tabs.
A document can also be named by its name or its `id`, which stays the same while the document is open, and
`every document` names them all. Filters (`whose`) and ranges are not supported. `make` and `set` are not supported
either. A command that brings another document to the front puts the previous one back when it ends, except
`open artwork`.

AppleScript's own `open` is not one of these commands. It opens a file as the Finder does, without the rules below, and
gives no document.

These commands follow the rules of the control channel. They work only while **Let AI agents use this window** and
**Allow Agent Control** are on in Preferences › AI Integrations, or while the app runs with `--control`, and otherwise
fail with error -10004. With the suite's `AI-MCP` flag, Preferences does not show those two switches, and the ArtCraft
Launcher's *Settings › AI agents* switch lets the commands in instead ([Agents in the open window](#agents-in-the-open-window)).
Allow Agent Control saved as off still refuses them then. The commands read and write only inside the window's folders: those given with `--control`
([Confining file access](#confining-file-access)), otherwise the ones saved in Preferences › AI Integrations
(`Documents/ArtCraft/Agents/VectorCraft` when none is set). A command that names a file outside them fails, and the error says where
the folders are set. Commands that use no file, such as `count` or `get name`, work without folders. While *Let agents use
files outside their folders* is on in Preferences › AI Integrations, the commands can use any file, except in a window that
was started with `--control` and folders. A document's `file`
is `missing value` when the document was never saved or its file is outside the read folders. A command that arrives
while the app starts waits up to a minute for the control channel, the plug-ins and the startup scripts. `count`,
`exists` and `get` do not wait for the startup scripts. Commands run in the order they arrive, so one behind a command
that waits also waits. A started `do script` does not hold back the commands behind it. A command that has not started a minute after VectorCraft received it fails and does not run.
While VectorCraft is not ready to run commands, it keeps at most 100 of them. The ones that come after those fail at once and do
not run, and their error says to send them again later.

Except for the dialogs of a script, a command does not wait for an answer in a dialog:

- `open artwork` uses the import choices saved in Preferences, such as how a PDF's text comes in, the default for every
  other import option, and the choice Color Settings makes about a color profile. It does not ask about missing fonts or
  linked files.
- `save`, `close` and `export` fail with an error where the menu command would ask. That is the case when another program
  changed the file, when opening the file left something out that a save would lose, and when files written beside the
  named one would replace others.
- While a dialog is open, a drag goes on or a script runs, a command that opens, writes, closes or changes to a document fails.
  The **Update available** and **Check for Updates** dialogs are the exception: while no other dialog or popup is open, the
  command runs and they stay open.
- `do script` waits while its script shows an `alert`, a `confirm` or another dialog, until a person answers it in the window.
  The script's dialogs open once **Update available** and **Check for Updates** are closed.
- When the settings no longer let other programs control the window while a `do script` runs, the script stops at its next
  step, the documents go back to their state before it, and the command fails with error -10004. Files that the script has
  written stay.

`save` applies an edit waiting in the SVG Source panel first, as the window's Save does. When that edit cannot be applied, `save`
writes the drawing without it and gives an error that says so. The edit stays in the panel, the document's `modified`
stays true, and `close` with `saving yes` leaves the document open.

`save`, `export` and a `close` that saves first wait for every file VectorCraft is writing. Any other `close` waits only
while a file of its own document is being written or is queued behind other files, and fails when that file cannot be
written yet.

A command on several documents or files stops at the first one that fails. The ones before it stay opened, written or closed.
`open artwork` checks its whole list first. When an item is not a file or a full path, it opens nothing.

The Script Console keeps the last 2,048 lines of up to 4,096 bytes each, and at most 1 MiB. `do script` fails when the
script wrote more than that. The script has run to its end by then.

AppleScript reads the names of these commands from the dictionary `VectorCraft.sdef`
(`crates/ui-egui/src/apple_events/`), which `VectorCraft.app` holds in `Contents/Resources`. Its `Info.plist` names the file in
[`OSAScriptingDefinition`](https://developer.apple.com/documentation/bundleresources/information-property-list/osascriptingdefinition)
and sets
[`NSAppleScriptEnabled`](https://developer.apple.com/documentation/bundleresources/information-property-list/nsapplescriptenabled)
to true. VectorCraft Nightly has no dictionary and refuses these commands, as it has no control channel. macOS asks the
person to allow the program that sends the events, the first time it controls VectorCraft. A sender with the hardened runtime needs the
[Apple events entitlement](https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.security.automation.apple-events)
and an [`NSAppleEventsUsageDescription`](https://developer.apple.com/documentation/bundleresources/information-property-list/nsappleeventsusagedescription).

## Synthetic input budgets

`ui.drag` accepts at most **256** `steps`; `ui.click` and `ui.drag` accept at most **16** `count`.
They must be non-negative JSON integers. Omitted values keep their defaults (8 steps, one click);
explicit zero still acts as one, as before. Oversized or malformed values return an error before
any move, press or release is queued.

All synthetic methods (`ui.key`, `ui.text`, `ui.move`, `ui.click`, `ui.drag`, `ui.wheel`) share a
**1,024-event** pending-queue limit. The whole request must fit; rejection preserves existing input
and does not append a partial gesture. Clients can retry once earlier input has drained. At most
**64 control requests** run per frame; later requests remain on the channel and another frame is
scheduled. These limits cover synthetic input admission, separately from socket transport and
command-processing timeouts.

A request the app hasn't answered after **60 s** gets `{"ok": false, "error": "timeout: …"}`. If the
app had not started it (it was busy, or its window wasn't being drawn), the request is withdrawn
and never runs, and the error says "will not run": retrying is safe. If the app was already
running it, the error says "still running": it may yet complete, so check the document before
retrying. On macOS the app keeps itself out of App Nap while the control channel is on, so it keeps
answering with its window hidden, minimized or covered, or with the screen locked.

## Confining file access

```sh
vectorcraft --control 7979 --automation-read-root /work/project --automation-write-root /work/project/out
```

`--control` needs a folder to open files from and one to save files to. Without one of them, the app prints which flag is
missing, with a whole command to copy, and does not start. In a Flatpak the command names each folder with links and `..`
followed; for a file, `/`, or a path with `..` to a folder that isn't there, the app says why there is no command. Without either, it starts only while *Let agents use files
outside their folders* is on in Preferences › AI Integrations. Requests can then use any file that the person can, until the
setting is turned off; from then on, every request that reads or writes a file fails. A run with `VECTORCRAFT_NO_PREFS` does
not read the setting, so it always needs both folders.

`--automation-read-root <dir>` and `--automation-write-root <dir>` (or `VECTORCRAFT_AUTOMATION_READ_ROOT` /
`VECTORCRAFT_AUTOMATION_WRITE_ROOT`; `--flag=<dir>` works too) confine what the control channel reads and
writes, with the same flags as `vectorcraft-cli mcp` and the other Craft apps. Every path a request reads
(open, place, relink, library and profile loads, plug-ins…) must lie inside a read root, every path it
writes (save, export, package, captures, library saves…) inside a write root; anything else is an
ordinary error reply. The roots do not apply to the Libraries panel's own files, which the `library` commands and a
save that puts a graphic back into its library write in the app's library folder. Paths are made absolute against the app's working directory, links are followed
(for a file that doesn't exist yet, its folder's), and the comparison is by whole folder names (`/work2` is
not inside `/work`), ignoring case on Windows; `..` below a folder that doesn't exist, a link that leads
nowhere, Windows device names and, on Windows, a `:` in any name after the drive (an NTFS alternate data stream such as `x.svg:evil`) are refused. The roots must be
existing folders, or the app doesn't start; without `--control` they are ignored. See `docs/mcp.md`
› Confining file access for the details.

Each root flag may be given more than once, a path inside any of its folders being allowed (#3546); the
command line's folders of a kind replace its environment default. Missing or empty values and another
option used as a value stop the desktop before it starts any services, even without `--control`. For a folder name starting with `-`, use `--flag=-folder`
or the relative path `./-folder`.

An app reached through `vectorcraft-cli mcp --connect` needs both root flags, except as
[Files outside the agent folders](mcp.md#files-outside-the-agent-folders) says. Every folder the app has must lie inside a folder of the same kind given to `mcp`.

What is confined: the requests themselves, the frames that carry input they inject (`ui.click`, `ui.key`,
`ui.text`…, so a menu item an agent clicks is confined too), the background saves and exports they start,
window captures, and what a dialog does once a request answers it (`ui.dialog.confirm`, or `ui.dialog.set` with
`action: "confirm"`): Package, Batch, an answer to Save Changes and the documents it goes on to, a question the
person's own command asked, and the rest of a running script whose dialog a request answered. A file the script has
open outside the write roots by then is written with what the script gave it before the answer, and takes no more
writes; text it had read from a file outside the read roots can no longer be read from that file's object. When the
person answers Save Changes with Save and Apply to All and a request answers what one of those saves asks, or a request
or a script it runs saves that document itself, the documents after it are confined too. A confirm can reply with
success before the work it starts is refused, for example the save after an answer to Save Changes: the refusal then
shows in the status bar (`ui.inspect` → `ui.status`) or in a message dialog (`ui.inspect` → `dialogs`), so check both
after such a confirm. The person at the keyboard is not confined: files opened from the command line, Finder or a file dialog, and everything done with the
mouse and keyboard, work as usual, except in these cases. A dialog the person answers in the same frame as a `ui.dialog.*` request
that was not refused, in the first frame drawn after one that a hidden window took, or while the app still carries out
a request's OK, is confined as the request is. When the person answers a dialog that holds a file or folder path
from a request or injected input, the work stays inside the roots. A follow-up dialog that uses the same path keeps
the limit. To lift it, type or choose a different path in each field that holds a path from automation, or dismiss
the dialog and start again. A parameter dialog that a request opened with fixed parameters (a `__params` of
`ui.paramDialog` that is not empty) runs its command inside the roots whoever answers it and whatever its fields hold;
only dismissing it lifts the limit. A path the app fills in from its own defaults keeps the person's usual access.
In Preferences, OK and Apply check each folder value supplied by automation against the window's roots, until the
person types another folder in that row or chooses one with Browse…, also the same one.
The preferences that move folders the app reads or writes on its own (Additional Fonts Folder, Additional Plug-ins Folder, Data
Recovery's folder, the Templates folder) can only be pointed inside the roots by automation. An Additional
Fonts Folder or Additional Plug-ins Folder that automation chose under roots stays confined after a restart: the app
reads only what is inside it, not what links lead to outside it, until the person clears the field in Preferences,
chooses OK and sets the folder again. A client without roots can lift the limit with the same steps; when a
client under roots takes them, the folder it sets is confined again. When the record saved with such a folder names a
different folder, for example after two open windows or an earlier version saved different folders, the app does not
read it until it is cleared and set again. A folder saved without a record, as earlier versions saved it, is read as
before. The app's own folders
(preferences, Data Recovery, the library folders, VectorCraft's Fonts and Font List folders) are not confined, since no
agent names a path there. A path is checked, then opened: another program that swaps in a link between
the two can still win that race. The documents `app.open` and `file.open` read are also checked once open, and
so are the font files that `text.findFontFiles` and `text.addFontFiles` read (see
[MCP](mcp.md#confining-file-access)). When a request sets the `path` of the Import PDF dialog, OK reads that file
inside the request's roots, also when a person chooses OK. The import options that placing a PDF, PSD, DXF or DWG
file asks for hold the file as they read it. Their OK is refused when the file read was outside the roots, also
when its path leads inside them by then.

For `engine.commands`, `filter` (or `query` when `filter` is absent or empty) matches a case-insensitive substring
of the id, label or menu path. `menu` matches the menu path with levels joined by ` > `, also case-insensitively.
`enabledOnly: true` excludes disabled entries, and `brief: true` omits `params`, `schema` and `inputSchema`.
No matches return an empty array. The result retains catalogue order.

| Method | Params | |
|---|---|---|
| `engine.execute` | `{command, params}` | run any engine or UI command (see `engine.commands`). A key of `params` that the command's params description doesn't name is an error naming it and the nearest key the command takes, before anything runs (`unknown parameter `widht`; did you mean `width`?`); see [Parameter keys](mcp.md#parameter-keys) |
| `engine.commands` | `{filter?, query?, menu?, enabledOnly?, brief?}` | command catalogue with label, shortcut, params doc and enablement. Without options returns the full catalogue |
| `document.inspect` | `{depth?, childLimit?, ids?, kind?, limit?, offset?}` | layer tree, selection, the key object (`key`, null without one; a key ruler guide as `keyGuide`), history, paint defaults; `depth` / `childLimit` slice the layer tree as `document.node {summary: true}` does; `ids`, `kind`, `limit` and `offset` list just some nodes as `nodes` (with `total`) instead of the whole tree, see [mcp.md](mcp.md). Each node reports `opacity` below 1 and `blend` when it isn't Normal; objects and compound paths report `fill`, `stroke` and `strokeWidth`, a compound path's members `compoundMember: true` instead. A clip group or clipping layer reports `clippingPathId`, and its clipping path `clippingPath: true` |
| `ui.inspect` | | tool, UI state, `screenMode` (0 normal, 1 full screen with menu bar, 2 full screen, 3 Presentation Mode), `taskBar` (`pinned`, and `rect`, which is `[x, y, w, h]` while the Contextual Task Bar shows and null otherwise), `quickPenToolbar` (the same for the Quick Pen toolbar), `assetExport` (the Asset Export panel's checkboxes for the active document, `artboardSize`, `subfolders` and `openLocation`; null without a document), `freeTransformWidget` (`[x, y, w, h]` while the Free Transform widget shows, null otherwise), view, canvas rect, window size, perf, background saves and exports still running, `nativeMenuBar` (true when the menus are in the macOS menu bar rather than the window; `ui.menu.list` lists the in-window menus either way), `fileDialog` (`"open"`, `"place"`, `"save"` or `"folder"` while a native file dialog is open, `null` otherwise; see below), `opening` (the paths of the documents still being read). Under `--automation-read-root` the reply leaves out the paths outside the read roots (see `docs/mcp.md`) |
| `ui.menu.list` / `ui.menu.invoke` | `{command, params}` | the full menu tree / invoke an item. With an active document, `ui.menu.invoke` opens a plug-in command's own dialog (key `plugin`) when the command has parameters and the request supplies no params or only `ids`. `view.snapToPixel.options` and `view.snapToGlyph.options` with no params, `params: null` or an empty `params` object open their dialogs (keys `pixelSnapOptions` and `glyphSnapOptions`). While Construction Guides is off, `ui.menu.invoke` refuses non-empty params for `view.smartGuides.constructionAngles` with "turn on Construction Guides first" and leaves the preference unchanged. Empty params still read the set. `view.smartGuides.rotationTickStep` and `view.smartGuides.rotationShiftStep` with empty params open the dialog that asks for the step. While Angle Ticks While Rotating is off, `ui.menu.invoke` refuses `view.smartGuides.rotationTickStep` with "turn on Angle Ticks While Rotating first" and leaves the preference unchanged. While a drawing tool's on-canvas value box has the keys, `edit.paste` and `edit.pasteWithoutFormatting` with no params, `params: null` or an empty `params` object type the first line of the clipboard's text, trimmed, in the box, leaving out the characters the value does not take, and reply `{handledBy: "valueBox"}`, or fail with "The clipboard holds no text to paste" or "The value box took none of the pasted text". While the box also shows a value, `select.all`, `edit.copy` and `edit.cut` with no params, `params: null` or an empty `params` object act on its active value and reply `{handledBy: "valueBox"}`, or fail with the tool's error when it refuses the edit: Select All selects the typed text, Copy puts the value's text as the box shows it on the clipboard, and Cut does the same and empties a typed value. A non-empty `params` object pastes objects or acts on the document. Otherwise it runs the command as `engine.execute` does |
| `ui.contextMenu.list` | | the canvas context menu for the current selection, flattened like `ui.menu.list` (`path` holds its submenus). `ui.click {x, y, button: "right"}` on the canvas opens it, after selecting the object there unless it is already selected. With the Artboard tool it lists the artboard entries (see `docs/mcp.md`), after selecting the artboard there unless it is already selected. While a menu opened over locked objects is open, it has an `Unlock` submenu with one item for each locked object under the pointer, topmost first and at most 20, labeled with the object's name, which runs `layer.setProps {ids: [id], locked: false}`. A locked group gets one item, and the locked objects inside it get none. Hidden objects, objects on hidden, locked or template layers, and in isolation mode objects outside the isolated group get no item |
| `ui.tool.select` / `ui.tool.list` | `{tool}` | choose a tool / the toolbar's groups, each a list of `{id, label, shortcut, icon}`. The `icon` of a plug-in's tool that draws its own is the tool's `id` |
| `ui.pointer` | `{events:[{kind: down\|drag\|up\|move\|leave\|doubleclick\|tripleclick, x, y, space?: "doc"\|"screen", mods?}]}` | drive the active tool exactly like the mouse (`doubleclick` follows the second click's `up`, and `tripleclick` the third's; `leave` is the pointer leaving the canvas, needs no `x` and `y`, ends the hover that a `move` began, and does nothing while the button is held; with `space: "screen"`, an `x` or `y` beyond ±1000000 is an error and none of the request's events is sent): `mods.cmd` held at a press with any tool but a selection tool drags with the selection tool chosen last (Direct Selection with the Pen until one is); with Direct Selection, Group Selection or Shared Points it drags with the Selection tool (with Direct Selection or Shared Points and `mods.alt` held too, with Group Selection), except that `mods.cmd` alone with Shared Points deletes the anchors at the press, and with the Selection tool it drags with Direct Selection, Group Selection or Shared Points, whichever was chosen last (always Group Selection with `mods.alt` held too), except, after an earlier press with `mods.cmd` and with `mods.cmd` on every event since, on a selected object (or an object inside one) with another object under the pointer, away from its anchors, direction handles, mesh points, blend spine and the bounding box's handles and rotate zones while `ctrlClickSelectsBehind` is on, where the press selects the next object under the pointer (members of groups one by one, back to the topmost after the last); the release gives the tool back as it was; the reply lists `selection`, `key` (the key object, null without one) and `tool`. A drag made with this or the other input methods never leaves the app: only the user's own drag puts artwork into another app. With the Shape Builder or the Live Paint Bucket and a selection of more than 128 segments, the app finds the regions off the UI thread, so a `move` replies before the region under the pointer is highlighted, and the highlight shows in the first frame after the regions are found. With the Shape Builder and such a selection, the app also merges off the UI thread: the reply to the events that end a click or drag comes once the merge is applied. A click or drag made before the regions are found does not wait for them; the app records it and makes it once they are found. Until then the canvas keeps drawing, with the touched regions highlighted and the busy pointer. A click or drag sent meanwhile, with `mods.cmd` too, and the Shape Builder's arrow keys are made after the merge in the order sent, and the reply to such a request comes once its events are made and any merge they start is applied; a request of `move` and `leave` events alone is answered at once. A command that can edit, select, save or redraw the documents (an edit, an undo, a selection, a save or an export, a tool option, another tool, another document, closing, a dialog's preview, a menu item, a command of the app's own such as `ui.recolorDialog`, the proof and separations views, a preference, added fonts) waits for the merge and the input sent before it, and runs after them; queries that only read, such as `document.inspect`, run at once on the document before the merge |
| `ui.key` / `ui.text` | `{key, shift?, alt?, cmd?}` / `{text}` | synthetic keyboard input |
| `ui.move` | `{x, y}` | screen-point pointer move |
| `ui.click` / `ui.drag` | `{x, y, button?, count?, shift?, alt?, ctrl?, cmd?}` / `{x, y, toX, toY, steps?, count?, button?, shift?, alt?, ctrl?, cmd?}` | egui pointer input; see synthetic input budgets above |
| `ui.wheel` | `{x, y, dy?, dx?, unit?: "lines"\|"points", shift?, alt?, cmd?}` | a mouse wheel turn over screen point (x, y): `dy` notches up (+) or down, `dx` sideways. With `unit: "points"` `dy` and `dx` are screen points instead, as a trackpad sends them. `"line"` and `"point"` are taken too. Over the canvas the wheel scrolls, Cmd-wheel (Ctrl on Windows and Linux) scrolls sideways and Alt-wheel (Option on the Mac) zooms about the pointer (with the `ctrlWheelScrollsSideways` preference off, Cmd-wheel zooms too); with the `zoomWithMouseWheel` preference the wheel and Alt-wheel zoom about the pointer, Shift-wheel scrolls up and down and Cmd-wheel (Ctrl on Windows and Linux) sideways. Over a focused numeric field (click it first) each notch steps its value as Up/Down do (Shift: ten, Cmd/Ctrl: a tenth) and the panel stays put; over anything else in a panel the wheel scrolls it. Over the canvas, the wheel preferences in `docs/mcp.md` change what these keys do |
| `ui.set` | `{brightness?, panel?, rulers?, outline?, grid?, smartGuides?, boundingBox?, controlBar?, imageTracePreview?}` | `outline`: View › Outline for the active document only (each document has its own, a document opens in Preview, and `ui.inspect` shows it as `view.outline`; an error without a document). `imageTracePreview`: the Image Trace panel's Preview (`ui.inspect` shows it as `ui.image_trace_preview`) |
| `ui.dialog.set` / `.confirm` / `.cancel` | `{field, value, action?}` or `{fields: [{field, value}…], action?}` | fill and submit the open dialog. `ui.dialog.set` takes the fields the dialog has (`ui.inspect`) other than its `__` fields, the `__` fields that are controls of the dialog (such as `__constrain` in Transform Each and the shape dialogs, and `__search` and `__category` in Preferences), `choice` on a dialog whose OK can give more than one answer (such as Delete in Width Point Edit), `discard`, `useForDocument`, `download` and `stopDownload` in Missing Fonts, `preview` on one with a live preview, the fields that the dialog reads but adds only when a control changes (such as `searchFolder`, or `copy` in the Transform dialogs), and the fields it passes to the command it runs: every parameter of the `command` dialog's command (`ui.paramDialog`), and the `textureImage` that Load Texture… sets in the Glass, Texturizer and Rough Pastels effects; any other field is an error (in most dialogs "unknown field `<field>`"), and the dialog stays as it was. In Preferences, `ui.dialog.set` refuses `true` and `"true"` for `invertTextSelection` when the window cannot invert colors and still accepts `false` and `"false"`. A question that asks before a command runs (a `confirm` or `replaceFiles` dialog) lists only `choice`; the command and its parameters are not fields. `fields` sets the list (at most 256 items) in order (a missing `value` is `null`) and checks every item first: when one is refused, the call is an error and no field changes. `action: "confirm"` or `"cancel"` on `ui.dialog.set` then confirms or cancels the same dialog in the same request, as `ui.dialog.confirm` and `ui.dialog.cancel` do, and the reply is `{dialog, result}`: the dialog after the fields were set and the reply to confirm (`null` for cancel); any other `action` is an error and no field changes. When the dialog waits for the app to accept or refuse its OK (a color adjustment refuses OK while another document is the active one), `ui.dialog.confirm` and `action: "confirm"` reply once the app has answered: `null` (`result: null` for `action`) when it accepts the OK, and the app's refusal as the error when it refuses it, with the dialog left open. A control confirmation of a plug-in command waits for that command to finish. If it fails, the confirmation returns the error and leaves the fields available for correction. A confirm whose dialog closes first is the error "the dialog closed while its OK waited for the app's answer". A dialog whose OK the app has accepted closes at the next pass: until then `ui.inspect` does not list it or the dialogs over it, a request that names one of them is the error "no dialog `<id>`", `"top"` names the dialog under them, a confirm or cancel of a dialog they are over is refused, and `ui.dialogReset` resets the top dialog under them |
| `ui.screenshot` | `{path?, data?, focus?, viewport?}` | capture the window (PNG), written to `path`; `data: true` sends it back as `pngBase64` too. `viewport` names the window: `"main"` (the default), `"preferences"` for the Preferences window, or the id of any panel in a floating panel window (`ui.docking` lists them); a non-string value, a window that is not open, or a floating window hidden by the screen mode, Tab, or Shift+Tab is an error. Shift+Tab keeps floating toolbars available. A floating panel embedded in the main window has no separate window to capture. Captures of newly opened windows wait for their first draw, requesting a UI pass even when the main window is minimized or covered. Captures of floating windows wait for pending changes to screen mode or Tab visibility to reach the shell. `focus: false` leaves the window's focus as it is. The inline PNG is capped at 64 MiB: with a `path` the file is still written and `pngBase64` is omitted when the image is larger, while a path-less `data: true` request fails if either the raw RGBA image or the encoded PNG exceeds the cap. Needs a presented frame: with the screen locked or the window minimized/covered it fails after ~8 s with an explanatory error |
| `ui.render` | `{path?, scale?, artboard?, data?, traceViews?}` | render an artboard headlessly (PNG with the pixels of `app.export {format: "png", background: "white"}` at the same scale; `artboard`: its 0-based index, default the first; `traceViews: true`: Image Trace objects draw in their View, as on the canvas, instead of their tracing result): written to `path`, else (or with `data: true` as well) sent back as `pngBase64`. Linked images and placed documents are drawn from their files, as the export draws them, the artboard's background color is drawn behind its art, the temporary layer of symbol or opacity mask editing is left out, and pure CMYK black is drawn as the `blackOutput` preference sets it. The reply has `warnings` when a PNG `app.export` gives them, in its order and wording: type on the artboard that doesn't fit its frame, a stroke outline drawn with its inner lobes, an image that couldn't be decoded and is missing from the picture, a Rasterize image made at the resolution of the drawing around it, type in a font or style that isn't available, and a linked file that can't be read (its preview is drawn) |
| `ui.resize` | `{width?, height?}` | request the window's inner size; omitted or null `width` and `height` default to 1440 and 900. Returns `null` |
| `ui.focus` | `{}` | request keyboard focus for the window. Returns `null` |
| `app.open` / `app.save` / `app.export` / `app.quit` | `{path, importer?, params?}` / `{path?}` / `{path?, format?, artboard?, range?, scale?, …}` | `app.open` reads every format `document.open` reads (see `document.formats`) and returns its result (`{index, title, format, warnings, …}`; `warnings` say what didn't come in as it was, such as an EPS shown as its preview image and why its PostScript couldn't be read), or null when a dialog asks first or a library loads. Without `importer`, an open document that was opened from or saved to this file comes to the front with its unsaved edits instead, the file is not read again, and the reply is `{index, title, fileInfoTitle, format, warnings: [], activated: true}` (null while a dialog, a question or a drag holds the active document: the open document comes to the front once that ends, and no second reply is sent). While the app is still reading this file to open it, the reply is null too, and the file opens once. If the file has changed on disk since that read, the request reads it again: the document opens as the file is now, and the reply is that of any other open. A file counts as changed when its size, its modification time or, on macOS and Linux, the file itself differs; its contents are not compared. If the new read fails, the reply is an error, and the document opens as the file was before. Only the read just before the new one is kept for that: when the file changes again and both of the last two reads fail, no document opens. The file is not read again, and the reply is null, when the file is gone, when it is read with the import options that a dialog asked for, or while the app asks about the file's import options or color profile. A request that names an `importer` or whose `params` hold at least one value opens a document of its own, and a read for such a request does not count as reading the file to open it. A document converted from a file Save does not write back to (a PNG, a `.ai` without its VectorCraft document) counts until it is saved under a name. Only such a document's file opens as a new document when it changed on disk since, when the document was opened with import options (some pages of a PDF, the layers of a PSD file, a DXF layout, also when a dialog asked for them) or when `params` holds at least one value (`null` and `{}` do not count). A document whose own file this is comes first and comes to the front in those cases too. A template opens as a new untitled document. The status bar (`ui.inspect` → `ui.status`), after a line about the document's linked files when there is one (Missing linked files below), counts the `warnings` and names the first that says reading the file left something out (the notes that make Save ask before writing over it, those for `.ai` and EPS brushes that are left out or come in without some of their settings among them), else the first; with several, hovering it lists them in that order, as many as fit in the window (at most 30), then how many more. After `app.save`, and `app.export` with a `path`, the status bar counts the reply's `warnings` and names the first, and with several, hovering it lists them in the reply's order (a save's notes start with what the format loses). With `importer` (an importer plug-in's format id, `plugin.<id>`) it runs `file.openWith`: the file opens with that importer, also when a built-in format reads its extension, with the importer's parameters `params` (their defaults when omitted; no dialog asks for them). Without `importer`, `params` go to the importer that opens the file, and a built-in format does not read them. `app.export` encodes through the engine's `document.export` (same options; the document keeps its path) and writes `path` through the host; without `path` it returns `{dataBase64, format, bytes}`, as headless mode does. It refuses a key that no format takes, and an unknown key inside a PDF or EPS option object, before it writes anything (`docs/mcp.md`, Parameter keys). It accepts a key that only another format takes and does not use it: the reply's `warnings` and the status bar name the key ("`quality` was not used: PDF files don't read it"). `app.save` refuses a key that no save format takes, beside the path or in `options`, the same way. `app.quit`, `file.close` and `file.closeAll` first open a `saveChanges` dialog for each modified document (they return `{"pending": "saveChanges"}`): `ui.dialog.confirm` saves and closes the document once its file is written (when a synchronous save fails, the status bar shows its error; when a background save fails or the document is still modified after saving, the status bar says "`<name>`: not saved, so not closed"; either way the document stays open, any existing recovery copy is kept, and the close or quit stops), `ui.dialog.set {field: "choice", value: "dontSave"}` then confirm closes the document without saving, `ui.dialog.cancel` cancels the whole close or quit. `choice` takes `save`, `dontSave` or `cancel`, and any other field or value is an error. While more modified documents wait to be asked about, the dialog also has `applyToAll`: `ui.dialog.set {field: "applyToAll", value: true}` before confirm gives the same answer for each of them. `ui.dialog.set {fields: [{field: "choice", value: "dontSave"}], action: "confirm"}` answers the same question in one request, so no other dialog can be answered between the set and the confirm, and `{field: "applyToAll", value: true}` can go in the same `fields` |
| `app.export` with `useArtboards` | `{path, useArtboards: true, range? \| artboards?, …}` | Export As: PNG, JPEG and WebP write one file per chosen artboard (default all; SVG does so for a `range`), `<path stem>-<artboard>.<ext>`, and return `{path, files: [path…]}`; a PDF keeps them as pages of `path`. `useArtboards: false` covers the bounds of the visible art. The menu's Export As… is `file.exportAs`: the `exportAs` dialog (`format`, `useArtboards`, `all`, `range`), then a save dialog and the format's options: `pngOptions` / `jpgOptions` / `webpOptions`, `svgOptions`, or `pdf-export` for a PDF. With the preference `exportAsRasterOptions` on (off by default), the `exportAs` dialog also holds the chosen raster format's option fields: set them before `ui.dialog.confirm`, because the save dialog then writes the file and no raster options dialog follows |
| `ui.dialog.*` on `gradientStop` | `{field: "tab" \| "color" \| "opacity" \| "location" \| "spread", value}` | double-clicking a stop on the Gradient tool's annotator opens its popover, which `ui.inspect` lists with key null and the fields `tab` (`color` or `swatches`), `color`, `opacity` and `location` for a stop (`spread` for the selected point of a freeform gradient on an object); set `color` (hex), `opacity` or `location` (percentages) and `ui.dialog.confirm` to apply them to the selected stop. For the selected point of a freeform gradient on an object, set `spread` (a percentage) instead of `location`. `gradient.selectStop {index}` picks the stop the annotator, the panels and Delete/←/→ (`ui.key`) act on |
| `engine.execute` `ui.savePdfDialog` | `{path?, preset?, range?, …document.exportPdf options}` | opens the Save PDF dialog (`pdf-export`; `file.export.pdf` with no params opens it too). Its fields are the `document.exportPdf` options: set `compatibility` with `ui.dialog.set {field: "compatibility", value: "1.5"}`, a section with `{field: "compression", value: {…}}` (the options it leaves out keep the dialog's values, in Save PDF and in the preset editor, and in an object inside a section such as `compression.color`; a value that isn't an object, null included, is an error), the artboards with `artboards` (`all` or `range`) and `range`, the visible section with `section` (`general`, `compression`, `marks` for Marks and Bleeds, `output`, `advanced`, `security`, `summary`), and the bleed link with `bleedLinked` (true gives every side the top value; any value other than true or false is an error; setting `bleed` turns the link on when its four sides are equal and off when they differ). The dialog refuses `bleedLinked` while `bleed.useDocument` is true. In Advanced, Custom… beside Flattener preset (enabled when the file is flattened: PDF 1.3, PDF/X-1a, PDF/X-3) opens the `pdfFlattenerOptions` dialog over Save PDF on the flattener options the save would use; its fields are those options, with `clipComplexRegions`, `preserveAlpha` and `preserveOverprints` set by the writer and Overprint. Its `ui.dialog.confirm` sets `flattener` (the preset then shows [Custom]; options equal to the preset's leave it unset) and goes back to Save PDF, and `ui.dialog.cancel` goes back unchanged. Setting `flattenerPreset` drops `flattener`. `useArtboards: false` opens it for one page of the visible art's bounds, as Export As with Use Artboards off does: the dialog has no Artboards section and its `artboards` field is `artBounds`. `ui.dialog.confirm` writes `path` (else asks for one), returns `{path, bytes, warnings}` and opens the file when `viewAfterSaving` is set. With `useArtboards: false` it writes the page as `app.export` does and returns `{path, warnings}`, or `{background: true, status}` while Background Export writes it |
| `file.save` / `file.saveAs` / `file.saveCopy` / `file.saveAsTemplate` (via `engine.execute`) | `{path?, format?, options?, svg?}` | Save writes the document's own file in its own format (a document opened from or saved as SVG/PDF saves as that again; the result's `warnings` say what the format loses). A document that `library.editGraphic` or `library.editText` opened puts its art or text back into its library instead (→ `{library, kind: "graphic" or "text", item, name, warnings}`) while it has no file of its own, the library holds the item, and the save gives no path, format or option. With `path` the file is written at once (Save As or a Copy to an SVG path without SVG options first opens SVG Options, below). A save fails if it would give the document a file that another open document already owns. A copy or a template can still be written there. Without one (never saved, a converted older file, Save As, a Copy, a Template) the app shows a save panel with one file type per save format (`vectorcraft`, `template`, `pdf`, `svg`, `svgz`, `ai`; for a Template, `template` and `ait`), then the format's options: SVG opens the `svgOptions` dialog (below; returns `{"pending": "svgOptions", "path"}`), PDF the `pdf-export` dialog; `ui.dialog.confirm` finishes the save. A name typed in the panel without the file type's extension gets it, and a name the panel returns with the extension of a format the panel does not list has it replaced (in a native save, `card.png` and `card.ait` are saved as `card.vectorcraft`, and `notes.v2`, whose extension names no format, is saved as `notes.v2.vectorcraft`); when a file of that name exists, which the panel did not ask about, or another program has created a file at the picked name since the panel closed, the save (and every export or other write through a save panel) answers `cancelled` and asks whether to replace it (`ui.inspect` lists the question with key null and the one field `choice`: `proceed`, the default, or `cancel`): `ui.dialog.confirm` goes on with the save or export, which may open its options dialog first, and `ui.dialog.cancel` writes nothing. A save or export that writes other files beside that path (a file per artboard, linked images, image maps, the images of `file.saveForWeb`, the pictures of `css.exportFile`) or files into a folder (`file.exportForScreens`, the Asset Export panel, Package, which first saves a changed document) checks them before it writes anything: when any of them exists, it writes nothing and opens a `replaceFiles` dialog (one field, `choice`: `proceed`, the default, or `cancel`; its text names each file; the reply is `{"pending": "replaceFiles"}`, or comes once a Background Save or Export ends): `ui.dialog.confirm` continues the save or export and replaces the approved files, `ui.dialog.cancel` writes nothing before the first write; a dialog open when a background job asks stays open, and the question follows it. Save for Web, Export for Screens, Asset Export, CSS export and Package keep their prepared output through confirmation. A collision during writing preserves the colliding file and explains that Cancel skips only the remaining files; OK resumes without rewriting completed files. Save for Web and CSS export also check an explicit output path when no save panel confirmed it. Screen exports and joint mesh and picture exports refuse shared output paths before writing. A save does not ask about the files the document's last Save or Save As in this session wrote, except for a file beside the path that the document was read from when reading it left things out: the `replaceFiles` dialog names that file and says what replacing it loses. On the web a `saveOptions` dialog (fields `path`, `format`) first names the file and picks the format. `file.formatOptions {format?}` reads the options a save would use. `file.revert` opens a `confirm` dialog (`{"pending": "confirm"}`) with Cancel and Revert (one field, `choice`: `proceed`, the default, which is Revert, or `cancel`); `ui.dialog.confirm` reloads the saved file in the same tab. On screen Cancel has the focus first and Enter answers nothing. Location refusals return `READ_ONLY_LOCATION: <reason>` without a fallback panel for automation; see [Save location errors](#save-location-errors). |
| SVG Options (`engine.execute` of `file.export.svg`, `file.saveAs`, `file.saveCopy`) | `{}` / `{path?, svg?: {…}}` | `file.export.svg` without params, and Save As or Save a Copy to an `.svg`/`.svgz` path without SVG options, open the `svgOptions` dialog (`ui.dialog.set` its fields: `styling`, `outlineText`, `images`, `objectIds`, `decimals`, `minify`, `responsive`, `fewerTspans`, `metadata`, `preserveEditing`, `useArtboards`, `allArtboards`, `range`, `showCode`, `profile` (`svg11`/`tiny12`), `encoding` (`utf8`/`utf16`/`latin1`), `embedFonts`; `ui.dialog.confirm` exports or saves and remembers the choices). The dialog's Show in Browser button (`file.export.svg.browser`) writes the SVG of the current choices for one page to a temporary folder and opens it in the default browser, leaving the dialog open; a request through `engine.execute` is refused because it opens another app. With `svg: {…}` (the `document.formats` SVG options) they run directly. `app.save {path?, svg?}` takes the same options; a document saved as SVG saves as SVG again with the same options |
| `engine.execute` `file.place` | `{paths?}` / `{path \| name+dataBase64, …file.place params}` | with no file, picks files and opens the `place` dialog; with `paths`, opens it for them (fields `files`, `link`, `template`, `replace`; `__replace` says whether Replace applies, `__info` describes each file). `ui.dialog.confirm` places one file centered in the view (or in place of the selected object) and loads the place cursor with several (`file.place.queue`). In the desktop app the dialog reads its files off the UI thread: `__info` is empty until they are read, `ui.dialog.confirm` returns `{background: true, status}`, `ui.inspect` lists the files still being read in `placing`, and the file is placed (or the cursor loaded) once it is read. With a file, it runs `file.place` centered in the view, at once. Files dropped on the window with no document open open. On the web, files dropped on the canvas are placed at the drop point (linked; Shift embeds) and files dropped off it (the tab bar) open, as in Illustrator; desktop drops carry no pointer position, so documents (native, SVG, PDF, `.ai`, EPS, DXF, EMF/WMF) open as tabs of their own and pictures and text are placed in the middle of the view. Swatch libraries and color books (`.vcswatches`, `.gpl`, `.ase`, `.acb`), graphic style libraries (`.vcstyles`), Libraries panel files (`.vclibrary`), presets (`.vcflattener`, `.vcpdfpresets`, `.vcprintpresets`, `.vcperspective`, `.vcexportpresets`), plug-ins (`.wasm`) and shortcut sets (`.kys`, in Import Shortcut Set) open wherever they are dropped, as File › Open opens them. With the cursor loaded (`ui.inspect` → `tool: "place"`, `toolOptions: {count, current, name, names}`), `ui.pointer` clicks and drags place files (in the desktop app each file is read off the UI thread and placed once it is read, and `ui.inspect` lists it in `placing` until then) and `ui.key` ←/→/↑/↓ and Escape cycle and discard them |
| `app.export` raster options | `{path?, format: png \| jpg \| webp, ppi?, width?, height?, background?, antiAlias?, interlaced?, quality?}` | `ppi` sets the pixel size (72 = one pixel per point) and is stored in PNG and JPEG files (WebP files store no resolution); `width` or `height` sets the size of each file in pixels instead (`width` wins), and PNG and JPEG files store the resolution that results; `background` is `transparent`, `white`, `black` or `"#rrggbb"`; `antiAlias` is `none`, `art` or `type` (text snapped to pixels); `interlaced` writes an Adam7 PNG. The PNG Options dialog (`pngOptions`; `jpgOptions` / `webpOptions` for the other raster formats) has the same fields: fill them with `ui.dialog.set` and press OK with `ui.dialog.confirm` |
| `app.export` JPEG options | `{path?, format: jpg, quality?: 0–100, colorModel?: rgb \| cmyk \| gray, method?: baseline \| optimized \| progressive, scans?: 3–5, embedIcc?, imageMap?: none \| client \| server}` | `cmyk` writes ink amounts in the working CMYK space (CMYK colours keep their inks; RGB ones are separated with the colour settings); `embedIcc` (default true) embeds sRGB, the working CMYK profile or a grey profile, generated by the CMS; `imageMap` also writes `<stem>.html` (client-side `<map>`) or `<stem>.map` (NCSA) beside the image for the objects with a URL and an Image Map shape (`attributes.set`), returned in `linked`. The `jpgOptions` dialog has these fields too (`quality` is shown 0–10; a CMYK document defaults to `cmyk`) |
| `app.export` PNG-8 and GIF | `{path?, format: png8 \| gif, colors?: 2–256, reduction?: perceptual \| selective \| adaptive \| web \| blackWhite \| gray, dither?: none \| diffusion \| pattern \| noise, ditherAmount?: 0–100, transparency?, matte?, interlaced?, …raster options}` | a palette of at most `colors` entries (art with that many colours or fewer keeps them exactly); pixels under half opacity become one transparent entry unless `transparency` is false, partly transparent edges are blended over `matte` (`none` keeps their colour). `png8` writes an indexed `.png` (1–8 bits per pixel); Export for Screens rows take both. The `png8Options` / `gifOptions` dialogs have these fields |
| `app.export` Text and WebP | `{path?, format: txt, encoding?: utf8 \| utf16, lineEndings?: lf \| crlf, selectionOnly?}` / `{format: webp, lossless?, quality?}` | Text writes the stories in stacking order (back to front; a thread once; hidden objects and template layers left out), each line ended by `lineEndings`; `utf16` is little-endian with a byte order mark. Export As → Text opens `txtOptions` (fields `path`, `encoding`, `lineEndings`, `selectionOnly`; OK writes the file). WebP is always lossless: `lossless: false` adds a warning |
| `engine.execute` `document.exportForOffice` | `{}` / `{path?, ppi?: 72 \| 150 \| 300, transparent?, artboard?}` | File → Save for Office Documents…: without params opens `saveForOffice` (fields `ppi`, `transparent`, `artboard`; OK picks the file); with params writes the artboard as a PNG (`path`, else a picked file) → `{path}`, and the status bar shows the export's `warnings` as Save As shows a save's notes. Headless it returns `{dataBase64, width, height, warnings}` |
| Native file dialogs | any command with no `path` that needs one (`file.open`, `file.saveAs`, `file.place`, exports…) | on macOS (a sheet on the window) and Linux the dialog doesn't hold the window: the call returns `"cancelled"` at once, `ui.inspect` reports `fileDialog`, and when the person at the computer picks a file the command runs again on the document it was asked for. While it is open another dialog is refused: that call returns `"cancelled"` too, and the status bar (`ui.inspect` → `ui.status`) says `"A file dialog is open: choose there first"`; on macOS `app.quit`, `file.close` and `file.closeAll` return that message and the menu bar does nothing (#592, #867). On Windows the dialog is shown in line: the call returns once it closes. Pass `path` to skip the dialog |
| Background Save / Export | `app.save`, `app.export {path}`, `file.save`, `file.saveAs`, `file.saveCopy`, `file.exportForScreens {folder, …}` | with the `backgroundSave` / `backgroundExport` preferences on (the default) the desktop app writes the file from a snapshot on a worker thread: the call returns `{path, background: true, status}` at once (`file.exportForScreens`: `{background: true, status}`, and the files are written into the folder from a snapshot taken at the call; an `app.export` given an option the format doesn't read: also `warnings`, naming the option), `ui.inspect` lists the jobs still running in `background` (labels such as `"Saving a.vectorcraft"`), then the saves and exports that wait for one of them, and the document counts as saved (as of the snapshot) once its file is written. An `app.quit`, `file.close`, `file.closeAll`, second save of a document, or Export for Screens, asset export or package made with Background Export off, that a control request asks for waits for these files before it replies. `app.quit` also waits for a font that Create Font is installing or removing. When a dialog or a drag in the app holds one of them back, a save or export is queued behind it and replies `{background: true, queued: true}`, or is refused with `wait: true`, and a close or quit replies `{pending: "saving"}` and follows once the file is written. While a save or export of a document that a close or quit would close asks about replacing files, nothing closes and the reply is `{pending: "replaceFiles"}`: answer the question, then ask for the close again. With Background Export off, `app.export` writes its file at once, and only `wait: true` has it wait for the jobs already running. The same action by the person at the computer does not hold the window: the close, save or export follows in a later frame, and `file.cancelSave` and `file.cancelExport` also drop the ones that still wait. A job that fails reports the error in the status bar only (`ui.inspect` → `ui.status`), a path outside `--automation-write-root` included. With the preferences off (`prefs.set`), saves return once written. `app.save {path?, wait: true}` and `app.export {path, wait: true}` wait for the jobs already running, write the file before they reply whatever the preferences are set to, and return its result or the error. When the save asks first (the question before replacing a file that opened with losses, or on macOS and Linux the file dialog for an untitled document without `path`), the reply is `{pending}` or `"cancelled"` as before, and the save that runs after the answer uses the preferences. A `wait` that is not `true`, `false` or `null` is refused with "`wait` must be true or false", and nothing is written |
| `engine.execute` `file.exportForScreens` | `{}` / `{…document.exportForScreens params}` | without params opens `exportForScreens` on the settings the document last exported with (`document.exportSettings`). While the Artboard tool is in use, the artboards it has selected (its `selected` option, the rows the Artboards panel highlights) are checked instead, and `select` is `range`, or `all` when every artboard is selected. Fields: `tab` (`artboards` \| `assets` \| `layers`; OK reads Export Asset or Export Layer on the last two; the Layers tab shows with More Options on), `layers` ([layer id…] checked), `artboardSize` (Use Artboard Size, for assets and layers), `name` (the file name pattern of `document.exportForScreens`), `counterStart`, `folders` (`none` \| `rows` \| `format` \| `item` \| `itemFormat`), `exportPreset` (the preset applied last), `__savePreset` (the name typed to save one), `select` (`all` \| `range` \| `full`), `range` ("1-3, 5"), `boards` (a bool per artboard; checking them sets `select` and `range`), `includeBleed`, `folder` (desktop; default the Desktop, else home), `openLocation`, `subfolders`, `prefix`, `preset` (`""` \| `mobile` \| `density`), `formats` (rows `{format, scale: "2x" \| "100w" \| "100h" \| "72ppi", suffix, quality?, folder?}`), `settings` (`{png \| png8 \| jpg \| webp \| jxl \| gif \| tiff \| svg \| pdf \| dxf \| dwg \| hpgl: {…options}}`, the gear's Format Settings. DWG appears only in builds that write it. `__settings` names the format shown). `ui.dialog.confirm` exports (a bad range or no folder keeps it open); on the web OK reads "Download" and the files download (several as one `.zip`). With params it runs `document.exportForScreens`: no `folder` returns the files (or with `zip: true` one zip) as `dataBase64`; with `openLocation` the first file is shown in the file manager, except for an export that a control request asks for. When `warnings` is not empty, an export into a folder or a download shows the first in the status bar as Save As shows a save's notes |
| Export for Screens' Assets tab, Asset Export panel | `ui.dialog.set` `tab: "assets"`, `assets: [asset id…]`; `window.panel {panel: "assetExport"}` | on the Assets tab of `exportForScreens` the `assets` field lists the checked asset ids (all of them when it opens); `ui.dialog.confirm` runs `assets.export3D {assets}` with the checked 3D assets when there are any, and `document.exportForScreens {assets}` with the other checked assets when there are any (nothing checked keeps it open; on the web each group downloads on its own, several files as one `.zip`) and OK reads "Export Asset". The Asset Export panel acts through `assets.*` and shares the format rows with the dialog (`assets.settings.set`). The dialog has the format presets menu (☰). In the dialog, `exportPreset` names the preset applied last (`ui.dialog.set` of it applies the preset it names, also when that preset is already applied, and `""` is none; in the menu, Custom or the checked preset turns the preset off and keeps the settings; a name that is not a preset's is an error and leaves the dialog as it was), and `__savePreset` holds the name being typed after Save Preset…. The panel menu applies presets through `assets.settings.set {exportPreset}` and holds Save As Preset…, Save Changes, Delete Preset, Import Preset… and Export Preset…. Import and Export use picked files. Its Use Artboard Size (a checkbox of the panel too), Create Sub-folders and Open Location after Export run `assets.settings.set {artboardSize}`, `{subfolders}` and `{openLocation}`, and `ui.inspect` lists the three as `assetExport`; its Format Settings… opens the dialog on the Assets tab with `__settings` set to the first row's format. When the panel would export 3D assets alone, Use Artboard Size and Format Settings… are off and their commands return an error that names the 3D Format setting (`assets.set3DFormat`). |
| `engine.execute` `file.exportSelection` | `{multiple?}` | File › Export Selection…: collects the selected objects as assets (`assets.add`). Omitted `multiple` uses the preference `exportSelectionPerObject` (off by default; it has no row in the Preferences window, and `prefs.set` changes it). Explicit `multiple: true` collects one asset per object and `multiple: false` collects one combined asset, overriding the preference. An explicit null also collects one combined asset. With one asset per object, an object inside another selected object is part of that object's asset and gets none of its own, and a selected path of a compound path stands for the whole compound path. Opens `exportForScreens` on its Assets tab with just them checked → `{assets}`. `document.exportSelection` with params still exports the selection in one go, without the options dialog (without `path`, the save panel picks the file first); with no params or `{}` the save panel picks the file and its format's options dialog follows, as after Export As, and the call returns `null` while the dialog is open (OK returns what `file.exportAs` returns, without `format` or `bounds`). `file.exportAs {path, exportSelection: true, …options}` writes the selection without a dialog |
| `engine.execute` `file.exportSelectionMultiple` | `{}` | File › Export Selection as Multiple Assets…: does what `file.exportSelection {multiple: true}` does, whatever `exportSelectionPerObject` says → `{assets}`. Any param is an error |
| CSS Properties panel | `window.panel {panel: "cssProperties"}`; `engine.execute` `css.copy` / `css.exportFile` | the panel shows `css.selection` of the selection (after Generate CSS, while nothing is selected, `css.generate`); its menu holds the options the commands take (`units`, `position`, `dimensions`, `unnamed`, `rasterize`). `css.copy {scope?, …options}` copies the CSS to the clipboard → `{css, rules, skipped, warnings}` (the last two are those of `css.selection` or `css.generate`, with one more warning when a rule refers to a picture of rasterized art, which a copy does not write); `css.exportFile {path?, scope?, …options}` writes `css.export` to `path` (else a picked file; the web downloads it) with the pictures of rasterized art next to it → `{path, rules, images, warnings}`. After either, the status bar shows `warnings` as Export As shows an export's notes |
| `ui.dialog.*` on `openAiEditingData` | `{field: "source", value: "pdf" \| "editable"}` | Opening a PDF-compatible `.ai` in the window can ask which version to open if readable editing data draws differently from the PDF artwork. The initial choice is PDF artwork. Confirm opens the choice and Cancel abandons the open. The headless `document.open` default still falls back to PDF artwork and `editingData: "always"` chooses the editing data. |
| `ui.dialog.*` on `importPdf` | `{field: "page" \| "allPages" \| "range" \| "cropTo" \| "password", value}` | opening (`app.open`, `file.open`) a PDF, `.ai` or `.ait` with a password, or one with several pages unless it is a `.ai` or `.ait` with its editing data or carries its VectorCraft document (those open whole), or placing (`file.place` without `page`) any of them with several pages or a password, opens the Import PDF dialog (`mode`: `open` or `place`; `pageCount`). While `__locked` is true, set `password` and `ui.dialog.confirm` to unlock it (a one-page file then opens or is placed). A file with pages to pick keeps the dialog open: the confirm replies as an accepted OK, nothing opens or is placed yet, and `ui.inspect` lists the dialog with `__locked` false. Then set `allPages: false` and `range` ("2-3, 5") to open some pages, or `page` to place one, and `cropTo` (`bounding`, `art`, `crop`, `trim`, `bleed`, `media`); `ui.dialog.confirm` opens or places them (placing keeps the other `file.place` params, such as `link`, `template` and `at`, in `__place`). Setting `path` makes `ui.dialog.confirm` read the file there instead; a path outside the read roots is refused as it is set. In `open` mode, a confirm while `__locked` is true with a changed `path` opens every page of that file at once. `previewed` (read-only) is true once the preview of the page, box and text shown has ended, and false again when one of them or `password` changes, and `previewError` (read-only) is why that preview has no picture, or `null`. After a refused OK, the dialog shows the answer to that OK in its place. `previewError` still gives the preview's reason. `document.open {pages, cropTo, password}` and `file.place {page, crop, password}` do the same without the dialog |

Swatch editors: `engine.execute` with `ui.swatchOptions {name}` opens the `swatchOptions` dialog for a colour swatch
(fields `name`, `spot`, `global`, `mode`: `gray`/`rgb`/`hsb`/`lab`/`cmyk`/`web`, `color`: `"#rrggbb"` or a colour object,
`preview`), which previews on the canvas while open; `ui.dialog.confirm` applies it with `swatch.edit` as one undo
step (none when nothing changed) and `ui.dialog.cancel` rolls the preview back. The sliders show `color` in `mode`, and
confirming converts it to that mode; the `color` field stays as it is until a slider, the hex field or a warning sets
it. Under the colour it shows the out-of-gamut warning (in RGB, HSB
and Lab) and the out-of-web-color warning (in every mode but `web`); a click on one sets `color` to the correction
and `mode` to `cmyk` for the gamut correction, or to `rgb` for a web correction of a `gray`, `lab` or `cmyk` colour.
The warnings are not fields: set `color` and `mode` to apply a correction from a script. For a gradient swatch the dialog has `name` only (it shows the
gradient) and OK renames it; pattern swatches open pattern editing instead. Dropping a gradient (or colour) on a
swatch of its kind in the Swatches panel with Alt held replaces it (`swatch.edit {name, paint}`), unless that is a
tint swatch. A swatch dragged from the panel with Alt held also replaces the swatch of its kind it is dropped on,
which keeps its name and place (`swatch.edit {name, paint: {swatch}}`); without Alt, or on a tint swatch or a swatch
of another kind, it moves.

Confirmations: deleting swatches from the Swatches panel opens a `confirm` dialog (one field, `choice`: `proceed`, the
default, or `cancel`); `ui.dialog.confirm` runs the command it asks about (here `swatch.delete`) and `ui.dialog.cancel` drops it.
Deleting Layers panel rows that include a layer or sublayer with art (`engine.execute` of `ui.layerDelete`, which the
panel's trash, its menu's Delete Selection and Delete or Backspace run) opens a `confirm` dialog too; its OK deletes
those rows with `layer.delete` in the document the question was asked in. `layer.delete` itself deletes at once.

New swatches and colour groups: `ui.newSwatch {spot?, global?, group?}` opens the `newSwatch` dialog prefilled from the active
fill or stroke (fields as in `swatchOptions`; of those, a gradient, a pattern or a tint only takes `name`). Its
`addToLibrary` (false each time it opens), `library` (a library's id, or `/new` for Create New Library) and `newLibrary`
(the new library's name) also add the swatch to a library, only on `ui.dialog.confirm`; when the library can't be saved,
or no library has its id and the name it had when the dialog opened, no swatch is made and the dialog stays open. `ui.newColorGroup {swatches?}` opens `newColorGroup` (fields `name`, `fromArtwork`, `toGlobal`, `includeTints`,
`swatches`); `ui.dialog.confirm` runs `swatch.new` / `swatch.newGroup`. `ui.colorGroupOptions {group?}` opens
`colorGroupOptions` (field `name`) for `group`, or without it for the
color group selected alone in the Swatches panel; its `ui.dialog.confirm` runs `swatch.renameGroup`. A refused name keeps
the dialog open; when another document is active, or the color group at the group's place in the list no longer has the
name and swatches it opened with, the confirm closes the dialog and renames nothing.

`engine.execute {command: "ui.colorPicker", params: {stroke?, color?}}` opens the Color Picker for the fill (or stroke) proxy. After `ui.dialog.set {field: "color", value: "#00FF00"}`, `ui.dialog.confirm` applies the color through `paint.setFill` / `paint.setStroke`. The other picker fields are `mode`, `webColors`, `swatches`, and `library`; `ui.inspect` reports their current values. `hex`, `channel`, and `webOnly` are not picker field names. When the proxy shows a gradient, `ui.dialog.confirm` changes the active stop (or freeform point), updating only the default when the proxy shows the default for new art.

Sample Color from Screen: `ui.sampleScreenColor {stroke?, picker?}` shows the system's color sampler (macOS; Linux through the XDG desktop portal's [PickColor](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Screenshot.html); Windows; browsers with an EyeDropper) and returns `null` at once. When the person at the computer clicks a color anywhere on the screen, it runs `paint.setFill` (or `paint.setStroke`) with that color as one undo step, or with `picker: true` sets the open Color Picker's `color`; a cancel (Escape on macOS, Windows and in browsers) leaves the colors as they were. The sampled display sRGB color is converted into the working RGB space. `ui.inspect` reports `screenSampler: true` until the sampler answers. On Windows, the sampler copies every monitor when it is shown and covers them with that still copy under a crosshair: a left click picks the copied pixel, read as sRGB (the colors of HDR and wide-gamut displays are not converted), and Escape, a click of another mouse button or switching to another window cancels. A screen that can't be copied puts a message in the status bar and ends the wait. On Linux, a session without a portal that has PickColor, a portal that does not return from the call within 25 seconds (VectorCraft's own limit) or leaves the bus before it answers, and a portal that ends the request in another way each put a message in the status bar and end the wait, so the sampler can be shown again. A portal that returns from the call and then neither answers nor leaves the bus keeps the sampler open. Without a sampler (FreeBSD, DragonFly BSD, NetBSD, OpenBSD, other browsers) the call returns an error. To read a color from VectorCraft's own window without a person, call `ui.screenshot`.

Graphic styles: `ui.graphicStyleOptions {name}` opens the `graphicStyleOptions` dialog (field `name`) for a style and
`ui.dialog.confirm` renames it with `graphicStyle.rename` (a name another style has returns an error and keeps the
dialog open); without `name` it names a new style made from the selection (`graphicStyle.new`).
`ui.mergeGraphicStyles {names}` opens the same dialog to name the style `ui.dialog.confirm` merges from them
(`graphicStyle.merge`). Deleting styles from the panel asks first with a `confirm` dialog (`graphicStyle.delete`).

Text styles: `ui.newCharStyle` and `ui.newParaStyle`, what Alt-click on New in the Character Styles and Paragraph
Styles panels runs, open the `newTextStyle` dialog (field `name`) for a style made from the text selected when it
opened; `ui.dialog.confirm` makes it with `charStyle.new` / `paraStyle.new` (a name another style has returns an error
and keeps the dialog open).

Symbols: `ui.symbolOptions` opens the `symbolOptions` dialog (field `name`) that the Symbols panel's New Symbol asks
first; `ui.dialog.confirm` makes the symbol from the selection with that name (`symbol.new`). F8 runs
`ui.symbolOptions` without params.

Gradient panel: double-clicking a stop on the panel's slider opens the same `gradientStop` popover next to the stop,
with the fields `tab`, `color`, `opacity` and `location`. The panel's stop eyedropper
selects the Eyedropper tool with the tool option `stop` (the tool to return to;
`tool.setOption {key: "stop", value: "gradient"}`): its next click on art
samples the colour there into the selected stop (`paint.sampleColor {color, stop}`) and switches back. Dragging a
swatch, a Fill/Stroke proxy or the panel's gradient thumbnail onto art runs `paint.setFill` / `paint.setStroke` (the
active proxy) with the paint's params and the object's `ids`; a colour dropped on the panel's ramp adds or recolours
a stop. Alt-clicking a color swatch in the Swatches panel recolors the selected stop as a drop on it does
(`paint.editGradient {stops}`), or the selected point of a freeform gradient (`paint.freeform.setPoint`); with no stop
or point selected, it paints the inactive Fill or Stroke.

Freeform gradients: double-clicking a point with the Gradient tool opens the same `gradientStop` popover on the selected
point (`paint.freeform.selectPoint`); its fields are `color` (hex), `opacity` and `spread` (percentages), applied by
`ui.dialog.confirm` through `paint.freeform.setPoint`. Its eyedropper chooses the Eyedropper tool and sets the
`freeformPoint` option to the tool to return to. The next click on art samples its color into the same point if it
is still current. Escape cancels a pick and switches back. When drawing a line, `ui.key` Escape ends that line.

Tool options: double-clicking a tool button runs `tool.options {tool}`. For `gradient` it opens the Gradient panel;
for `eyedropper` it opens Eyedropper Options, an `eyedropperOptions` dialog (fields `sampleSize` 1/3/5, `pickUp` and
`apply`, the attribute trees of `eyedropper.setOptions`) whose `ui.dialog.confirm` runs `eyedropper.setOptions` (what
`appearance.copyFrom` copies). For `hand` it fits the artboard in the window (`view.fitArtboard`) and for `zoom` it
shows 100% (`view.actualSize`). For `rotateView` it resets the view's rotation (`view.rotateReset`). For `rotate`, `scale`, `reflect` and `shear` it opens the same dialog as Object ›
Transform (`key` in `ui.inspect`: `object.<tool>`, such as `object.rotate`), or fails with `nothing selected`.
The returned `dialog` field holds `rotate`, `scale`, `reflect` or `shear`, respectively. For `selection`, `directSelection`,
`groupSelection` and `sharedPoints` it opens the Move dialog (`key` in `ui.inspect`: `object.move`), with the same failure, and returns
`dialog: "move"`. Move opens on the offset of the last
drag or Move (`dx`, `dy`) and with the `copy`, `objects` and `preview` it was last confirmed with (its `patterns` is
the `transformPatternTiles` preference, which its OK sets). For `selectByPath` it opens Select by Path Tool Options
(dialog `selectByPathOptions`, field `ignoreFillAreas`, off by default; OK runs
`tool.setOption {tool: "selectByPath", values}`), even without a selection. `ui.key` Enter with one of those eight
tools opens its dialog too (nothing happens without a selection for the first seven), with the transform tools' `origin`
at their reference point. For `lineSegment`, `arc`, `rectangularGrid`, `polarGrid` and `ellipse` it opens the tool's Tool Options: the dialog its
click opens (kind = the tool id) without `x` and `y`, whose `ui.dialog.confirm` runs
`tool.setOption {tool, values}` with the options changed in the dialog and draws nothing; the next drag with the tool and its click dialog use the values
(the line's `fillLine`, the line's and the arc's `join`, which only the tool's Tool Options have, the grids' Default Size `width`, `height` and `reference` too; the arc's and the grids'
`reference` is an index from 0 to 8, row by row from the top left). The ellipse's has `anchors` and `live` without the
click dialog's `width` and `height`; `live` holds the `keepEllipseAnchorsLive` preference and the arc's `easeEnds` the
`easeArcEnds` preference, and OK runs `prefs.set` for them when they changed. For `typeOnPath` and
`verticalTypeOnPath` it opens Type on a Path Options for the selected type on a path (`key` in `ui.inspect`:
`type.pathOptions`, which runs that command), or fails when no type on a path is selected. The returned `dialog` field
holds `command`. Gradient tool handles snap to
anchors, edges and smart guides; Shift constrains them to 45° steps from the `constrainAngle` preference.

Effect dialogs: `engine.execute {command: "effect.dialog", params: {effect, index?, item?}}` opens the `effect` dialog
(fields: the effect's parameters, `preview`). With `index` it edits that applied effect of `item` (null: the object's
effects) prefilled with its values, and `ui.dialog.confirm` runs `effect.setParams`; otherwise confirm runs
`effect.apply`. A dialog that edits an applied effect (the 3D dialogs too, Apply SVG Filter not) keeps what it
read in the objects it edits when it opens, or when the question below opens: their own effects for an edit of an
object's effects, their fills and strokes with their effects for an edit of a fill's or stroke's effect.
`ui.dialog.confirm` compares that with the confirmed drawing, which is the drawing without a preview in progress. When
they differ, or an object is gone, it fails with "The effects of the artwork changed while this dialog was open. Reopen
this dialog to continue.": the dialog stays open, changes nothing and records no undo step, and it previews nothing
while they differ. Only the state at OK counts: a change that was taken back before OK refuses nothing, and neither
does a change to what the edit does not read. A command that runs inside the dialog's preview leaves the confirmed
drawing as it was, so it does not refuse OK, and OK drops what that command did; `undo` and `redo` cancel the preview
and change the confirmed drawing. Choosing an effect that the list already has returns `{"pending": "effectExists"}` and
opens a question, which `ui.inspect` lists with key null and the field `choice` (`proceed` for Edit, `alternate` for Add
New): `ui.dialog.confirm` opens the applied effect's dialog, `ui.dialog.set {field: "choice", value: "alternate"}` then
confirm opens a fresh one that adds another, `ui.dialog.cancel` drops it. When what the question read has changed,
`ui.dialog.confirm` of Edit fails with the same sentence and opens no dialog: the question stays open for Add New or
`ui.dialog.cancel`. A confirm that gives its own `choice` is checked on that answer, not on the one the question holds.
After the drawing was reverted, or while another drawing is active, `ui.dialog.confirm` of either
answer fails with that reason and the question stays open. Pressing Edit or Add New then closes the question and shows
the reason in the status bar.
With several objects selected, the list is
the backmost object's, or the first selected object's when `aligned` is true or `item` is omitted and a row is active,
and, without `index`, the applied effect's dialog edits the effect found and its match in each other object, as
`effect.setParams` with `aligned: true` does, and not another effect at the same place in their lists. For a row named
by `item` without `aligned: true` it adds `itemFallback: true`, so an object with no equal row uses its row at the
same index; the object is edited only when that row has the effect's match, and is left out otherwise. Warp Options
without `index`, unless `aligned` is true or `item` is omitted and a row is active,
keeps the index of the Warp found
instead and names only the objects that have a Warp there, of whatever style: Warps of different styles are edited
together, and an object with another effect there is left out. A dialog opened with `index`, Warp Options and the 3D
dialogs included, adds neither the match nor that filter: it sends that index with the `item` and `aligned` its
caller gave. When `item` is omitted and a row is active, it edits the effect in that row instead, and its match in
each other object's equal row, else in its row at the same index (`aligned: true` and `itemFallback: true`), whatever
`aligned` its caller gave. Apply SVG Filter, which `effect: "svg.filter"` opens, is the exception: it keeps no row,
and its OK runs `svgFilter.apply` on the selection with the filter's name. Opened with `index`, it also sends that
index and the `item` and `aligned` its caller gave; with no `item`, `svgFilter.apply` reads the active row at OK.
Opened without `index`, it sends the name alone, so a given `item` or `aligned` is not used.
The Transform effect's dialog (`effect.dialog {effect: "distort.transform"}`) has Transform Each's controls: sliders
for `scaleH`, `scaleV` (%) and `moveH`, `moveV` (pt), an angle dial for `rotate`, then `copies`, `stackOrder`
(`"below"` or `"above"`, default `"below"`; omitting `stackOrder` behaves like `"below"` except on a brushed stroke,
where omitted keeps copies in one path while explicit `"below"` or `"above"` splits them into separate objects; on a
gradient fill or stroke row with Transform Patterns and Scale Strokes & Effects off, the row stays one path so the
order has no effect), `reflectX`,
`reflectY`, `reference` (0–8, the 9-point grid) and `random` (each object varies its own way, the same on every redraw).

Plug-in dialogs: `engine.execute {command: "plugin.dialog", params: {id}}` (Object › Plug-ins) runs an object filter
plug-in at once when it takes no parameters, else opens the `plugin` dialog: one field per declared parameter (named
after it) and, except for a heavy filter or a filter that runs in a Web Worker, `preview`. It previews `plugin.run`
on the canvas while open;
`ui.dialog.confirm` keeps the result as one undo step and `ui.dialog.cancel` rolls it back. Live-effect plug-ins open
the `effect` dialog (`effect.dialog {effect: "plugin.<id>"}`). An exporter plug-in with parameters opens the
`pluginExport` dialog once Export As has picked the file, with one field per parameter; `ui.dialog.confirm` writes the
file. An importer plug-in with parameters opens the `pluginImport` dialog when `file.openWith` is given no `params`,
with one field per parameter; `ui.dialog.confirm` opens the file. `ui.installPlugin {path?}` installs a `.wasm` (without
a path it asks for one); one that needs approval opens the `pluginInstall` dialog, which only a person can confirm
(`ui.dialog.confirm` and injected input are refused). When a control request opened it, directly or through a file
dialog, the reply adds `approval: "personMustStartInstall"` and nobody can confirm it: the person chooses Object ›
Plug-ins › Install Plug-in… to install the plug-in; see [plugins.md](plugins.md).

Panel plug-ins: each has a panel `plugin:<id>` that `window.panel` and `window.panel.*` show, hide, move, dock and
close as any panel. Unlike other panels, it is named only by that exact id: `plugin:` in lower case and the plug-in's
id as it is, not in another case and not by the panel's label; the Window › Plug-ins items are `window.panel {panel: "plugin:<id>", toggle: true}`, and
`window.pluginPanel {id}` shows one and leaves it be when it shows. `ui.docking` tells where it is. The panel sends its
plug-in `plugin.panelEvent` when it is first drawn after opening and when its fields are used, and draws the answers
to those: one sent with `engine.execute` changes what the plug-in keeps, not what its panel shows, until the panel's
next event.

Overprint Black: the Edit → Edit Colors → Overprint Black… menu item opens a `command` parameter dialog for
`edit.colors.overprintBlack` (fields `remove`, `percentage`, `fill`, `stroke`, `includeCmyBlacks`,
`includeSpotBlacks`); `ui.dialog.set` then `ui.dialog.confirm` runs it on the selection.

Color Guide: `color.harmony {color, rule, steps?, variation?, amount?}` returns the harmony group (base first) and
its variation grid; the panel draws the same grid. `ui.colorGuideOptions` opens the `colorGuideOptions` dialog
(fields `steps` 1–20, `amount` 0–100) and `ui.dialog.confirm` sets the panel's options, which `ui.inspect` reports
as `ui.color_guide` (`variation`, `steps`, `amount`). Save Colors as Swatches runs `swatch.new {colors: [...]}`
(one swatch per colour, one undo step). The panel menu's Show None, Black and White (`colorGuide.plain_colors`) shows or
hides the None, Black and White swatches beside the harmony rule, and `ui.inspect` reports it as
`ui.color_guide_plain_colors`; a click on one runs `paint.setFill` or `paint.setStroke` with `none: true`, or with black
or white in the document's color mode.

Color Wheel contrast: `color.contrast {color?, against?, opacity?, for?}` answers the WCAG 2 contrast ratio of the
active proxy's color against the color drawn behind the selection (`against: "below"`, the default) or against a given
color, with the AA and AAA results for normal text and large text and the AA result for graphics, and as `fix` the
closest color of the same hue that meets each level of the category `for` names (docs/mcp.md). The Color Wheel panel's
Show Contrast row shows the same answer for the category picked under Contrast For, with a chip of the fix color;
`ui.colorWheel {contrast?, contrastFor?, contrastBackground?}` sets the row, its category and a pinned background, and
`ui.inspect` reports them as
`ui.color_wheel`.

Color Guide Limit to Library: `ui.colorGuideLimit {library}` (a swatch library id or name, `"document"` for the
document's swatches, `""` for none) limits the panel's colours; `ui.inspect` reports it as `ui.color_guide_limit`, and
`color.harmony {..., limitTo}` answers the limited guide (every colour snaps to the library's nearest colour, ΔE 2000).
Edit or Apply Colors runs `ui.recolorDialog {colors, library?}` with the harmony colours: on the selected art it
recolours as usual; with nothing selected the colours themselves are the rows and `ui.dialog.confirm` saves them as a
new colour group (`swatch.newGroup`, named by the `groupName` field).

Color panel options: `ui.colorPanel {mode?, options?, recentColors?, rgbPercent?, popup?}` picks the panel's mode as its
panel menu does (`grayscale`, `rgb`, `hsb`, `cmyk` or `websafe`; the panel shows the active color's values in that mode
without changing the color or adding an undo step), shows (`options: true`) or hides (`false`)
the options, and checks (`recentColors: true`) or unchecks
(`false`) Show Recent Colors, which shows or hides the panel's Recent Colors row. Applied colors still join the list
while the row is hidden, and the Swatches panel keeps its own row. `rgbPercent: true` shows the RGB mode's R, G and B
in percent and `false` shows them from 0 to 255, as a double-click right of an RGB field switches them; the color does
not change, and Web Safe RGB and the hex field stay in 0 to 255. The color mixer in the popovers of the Fill and
Stroke chips (Control bar and Properties panel) and the gradient stop dialog show the Color panel's rows and follow
the same mode and `rgbPercent`. They have their own `options` and `recentColors`, shown to begin with, which
`popup: true` sets and answers instead of the Color panel's; the gradient stop dialog has no Recent Colors row, so
`recentColors` does not change it. `ui.colorPanel` answers `{mode, options, recentColors, rgbPercent,
shown}`: `mode` is null until a mode is picked, and `shown` is the mode the panel shows the color in, or `tint` for a
tint of a global or spot swatch. Another mode, `lab` included, answers an error, as does an `options`, `recentColors`,
`rgbPercent` or `popup` value that is not true or false. The desktop app keeps the settings with its preferences, and
`ui.inspect` reports the Color panel's as `ui.color_panel` (`mode`, `hideOptions`, `recentColors`, `rgbPercent`) and
the pop-ups' as `ui.color_popup` (`hideOptions`, `recentColors`). `ui.colorRgbPercent {}` (Toggle RGB Percent in the
command palette and Keyboard Shortcuts) switches R, G and B between percent and 0 to 255 and answers true when they show in percent; a parameter answers an
error and changes nothing.

Swatch Strip panel (`window.panel {panel: "swatchStrip"}`): a None chip, then the document's color swatches (the
swatches outside any color group, then each group's; gradient and pattern swatches are left out), in a row of chips
that wraps to the panel's room and scrolls when they do not fit. `window.panel.dock {panel: "swatchStrip", anchor:
"canvas", placement: {"Edge": "Bottom"}}` docks it along the window's bottom edge, where the chips run across in one
line. Alone in a dock column or a floating window, the strip narrows to one chip.
A click on a chip runs `paint.setFill {swatch}` (`{none: true}` for None) and a right-click, an Alt-click,
Shift+F10 (or the Menu key off macOS) on the focused chip, or a screen reader's context menu action runs `paint.setStroke`, both
with `focus: false`, so the active proxy stays as it was. While the color of a condition or the Replace color of the
Advanced Search & Replace panel is active (its chip was clicked or focused last, or its eyedropper is on), these actions
and clicks in the dockable Swatches panel set the field without painting the art. The field accepts solid color swatches and None. Choosing a gradient
or pattern swatch leaves the field as it is and shows a status message. The first Escape turns off an armed eyedropper,
and the next Escape ends the active field.
You can drag a color chip onto art, onto a Find or Replace color, or to another place in the Swatches panel. Dropping
it on the canvas where there is no art places a rectangle filled with the swatch. The None chip takes the paint off
the art it is dropped on and sets a Find or Replace color to None. The Swatches panel and the canvas where there is no
art do not accept the None chip. A Find or Replace color takes a solid color or None dragged from any panel, whether
or not the color is active, and records no undo step.

The Fonts panel (`window.panel {panel: "fonts"}`, desktop only) has a Browse tab that searches the font list on this
computer. The list starts as the one that ships with the app and reflects updates and sources added in Font Sources.
The Installed tab lists installed fonts. Type selected in the document is the preview text.
Install downloads a family into the font store the Craft apps share, and the font is then in the font menus. Install also
copies it into the operating system's font folder for other apps, unless its menu's choice for Craft apps only is
picked. Apply runs `text.setStyle` (`text.setRangeStyle` while the Type tool edits text) as one undo step, or
`text.newTypeStyle` when no type is selected. No font downloads until the person has allowed downloads, and opening and
searching the panel makes no request unless the font store's settings name a preview service. A click the control channel
injects cannot allow downloads, install fonts or remove them.
Font Sources… in the panel menu (`ui.fonts.sources`) opens a dialog with the built-in font sources and the ones the
person added. A person can add a source by the `https` address of its index, edit the address of an added source,
remove an added source, or update the font list. The Fonts panel and the Missing Fonts dialog use the new list.
The Retype panel looks up similar fonts in that list too, in the built-in sources only. The dialog has no fields for
`ui.dialog.set`, and injected input cannot add or remove a source, edit its address, or update the font list.

Color Themes panel (`window.panel {panel: "colorThemes"}`): its Create tab makes a theme on a harmony wheel and its
My Themes tab lists the saved themes; every action runs a command (`colorTheme.save`, `colorTheme.delete`,
`colorTheme.addToSwatches`, `swatch.newGroup` for the theme being made), and `colorTheme.list` reads the library.

Color Wheel panel (`window.panel {panel: "colorWheel"}`): a hue ring around a saturation and brightness square. A
pick runs the commands the Color panel's sliders run: `paint.setFill` or `paint.setStroke` with `keepModel`,
`paint.editGradient` for a gradient's selected stop, and `paint.freeform.setPoint` for a freeform gradient's selected
point (the first stop or point when none is selected). A hue picked on the ring or the box's hue strip for
black, white, a gray or None is at full saturation and brightness. A tint too faint for an 8-bit color counts as gray.
`ui.colorWheel {view?, channel?, sliders?, gamut?, harmony?, harmonyRule?, opacity?, hexField?, vision?}` shows the
wheel or the box (a color field with a channel strip at its right), picks the box's channel, shows OKLCH Sliders, HSL
Sliders or neither, grays out the colors the CMYK space cannot print, shows the other colors of a harmony rule as
markers on the wheel's ring, checks or unchecks Show Opacity (an opacity row under
the wheel or the box) and Show Hex Field (a field for a hex or CSS color), and shows or hides the color vision row; it
returns the settings, and `ui.inspect` reports them as `ui.color_wheel`.
The key `sliders` takes (`"oklch"`, `"hsl"` or `"none"`; `"oklch"` is an error while the active document's RGB space, its assigned
profile or else the working RGB space, is not sRGB), and the settings carry it too.

Edit Colors dialogs: `ui.colorBalanceDialog` opens Adjust Colors (`colorBalance`: fields `mode` `gray`/`rgb`/`cmyk`/
`global`, the channels `r` `g` `b` / `c` `m` `y` `k` / `gray` / `tint` (global mode) from −100 to 100, `convert`, `fill`, `stroke`,
`preview`) and `ui.saturateDialog` opens Saturate (`saturate`: `intensity` −100..100, `preview`). Both preview on the
canvas while open; `ui.dialog.confirm` keeps the result as one undo step (`edit.colors.adjustBalance` /
`edit.colors.saturate`) and `ui.dialog.cancel` rolls it back. Global mode answers with an error until tints of global
and spot colours exist; the dialog then stays open.

Recolor Artwork: `ui.recolorDialog {colors?, library?, group?, preset?}` opens the `recolor` dialog on the selected art
(`colors`: a count for an n-colour job, or colours to assign as the new colours; `library`: Limit to Library, a library
or `"document"`, `""` for the first library; `group`: a colour group, Edit or Apply Color Group). With `preset: true`
(the Edit › Edit Colors › Recolor with Preset items) it first opens the `recolorPreset` dialog, which asks whether to
limit the colors to a swatch library: its field `limitTo` (a library id, `"document"`, or `""` for None) starts on
`library`, and its OK opens the `recolor` dialog with `colors` and that library; `preset: true` with `group` is an
error. Fields: `rows` (`[{from: [keys], to: key, exclude?, tint?, model?}]`
as `recolor.reduce` returns them), `colors` (null for Auto), `method`, `preserveWhite`, `preserveBlack`,
`preserveGrays`, `limitTo`, `groupName`, `tab` (`assign` or `edit`), `rule` (harmony id), `linked`, `preview`,
`sliderMode` (the mode of the color sliders under the rows: `hsb`, `rgb`, `cmyk`, `lab`, or `tint` for a row whose new
color is a spot color of the library; unset, they show the new color's own model). The sliders edit the first selected
row's new color and give that row `model: "new"`, so the preview and confirm give only that row's art the color in
the sliders' mode; another edit of the row's new color, Reset and rows reduced again remove it. The Edit tab shows the
same sliders under the wheel, and its mode menu also has Global Adjust (`sliderMode: "global"`): Saturation,
Brightness, Temperature and Luminosity sliders that set `globalAdjust` (`{saturation, brightness, temperature,
luminosity}`, percent from -100 to 100, 0 by default). The dialog sends a non-zero `globalAdjust` as `recolor.apply`'s
`globalAdjust` in every slider mode, so one slider changes every recolored color at once and the rows keep their new
colors; colors opened alone are saved as a group with the change. `display` sets how the Edit tab shows the new
colors: `smooth` (the smooth wheel, also when unset; each opening starts there), `segmented` (a wheel of solid patches,
24 hues by 5 saturations, whose markers move as freely) or `bars` (a solid bar per recolored color in row order; a click
selects its row for the sliders and a drag moves the row without changing a color; the moved row keeps the color group
swatch it took). `wheelTool` turns on a wheel tool
on either wheel: `add` (the Add Color tool) adds a click as a new color, the hue and saturation clicked at the selected
color's brightness (the base color's when none is selected; the patch's color on the segmented wheel), in a new row with no current colors (`from: []`) and
`added: true` that becomes the selected row; `remove` (the Remove Color tool) removes the color of the marker clicked.
`wheelAxes: "hueBrightness"` makes both wheels show hue and brightness: brightness runs from black at the center to
full at the edge, the wheel is drawn at the selected color's saturation (the base color's when none is selected), a marker drag sets hue and brightness, the slider
under the wheel sets saturation, and Add Color adds the hue and brightness clicked at the selected color's saturation.
`hueSaturation`, unset (each opening) or any other value shows hue and saturation; switching changes no color. A color bar's
right-click menu has Remove Color too. The base color can't be removed. A removed color's row is dropped, unless it
has current colors and art or a group is open: it then keeps them with `to: null`, that art keeps its colors, and the
group's swatch at that place is removed, unless the row is excluded: an excluded row with current colors leaves the group's swatch at its place as it is. A row with no current colors recolors no art; with a group, the new color of
one with `added: true` that is not excluded is added to the group after the group's other colors, and a row made with New Row adds none.
The base color is the row with `base: true`, or the first color the Edit tab shows when no row has it; the harmony rules
build from it, and selecting another color for the sliders leaves it the base. A right-click on a wheel marker or a
color bar opens a menu with Set As Base Color (moves `base: true` to that row), Select Shade (a grid of the color's hue
at 7 saturations, 0% to 100%, by 7 brightnesses, 100% down to 14%; a click moves the color there as a drag of its
marker would, so linked colors follow), Color Picker and Remove Color; the base color's menu has neither Set As Base
Color nor Remove Color. A right-click elsewhere on either wheel offers Add New Color, which adds a color as the Add
Color tool does. A color added on the line from the center to a marker moves with that marker while the colors are
unlinked: the marker's row gets `tie: n` and the added row `follows: n`, and dragging the marker, or Select Shade on
it, moves every row that follows its `tie` by the same change. Set Current Color As Base Color, before the color chips,
makes the selected color the base. The rows keep these marks when Randomize (`recolor.randomize`) or Prominent Colors
(`recolor.weigh`) changes them, and the rows the dialog sends `recolor.apply` leave `base`, `tie` and `follows` out.
`groupStorage` shows the Color Groups list (true when the dialog opens); setting `group` to a color group's name makes
it the group being edited, as opening on it does, and refuses a name no group has; `groupAction` (`save`, `new` or
`delete`) runs the list's Save Changes, New Color Group or Delete button on the next frame, or first on confirm (see
`docs/mcp.md`). Setting `colors`, a preserve flag or `limitTo` reduces the rows again (also on `ui.dialog.confirm`).
The dialog previews
`recolor.apply` on the canvas; confirm keeps it as one undo step (with a group, the group is rewritten in the same
step; with no art selected only the group changes). In the Swatches panel, double-clicking a colour group's folder,
or the options button while a group is selected, opens it.

`color.used {selection?, limit?}` lists the colors of the selection, or with nothing selected the colors of the art
`select.all` takes, most used first, as `recolor.colors {}` counts them. Each entry adds `color`, the color in its own
model as the paint commands take it, and `tint`, the percent of its global `swatch` it is, to three decimals. The
swatch and tint come from the color's first linked use in paint order; a plain use goes before a gradient stop that
mixes a spot ink with process inks, and a color only such stops link has no `swatch` here. `selection: false` reads
the art `select.all` takes while something is selected, and the answer's `selection` says whether the colors are
the selection's. `limit` keeps only the most used entries, and the answer's `uses` counts the uses of every color.
The selection does not change. The Color Wheel panel's Show Document Colors row (`ui.colorWheel {documentColors:
true}`) shows these colors.

Library panel: `engine.execute {command: "window.swatchLibrary", params: {library}}` opens the read-only library
panel on a swatch library (`ui.inspect` shows it as `library_panel: {kind, id}`; `library: null` closes it).
Clicking a swatch there runs `swatch.library.add {library, names: [name], apply}` (the active proxy, or the other
one with Alt), so one undo step adds and applies it; Shift/Cmd-clicks select swatches and colour groups for
Add to Swatches.
`window.swatchLibrary.other {path?}` loads a library file (or another document's swatches) and opens it there;
opening a `.vcswatches`, `.gpl` or `.ase` file with `app.open` does the same. A file with the same extension and
bytes as a User Defined library opens as that library. `ui.saveSwatchLibrary {names?}` opens the
`saveSwatchLibrary` dialog (fields `name`, `format`: `vcswatches`/`gpl`/`ase`/`css`, `user`: save to the user library
folder, `selectedOnly` with `names`); `ui.dialog.confirm` runs `swatch.library.save` (to a file it asks for a path
and suggests `name` with the format's extension as the file name; the web downloads the file under that name).

Graphic style libraries open in the same panel: `window.graphicStyleLibrary {library}` (`library_panel: {kind:
"graphicStyles", id}`; `library: null` closes it). Clicking a style there runs `graphicStyle.addFromLibrary {library,
name, apply: true, add}` (`add` with Alt), adding and applying it in one undo step, or, with nothing selected, adding
it and setting it for the next object drawn; Shift/Cmd-clicks select styles for Add to Graphic Styles.
`window.graphicStyleLibrary.other {path?}` loads a `.vcstyles` file (or another
document's graphic styles) and opens it there; opening a `.vcstyles` file with `app.open` does the same. The User
Defined libraries are `window.userGraphicStyleLibrary1`…`10` in Window → Artwork Libraries → Graphic Style Libraries.
With Window → Show All Panels in One List on, the library menus are in Window itself, without Artwork Libraries.
`ui.saveGraphicStyleLibrary {names?}` opens the `saveGraphicStyleLibrary` dialog (fields `name`, `user`: save to the
user library folder, `selectedOnly` with `names`); `ui.dialog.confirm` runs `graphicStyle.saveLibrary` (to a file it
asks for a path and suggests `name` with `.vcstyles` as the file name; the web downloads the file under that name).

Symbol libraries open in the same panels: `window.symbolLibrary {library}` (`library_panels` kind `symbols`; `library:
null` closes them). Clicking a symbol there runs `symbol.addFromLibrary {library, name}`, adding it to the document's
Symbols in one undo step; Shift/Cmd-clicks select symbols for Add to Symbols, and a symbol dragged onto the canvas runs
it with `place: true` and the drop point as `x`, `y`. `window.symbolLibrary.other {path?}` loads the symbols of any
document VectorCraft opens (a saved symbol library is a `.vectorcraft` document) and opens them there. The User
Defined libraries are `window.userSymbolLibrary1`…`10` in Window → Artwork Libraries → Symbol Libraries. `ui.saveSymbolLibrary {names?}`
(Save Symbols…, the Symbols panel's Save Symbol Library…) opens the `saveSymbolLibrary` dialog (fields `name`, `user`:
save to the user library folder, `selectedOnly` with `names`); `ui.dialog.confirm` runs `symbol.saveLibrary` (to a
file it asks for a path and suggests `name` with `.vectorcraft`).

Brush libraries open in the same panels: `window.brushLibrary {library}` (`library_panels` kind `brushes`; `library:
null` closes them). Clicking a brush there runs `brush.addFromLibrary {library, name}`, adding it to the document's
Brushes in one undo step, with `apply: true` when paths are selected (they take the brush in the same step; the step is
Apply Brush when the document has the brush already and the click only applies it);
Shift/Cmd-clicks select brushes for Add to Brushes. A brush dragged onto a path runs it with `apply: true` and that
path as `ids`, and one dragged onto the Brushes panel runs it without. `window.brushLibrary.other {path?}` loads the
brushes of any document VectorCraft opens (a saved brush library is a `.vectorcraft` document) and opens them there.
The User Defined libraries are `window.userBrushLibrary1`…`10` in Window → Artwork Libraries → Brush Libraries. `ui.saveBrushLibrary
{names?}` (Save Brushes…, the Brushes panel's Save Brush Library…) opens the `saveBrushLibrary` dialog (fields
`name`, `user`: save to the user library folder, `selectedOnly` with `names`); `ui.dialog.confirm` runs
`brush.saveLibrary` (to a file it asks for a path and suggests `name` with `.vectorcraft`).

Tile Edge Color: Object → Pattern → Tile Edge Color… (`ui.tileEdgeColor`) opens the `tileEdgeColor` dialog (field
`color`: `#rrggbb` or a preset name such as "Light Blue"); `ui.dialog.confirm` sets the preference
`patternTileEdgeColor` (`prefs.set`), the colour pattern editing mode draws the tile edge and the swatch bounds in.
A `color` with an alpha part (`#rrggbbaa` or `#rgba`) is an error, and the preference does not change.

Window title bar: on Windows the window has no OS decorations and the app bar is the title bar. On Linux and the BSDs
the app bar is the title bar by default only on a Wayland session without server-side decorations, such as GNOME, in a
window not opened through XWayland. Elsewhere the desktop draws the frame and the app bar has no caption buttons
unless Title Bar is set to VectorCraft or an environment override selects the app frame. The
caption buttons (Minimize, Maximize/Restore, Close) are 46 pt each. When the app draws the frame, the caption layout
comes from the shared window policy, including when Title Bar is set to VectorCraft or the title bar environment
override selects the app frame. On Linux, FreeBSD, OpenBSD, and NetBSD, GNOME reads
`button-layout` from `org.gnome.desktop.wm.preferences` through `gsettings`, with fallbacks to
`gtk-decoration-layout` in GTK 3's `settings.ini` and then Close on the right. KDE reads the button order from `kwinrc`. Tiling and
other desktops read GTK's layout and fall back to Minimize, Maximize, and Close on the right. A usable layout places
the buttons it names on the listed sides in order. A usable `VECTORCRAFT_CAPTION_LAYOUT` overrides the desktop layout,
with `CRAFT_CAPTION_LAYOUT` read when the app-specific variable is unset. Drive the caption buttons with
`ui.click` if needed. Close runs `app.quit` (the same `saveChanges` questions for modified documents), and empty bar space and the 5 pt window edges move and resize the window. Preferences › User
Interface › System Title Bar on Windows, or Title Bar set to System on Linux and the BSDs (`systemTitleBar`, read when
the app starts), gives the window its OS decorations back instead: the OS title then shows the active document (`*name — VectorCraft` with unsaved changes). The app
bar's own controls start with the VectorCraft icon, the ArtCraft mark and Home in every window frame and in the web
build; a click on the ArtCraft mark opens About VectorCraft (`help.about`). On macOS the window
buttons are centered on the app bar; the app bar of the web build has no window buttons.

On Linux and the BSDs, Preferences › User Interface › Title Bar is one choice over two saved preferences, both read
when the app starts and off by default. Automatic turns both off. System turns `systemTitleBar` on and `appTitleBar`
off. VectorCraft turns `appTitleBar` on and `systemTitleBar` off: the app bar is then the title bar also in the sessions
where the desktop would draw the frame, which are X11 sessions, Wayland compositors that draw server-side decorations
such as KDE Plasma, and a window opened through XWayland. `prefs.set` and `ui.dialog.set` take the two preferences by
their keys; with both on, `systemTitleBar` takes precedence and Title Bar shows System. `VECTORCRAFT_TITLEBAR` (`app`,
or `system` or `desktop`) takes precedence over both for the run it is set in: `app` keeps the app bar as the title bar
with `systemTitleBar` on. Only the values `app`, `system` and `desktop` take precedence (case-sensitive, surrounding
spaces ignored); any other value, such as `unknown`, is ignored. While `VECTORCRAFT_TITLEBAR` is unset, `CRAFT_TITLEBAR`
works the same way. On Linux and the BSDs, an active override dims Title Bar and the note names the variable.
Without an override, the note says which frame Automatic uses in the current session and that the choice applies at
the next start. A Linux Display Server change is reflected in the note at the next start.
On Windows, an active override dims the System Title Bar checkbox and the note names the variable.
Without an override, the checkbox's note says the choice applies at the next start.
On Linux and the BSDs, the Keyboard Shortcuts entries Title Bar (System) and Title Bar (VectorCraft) select that
saved choice. Triggering the shortcut for the selected choice switches back to Automatic. Existing bindings for
the two title bar preferences carry over to these entries.

Fill/Stroke chips and panel shortcuts: the Control bar's and Properties' Fill and Stroke chips bring their proxy
forward (`paint.toggleActive {fill}`) and open a popover with the Swatches panel (Shift-click: the Color panel's mixer);
a swatch clicked there runs `paint.setFill` / `paint.setStroke`. The popover's eyedropper closes it and selects the
Eyedropper tool with the tool option `paint` (the tool to return to): the next click on art samples the color there into
that fill or stroke (`paint.sampleColor {color}`) and switches back. In the mixer, while it edits a gradient stop or a
freeform point, it sets `stop` or `freeformPoint` for that stop or point. The Properties panel has the chips with nothing selected
too (they set up the next object), with the Control bar's Stroke link (the Stroke panel as a popover) and weight
spinner. Panel keys (Brushes F5, Color F6, Layers F7, Color Guide Shift+F3, Graphic Styles Shift+F5, Appearance
Shift+F6, Align Shift+F7, Transform Shift+F8, Info Cmd+F8, Gradient Cmd+F9, Pathfinder Cmd+Shift+F9, Stroke Cmd+F10,
Transparency Cmd+Shift+F10, Attributes Cmd+F11, Symbols Cmd+Shift+F11, Character Cmd+T, Paragraph Cmd+Alt+T, Tabs
Cmd+Shift+T, OpenType Cmd+Alt+Shift+T; Cmd is Ctrl on Windows and Linux) run `window.panel {panel}`, can be changed in
Edit › Keyboard Shortcuts (entry `panel:<id>`, every panel) and pressed with `ui.key`; `ui.menu.list` shows them on
the Window menu's items.
`window.panel` takes a panel id in any case or the panel's display label (`"Layers"`, `"Color Guide"`).

Collapsing the dock: `window.collapseDock {collapsed?}` (the » / « on the dock's column bar; omitted toggles the
outer column) collapses every expanded dock column to icons (`true`) or expands the outer column, Properties |
Layers | Libraries (`false`). A panel in a collapsed column opens as a flyout from its icon, as `window.panel` does
(`ui.open_panel` in `ui.inspect`, `flyout` in `ui.docking`); the state is `ui.dock_collapsed`.

Floating tool groups: dragging or clicking the tear-off bar down a tool group's flyout (or releasing the long press
that opened it over the bar) floats the group as a strip of tool buttons, moved by the same bar and put back in the
toolbar by the × at its top; `window.floatTools {tool, floating?}` does the same for the group of the current
layout holding `tool` (omitting `floating` toggles). A new strip requires several tools. You can put back a strip
that Edit Toolbar leaves open with one tool. A strip is titled, and read by screen readers, after its
group's first tool (Pen Tool Group). Window › Tools hides the strips with the Tools panel and
reopens each strip hidden with it if a group in the current layout starts with the strip's first tool, even
when that tool is alone. Switching between the Basic and Advanced toolbars closes an open strip whose group the new
toolbar does not have, and so does an Edit Toolbar edit or reset that changes the toolbar and leaves no group
starting with the strip's first tool. While a group floats, the presses
that open its flyout raise the strip instead. The strips (`ui.floating_flyouts` in `ui.inspect`: the group's tools
and the strip's top-left corner) are saved with the preferences and in user workspaces; the built-in workspaces
float none.

Edit Toolbar: the ••• button at the bottom of the toolbar (or `window.editToolbar {open?}`) opens the All Tools
drawer beside the toolbar; Escape or a click outside closes it. While it is open, `ui.drag` a tool from it onto the
toolbar to add it (onto a button's top or bottom edge: its own slot before or after; onto its middle: into its
group), from the toolbar into it to remove it, or within the toolbar to move it. `toolbar.addTool {tool, slot?,
place?}`, `toolbar.removeTool {tool, group?}` and `toolbar.reset` do the same for the current Basic or Advanced
toolbar and return its slots; the edits (`ui.toolbar_edits`) are saved with the preferences. The drawer lists
the tools one per row (icon, name, shortcut), each flyout group framed together under its heading; its ☰ menu
has the Basic and Advanced toolbars, the one the Tools panel shows checked (`window.toolbarAdvanced {advanced}`),
then New Toolbar and Manage Toolbars, and its footer has Restore Defaults. Its Show section (`toolbar.show {control?, on?}`, `control` one
of `fillStroke`, `coloring`, `drawMode`, `screenMode`) shows or hides the controls under the toolbar's tools,
saved with the preferences (`ui.toolbar_show`). The toolbar names its groups only with Preferences › User
Interface › Show Tool Group Labels, off as it ships (#1736).

New Toolbar: Window › Toolbars › New Toolbar… (or New Toolbar… in the drawer's ☰ menu) asks for a name, and
`window.toolbar.new {name}` makes the toolbar at once: a blank toolbar that floats on its own, moved by its title
bar; its tools scroll when the window is too short for them. The title bar's × hides it, and its double arrow
(`window.toolbarColumns {toolbar, double?}`) shows its tools in one column or two. Window › Toolbars lists each
toolbar by its name, and its item (`window.toolbar.custom {name, show?}`) shows or hides it. Window › Tools hides
the Tools panel alone, and Tab hides these toolbars with the other panels. Window › Tools after Tab shows the Tools
panel without them. A toolbar shown with its item or made with New Toolbar after Tab shows alone, and the other
toolbars Tab hid are turned off. A toolbar's ••• button
(`window.editToolbar {toolbar}`) opens the All Tools drawer beside it, and the drawer's drags and
`toolbar.addTool`, `toolbar.removeTool` and `toolbar.reset` with `toolbar` edit it. The + button above the •••
button (Add Tool…) opens a menu whose Add Tool submenu has every tool, in a submenu for each of the drawer's headings: a
click on a tool runs `toolbar.addTool {tool, toolbar}`, which puts it at the end, and the tools under its Remove Tool
heading run `toolbar.removeTool {tool, toolbar}`; the tools already in the toolbar are dimmed under their headings. The menu opens beside the
toolbar, level with the + button, or under or over the + button's row when it fits on neither side. With
`addToolSubmenus` off, the menu lists the tools and their headings itself. The drawer has no Show section
there. The same menu's Add Command submenu searches the Command Palette's results other than tools, and a pick runs
`toolbar.addCommand {command, toolbar}`, which puts a command button at the end of the toolbar, after its tools;
`toolbar.addCommand {command, toolbar, at}` moves one to place `at` among the command buttons (Move Up and Move Down
in the button's context menu), and `toolbar.removeCommand {command, toolbar}` takes one off (Remove Command in the
menu, Remove from Toolbar in the context menu). `command` is a palette result's id: a command's id, or
`plugin:<id>`, `effect:<id>` or `panel:<id>`; or a menu bar item's, which the menu's Add Menu Item submenu adds: a
command's id, a space and the item's params as JSON with no spaces (`object.align {"horizontal":"left"}`), or `menu:`
and the English menu path of an item that is not built yet. A click on the button runs what the command's menu item
runs, and the button is dimmed while that item is, and pressed while it is checked. A missing `toolbar` is an error for both and changes nothing. For
`toolbar.addCommand`, an unknown command, a tool, a command that needs params a click does not give
(`toolbar.addTool`) or a place past the end is also an error and changes nothing. `toolbar.removeCommand` with a
command the toolbar has no button for, a tool's id included, is not an error: it answers with the toolbar's command
buttons unchanged. A command that is no longer installed keeps its button, dimmed, and `toolbar.removeCommand` still
takes it off.
`toolbar.renameCommand {command, toolbar, label?}` (Rename Button… in the button's context menu, which opens a
dialog; without `label` the command opens that dialog and returns null) gives a button a label of its own, and
`toolbar.addCommand` takes the same optional `label`. The label loses the spaces at its ends and has at most 64
characters; an empty one, on either command, gives the button its command's label again. The hover text still shows
the command's name and shortcut, and a screen reader says the label and then the command's name, or only the label
when it is the command's label or name. A longer label, a
label that is not text or a button the toolbar does not have is an error and changes nothing. `toolbar.removeCommand`
and `toolbar.reset` drop a button's label with it.
`window.floatTools {tool, toolbar}` floats one of its groups. A strip hides with its toolbar and reopens if a group
of several tools in the current layout starts with the strip's first tool.
`window.toolbar.list` returns the toolbars (`ui.custom_toolbars` in `ui.inspect`: name, slots, commands, labels,
shown flag, two-column flag, top-left corner, the groups torn off it, and `dock` and `dock_right` while docked or once
docked). Its `slots` are the ones the toolbar shows, numbered as `slot` of `toolbar.addTool` counts them: the tools of a
plug-in that is not installed are left out.
`window.toolbar.dock {name, side?, order?}` docks a toolbar as a column of the dock along the window's left or right
edge, and `window.toolbar.float {name, x?, y?}` floats it again; dragging its title bar does the same (see the docking section in `docs/mcp.md`). They are kept with the workspace they were made in:
switching workspaces shows that workspace's toolbars, Reset Workspace keeps them, and New Workspace starts the new
workspace with a copy of them.

Manage Toolbars: Window › Toolbars › Manage Toolbars… (or Manage Toolbars… in the drawer's ☰ menu,
`window.toolbar.manage`) lists these toolbars. A new name typed for the selected toolbar renames it at Enter, when
the text box loses focus, or at OK (`window.toolbar.rename {name, to}`; the name must not be empty, longer than 200
characters or another toolbar's, whatever the case). The + button copies the selected toolbar with its tools as
"`name` Copy", shown a little below it and below earlier copies (`window.toolbar.duplicate {name}`), and with none
selected it makes a blank toolbar called "Toolbar N" (`window.toolbar.duplicate {}`). The trash can deletes the
selected toolbar and the groups torn off it (`window.toolbar.delete {name}`). Renaming or deleting a toolbar closes
the drawer and a group's flyout open on it; a new name that changes only the case leaves them open. Each change is
kept with the current workspace.

The Contextual Task Bar's handle (the grip at its left end) lets you drag the bar within its placement area.
The area leaves a gap at the canvas edges and excludes the scroll bar strips in modes that show them.
These limits also apply when the window shrinks. Unpinned, the bar keeps that offset as it follows the selection, until
another document becomes active. Its More Options (…) menu has Hide Bar (`window.taskBar`); Pin Bar Position
(`window.taskBar.pin {pinned?}`, omitted toggles, checked while pinned), which holds the bar where it is across
selection changes (the handle still moves it) and, turned off, lets it follow the selection again from there; Reset
Bar Position (`window.taskBar.reset`), which unpins it and puts it back under the selection; and Show Properties
Panel. As in Illustrator, neither the position nor the pin is saved: each launch starts with the bar under the
selection.

The Quick Pen toolbar shows while the Quick Pen tool is active and Window › Toolbars › Quick Pen Toolbar
(`window.quickPenToolbar`; Window › Quick Pen Toolbar with Show All Panels in One List on) is on. Its handle drags it as the Contextual Task Bar's does. Its buttons set the tool's
action and flip an aimed, held, or placed arc with a free starting direction (`tool.quickPen.flipArc`), and its More Options (…) menu has Hide Toolbar
(`window.quickPenToolbar`), Pin Toolbar Position (`window.quickPenToolbar.pin {pinned?}`) and Reset Toolbar Position
(`window.quickPenToolbar.reset`). `docs/mcp.md` (Drawing with the Quick Pen tool) says where it sits.

The Compound Shapes add-on's setting, `window.pathfinder.compoundShapes` (omitted params toggle; checked while on; kept with the
preferences; off by default), swaps what a click and an Alt-click do on the Shape Mode buttons (the Pathfinder panel's, the
Properties panel's Pathfinder buttons and Unite Quick Action, and the Contextual Task Bar's Unite): on, a click makes a compound shape
(`object.compoundShape.make`) and Alt-click gives the permanent Pathfinder result. With members of a compound shape selected, a
click gives them the clicked mode (`object.compoundShape.setMode`) and Alt-click makes a compound shape of the two or more
selected objects, whether the setting is on or off. The setting's submenu, Object › Plug-ins › Compound Shapes, also lists Make, Release and Expand
Compound Shape.

While the Free Transform tool (E) is active, a small widget appears near the canvas's top left. Its placement area
excludes the scroll bar strips in modes that show them. The widget holds Constrain above the tool's three modes,
Free Transform, Perspective Distort and Free Distort. The buttons set the tool's
options, as `tool.setOption {key: "mode", value: "free"|"perspective"|"distort"}` and `{key: "constrain", value}` do:
Constrain acts as Shift held for proportional scaling, constrained moves, and rotations in steps set by
`rotationShiftStep`. In Free Distort it keeps a corner on its diagonal, and in Perspective Distort it is disabled. The
modifier keys still work while dragging (Cmd on a corner distorts it freely, Cmd+Alt+Shift in perspective, Cmd on a
side shears). With something selected, the Contextual Task Bar shows the same buttons.

Ruler guides are layer objects: `guide.add` puts a guide on the current layer (or `layer`), where it shows, hides,
locks and is deleted with its layer and is listed in the Layers panel (a click on its row selects it, a drag onto
another layer's rows moves it there); `guide.setLayer {index?, indexes?, layer}` moves guides to another layer, and
`guide.list` gives each guide's `layer`, `shown` and `editable`. Guides on a hidden or locked layer leave the selection
and can't be picked, moved or deleted, and no guide goes onto a locked layer; Duplicate copies a layer's guides, Merge
Selected and Flatten Artwork keep them on the merged layer (Flatten discards a hidden layer's). Guides in files saved
before guides had layers go on the top visible, unlocked layer when the document opens.

Floating panels: the window's panels and the canvas are one craft-ui docking layout (see Shared panel docking
below). Dragging a tab, a group's drag bar or an icon out of the dock and dropping it on the canvas or on no target
floats it; dropping it on a group's tabs, on a group's upper or lower edge or beside a column docks it there. On
the desktop each floating window is an OS window of its own; on the web and on Wayland it floats inside the app
window. `ui.toolbar_pos` in `ui.inspect` is the Tools panel's corner (null: docked); `window.panel.float` and
`window.panel.dock` with `panel: "tools"` float it at `x`, `y` or dock it on the window's left edge. With
`window.toolsBesideCanvas {on?}` (Window › Toolbars › Keep Tools Beside the Canvas, off by default; `ui.tools_beside_canvas`)
the docked Tools panel sits between left-side panels and the canvas, and `window.panel.dock` docks it there. Dropping
a floating Tools panel on the canvas's left edge, right of panels docked on the left, turns the setting on, and on the
window's left edge turns it off; with no panels docked on the left, a drop leaves the setting as it is
(`docs/mcp.md` › Tools panel placement).

Flatten Transparency: `ui.flattenTransparencyDialog` opens the `flattenTransparency` dialog for the selection
(fields `preset`: a preset name, setting it loads that preset's options; the option keys of
`object.flattenTransparency`: `balance` 0–100, `lineArtPpi` and `gradientPpi` 1–2400, `textToOutlines`,
`strokesToOutlines`, `clipComplexRegions`, `antiAlias`, `preserveAlpha`, `preserveOverprints`; `preview`, off at first).
With `preview` on it flattens on the canvas while open; `ui.dialog.confirm` keeps the result as one undo step and
`ui.dialog.cancel` rolls it back. Out-of-range values answer with an error and the dialog stays open. In a document
with more than 30 bristle brush strokes a line under the options shows the warning that the command returns.

Flattener presets: `ui.flattenerPresetsDialog {selected?}` opens Edit → Transparency Flattener Presets (dialog
`flattenerPresets`). Fields: `selected` (a preset name), then the selected preset's `name` and option keys. On a saved
preset, `ui.dialog.set` of an option saves it and a new `name` renames it (both through `flattener.presets.save`);
built-in presets don't change. New, Delete, Import… and Export… are `flattener.presets.save {preset}`,
`flattener.presets.delete`, `flattener.presets.import` and `flattener.presets.export`; `ui.dialog.confirm` closes.
Opening a `.vcflattener` file with `app.open` imports its presets. In the Flatten Transparency dialog, Save Preset…
keeps the dialog's options as a saved preset.

PDF presets: `ui.pdfPresetsDialog {selected?}` opens Edit → PDF Presets (dialog `pdfPresets`, field `selected`: a
preset name). Built-in presets are read-only. New… and Edit… open the preset editor, which `ui.pdfPresetDialog {name?
(a saved preset to edit) | preset? (the preset a new one starts from)}` opens too: dialog `pdf-export`, the Save PDF
dialog's option fields plus `name` and `description`; `ui.dialog.confirm` runs `pdf.preset.save` and returns to PDF
Presets (a new preset can't take a name in use). Delete, Import… and Export… are `pdf.preset.delete`,
`pdf.preset.import` and `pdf.preset.export`; `ui.dialog.confirm` closes. Opening a `.vcpdfpresets` file with `app.open`
imports its presets. In the Save PDF dialog, the presets the preset row saves, renames or deletes go through
`pdf.preset.save`, `pdf.preset.rename` and `pdf.preset.delete`.

Flattener Preview: `window.panel {panel: "flattenerPreview"}` shows the panel; `ui.flattenerPreview {highlight?,
overprints?, preset?, options?, showOptions?}` sets it (a preset loads its options, `options` adjust them), shows it
and refreshes its snapshot of the document, answering as `flattener.preview` does. `ui.inspect` reports the settings
as `ui.flattener_preview`. The panel keeps its snapshot until Refresh (it notes when the document or the settings
changed since); its preview greys the art and paints the highlighted objects or areas red. When flattening refuses the
art, `ui.flattenerPreview` answers with the error, and the panel shows it until the document or the settings change.

Expand: Object → Expand… (`ui.expandDialog`, or `object.expand` without params from the menus, palette and shortcuts)
opens the `expand` dialog for the selection. Fields: `object`, `fill`, `stroke` (all on; `__canObject`, `__canFill`
and `__canStroke` say which of them is enabled: the selection has something for it, as `object.expand.info` says, and
what only the art of symbol instances holds needs `object` on), `gradient` (`objects` or `mesh`) and `steps`
(1–1000, default 255). `__canGradient` says whether `gradient` is enabled: `fill` is enabled and on, the selection
has a gradient fill (`object.expand.info`'s `gradient`), and `object` is on when only the art of symbol instances
holds it; `__canSteps` says whether `steps` is, which also needs
`gradient: "objects"`. `ui.dialog.confirm` runs `object.expand` with them as
one undo step. While the selection has an appearance Expand Appearance expands (effects, several fills or strokes, a
brush: `object.expand.info`'s `appearance`), the menu item is dimmed with a tooltip to use Object → Expand Appearance
first, and `ui.expandDialog` refuses with that message (#3089). While none of `object`, `fill` and `stroke` has
anything to expand (`object.expand.info` reports all three false, as for a path with a solid fill and no stroke), the
menu item is dimmed and `ui.expandDialog` refuses with `Expand: nothing to expand`, the error `object.expand` gives
(#11253).
These `__can*` fields update when the dialog next draws, so read them with `ui.inspect` after the next frame,
not from the reply to `ui.dialog.set`.

Attributes panel: `window.panel {panel: "attributes"}` (Cmd+F11) shows it; its controls run `attributes.set`,
`path.reverse {reversed}` and `path.setFillRule {rule}`, and its Browser button runs the UI command
`attributes.openUrl {url?}`, which opens the URL (default: the selection's) in the web browser and answers `{url}`.
It opens `http:`, `https:` and `mailto:` URLs only, and answers a control request with an error: it hands the URL to
another app.

SVG Interactivity panel: `window.panel {panel: "svgInteractivity"}` shows it; its controls run
`svgInteractivity.setEvent`, `svgInteractivity.removeEvent` and `svgInteractivity.clearEvents`, and its Link JavaScript
Files… button runs the UI command `ui.javascriptFilesDialog`, which opens the `javascriptFiles` dialog (fields `file`
and `selected`). The dialog's Add and Remove buttons run `svgInteractivity.addFile {file}` and
`svgInteractivity.removeFile {file}` at once, and `ui.dialog.confirm` closes it.

Spot Colors: the Swatches panel menu's Spot Colors… (`ui.spotColors`) opens the `spotColors` dialog (field `useLab`:
true shows and separates spot colours defined in Lab from their Lab values, false from their working-CMYK
equivalents); `ui.dialog.confirm` runs `swatch.spotOptions {useLab}` as one undo step.

Scale options: `ui.menuDialog {command}` opens the dialog a command's menu item opens (`object.scale` → `object.scale`,
`object.transformEach` → `transformEach`, also Move, Rotate, Reflect, Shear and the Path dialogs). The Scale dialog
(`object.scale`) and Object → Transform → Transform Each… (dialog `transformEach`: `scaleH`,
`scaleV` %, and `absH`, `absV` pt, the width and height each object becomes with `relative` false, absent while they
read "Mixed"; `moveH`, `moveV` pt, `rotate` °, `reflectX`, `reflectY`, `random`, `reference` 0–8, `copy`, `preview`)
have the fields `corners` (Scale Corners) and `strokes` (Scale Strokes & Effects). They start from the preferences
`scaleCorners` and `scaleStrokes`, and `ui.dialog.confirm` keeps them as the preferences (`prefs.set`) before running
`object.scale` / `object.transformEach` with them. The Transform panel's checkboxes and flyout item and the Properties
panel's checkbox set the same preferences through `prefs.set`. Transform Each opens on the values it was last
confirmed with (scale, Relative or Absolute, the link between the two scales, move, rotate, reflect, random,
reference, `objects` and `preview`; never `copy`), kept with the UI state (#1732). Its Copy button, left of Cancel,
sets `copy: true` and confirms; `ui.dialog.set {field: "copy", value: true}` then `ui.dialog.confirm` does the same.
`ui.dialog.set` refuses a number past its field's limit, on either side of 0: 100,000% for `scaleH` and `scaleV`,
10,000,000 pt for `absH` and `absV`, and 10,000,000 pt for `moveH` and `moveV` (2,000,000,000 pt on an infinite
canvas). The Transform effect's dialog has the same limits, with 10,000,000 pt for its moves on every canvas.

Use Preview Bounds: the Align panel flyout's Use Preview Bounds item shows and toggles the `usePreviewBounds`
preference (`prefs.set`); while it is on, the bounding box and the Transform panel, Properties and Control bar
fields measure visual bounds.

Align to Glyph Bounds: the Align panel flyout's Align to Glyph Bounds submenu shows and toggles the
`alignGlyphBoundsPoint` (Point Text) and `alignGlyphBoundsArea` (Area Text) preferences (`prefs.set`), checked while on.
The Control bar's Align To menu and the menu of More Align options (…) in the Properties panel also have Use Preview
Bounds, Align by Optical Center and Align to Glyph Bounds, which the Align To menu leaves out while the Artboard tool is
chosen. The Properties menu's Show Panel shows the Align panel.

Measure Type by Glyph Bounds: the Transform panel menu's Measure Type by Glyph Bounds item shows and toggles the
`typeGlyphBounds` preference (`prefs.set`), checked while on; while it is on, the bounding box and the Transform
panel, Properties and Control bar fields measure each point type object selected as an object (not inside a selected
group) by its glyphs' ink.

Align To: the Align panel's Align To choice is saved with the preferences, and `ui.inspect` reports it as
`ui.align_to` (`"selection"` or `"artboard"`; Align to Key Object stores no choice). The align buttons of the Align
panel, the Control bar and the Properties panel run `object.align` with `to: "artboard"` when one object is selected,
else with `"key"` while the selection has a key object, else with that choice. The Object → Align items send the same
`to` while every selected object is selected whole. With direct-selected anchor points or segments they send no `to`,
and the points align to their own bounds. `object.align` from `engine.execute` or `ui.menu.invoke` without `to` keeps
the engine's default: the key object while there is one, else the selection.

Width Point Edit: double-clicking a width point with the Width tool, or `ui.widthPointEdit {id, index}`, opens the
`widthPoint` dialog (fields `id`, `index`, `t`, `side1` and `side2`: the left and right widths in points, `linked`,
`adjustAdjoining`). `ui.dialog.confirm` runs `stroke.widthPoint.set` with them; `ui.dialog.set {field: "choice", value:
"delete"}` then confirm (the Delete button) removes the point with `stroke.widthPoint.remove`.
Either half of a discontinuous point opens both: `index` is the incoming half, and `outIndex`, `outSide1`, `outSide2`
and `outLinked` hold the outgoing half; `single` (`""`, `"incoming"` or `"outgoing"`) is Single Width Only. Confirm
sets both halves in one `stroke.widthPoint.set` (one undo step), and Delete removes both.
`ui.widthPointEdit {id, indices: [i…]}` opens it on several existing width points, as double-clicking one of several
Shift-selected width points does. `indices` must be a nonempty array of profile indices; repeated indices count once,
either half of a discontinuous point brings the other, and an index that is not a nonnegative whole number or not a
width point of the stroke is an error, as is giving more than one of `index`, `indices` and `t`. When the indices name one width point
(both halves of a discontinuous point count as one) it opens as `index` would. The fields are `indices` (every profile entry edited, in order), `side1`, `side2` and
`totalWidth` (null where the points differ), `linked` and `adjustAdjoining`, and with a discontinuous point among them
`outSide1`, `outSide2`, `outTotalWidth` and `outLinked` for the outgoing halves; the continuous points take both sets.
A side width set there replaces that side of every point (both sides with `linked`), and leaves each point's other side
as it was; `totalWidth` scales each point's own two sides to that total; a null field changes nothing. Confirm runs one
`stroke.widthProfile.set` (one undo step), or nothing when no width changed, and Delete removes every point with
`stroke.widthPoint.remove {id, indices}`. With `adjustAdjoining`, each changed point changes the nearest unselected
point at another place before and after it in proportion to its change since the dialog opened; a point next to two
changed points takes both changes. These rules for several points are VectorCraft's own. Confirm and Delete on existing
points, one or several, are refused when those points changed since the dialog opened (their place, their widths, or
which of them pair as a discontinuous point) or another document is active.

Corners: double-clicking a Live Corners widget with the Selection or Direct Selection tool, or `ui.corners {id?,
corners?}`, opens the `corners` dialog for a path's corners (the Direct-Selected ones, else every corner; a
double-click on a Direct Selection widget that is not picked opens it for that widget's corner alone; fields `id`,
`corners`: anchor indices of the path with its corners uncut, a rectangle's 0–3 clockwise from the top-left, `kind`:
round, invertedRound or chamfer, `radius` in points; `kind` or `radius` is absent while the corners differ). `ui.dialog.confirm` runs `object.setLiveShape` with them.

Perspective plane options: double-clicking a plane widget of the perspective grid, or `ui.perspectivePlane {plane}`,
opens the `perspectivePlane` dialog (fields `plane`: left, right or ground; `location`: points along the plane's
normal; `objects`: none, move or copy). `ui.dialog.confirm` runs `perspective.plane.move` with them.

Units: dialog distance fields (Move's `dx`/`dy`, shape sizes, Offset Path's `offset`, Split Into Grid's gutters and totals,
Artboard Options' sizes, effects' distances, `transformEach`'s `moveH`/`moveV` and its Absolute `absH`/`absV`, New
Document's `width`/`height`, the
length preferences in `preferences`) show in the General unit (the active document's units, or `unitsGeneral` without a
document). Through `ui.dialog.set` a number is in points and a string may carry its unit (`"10 mm"`; a bare number in a
string is points). The `preferences` dialog's `unitsGeneral` starts as the active document's units, and OK sets them.
`new-document` has `units` (a unit label; print presets start in `unitsGeneral`, screen presets in Pixels).

Document Setup: File → Document Setup… (`file.documentSetup`, Cmd+Alt+P) opens the `documentSetup` dialog. Its fields
are what `document.setup` reports (`units`, `bleed` [top, bottom, left, right] in pt, `outlineImages`,
`highlightSubstitutedGlyphs`, `gridSize`, `gridColors`, `simulatePaper`, `flattenerPreset`,
`discardWhiteOverprint`, `language`, `quotes`, `typographersQuotes`, `superscript`, `subscript`, `smallCapsSize`,
`exportText`, `backgroundContents`) plus `tab` (`General`, `Transparency`, `Type` or `Color`) and `bleedLinked`, and
the Color tab's `colorMode` (`rgb` or `cmyk`), `convertColors` (a mode change converts the colors; `false` keeps their
numbers), `rgbProfile` and `cmykProfile` (a profile name, or null for the working space).
`ui.dialog.confirm` runs `document.setup` with them as one undo step. When the Color tab's fields differ from the
document, it runs `document.setup`, then `edit.assignProfile` with the changed profiles, then `file.documentColorMode`
in one `command.batch`, and the document's changes are one undo step. A bad value answers with an error and the dialog
stays open.

New Document: File → New… (`file.newDialog`, Cmd+N) opens the `new-document` dialog. Its fields are `file.new`'s params
(`name`, `width` and `height` in pt, `orientation`, `units`, `artboards`, `artboardLayout`, `bleed`,
`backgroundContents`, `colorMode`, `rasterEffectsPpi`, `previewMode`, `alignNewObjectsToPixelGrid`, `profile`) plus
`size` (the size label shown, read only; set `width` and `height` instead), `tab` (the tab shown, such as `recent`),
`basedOn` (the card the fields were filled from; an edit in Preset Details other than units or orientation makes it
`Custom`, and `ui.dialog.set` leaves it as it is), `basedOnUnits` (that card's units, null after such an edit) and
`preset` (the saved preset whose settings the fields hold, else null). Setting `preset` to a saved preset's name applies
it as picking its card does. Preset Details sets the artboard count (`artboards`). The More Settings pop-up edits
`artboardLayout` (layout, right-to-left, spacing and columns); `ui.click` on the More Settings button opens it.
`ui.dialog.confirm` runs `file.new` with the fields (with `previewMode: "pixel"` the app turns Pixel Preview on); on an
error the dialog stays open. `ui.dialog.cancel` closes the dialog. To save a preset, use `ui.click` on the Save Document
Preset button beside Name to open the preset-name pane, whose Preset Name field holds a suggested name (such as
`Saved 1`). Use `ui.click {control: {name: "Preset Name", role: "TextInput"}}` on the Preset Name field, select its
text with `ui.key {key: "A", cmd: true}` and enter the name with `ui.text` (there is no `ui.dialog.set` field for the preset name), then use `ui.click` on Save Preset or
press Enter in the name field. This
saves the current settings through `file.newPresets.save` and keeps the dialog open. Do not use `ui.dialog.confirm` to
save the preset: it still runs `file.new` (Create) while the pane is open.

Swatch Conflict: through the app, when the pasted objects' global or spot swatches conflict with the document's
(see `clipboard.conflicts`) and the params have no `swatchConflict`, every Paste command opens the `swatchConflict`
dialog instead and answers `{dialog: "swatchConflict"}`. Fields: `conflicts` (`[{name, document, clipboard,
spot}]`, every conflict in the order they are asked about), `choice` (`merge` or `add`) and, with more than one
conflict, `applyToAll`. `ui.dialog.confirm` records the answer and asks about the next conflict (with `applyToAll`, answers the rest
the same); the last one runs the paste with `swatchConflict`. A confirm that asks about the next conflict replies `null`
and the dialog stays open with nothing pasted, so keep answering until it closes. The app refuses the
confirm while a dialog opened from Swatch Conflict is open over it. `ui.dialog.cancel` pastes nothing. While the Type
tool edits type, `edit.paste` asks the same way about characters copied from another document, and `swatchConflict` and
`profileMismatch` in its params answer for them.

Paste placement: through the app, `edit.paste` and `edit.pasteWithoutFormatting` without `center`, `dx` or `dy`
paste at the centre of the view. The Paste menu items are enabled while the system clipboard holds something to
paste (SVG, PDF, text or a bitmap on Windows; text or a bitmap on macOS; text on Linux, whose paste keys still take a
bitmap; SVG on the web, whose paste keys also take pictures and files), even with nothing copied in the app (looked
at up to four times a second; `ui.menu.list` shows it). The Layers panel menu (≡ on
the dock's tab strip while Layers shows) lists the layer commands (New Layer…, Duplicate and Delete Selection,
Options for Selection…, clipping mask, isolation, Locate Object, Merge Selected, Flatten Artwork, Collect in New
Layer, Release to Layers, Reverse Order, Template, Hide/Outline/Lock Others or Show/Preview/Unlock All Layers), Paste
Remembers Layers (`layer.pasteRemembersLayers`, checked when on), Show Opacity (`ui.layers.showOpacity {on?}`, off by
default, checked when on) and Panel Options…. Layer Options is the
`ui.layerOptions` dialog (`ui.layerOptions {ids?}`, `ui.newLayer {sublayer?}`), Panel Options the `ui.layersPanelOptions`
dialog (`ui.layersPanelOptions`), and `ui.layersExpand {ids?, open?}` opens or closes rows; see the Layers panel
section of `docs/mcp.md` for the row commands (`layer.setCurrent`, `layer.highlight`, `layer.move`…).

File Info: File → File Info… (`file.info` from the menu or Cmd+Alt+Shift+I; `ui.fileInfoDialog` for agents) opens the
`fileInfo` dialog. Its fields are what `file.info` reports (`title`, `author`, `authorTitle`, `description`,
`keywords` (a list: the chips), `rating`, `copyrightStatus`, `copyrightNotice`, `copyrightUrl`; `created` and
`modified` are shown read-only) plus `__keyword`, keywords typed but not added yet (comma-separated; OK adds them).
`ui.dialog.confirm` runs `file.info` with them as one undo step; a bad value answers with an error and the dialog
stays open.

Document Raster Effects Settings: Effect → Document Raster Effects Settings… (`ui.rasterEffectsSettingsDialog` for
agents) opens the `document.rasterEffectsSettings` dialog. Its fields are what `document.rasterEffectsSettings` reports
(`resolution`, `colorModel`, `background`, `antiAlias`, `clippingMask`, `addAround` in pt, `preserveSpotColors`);
`ui.dialog.confirm` runs it with them as one undo step; a bad value keeps the dialog open. Object → Rasterize… opens the
`object.rasterize` dialog, whose fields (`ppi`, `colorModel`, `background`, `antiAlias`, `clippingMask`,
`addAround`) start from these settings. `colorModel`, `antiAlias` (`none`, `art`, `type`) and `background` (`white`,
`transparent`) are dropdowns; `ui.dialog.set` also takes any other value the command takes, and the dialog sends it
unchanged.

Missing linked files: `app.open` of a document whose linked images' files can't be found (`document.open`'s
`missingLinks`) opens the `missingLinks` dialog for the first (fields `missing`: `[{name, path, ids}]`, `modified`,
`notes` (the open's `warnings`), `applyToAll`, `path`). `ui.dialog.set {field: "path", value}` then `ui.dialog.confirm` replaces it with that file
(`links.relink`; without `path` a file is picked), and with `applyToAll` the others are looked for by name in the same
folder; `ui.dialog.set {field: "choice", value: "ignore"}` then confirm ignores it (the images keep their preview), with
`applyToAll` the rest too. The next missing file is asked about after each answer; `ui.dialog.cancel` stops asking.
Then, with the preference `updateLinks: "askWhenModified"`, modified linked files are offered for update in a
`confirm` dialog whose `ui.dialog.confirm` runs `links.update`. The same happens when the app's window comes back to
the front and a linked file of the active document changed meanwhile (asked once per change of a file); with
`"automatically"` the files are read again at once, with `"manually"` the Links panel shows them as modified.
After an open, the status bar's line about modified files (with `"manually"`) or, on the web, about files that can't
be read comes first, followed by the line that counts the open's `warnings`; hovering it lists them as for any open.
When the line about modified files follows the `missingLinks` dialog, it is followed by that dialog's `notes`.

Find Linked Files: in the `missingLinks` dialog, `ui.dialog.set {field: "searchFolder", value}` then `ui.dialog.confirm`
is Find in Folder…: the dialog becomes `findLinks`, which looks in that folder and its subfolders for every file the
dialog still asks about (`links.findFiles`). Fields: `document` (the document's uid), `missing` (`[{name, path, ids}]`),
`modified`, `notes` (from `missingLinks`), `back`, `state` (empty, `searching`, `done`, `stopped` or `failed`), `search` (the search's `id`), `folder`,
`found` (`links.findFiles`'s `links`, with the files found), `searched`, `skipped`, `unreadable`, `stopped`, `error`,
`picks` (the file chosen for each row of `missing`, or null; with each search result, a row not chosen in the dialog
gets its only same file, else its only file found), `touched` (the rows whose file was chosen in the dialog; search
results leave their pick as it is), `copy` (Copy into the document's folder, shown for a saved document) and
`searchFolder`. `ui.dialog.set {field: "searchFolder", value}` then `ui.dialog.confirm` searches that folder and keeps
the dialog open. The fields change as frames draw the dialog; `links.findFiles {}` reports the search directly.
`ui.dialog.confirm` without `searchFolder` is Relink: each row with a file runs `links.relink {ids, path, copy}`, one
undo step each (`copy` for images only: a placed document is relinked where its file is); the status line counts the
images relinked and names the first file that failed. With `back` (opened from `missingLinks`), the rows left
without a file and those that failed go back to that dialog, then the modified files are offered for update.
`ui.dialog.cancel` closes it and stops its search. `ui.findLinksInFolder {folder?, ids?}` (Find in Folder… in the Links
panel menu) asks for a folder (or takes `folder`), then opens the dialog for the files of `ids`, or without `ids` of
the selected linked images and placed documents. An empty `ids`, or no such selection, looks for the missing files; with
nothing to look for, it fails with "No linked files to look for" and asks for no folder. The panel menu sends the
selected linked rows that the panel shows as `ids`, which is empty when Show Missing hides the selected image. On the web, `ui.findLinksInFolder` is disabled, `links.findFiles` can't start a search
and the dialog doesn't open.

Missing fonts: once the missing linked file questions are answered, or at once when there are none, `app.open` of a
document whose type uses fonts that aren't available (`text.missingFonts`) opens the `missingFonts` dialog, one document
at a time, and so does `links.editOriginal` of a placed document. When another dialog takes its place (Import PDF for a
file opened next, for example), the dialog opens again once that one closes. Fields: `document` (the document's uid),
`fonts` (`[{family, style, status, resolved}]`), `fontsNextToDocument` (the `Fonts` folder next to the document, or
empty), `state` (empty, `searching`, `done`, `stopped` or `failed`), `search` (the search's `id`), `folder`, `found`
(`text.findFontFiles`'s `fonts`, with the files found), `searched`, `skipped`, `unreadable`, `stopped`, `error` and
`chosen` (the files to add; a font's first file is chosen when the search finds it). Its buttons are Find Fonts and
Close, with Search Fonts Folder, Find in Folder… and, once files are found, Add Fonts in the dialog.
`canUseForDocument` (read only) is true where the dialog also has Use for This Document: there is a searchable `Fonts`
folder next to the document. The button is hidden when the last completed search was in that folder and covered all
the fonts and versions the document now needs to look for.
`ui.dialog.set {field: "useForDocument", value: true}` then
`ui.dialog.confirm` presses it: the dialog closes, the fonts are read and used from that folder while the document is
open (`text.useDocumentFonts`), and the dialog opens again if fonts are still missing. Fonts read for a document that
was closed or reverted meanwhile are not used. While a folder search or download runs, the button is dimmed and
confirmation returns an error naming the operation in progress. Confirming `useForDocument` also returns an error
if `canUseForDocument` has become false.
`ui.dialog.set {field: "discard", value: true}` then `ui.dialog.confirm` is Find Fonts: the dialog closes and Type ›
Find Font opens (dialog `findFont`) with the first missing font selected. `ui.dialog.set {field: "searchFolder",
value}` then `ui.dialog.confirm` searches that folder (`text.findFontFiles`), keeps the dialog open and clears
`searchFolder`, also when the search doesn't start. The fields change as frames draw the dialog; `text.findFontFiles
{}` reports the search directly. `ui.dialog.confirm` without `discard`, `useForDocument`, `searchFolder` or one of the
download's fields below is Add Fonts: it copies the files in `chosen` (`text.addFontFiles`) and closes the dialog. Add
Fonts is refused while a font download runs. `ui.dialog.cancel` (Close) closes it and stops its search and its download.
After Find Fonts or Close, the dialog doesn't open again for that open.

In the desktop app the dialog also downloads missing fonts into the font store the Craft apps share. These rules are
VectorCraft's own. It looks each missing font up in the font list on this computer (the one the Fonts panel shows, with
the sources the person added), by its exact family and style or its PostScript name, and offers no similar family. A
built-in source comes before an added one that has the same font. The lookup makes no network request. The
`downloadable` field lists `[{family, style, source, addedSource, license, size}]`, with `size` in bytes. `addedSource`
is true for a font of a source the person added. `downloadAccess` is `on`, `notChosen` or `off`.
It is empty only where there is no font store. `downloadState` is empty, `reading`, `downloading` or `stopping`.
`downloadProgress` reports `{done, total}` in bytes while a download runs. `downloadErrors` lists the fonts the last
download failed for as `[{family, style, error}]`. An error goes away when the font list offers its font from another
file than the one that failed. `downloadError` reports a refusal returned by the dialog's download
action or a font list read error. A confirm rejected before the dialog runs the action reports its reason in the
command reply.

`download` and `stopDownload` read `false` when unset. Setting one to request an action clears the other.
A refused confirm clears `download` and `stopDownload`.
`ui.dialog.set {field: "download", value}` then `ui.dialog.confirm` requests every font in `downloadable`
(`value: true`) or the named fonts (`value: [{family, style}]`). Both are strings and required; a font listed without a
style name takes `style: ""`. Setting `download` to `true` with no downloadable fonts or naming a font outside
`downloadable` returns an error.
The dialog stays open while a download runs. `ui.dialog.set {field: "stopDownload", value: true}` then
`ui.dialog.confirm` stops the download and keeps the fonts it installed. Confirming a stop when no download is running
returns an error. A completed download that installed a font and a completed read of the document's `Fonts` folder
are applied once no script, plug-in filter or font preview is running. If the download was not stopped,
`downloadState` stays `downloading` until then. Applying a download runs `text.rescanFonts` to lay out open documents
again with no undo step.
The fields of an open Missing Fonts dialog are refreshed when the fonts are applied. The dialog closes when no
fonts are missing.

Only the person using a Craft app can turn font downloads on, by clicking Download or Turn On Font and Language Pack
Downloads. The same setting allows language pack downloads.
Confirming a download returns an error until the person has turned downloads on, or while another download is
running. It also returns an error under automation roots because the font store is outside them.
`ui.missingFontsDialog {folder?}` opens the dialog for the active document, searching `folder` when given.
`ui.findFontsInFolder {folder?}` (Find in Folder… in Type › Find Font…, shown when the document misses fonts) asks for a
folder, then opens the dialog searching it. The web shows a status line instead of the dialog, and both commands are
disabled there. The line is updated, or goes away, when fonts arrive while it shows.

Added Fonts (web only): `type.addedFonts` opens the `addedFonts` dialog, which lists the font files the browser keeps
from Type › Add Font Files…. Fields: `selected` (the `id` of a listed font, or null) and, read only, `fonts` (`[{id,
name, size}]`, `size` in bytes), `state` (`reading`, `ready` or `failed`) and `error` (why the list could not be read,
else null). Its Remove and Remove All buttons remove the selected font or all of them from the
browser; they stay in use until the page reloads. `type.addedFonts` with `{"remove": "<id>"}` or `{"remove": "all"}` does
the same without the dialog and returns `{background: true, status}`. Follow the status line (`ui.inspect` → `ui.status`)
for success or failure. The dialog's `fonts` field shows the refreshed list. Opening the dialog returns null.

Text Import Options: placing a `.txt` file through the app (`file.place` with a file and no `text` options, the Place
dialog, a drop) opens the `textImport` dialog (fields `platform`: `windows`/`mac`, `characterSet`: a `text.characterSet` value,
`removeLineReturns`, `removeParagraphReturns`, `replaceSpaces`, `spaces`). `ui.dialog.confirm` places the file as area
type with those options (`file.place {text: {…}}`).

System clipboard formats: through the desktop app, `edit.copy`, `edit.cut`, `artboard.copy` and `artboard.cut` publish what `clipboard.flavours`
lists to the system clipboard (once they are written, the status bar shows the first of the PNG's and PDF's
`warnings`, such as an image that couldn't be decoded, and how many there are, and hovering the message lists them, unless
another message has replaced the Copy or Cut's meanwhile), and every Paste command first loads what another app copied (`clipboard.importSvg`,
`importPdf`, `importEps`, `importEmf`, `importFreeHand`, `importText` or `importImage`, centred in the view; the desktop app reads PDF and EPS
from the Windows clipboard and, with SVG, from the macOS pasteboard, legacy `.ai` paths and FreeHand clipboard data from the Windows clipboard, and an `.eps` file, or a `.ai` or `.ait` file that holds a PDF or PostScript, copied in a file manager anywhere; a copied `.ai` or `.ait` file that holds a PDF loads with `importPdf {editingData: true}`, which reads its editing data). FreeHand clipboard data, legacy
`.ai` paths or an EPS that can't be read gives way to another format on the clipboard, as `docs/mcp.md` describes: with unreadable FreeHand
clipboard data beside a PNG, the PNG pastes and the status bar shows "Pasted as a picture: the copied vector art couldn't be read". What reading the
art left out or changed is otherwise in the Paste's `warnings` and the status bar. When another
app copies something else while Paste looks for that other format, the Paste answers with an error that the system clipboard
changed and pastes nothing. When none
of them can be read, or the import of the format chosen fails, the Paste answers with that error
and pastes nothing. After a Copy or Cut whose formats could not be written to the system clipboard, every Paste
command takes the internal clipboard instead until another app copies something (only while the clipboard held text
that could be read when the write failed). After a `clipboard.import*` command, also one in a batch or a script, every
Paste command takes what it imported until something is copied, in VectorCraft or in another app; the paste keys in type
and text fields still paste the system clipboard's text. Cmd+V also pastes a bitmap or PDF with no text beside it (on the key's release, as egui sends no
Paste event for it). Screenshots paste on every platform: Windows reads `PNG`, else `CF_DIBV5`/`CF_DIB`, macOS the
pasteboard's PNG or TIFF, Linux `image/png`, and the web the picture the browser's paste event carries (#457).
In the desktop app a Paste from the menus or the keys (`ui.key`) decodes a bitmap off the UI thread: `ui.inspect` lists
`clipboard` in `placing` until it is pasted, and an import error then shows in the status bar. `engine.execute`
`edit.paste*` reads it at once.

File menu details: `file.openRecent1`…`file.openRecent30` open the recent files the `recentFilesCount` preference
lists (0 hides them all; `file.recentFiles` returns the listed paths; under a read root, `ui.menu.list` and
`file.recentFiles` leave out the files outside it and `file.openRecentN` answers `no such recent file` for one), `file.reveal` shows the document's file in the
system file manager (desktop only; answers `{path}`, and a control request with an error), and `file.newFromTemplate` without params opens a file picker
in the Templates folder (preference `templatesFolder`). In the desktop app the picked file is decoded off the UI
thread as File › Open does it: `file.cancelOpen` drops it and `file.openInBackground` closes its progress window. With
`path` the document opens before the reply. Older native files open as "<name> [Converted]" (preference
`appendConverted`), so their Save asks for a new `.vectorcraft` name. Native files reopen at the view they were saved
with.

DXF Options: Export As… with the DXF format (`file.exportAs {format: "dxf"}`, then the save dialog), or
`ui.dxfOptionsDialog {path?, …document.exportDxf options}` for agents, opens the `dxfOptions` dialog. Its fields are
`document.export` params: `dxfPreset` (`custom`, `cnc`), `version`, `unit` (a unit name such as `Millimeters`), `scale`,
`scaleLineweights`, `colors` (`8`, `16`, `256`, `true`), `rasterFormat` (`png`, `jpeg`), `includeImages` (Include
Placed Images), `preserve` (`appearance`, `editability`), `selectedOnly`, `alterPaths`, `outlineText`, `includeHatches`
(Include Fill Hatches), `groupBlocks` (Always Export Group as Block Reference) and `binary` (Binary DXF), which no
preset sets, plus `path` and
the artboard choice. Setting `dxfPreset` to
`cnc` sets the fields it sets (see `document.exportDxf`), and `dxfPreset` reads `custom` again once one of them is
changed; setting it to `custom` puts back the defaults. `ui.dialog.confirm` checks them (a bad value, or
Export Selected Art Only with nothing selected, keeps the dialog open), remembers them for the next DXF Options and
writes the file (asking for a path when there is none). Export As → DWG, and `ui.dxfOptionsDialog` with
`format: "dwg"`, open the same dialog as DWG Options: its `version` offers `2000` to `2018`, a version remembered from
DXF Options that a DWG isn't written as starts on `2018`, and OK writes a `.dwg` file. DXF and DWG Options share the
remembered options, except `binary`: DWG Options leave it out and keep the choice made for DXF.
Web builds and FreeBSD on 64-bit ARM can't write DWG: Export As doesn't list it there, and `file.exportAs` and
`ui.dxfOptionsDialog` with `format: "dwg"` answer an error that says to save as DXF. These options dialogs accept a
`format` id or extension and treat null as omitted. `ui.dxfOptionsDialog` accepts DXF and DWG, `ui.epsOptionsDialog`
accepts EPS, and `ui.hpglOptionsDialog` accepts HP-GL. Any other format returns an error before the dialog opens.

DXF Import Options: opening a DXF drawing through the app (`app.open`, `file.open`, a drop) or placing one
(`file.place` with a `.dxf` file and no `dxf` options, which answers `{"dialog": "dxfImport"}`) opens the `dxfImport`
dialog (`mode`: `open` or `place`; `layouts`, `units` and `version` describe the drawing). Its fields are the
`document.open` `dxf` options: `layout` (one of `layouts`), `fit`, `unit` (a unit name such as `Millimeters`) and
`scale` (1 unit = `scale` drawing units; ignored with `fit`), `scaleLineweights`, `center`, `mergeLayers`,
`xrefs` (read-only `[{name, path, found, checked}]`, with `checked` true if the file was looked for or the reference
names no file and has no located file), `previewed` (read-only, true once the preview of the current choices ends)
and `previewError` (read-only, the preview's reason for being empty or fitted, or `null`).
`ui.dialog.confirm` opens or places the drawing (placing keeps the other `file.place` params in `__place`) and
remembers `fit`, `scaleLineweights`, `center` and `mergeLayers` for the next drawing; an error (an unknown layout,
art too large at that scale) keeps the dialog open. If OK fails, the dialog can show that error in place of the
preview's reason.

Placement Options: the Links panel's flyout (or `ui.placementOptionsDialog {ids?}` for agents) opens the
`placementOptions` dialog for the images `ids` names, or the selected ones (fields `preserve`: `transforms`/`bounds`/
`fileDimensions`/`fit`/`fill`, `align`: an index from 0 to 8, row by row from the top left, so 0 is the top left, 4 the
center and 8 the bottom right, and `clip`; `align` and `clip` take input only while `preserve` is not `bounds`).
`ui.dialog.confirm` runs `links.placementOptions` with them as
one undo step, on the images the dialog opened on even when the selection has changed since. After that document is
reverted, or after an Undo or Redo in it, the confirm is refused and the dialog stays open; reopen it to continue.
`ui.dialog.confirm` refuses an `align` outside the integer range 0 to 8 and leaves the dialog open unless `preserve` is
`bounds`, in which case OK omits `align` and `clip` from `links.placementOptions` and keeps the saved ones. A field the
images differ in is left out of the dialog's fields, and OK keeps each image's own value of it unless `ui.dialog.set`
sets it; while `preserve` is such a field, `align` and `clip` take input.

Relink: the Links panel's Relink… button and flyout item (or `ui.relinkDialog {ids?}` for agents) open the `relink`
dialog for the selected images and placed documents (fields `ids`, `links`: `[{name, ids}]`, one row per linked file,
`scope`: `each`/`selected`/`all`/`missingInFolder`, default `selected`, `path` and `paths`). With nothing selected and
no `ids`, it fails with "select the images to relink, or pass ids". The web build cannot pick a file to link to, so
there Relink… is dimmed in the Links panel and menus, the Contextual Task Bar and Production Preflight leave it out,
and `ui.relinkDialog` fails. `ui.dialog.set {field: "path", value}` then `ui.dialog.confirm` runs
`links.relink {ids, path, scope}` as one undo step; without `path` a file is picked. With `scope: "each"`, each confirm
takes `path` (or picks a file) for the next row of `links`, adds it to `paths` and keeps the dialog open, returning
`{next}` (the next row's name); the last row's confirm runs `links.relink {scope: "each", paths}` for every row as one
undo step. In the desktop app this dialog, `missingLinks`, `findLinks`, Relink to Folder and Replace Image read their
files off the UI thread: the dialog closes, `ui.inspect` lists the files in `placing`, and the links change once they are
read, for the objects that are still there. `file.cancelPlace` drops them, and ends the questions of
`missingLinks` as its Cancel does. Otherwise the status bar says how many images were relinked or why a file can't be
read. `engine.execute` `links.relink` reads its files at once.
In the desktop app, Update Link in the Links panel (`ui.links.update`), the Control bar menu, the menus and Production
Preflight reads its files off the UI thread in the same way, and so does OK of the question about modified links.
`engine.execute` `links.update` reads them at once.
The desktop app also reads linked files that changed on disk off the UI thread when Update Links (Preferences › File
Handling) is Automatically, and when Update Changed Links is run from a menu, a shortcut or a toolbar. `ui.inspect` lists
them in `placing` too, after the files being placed, relinked or updated, which do not wait for them. It leaves out a file
that could not be read and is only tried again. A slow file in one document does not hold up the update of another. An
image that `links.update` or `links.relink` read again meanwhile keeps what that command read. No progress window shows.
`file.cancelPlace` cancels them only when nothing else is being read, and the links then stay modified until their files
change again. If another document comes to the front during the read, the images are updated after theirs is in front again.
`engine.execute` `links.updateChanged` reads them at once.
The Links panel (`window.panel {panel: "links"}`) shows `links.list` and the first selected image's
`links.info`; `links.editOriginal` and `links.reveal` (Edit › Edit Original, Show in Folder) hand the linked file to
the system and return `{path}`, the place where the file was found. Edit Original opens only a regular file whose extension is a format `document.open`
reads. Both answer a control request with an error, except Edit Original of a placed document (which opens in a tab).
The preference `editOriginalSystemDefaults` (Preferences › File Handling › Use System Defaults for Edit Original, on
by default, #5236) opens the file in the system's default app for it; off, in the app that made it: a raster image in
PhotoCraft, looked for only where it installs (the Applications folders on macOS; on Windows the path its installer
registers under App Paths, then `ArtCraft\PhotoCraft` in the per-user and per-machine program folders, then the `PATH`;
the `PATH` elsewhere), and any other file, or a raster image without PhotoCraft installed, in the system's default app.

Draft #5804 adds a local, native-picker-only raster editor override when Use System Defaults is off. Its saved choice and Preferences draft are outside engine preferences and `Dialog::fields`: `prefs.set` (including bulk values), `ui.dialog.set` and `ui.set` cannot assign it. The chooser refuses control requests and synthetic input. If the chosen application is missing, Edit Original tries PhotoCraft and then the system default; validation or launch errors are reported. The existing refusal of automated external Edit Original remains. No executable arguments or shell command are accepted.

Package: File → Package… (`ui.packageDialog`) opens the `package` dialog for a saved document (a document never saved
gets a `confirm` dialog whose OK runs `file.saveAs`). Fields: `folder` (the location), `name` (the package folder),
`copyLinks`, `linksFolder`, `relink`, `copyFonts`, `report`. `ui.dialog.confirm` saves unsaved changes (when that save
fails, no package is written, also with Background Save and Background Export on), runs `file.package` and then opens a `confirm` dialog whose OK runs `file.showPackage {folder}`; the web downloads the zip
instead. Document Info's flyout picks a category and Save… runs `docInfo.save {path?, selectionOnly?, category?}` with the
category the panel shows (none for All Categories, which writes every category).

Slices: through the app, `object.slice.options` and `object.slice.divide` with no params open their dialogs on the
selected slices; `ui.inspect` lists both with key null. Slice Options (fields `kind`: `image`/`noImage`/`htmlText`,
where `htmlText` is offered only when HTML Text applies, `name`, `url`, `target`, `message`, `alt`, `cellText`,
`background`: null/`matte`/`#rrggbb`, `hAlign`, `vAlign`) runs `object.slice.options` on `ui.dialog.confirm`; Divide
Slices (fields `rows` and `columns`, a count or with `rowsBy` or `columnsBy` `size` a length in pt, null while the axis
is off) runs `object.slice.divide`.
Read slice options with `slice.list`.

The Slice tools: `ui.pointer` drags with the `slice` tool make a user slice (Shift square, Alt from the centre; one
undo step). With `sliceSelection` a click selects a slice (Shift toggles), a drag moves the selected slices, a drag on
a selected user slice's handle resizes it (both snap), a double click opens Slice Options and `ui.key` Delete deletes
the selected slices. Hidden or locked slices (`view.slices.hide`, `view.slices.lock`) can't be picked.

EPS Options: Export As… with the EPS format (`file.exportAs {format: "eps"}`, then the save dialog), or
`ui.epsOptionsDialog {path?, …document.exportEps options}` for agents, opens the `epsOptions` dialog. Its fields are
`document.export` params: `previewFormat` (`none`, `tiffBw`, `tiffColor`), `transparentPreview`, `overprints`
(`preserve`, `discard`), `flattenerPreset` (a built-in or saved preset's name), `flattener` (custom flattener options
over the preset, as `object.flattenTransparency` takes them), `includeLinkedFiles`, `thumbnails`,
`cmykPostScript`, `compatibleGradients`, `level` (`2`, `3`), plus `path` and the artboard choice (`useArtboards`,
`range`). `ui.dialog.confirm` checks them (a bad value or an unknown preset keeps the dialog open), remembers them for
the next EPS Options and writes the file(s), asking for a path when there is none. With Use Artboards and two or more
artboards, it writes a central file of the whole document under the chosen name and one `{stem}_{artboard}.eps` per
artboard. When no art shows, it writes only the artboard files.

The Custom… button beside the preset opens the `epsFlattenerOptions` dialog over EPS Options, on the options the
export would use. Its fields are the flattener options; `preserveAlpha` is always off, and overprints are kept only
with `overprints: "preserve"`. Its `ui.dialog.confirm` sets every option as `flattener` (the preset then shows
[Custom]) and goes back to EPS Options; `ui.dialog.cancel` goes back with the options unchanged. Choosing a preset,
in the dropdown or with `ui.dialog.set {flattenerPreset}`, drops `flattener`, and so does `ui.epsOptionsDialog` with
a `flattenerPreset` and no `flattener`.

Data Recovery: at launch, the app asks about each copy left behind by a crash in turn (never copies another running
instance keeps, so instances started side by side for screenshots don't get it). `ui.inspect` lists each question in
`dialogs` with key null and one field, `choice`: `recover` (the default) or `discard`. `ui.dialog.confirm` answers for that copy: `recover` restores it (`file.recovery.restore`, opening a
"<name> [Recovered]" document) and `discard` deletes it (`file.recovery.discard`); the next copy is then asked about.
`ui.dialog.cancel` keeps that copy and every later one for the next launch. A `copyOnly` row instead has key
`recoveryCopy`: `choice` is `proceed` (Open a Copy, the default), `alternate` (Skip just this copy) or `cancel`
(keep all remaining copies). It never offers Discard. The original remains in place and may be offered again;
use Save As for the new document. Recovery commands report any nonfatal cleanup issues under `warnings`.
While copies are written in the background `ui.inspect` lists them under `background`
("Saving recovery data for <name>"). After a restore the status bar shows the count followed by the first of the
restored documents' notes: each document's lines about its linked files, then its warnings (what reading the copy left
out first), named with the document's title when more than one was restored. Hovering the message lists them all. The
questions about each document's missing or modified linked files open one document at a time, with that document made
the current one. When a copy can't be restored, confirm returns the error and the status bar shows it; its hover lists
the count and the notes of the documents that were restored.

Native save options: File → Save As to a native or `.ai` file opens the `saveOptions` dialog after the save panel
(heading "VectorCraft Options" or "PDF-compatible .ai Options"). Fields: `separateArtboards`, `all` (true: every
artboard; false: `range`, such as "1-3, 5"), `includeLinked`, `embedProfiles`, `pdfCompatible`, `compress`, and for
native files `version` and `preview`. A bad range keeps the dialog open; `ui.dialog.confirm` writes the file and the
artboards' files. A `.ai` file's `aiVersion` comes first: `"pdf"` (the default), `"16"`, `"15"`, `"14"` (the same options, except that `editingData` can't be false; the editing copy is in the older form of that version) or `"7"` (legacy, heading "Legacy .ai
Options"), which takes only `transparentImages` (`"flatten"` or `"omit"`), `hiddenObjects` (`"layer"`, `"omit"` or
`"visible"`, the Hidden Objects menu), `outlineText` (the Text menu: false Editable, true Outlines) and, with several artboards, the artboard
picker: `boards`, one bool per artboard (default: those last saved, else all), saved as `range`, one file per checked
artboard. OK is disabled with none checked. Save As to an EPS file opens the same dialog after the save panel (heading
"EPS Options") with `useArtboards`, `all` and `range`, then the options Export's EPS Options shows. Preview
(`previewFormat`), Overprints (`overprints`), Flattener preset (`flattenerPreset`) and PostScript (`level`) are menus:
a pick writes the option's value (`"tiffColor"`, `"preserve"`, a built-in preset's id such as `"medium"` or a saved
preset's name, the level as a number), and a value none of them names shows as it is.

EMF, WMF and PICT: Export As… lists the three formats (`file.exportAs {format: "emf"}`, `"wmf"` or `"pict"`); they
have no options dialog, so `ui.dialog.confirm` asks for the path and writes the file (one per artboard with Use
Artboards). Open and Place read `.emf`, `.wmf`, `.pct`, `.pic` and `.pict`; a paste of `image/emf` from a system clipboard service runs
`clipboard.importEmf`.

HP-GL Options: Export As… with the HP-GL format (`file.exportAs {format: "hpgl"}`, then the save dialog), or
`ui.hpglOptionsDialog {path?, …HP-GL options}` for agents, opens the `hpglOptions` dialog. Its fields are
`document.export` params: `hpglVersion` (`hpgl`, `hpgl2`), `curveTolerance` (points, 0.01 to 10), `origin`
(`bottomLeft`, `center`), `pens` (null for One Pen per Color, or the pen table's `"#rrggbb"` colors, pen 1's first),
`sortPaths` and `insideFirst`, plus `path` and the artboard choice (`useArtboards`, `range`). A typed Curve
Tolerance is kept within 0.01 to 10. Choosing Pen Table fills the table with the table set aside when One Pen per
Color was chosen, else with the pens One Pen per Color gives the art this export plots (its artboards, the art's
bounds, or the selection from Export Selection or with `selectedOnly`), or one black pen when that art draws nothing;
when the export refuses the options or the artboard choice, `pens` stays null and the dialog shows the error.
`ui.dialog.confirm` checks the options and the artboard choice (one the export refuses keeps the dialog open),
remembers the options for the next HP-GL Options (not `exportSelection`) and writes the `.plt` file(s), asking for a
path when there is none (one per artboard with Use Artboards). A canceled save dialog writes nothing and keeps the
options remembered before; a save dialog shown in line (not as a sheet or off the UI thread) also keeps HP-GL
Options open. When another document has become the active one since the dialog opened, `ui.dialog.confirm` closes
it and writes nothing.

TIFF, BMP and Targa Options: Export As… with the TIFF, BMP or Targa format (`file.exportAs {format: "tiff"}`, then
the save dialog) opens `tiffOptions`, `bmpOptions` or `tgaOptions`: the raster rows of PNG Options (`ppi`,
`background`, `antiAlias`), then TIFF's `colorModel` (`rgb`, `cmyk`, `gray`; a CMYK document starts on `cmyk`),
`byteOrder` (`little`, `big`), `lzw` and `embedIcc`; BMP's `colorModel` (`rgb`, `gray`), `fileFormat` (`windows`,
`os2`), `depth` (1, 4, 8, 16, 24, 32), `reduction` and `dither` (4 and 8 bits), `rle` and `flipRows`; Targa's `colorModel`
(`rgb`, `gray`) and `depth` (16, 24, 32 for `rgb`; 8, 16 for `gray`). The BMP dialog keeps its choices writable together
(OS/2 falls back to 24 bits and turns RLE and flipped rows off; RLE turns flipped rows off), and the Targa dialog moves
a depth the new color model lacks to that model's default (24 bits, or 8 for `gray`). `ui.dialog.set` the fields and `ui.dialog.confirm` writes the file(s) with
`document.export`.

Save for Web: File → Export → Save for Web (Legacy)… (`file.saveForWeb`, Ctrl/Cmd+Alt+Shift+S) opens the `save-for-web`
dialog on the remembered settings (`webExport.settings`). Its export fields are the settings the dialog shows, under
the names and values `ui.inspect` lists for it; these differ from `document.exportForWeb`'s parameters in places (for
example `format` takes `jpeg`, and the size is `size` or `width` and `height` in pixels). Its other fields are `preset`
(setting it loads a preset with its color table), `view` (`original`, `optimized`, `twoUp`, `fourUp`), `zoom` (`fit` or a scale, 1 for
100%), `kbps` (the download speed the panes' times use), `colorSelection` (the color table's selected colors),
`path` (the file Save… writes; null until one is set) and `choice` (`save` or `done`). With slices, the size and time
cover all the image slice files together. The dialog measures those files after showing the picture, and the pane
keeps its previous size or shows that it is encoding until its first size is ready. If an encode fails, the pane
shows the reason. The pane shows 0 bytes when Save would write no image. The status bar gives the reason if Save
refuses the chosen slices because none is in the image, or because none is an image and there is no page.
`ui.dialog.confirm` remembers the settings and saves. On desktop, it writes to `path` when set;
otherwise, a save panel asks for the image's path, or the page's path with HTML output. Slice images go to the images
folder beside that path, even when there is only one.
Setting `path` first saves without a panel. In a Flatpak sandbox, when the save panel grants access to one file and the
export needs to write other files, a folder panel follows if the platform provides one, and otherwise the app refuses
the save and gives the reason. In the selected folder, the page or image uses the file name chosen in the save panel, and
slice images go to the images folder (`outputSettings.imagesFolder`, `images` by default; when empty, the selected folder
itself). They keep their own names there unless `outputSettings.fileName` gives a pattern, and `outputSettings.sliceName`
gives one for slices without a name of their own. Canceling the folder panel writes nothing. On the web, it
ignores `path` and downloads the files under the export's own names. After
`ui.dialog.set {field: "choice", value: "done"}`, `ui.dialog.confirm` is Done: it remembers the settings and closes. `file.saveForWeb` with settings saves without the dialog. Saves from the
dialog and `file.saveForWeb` with settings scale proportionally from `width`, or from `height` when `width` is absent.
The dialog converts `size` to those settings when it saves. `file.saveForWeb.browser` writes the HTML page to a
temporary folder and opens it in the default browser (desktop). Both return the export's `warnings`, and the status bar
shows them as Save As shows a save's notes.

`ui.dialog.set {field: "outputSettingsOpen", value: true}` on that dialog presses Output Settings…, which opens
`webOutputSettings` over it. Its fields are the keys of `outputSettings` of `document.exportForWeb`, on the remembered
values. OK remembers them (`webExport.settings`) for Save…, Preview in Browser and Optimize to File Size…, and they
stay remembered when Save for Web is then canceled; a value the export cannot use keeps the dialog open. Under read
roots, a confirm of `webOutputSettings` with a new `backgroundImage` file outside them is refused, and so is one of Save
for Web that would save a page with such a background or write to a `path` outside the write roots; the dialog stays
open. A save that a request asks for stays within the request's roots until its files are written. Preview in Browser
warns that it does not show a background given by a path from the page's folder. The web build has no `copyBackground`
row: its page refers to the background image by the path or URL given.

PSD Options: Export As… with the PSD format (`file.exportAs {format: "psd"}`, then the save dialog) opens `psdOptions`:
the raster rows of PNG Options (`ppi`, `background`, `antiAlias`), then `colorModel` (`rgb`, `cmyk`, `gray`; a CMYK
document starts on `cmyk`), `layers` (true: Write Layers; false: Flat Image, whose background list starts at White),
`preserveText`, `maxEditability` and `hiddenLayers` (with layers) and `embedIcc`. `ui.dialog.set` the fields and
`ui.dialog.confirm` writes the file(s) with `document.export`; with Flat Image it leaves `preserveText` out.

Print: File → Print… (`file.print` with no params, Ctrl/Cmd+P) opens the Print dialog on the document's print
settings. `ui.inspect` lists it last in `dialogs`, with key null. Its fields are the `print.setup` settings (`copies`,
`artboards`, `range`, `sendAsPostscript`, `media`, `orientation`, `placement`, `scaling`, `marks`, `bleed`, `output`, `graphics`,
`color`, `margin`…; a section is an object, as `{field: "marks", value: {"trim": true}}`) plus `printer` (a name from
`print.printers`, or `PDF File`, with which Print saves the job as a PDF), `printerOptions` (the chosen printer's driver
options, keyword → choice: `{field: "printerOptions", value: {"InputSlot": "Tray2"}}`), and the UI-only `section`
(General, Marks and Bleed, Output, Graphics, Color Management, Advanced, Printer Options, Summary) and `sheet` (the page the preview shows, 0-based). `ui.dialog.confirm` (Print) keeps the settings with the
document (`print.setup`, one undo step; its paper also opens the dialog on a document never set up, which with none kept opens on the paper of the system's region: Letter in such regions as the United States, Canada and Mexico, and A4 elsewhere) and prints them:
through the system's print queue - on Windows as PostScript when Send as PostScript is on (it is offered only for a
printer whose driver reads PostScript; off by default), so named inks such as `CutContour` reach its RIP, and as the
PDF otherwise (a printer whose driver reads no PostScript always gets the PDF; macOS and Linux always send the PDF; a
driver that could not be read stops a PostScript job with an error rather than guessing, while a PDF job prints) -
through the browser's print dialog on the web, else, with `PDF File` or no printing available, a save panel for the PDF. After
`ui.dialog.set {field: "choice", value: "done"}`, `ui.dialog.confirm` is Done: it only keeps the settings. Settings that can't print (a missing artboard, a
range of no tiles) answer with an error and keep the dialog open. `file.print {settings?, printer?, toFile?, path?}`
prints without the dialog (with `printerOptions?` for the driver options); `print.printers` lists the printers,
`print.printerOptions {printer?}` a printer's driver options (macOS and Linux, CUPS; none on the web, and none on Windows,
where Setup… shows the driver's own dialog) and `print.printerSetup {printer?}` opens their system settings (Setup…). On
Windows it shows the printer driver's own dialog (print quality, media type and the driver's other options), and the jobs
printed through the driver on that printer for the rest of the session use the settings chosen there (a `directPdf` job
does not). It answers with the paper and orientation changed there (`{width?, height?, custom?, landscape?}`, in points, with
`custom: true` for a custom size and no `custom` for another paper), or null when neither changed (a paper the driver gives no size for is left out), and Setup… in the Print dialog sets Size and Orientation to them
(Size stays while a PPD supplies the paper sizes, and for a size with a side under 3 or over 14,400 pt); a driver without such a dialog opens the printer's preferences instead, and a printer's
driver still being asked for its paper sizes after 3 seconds makes it an error. Desktop submission returns `{background: true, printed: false, printer, status}`
while the spooler runs on a worker. `ui.inspect` lists it under `background`; completion or refusal
appears in `ui.status`. Quit waits for submissions. PDF/PostScript export keeps its existing command
result. For a job sent to the browser's print dialog, the web build returns `{printed: false, dialogPending: true, pages, bytes, format, printer,
warnings}`: it asks the browser for its print dialog once the job has loaded, and the browser does not
tell it whether the person prints or cancels there. A job that another one replaces before then fails. `ui.status` shows an error when the browser reports one. A browser that
blocks dialogs, as in a sandboxed frame without `allow-modals`, opens none and may report no error.

Agents still get `{printers: [{name, default}], service, setup}` from `print.printers`;
discovery failure yields an empty list. Print replies preserve `pages`, `bytes`, `format` and
`warnings`, and `copies` and `collate` when the print queue makes the copies (not with `directPdf`),
alongside the pending fields above. Validation/start failures use the existing control
reply `{ok: false, error: "…"}`; later spooler failures appear in `ui.inspect` → `ui.status`, with
no second reply or structured backend error object. Headless MCP keeps its engine-only `file.print`
result (`path` or `dataBase64`, plus the same print metadata); by default, no spooler fields are added there.
A headless `file.print` with `spoolerCopies` answers a one-copy PDF with `copies` and `collate`.

Print presets: in the Print dialog, `preset` names the print preset whose settings were loaded last; setting it
(`ui.dialog.set {field: "preset", value: "Posters"}`) loads that preset's settings, and the list reads `[Custom]` once
they differ. New… on the preset row asks for a name in the dialog: typing it (`ui.text`) and Enter (`ui.key`) save
the dialog's settings as that preset and select it, and the dialog stays open without printing. `ui.printPresetsDialog {selected?}`
opens Edit → Print Presets (dialog `printPresets`, field `selected`); `[Default]` is protected. New… and Edit… open the
preset editor, which `ui.printPresetDialog {name? (a saved preset to edit) | preset? (the preset a new one starts
from)}` opens too, listed last in `dialogs` with key null: the Print dialog's settings fields plus `name`; `ui.dialog.confirm` runs
`print.presets.save` and returns to Print Presets (a new preset can't take a name in use). Delete, Import… and
Export… are `print.presets.delete`, `print.presets.import` and `print.presets.export`; `ui.dialog.confirm` closes.
Opening a `.vcprintpresets` file with `app.open` imports its presets.

Modifiers on synthetic input: `ui.key`, `ui.click`, `ui.drag` and `ui.wheel` take `shift`, `alt`, `ctrl` and `cmd` (Command on
macOS, Ctrl elsewhere), and the app holds them for the frames the input spans, as if the keys were down: a key's
press, its `text` and its release; a click's press and release; a drag from the press through every move to the
release. Every handler sees them (Shift+arrow nudges by the big increment, Alt+arrow nudges a copy, Shift-clicking a
Layers selection square adds to the selection); the keyboard's own modifiers apply again afterwards.

Cutting tools: Mirror & Cut (`mirrorCut`), Line Cut (`lineCut`) and Rectangle Cut (`rectCut`) cut the selected paths
and compound paths. `ui.tool.select` one, then drag with `ui.pointer`: the cut previews live and the release keeps it
as one undo step (`ui.key` Escape cancels). They run `path.mirrorCut`, `path.lineCut` and `path.rectCut`, which an
agent can call directly. Mirror & Cut's tool options (`tool.setOption`, shown in the Control bar) are `axis`
(`free` | `vertical` | `horizontal`; a constrained axis follows the pointer and a click places it) and `keep`
(`left` | `right` | `top` | `bottom`); Alt on release keeps the other side.

Puppet Warp (`puppetWarp`): with art selected, the tool shows pins at once (automatic ones at the centre and the end
of each limb until pins are placed). `ui.pointer` clicks on the art add pins (each new pin is selected; Shift-click
adds a pin to the selection or takes it out), dragging a pin moves every selected pin and warps the art, and
Alt-dragging near (not on) a selected pin turns the art around it. A click off the mesh adds nothing: the cursor shows
not-allowed there and the canvas says so. `ui.key` Delete or Backspace removes the selected pins. Adding, deleting and
each drag are one undo step each, running `object.puppetWarp {rest: true, …}`; the pins live in the document, so
Undo/Redo take them back with the art, they stay across tool switches while the selection is unchanged, and another
selection starts afresh. `object.puppetWarp.pins` reads them. Its tool options (`tool.setOption`, shown in the
Control bar) are `expand` (Expand Mesh, points, 0 allowed), `showMesh` (on by default) and `selectAllPins` (`true`
selects every pin, `false` none); `ui.inspect` → `toolOptions` lists the `pins` the tool last showed and the
`selected` ones.

Colour adjustment effects (Effect → Color Adjustments) open the `effect` dialog like the other effects
(`effect.dialog {effect: "adjust.hueSaturation"}`): its fields are the effect's parameters (sliders for the amounts,
`channel` for Curves and Levels, `points` for Curves, `color` for Shift to Color) and they preview live; set them with
`ui.dialog.set` and `ui.dialog.confirm` to apply (Curves also has a graph: drag its points). Object → Vector
Halftone… (`engine.execute {command: "ui.menuDialog", params: {command: "object.vectorHalftone"}}`) opens the
`object.vectorHalftone` dialog (fields `style`, `shape`, `frequency`, `angle`, `mode`, `cyanVisible`, `cyanAngle`,
`magentaVisible`, `magentaAngle`, `yellowVisible`, `yellowAngle`, `blackVisible`, `blackAngle`, `color`, `invert`,
`clip`, `screening`, `minDot`, `spread`, `seed`, `keepOriginal`, `preview`): it previews live and `ui.dialog.confirm`
keeps the halftone as one undo step. The ink fields show only with `mode` `cmyk`; the ink angles run from −180° to 180°,
and `scattered` hides them. The `screening` field accepts `am`, `hybrid` and `scattered`; `minDot` (1 to 20 percent) shows
only with `hybrid`, and `spread` (0 to 100 percent) and `seed` (0 to 999999) only with `scattered`, which hides `style`,
`shape` and `angle`.
The `style` field accepts `custom`, `grid`, `gridAngle`, `gridDots`, `gridDotsAngle`, `mergingDots`,
`mergingDotsAngle`, `gridEllipses`, `gridEllipsesAngle`, `gridSquares`, `gridSquaresAngle`, `gridDiamonds`,
`gridDiamondsAngle`, `gridLines`, `gridLinesAngle`, `gridChains`, and `gridChainsAngle`. A named style hides
Shape and Angle, which apply only with Custom.

Tool options last: `tool.setOption {key, value}` or `{values: {…}}` (and `tool` to set another tool's) sets them, and
the options a tool keeps (Liquify brush and tool options, Mirror & Cut, Puppet Warp, Symbolism, drawing tools) stay
when you switch tools or documents and are saved with the preferences. The Liquify tools share their Global Brush
Dimensions (`width`, `height`, `angle`, `intensity`). `{}` reads the options and sets nothing; parameters that are
not an object are an error. Every option given is checked before any is set: an option the tool doesn't have, a value
of the wrong type, a number outside the tool's range or an unknown choice is an error that names the tool and the option
(``tool `smooth`: `fidelity` must be a number from 0.05 to 100``), and no option, preference or undo step changes.
The Live Paint tools' `width` and the Shape Builder's `gapLength` are set to the nearest end of their range instead.

Perspective grid: View → Perspective Grid → Define Grid… (`ui.perspectiveGridDialog`) opens the `perspectiveGrid`
dialog prefilled from the grid. Its fields are those of `perspective.grid.define` (`kind`, `units`, `scale`,
`gridline`, `angle`, `distance`, `horizonHeight`, `thirdVp`, `leftColor`, `rightColor`, `groundColor`, `opacity`;
lengths in `units`, so setting `units` converts them). `ui.dialog.confirm` runs `perspective.grid.define`; a refused
value keeps the dialog open.

Object → Envelope Distort's dialogs open through their menu items or `ui.menuDialog {command}`. Make with Warp…
(`object.envelope.makeWithWarp`) opens `envelopeWarp` (fields `style`, `horizontal`, `bend`, `h`, `v`, `preview`, and
`reset`); while an envelope is selected the menu shows Reset with Warp… instead, and the same item, shortcut or
`object.envelope.resetWithWarp` opens it with `reset: true` and the envelope's values. Make with Mesh… / Reset with
Mesh… open `envelopeMesh` (`rows`, `cols`, `reset`, and `maintainShape` when resetting). Envelope Options…
(`object.envelope.options`) opens `envelopeOptions` (`antiAlias`, `preserveShape`, `fidelity`, `distortAppearance`,
`distortLinearGradients`, `distortPatternFills`) with the selected envelope's values, or with nothing selected the
defaults for new envelopes. They preview live while an envelope is involved, and `ui.dialog.confirm` keeps the result
as one undo step.

Liquify Tool Options: double-clicking a Liquify tool (`tool.options {tool: "twirl"}`) opens a `liquifyOptions` dialog.
Its fields are `tool`, the Global Brush Dimensions `width`, `height` (pt), `angle`, `intensity` (%) and `usePressure`,
then the tool's options `detail`, `simplify` and `simplifyOn` (Warp, Twirl, Pucker, Bloat), `rate` (Twirl),
`complexity`, `affectAnchors`, `affectIn` and `affectOut` (Scallop, Crystallize, Wrinkle), `horizontal` and
`vertical` (Wrinkle, %), and `showBrush`. `ui.dialog.confirm` runs `tool.setOption {tool, values}`. `ui.pointer`
events take `pressure` (0..1, default 1): it is the Liquify intensity while Use Pressure Pen is on.

Measure & Inspect Tool Options: double-clicking the tool (`tool.options {tool: "measureInspect"}`) opens a
`pathToolOptions` dialog. Its one field is `measureCurveNormalDivisions` (2 to 1000; 20): how many equal divisions of a
curve Shift shows normals at. `ui.dialog.confirm` runs `prefs.set {key: "measureCurveNormalDivisions", value}`.

Freehand Tool Options: double-clicking the Pencil, Paintbrush, Smooth, Blob Brush or Eraser tool
(`tool.options {tool: "pencil"}`) opens a `freehandOptions` dialog. Its fields are `tool` and the options the tool
keeps: `fidelity` (screen pixels for the Pencil, Paintbrush and Smooth, the same at any zoom; pt for the Blob Brush), `fill` (Pencil, Paintbrush), `keepSelected` (Pencil,
Paintbrush, Blob Brush; on by default for the Pencil and Paintbrush and off for the Blob Brush, and while it is off
the path a stroke draws, continues or merges into is not selected afterwards), `mergeOnlySelection` (Blob Brush;
off by default, and while it is on a stroke merges only with selected blobs), `closeWithin` and `editWithin`
(screen pixels, 0 turns it off; Pencil, Paintbrush), `join` (Join to Open Path Ends: true or false, off by default;
Pencil, Paintbrush), `size` (pt; Blob Brush, Eraser), and `angle`
(°, −180 to 180; 0) and `roundness` (%, 0 to 100 for the Blob Brush, where 0 is drawn as 0.1, and 1 to 100 for
the Eraser; 100) of the tip (Blob Brush, Eraser); the tip keeps its angle on the page along a stroke, unless `angleMode` varies it. `sizeMode` and
`sizeVariation` (pt, 0 to 1000), `angleMode` and `angleVariation` (°, 0 to 180), and `roundnessMode` and
`roundnessVariation` (%, 0 to 100) vary the size, angle and roundness (Blob Brush, Eraser). The three modes are each
`fixed`, `random`, `pressure`, `tilt`, `bearing`, `rotation` or `stylusWheel`, as `path.blob` and `path.eraseRegion`
take them. The Paintbrush's `clickDrawsDot` holds the `paintbrushClickDrawsDot` preference. `ui.dialog.confirm` runs
`tool.setOption {tool, values}` with the options changed in the dialog, and `prefs.set` for `clickDrawsDot` when it changed.

`ui.pointer` events also take `holdMs` (0..60000): the pointer then holds still that long, button down, before the
next event. Twirl, Pucker and Bloat keep applying while held (a repeat of the last point every 0.1 s), exactly as
for the same time held with the mouse. Liquify leaves type, symbols, images, graphs, meshes, envelopes, repeats and
blends as they are and says so in the status bar.

Perspective grid presets: in the `perspectiveGrid` dialog, `name` is the preset whose fields are loaded (setting the
fields of a preset, as the Preset menu does, keeps its name; other changes clear it, which reads [Custom]).
Define Grid, Save Grid as Preset and the preset editor list the same fields in `ui.inspect`, which does not say
which one is open; a client knows from the request that opened the dialog.
`ui.click` on Save Preset… sets `name` to a new preset name and turns the dialog into Save Grid as Preset:
`ui.dialog.confirm` then saves the fields as the preset `name` (`perspective.presets.save`) and returns to Define Grid
on it. View → Perspective Grid → Save Grid as Preset… (`ui.savePerspectivePreset`) opens the same dialog with `name` a
new preset name; OK saves and closes. Edit → Perspective Grid Presets… (`ui.perspectivePresetsDialog {selected?}`)
opens dialog `perspectiveGridPresets` (field `selected`): New… and Edit… open the preset editor (`perspectiveGrid` with
`name` the preset's name; Edit… renames the preset when `name` changes), whose OK runs `perspective.presets.save` and
comes back; Delete, Import… and Export… are
`perspective.presets.delete`, `import` and `export`. View → Perspective Grid → One/Two/Three Point Perspective list
that type's built-in views and the saved presets (`ui.perspectiveUserPreset<type>.<n>`, hidden while empty). Opening a
`.vcperspective` file with `app.open` imports its presets.

Blend Options (Object › Blend › Blend Options…, `ui.blendOptions`, the Blend tool's double-click, Alt-click and
toolbar button) opens the `blendOptions` dialog on the selected blend's options: `spacing` (`smooth` | `steps` |
`distance`), `steps`, `distance` (pt), `orientation` (`page` | `path`) and `preview`; it previews live and
`ui.dialog.confirm` keeps the change as one undo step. With no blend selected (`__target: "defaults"`) OK sets what
new blends start with. Object › Blend › Make… and its shortcut open the same dialog (`__target: "make"`) when two or
more objects are selected, on the options new blends start with (or those of a blend among the objects): with
`preview` on, the blend of the selected objects shows live; OK makes it as one undo step and keeps its spacing and
orientation for new blends, and Cancel makes nothing and records no undo step. `object.blend.make` run as a command
(scripts, MCP `command_run`, the Blend panel's Make and the Blend tool's clicks) makes the blend without the dialog. The Blend tool (`ui.tool.select {tool: "blend"}`): `ui.pointer` down on an object, then on
another, blends them; down on an anchor point blends from that point; each further object clicked joins the blend.
Down on an anchor of one of a blend's key objects, then on an anchor of another of its keys, makes that blend start
from those two anchors (`object.blend.options {id, starts}`, one undo step). On open paths, only endpoints
can be picked as starts; closed paths offer every anchor.
A selected blend shows its spine. With Direct Selection (`directSelection`) a `ui.pointer` drag from a spine point
moves it (`object.blend.spine.moveAnchor`, one undo step) and, once a point is clicked, from one of its handles
reshapes the curve. A drag on a curved spine segment bends it (`object.blend.spine.reshapeSegment`).
Without Shift or Alt, a drag on a straight segment moves its two points, or every picked point when both ends are picked.
With only the blend selected and no drag running, an arrow key (`ui.key`) nudges the picked points, one undo step per
press. With Alt it nudges a copy of the blend, with Backtick held only pattern paint, and in Presentation Mode nothing.
The Anchor Point tool (`anchorPoint`) bends any segment of a selected blend's spine, straight ones too. Direct and Group Selection
pick a blend's key objects. With the Pen tool a click on a selected
blend's spine adds a point (on a point no key sits on, deletes it).

Perspective grid view options: View → Perspective Grid lists Show/Hide Grid, Show/Hide Rulers, Snap to Grid
(checked), Lock/Unlock Grid and Lock Station Point (checked); `ui.menu.list` reports the current labels. They run
`perspective.grid.show`, `rulers`, `snap`, `lock` and `lockStation`.

Perspective grid widgets: the Plane Switching Widget is fixed in a corner of the canvas (`ui.pointer` with
`space: "screen"` reaches it at the same pixels whatever the zoom); a press on it with any tool picks the plane while
the grid shows. `ui.key` with `key` `"1"`…`"4"` picks the left, horizontal, right or no plane. Double-clicking the
Perspective Grid tool (`tool.options {tool: "perspectiveGrid"}`) opens `perspectiveGridOptions` (fields `show`,
`position`: `topLeft`, `topRight`, `bottomLeft`, `bottomRight`, taking input only while `show` is true, and Automatic
Plane Positioning's `anchorPoint` and `gridlineIntersection`, each true or false); `ui.dialog.confirm` runs
`perspective.widget.options`.

Envelopes on the canvas: `pointer_gesture` with the Mesh tool (`mesh`) or Direct Selection on a selected mesh envelope
drags its points (a press on a point focuses it, and a press on one of the focused point's handle ends drags that
handle); a Mesh tool click inside a mesh envelope adds a row and a column. While an envelope or its content is
selected the Control bar shows its controls (Edit Envelope / Edit Contents, warp style, orientation, bend and
distortions or mesh rows and columns, Reset, Envelope Options); each runs an `object.envelope.*` command.

## Retype commands

The open window supports `ui.retype` to show the Retype panel. `type.retypeFonts` lists matching fonts for supported selected outlines and readable placed images. The separate `type.retype` command converts supported lettering to editable type when its matching and placement checks succeed. See [Retype panel](mcp.md#retype-panel) for the query's results and matching scope. Opening the panel and finding matching fonts leave the selected artwork unchanged.

## OpenType feature values in text commands

`text.setRangeStyle`, `text.setStyle` and the character style commands take OpenType features as a list of tags in
`features` (the whole list) or `featureChanges` (changes on top of each character's own): `"dlig"` on, `"-liga"` off.
A feature with alternates (`swsh`, `ss01`–`ss20`, `salt`, `titl`, `pnum`, `lnum`, `sups`, `subs`, `numr`, `dnom`,
`aalt`) also takes `tag=N`, `N` from 0 to 65535, the font's alternate number: `"salt=2"` draws the second alternate of
each glyph in the range that has one. It is the value the shaper gets (an OpenType alternate substitution picks the
glyph at that position of its set), so `"salt"` is `"salt=1"`, and `"-salt"`, `"salt=0"` and a missing tag are off. A
later value replaces an earlier one; `salt=x`, `salt=65536`, `-salt=2` and `liga=2` are refused. The style's
`features` list and the saved file keep the string as typed (`["salt=2"]`), and SVG export writes CSS
`font-feature-settings: "salt" 2`. Runs that differ only in `features` are shaped as one piece of text with each run's
features over its own characters, so one letter of an Arabic word with `salt=2` keeps its neighbours' joining forms.

```json
{"id":1,"method":"engine.execute","params":{"command":"text.setRangeStyle","params":{"id":7,"start":4,"end":6,"features":["salt=2"]}}}
```

## Shared panel docking

The canvas and the panels form one craft-ui docking layout: the protected `canvas` panel beside a dock at the
window's right edge. The dock's columns, from the window edge inwards, are the Properties | Layers | Libraries
column, the icon column (one group per row of icon panels) and any columns the user adds. Floating windows hold
groups stacked top to bottom or split side by side. Workspaces save the layout (`ui.docking` in `ui.inspect`;
absent while the workspace was never customized and its layout follows `ui.dock_tab`, `ui.dock_collapsed` and
`ui.dock_width`) and where each hidden panel was (`ui.docking_hidden`). `ui.inspect` has no `floating_panels`.

Commands (`panel` and every panel parameter take a panel id in any case or its display label):

| Command | Params (`?` optional) | Does |
|---|---|---|
| `window.panel.move` | `{panel, anchor, zone?, before?, group?, placement?}` | into the group holding `anchor`: `zone` is `tab` (default), `center`, `left`, `right`, `top`, `bottom`, `above` or `below` (a group of its own above or below it); `before` reorders tabs |
| `window.panel.float` | `{panel, x?, y?, width?, height?, group?, column?, onto?, above?, below?, collapsed?}` | floats the panel, its group (`group`) or its dock column or floating window (`column`; a number counts as `true`) at the rect given, else, for a docked panel or group, where it last floated, else inside the dock area at the size a drag floats it at. For a docked panel or group, omitted parts of a partial rect come from the last floating rect only when floats show in the main window. When floats open as windows of their own, omitted parts come from the dock's default placement. |
| `window.panel.dock` | `{panel, anchor?, zone?, before?, group?, column?, side?, onto?, above?, below?, icon?, collapsed?}` | without a destination, a floating panel goes back where it floated from (else joins the first dock group) and a hidden one shows where it was; `anchor` and `zone` as for `move`; `side` (`Start`, `End`) makes it a new innermost column of that dock |
| `window.panel.activate`, `.close`, `.closeGroup`, `.closeOthers` | `{panel}` | shows and selects, or hides |
| `window.panel.minimize` | `{panel, minimized?}` | minimizes a dock group to its tabs, or a floating window to its title bar; omitted toggles |
| `window.panel.collapse` | `{panel, collapsed?}` | `window.panel.minimize`; returns `{panel, collapsed, layout}` |
| `window.panel.cycleOptions` | `{panel}` | shows the panel at its next display size (its Show/Hide Options states, largest first), as the double triangle on its tab strip does. If the panel cannot change size in the current context, returns an error and keeps its saved size. Otherwise returns `{panel, size, sizes}` |
| `window.panel.iconic` | `{panel, iconic?}` | collapses the panel's dock column to icons, or expands it |
| `window.panel.layout`, `ui.dock` | `{action}` | one craft-ui `Action`, externally tagged, e.g. `{"MoveFloating":{"panel":"swatches","rect":[44,66,360,450]}}` or `{"ResizeSplit":{"path":[],"size":{"Ratio":0.35}}}`; a panel in it is given by its exact id; `ui.dock` also takes craft-ui's `{operation, …}` |

Parameters from VectorCraft's own docking, on `window.panel.float` and `window.panel.dock`:

- `onto`: as a tab of the group holding that panel. On `float` that group must float; on `dock` it is `anchor`.
- `above`, `below`: as a group of its own above or below the group holding that panel, in its floating window or
  dock column.
- `column: n` on `dock` (with no other destination): its group (or the panel, when `group` is false and its group
  holds others) as a new dock column at place `n`, 1 next to the icon column, counting inwards. A panel whose group
  floats takes its whole floating window along. `column: true` with no `anchor` or `side` docks at the innermost place.
- `icon: true` on `dock`: in a row of its own at the end of the icon column.
- `collapsed`: then minimizes (`true`) or restores (`false`) its group or floating window.

Give at most one of `onto`, `above`, `below`, `icon` and a column place, and none of them with `anchor`, `side`,
`zone`, `before`, `x`, `y`, `width` or `height`. The commands return `{layout, closed, floating}`: the layout,
the panels the command closed, and the floating panels. A hidden panel is shown first. Unknown panels, opening
the panel of a toolbar or tool group that is gone or of a plug-in that is not installed, invalid geometry or
destinations, and stale split paths return an error and leave the layout unchanged.

`ui.docking` (a control method, read only) returns:

- `layout`: the layout in use; `customized`: whether the workspace has a saved layout; `hidden`: the hidden panels
  with a remembered place, without ids the app does not know, deleted toolbars and torn-off tool groups that their
  toolbar no longer has.
- `flyout`: the panel open as a flyout from an icon column; `focused`: the panel the user last clicked or pressed
  in; `autoCollapse`: flyouts close on a press outside them; `panelsShown`: false while Tab or a full screen mode
  hides the panels.
- `hitRects`: `[{hit, rect}]`, every docking control the main window drew last frame (tabs, drag bars, borders,
  column bars, » buttons, icons, icon grips, floating title bars and close buttons, resize edges, dividers) as a
  craft-ui `Hit`, e.g. `{"Tab":"layers"}`, with `[x, y, width, height]` in window points. Groups, columns and
  windows are named by their first panel.

Floating windows in OS windows of their own (the desktop): `hitRects` leaves out their controls, and `ui.pointer`,
`ui.click` and `ui.drag` reach the main window only, so drive them with commands. Such a window's place on screen is
`floating[].native` in the layout (`rect` is where it would float inside the app window). Keys typed in one run the
main window's shortcuts; modal dialogs block them.

## Synthetic input hardening checklist

- [x] Validate counts and reserve the whole gesture before queue mutation.
- [x] Bound pending events across all synthetic methods, preserving rejected requests' prior queue.
- [x] Yield after a finite control-request batch per frame; retain later requests and schedule another frame.

## Transport hardening checklist

- [x] Bound the explicit loopback authentication deadline and socket read and write waits.
- [x] Release connection slots on worker exit, including timeout and failed worker creation.
- [x] Preserve correlated replies and persistent connections within the transport budgets.

## In the browser: `window.vectorcraft`

The web build has no TCP server (a page can't listen on a socket), so it offers the same methods to the
page itself, as promises on `window.vectorcraft` (`apps/vectorcraft-web/src/api.rs`). An agent driving VectorCraft in a
browser tab, or a host app showing it in an `<iframe>`, uses the commands it would send to the desktop
app:

| Call | |
|---|---|
| `vectorcraft.request(method, params)` | any control method of this document → its `result` |
| `vectorcraft.execute(command, params)` | `engine.execute` |
| `vectorcraft.commands()` | `engine.commands` with no options. Use `vectorcraft.request("engine.commands", {filter: "align", brief: true})` for a smaller reply |
| `vectorcraft.docInspect(params)` / `vectorcraft.uiInspect(params)` | `document.inspect` / `ui.inspect` |
| `vectorcraft.inspect()` | `ui.inspect` (the name before `uiInspect`) |
| `vectorcraft.screenshot(params)` | `ui.screenshot` (no `path`: the PNG comes back inline, as `data` and as `pngBase64`) |
| `vectorcraft.openFile(name, bytes)` | opens the bytes the way a dropped file opens, as automation: a plug-in install it asks for has to be started by the person (returns `true` once queued) |
| `vectorcraft.captureDownloads(on)` | while on, a save or export is kept in the page instead of downloaded |
| `vectorcraft.files()` / `vectorcraft.readFile(name)` | the kept files (`{path, size, read}`) / one of them as a `Uint8Array`, which marks it as read |

A captured file is kept under its file name without its folder. One that the page has not read is never
dropped: when a later save of the same name holds other bytes, the later file gets the name and the unread one is
renamed, so `poster.png` becomes `poster (1).png` in `files()`. A save fails when 256 files are unread, or when
the unread files would pass 512 MiB together. A save that replaces a file with the same name and bytes skips that
file when counting unread files and bytes. The page keeps a file larger than 512 MiB when no other file is unread.
Read the kept files, then save again. A save replaces a read file of the same name. The oldest read files go when
more than 16 files are kept. If an export fails, the page keeps the files it saved before the error. A retry
starts from the first file, so split an export that exceeds the limits. When the browser has no memory for the
`Uint8Array`, `readFile` throws its error and the file stays unread.

Errors reject with an `Error` carrying the method's message. Requests run on the UI's next frame, so a
hidden tab (whose frames the browser pauses) answers when it is shown again.

`request`, `execute`, `commands`, `docInspect`, `uiInspect` and `screenshot` come from [`craft-web-api`](https://github.com/storytold/craft-libs/tree/main/crates/web-api) (storytold/craft-libs#413), the same shape in every Craft app. A call the app does not answer within 30 seconds rejects, and the app drops it unrun if it had not started it. `openFile`, `captureDownloads`, `files`, `readFile` and `inspect` are VectorCraft's own.

## Revision history

| Date | Change | Summary |
|---|---|---|
| 2026-11-15 | minor | Completed the `ui.resize` defaults and `ui.focus` contract; kept one `ui.render` entry, including `traceViews`. Documentation only. |
| 2026-11-07 | minor | Documented OpenType feature values in text commands (`"salt=2"`, the font's alternate number) and that runs differing only in features shape as one piece of text. |
| 2026-10-31 | minor | Confining file access: on Windows a `:` in a name after the drive (an NTFS alternate data stream) is refused with the device names (#3604). |
| 2026-10-25 | minor | Panel docking on craft-ui's layout: `ui.docking`, the floating and dock parameters, native floating windows. |
| 2026-10-25 | minor | Documented that Object → Expand… is dimmed, and `ui.expandDialog` refuses, while the selection has an appearance Expand Appearance expands (`object.expand.info`'s `appearance`, #3089). |
| 2026-10-25 | minor | Documented that Transform Each opens on the values it was last confirmed with and that its Copy button confirms with `copy: true` (#1732). |
| 2026-10-24 | minor | Documented the brush library panel commands (`window.brushLibrary`, `.other`, `ui.saveBrushLibrary`, `window.userBrushLibrary1`…`10`). |
| 2026-10-24 | minor | Documented `ui.screenshot`'s 64 MiB inline-PNG reply cap: with `path` the file is still written and `pngBase64` is omitted when over the cap; a path-less `data: true` request fails before encoding. |
| 2026-10-23 | minor | Documented the symbol library panel commands (`window.symbolLibrary`, `.other`, `ui.saveSymbolLibrary`, `window.userSymbolLibrary1`…`10`). |
| 2026-10-18 | minor | Documented `window.vectorcraft`, the web build's control channel. |
| 2026-10-13 | minor | Documented count, pending-event and per-frame request budgets (#1709). |
| 2026-10-13 | minor | Documented transport deadlines and connection-slot recovery (#1726). |

## Save location errors

A save refused by the filesystem with PermissionDenied or ReadOnlyFilesystem, and a save or an export over a
read-only file, return `READ_ONLY_LOCATION: <reason>`. The reason retains the path and system message. This is a
stable prefix within the existing error string, not a new response field or JSON-RPC code.
An automation-root denial, an encoding failure, an error retaining recovery copies, and a
file that another program holds open (on Windows) do not use this code. Choose a writable destination and explicitly save there; automation never
opens the fallback Save As panel. Failed saves keep the original document path and modified
state; multi-file saves and exports may already have written other output files.

A save or an export over the document's own file returns `CHANGED_ON_DISK: <reason>` when another program
changed that file since VectorCraft read or wrote it. The file is left as it is, and the document keeps its
path and modified state. This holds for `app.save`, `app.export`, `document.save`, `file.saveCopy`,
`document.export`, `document.exportSelection`, `document.exportForOffice`, `document.exportPdf`,
`document.exportForWeb`, `document.exportForWeb.saveColorTable`, `css.export`, `cut.export`, `assets.export3D` and
`file.print`, in the window, headless and in a
batch, and in the window for `file.saveForWeb`, `css.exportFile` and the 3D assets that the Asset Export panel and Export
for Screens write. It also holds when the path names the file through `..` or a link, and
for the files written beside the path (a file per artboard, linked images, the images of a web page or a CSS file). A file that has
other bytes counts as changed, and one with the same bytes and another modification time does not. When the bytes
last read or written are not known, which can be so for a file larger than 64 MiB until it is saved, or the file
cannot be read now, it counts as changed if its size, its modification time or, on macOS and Linux, the file
itself differs. The same bytes with another modification time then count as changed, and an edit in place that keeps
the size and the modification time is not noticed.
The last comparison is right before the file is replaced: what another program writes between the two is written over.
A save or an export that writes several files compares them before it writes the first one.
An export that a person starts in the window asks that person first instead of returning the error, and replaces the
file when the answer is to replace it. A request of automation returns the error and keeps that file. The export may have
written others of its files before another program changed this one.
Write to another file to keep both versions. `assets.export`, font exports and the other files of Export for Screens do
not make this check. VectorCraft looks for links to the document's file beside the path before it encodes the files: a file that
another program puts in the place of such a link while they are encoded is kept too. In a folder that it cannot list,
VectorCraft finds no links, and such a file is written over.

`app.save` with `wait: true` returns the write failure in its reply (`save_file` already asks
for this on the desktop). Without waiting, an accepted background save still replies before
completion; any later failure opens no panel. MCP retains its usual tool-name prefix around
the error text. The interactive fallback applies only to ordinary File > Save, not Close/Quit.

## Revision history

| Date | Change |
|---|---|
| 2026-11-11 | Document READ_ONLY_LOCATION for saves (#6146); no response-shape change. |
