# Plug-ins: the WebAssembly plug-in API (ABI v1)

VectorCraft does not host native plug-ins built for other illustration apps: that needs unsafe FFI into
arbitrary machine code and cannot work in the browser build. Instead, plug-ins are **WebAssembly modules** run in a
sandbox. One `.wasm` file works on macOS, Windows, Linux and the web. The design follows PhotoCraft's plug-in API (same
sandbox, same manifest and parameter schema), extended for vector documents.

There are seven kinds of plug-in:

- **Object filters** read the selected paths and compound paths (geometry, fills, strokes, gradients, opacity)
  and return the objects to keep, change or add. A run is one undo step, and a run that changes nothing records
  none. Use them for recoloring, path
  clean-up, halftones, generative patterns and the like.
- **Live effects** rewrite one object's geometry each time it is drawn, from its appearance stack, like the
  built-in Distort & Transform effects. The art stays editable: move or reshape it and the effect follows. A live
  effect may also paint what it returns ([painted live effects](#painted-live-effects)).
- **Exporters** write the whole document in a file format of their own, for pen plotters, cutting machines,
  laser cutters and the like. File › Export › Export As lists them after the built-in formats, and the host writes the
  bytes they return: a plug-in still never touches a file.
- **Importers** read files in a format of their own, such as a plotter's or a cutting machine's, into a new document of
  paths and compound paths, and at API level 4 also of point type, embedded images, layers and artboards ([importer
  output kinds](#importer-output-kinds)). File › Open lists their files, File › Open With lists the importers by name,
  and the host hands them the file's bytes.
- **Generators** draw art from their parameters and are given no objects of the document. The art goes into a generated
  art object that keeps the parameters, so it can be drawn again with changed ones ([generators](#generators)).
- **Panels** have a panel of their own in Window › Plug-ins. They declare what it shows and answer its events (it
  opened, a button was clicked, a field was set) with what it shows now and the commands their manifest lists, run as
  one undo step ([panels](#panels)).
- **Tools** add a tool to the toolbar. While it is chosen they are handed each press, drag and release on the canvas,
  and answer with guides to show and the objects to add or change, previewed during the drag and kept as one undo step
  ([tools](#tools)).

An object filter may also be written in JavaScript, as a manifest and a `.js` file ([JavaScript
filters](#javascript-filters)).

This page is the contract for plug-in authors and the reference for the host (`crates/plugins`, the `plugin.*` commands
in `crates/engine/src/cmd/plugin.rs`).

## Using plug-ins

The existing plug-in interface includes dedicated dockable panels, native number sliders, grouped parameter dialogs and tabs, toolbar icons for plug-in commands, toolbar tools implemented by plug-ins, and saved parameter presets in hosted dialogs (#10981, #13041, #13038, #13095, #13127, #13413). The command and manifest descriptions below reflect the current implementation.

| Command | Params | What it does |
|---|---|---|
| `plugin.list` | `{}` | `{"plugins": [{id, name, version, kind, author, description, params, paramsSchema, effect?, format?, extensions?, budget?, commands?, commandAllowlist?, context?, size, source, api, paintOutput?, appearanceOutput?, outputKinds?, tool?, toolGroup?, icon?, ownIcon?, cursor?, permissions, hash, cacheBytes}], "folder": report}` (`api` is the manifest's [plug-in API level](#permissions); `context` lists the [document information](#document-information) it reads; `budget: "heavy"` for a [heavy filter](#heavy-filters) or [exporter](#heavy-exporters); `commands` lists its [commands](#commands); `commandAllowlist` lists the commands it may [call](#command-calls); `paintOutput: true` marks a [painted live effect](#painted-live-effects), and `appearanceOutput: true` one whose pieces carry [opacity, blending and effects](#opacity-blending-and-effects-on-pieces); `outputKinds` lists what an importer returns besides paths ([importer output kinds](#importer-output-kinds)); `permissions` lists what it [may do](#permissions), `hash` is the module's SHA-256; `tool`, `toolGroup`, `icon`, `ownIcon` and `cursor` are a [tool](#tools)'s: `tool` is the id to choose it with (`tool.select`), and `ownIcon` is true when the plug-in [draws its icon itself](#a-tools-own-icon); `runtime: "js"` and `script` mark a [JavaScript filter](#javascript-filters); `cacheBytes` is the size of its [cache](#settings-and-cache)), `"failed": [{file, error, from}]` (the plug-in files that [didn't load](#plug-ins-that-didnt-load)) |
| `plugin.info` | `{"id"}` | One plug-in: the `plugin.list` entry plus `manifest`, `defaults` and `lastError` (a live effect's last failure). |
| `plugin.run` | `{"id", "params"?: {…}, "ids"?: [...]}` (plug-in params may also be top-level keys) | Runs an object filter on the selection (or `ids`; an `ids` that is not a list of object ids is an error). One undo step; the result is selected, except the objects it locked or made guides. An output that changes no object and none of the data it keeps with the document ([`documentData`](#output)) records no undo step and leaves the document unmodified. |
| `plugin.panelEvent` | `{"id", "event": {"type": "open"\|"click"\|"change"\|"file"\|"selection"\|"document", "target"?, "value"?, "name"?, "dataBase64"?}, "values"?: {…}}` | Hands a [panel](#panels) an event (`target` names the field for `click`, `change` and `file`; `value` is a `change`'s new value; `name` and `dataBase64` are a `file` event's file name and bytes; `selection` and `document` go only to a panel that asks for them and refuse returned commands) and runs the commands it returns. → `{plugin, panel, results}` |
| `plugin.install` | `{"path": "/x/y.wasm"}` or a [JavaScript filter's](#javascript-filters) `.vcplugin` (desktop), or a `.zip` holding one with optional `entry` and `archiveHash` when Look Inside ZIP Archives is on (desktop), or `{"dataBase64": "…", "name"?}`, `"replace"?: bool`, `"allowHeavy": bool = false`, `"grant"?: [permission]`, `"hash"?: "sha256 hex"` | Validates and installs a module; returns its `plugin.list` entry. The desktop app and `vectorcraft-cli run` keep it in the `Plug-ins` folder next to the preferences, so it is installed again after a restart (#2541). An `mcp` session without a window keeps an installed plug-in only for that session. A module with other bytes than the plug-in installed with its id, or, with none installed, one whose id has [settings and a cache](#settings-and-cache) in the `Plug-ins` folder, installs only with `replace: true`, once the user agreed; it takes that plug-in's place and gets its settings and cache. The same module installs again without `replace`, and `replace: false` refuses a module whose id is installed. A [heavy filter](#heavy-filters) or [exporter](#heavy-exporters) installs only with `allowHeavy: true`. A plug-in whose manifest lists [permissions](#permissions) installs only when `grant` lists every one of them, unless a grant is already recorded for a module with the same SHA-256. A request's `grant` and `allowHeavy` are refused except in `vectorcraft-cli run` started with `--allow-plugin-grants`. With `hash`, a module whose SHA-256 differs is refused. `archiveHash` is the lowercase hexadecimal SHA-256 of the entire archive. Both archive options require a `.zip` path without `dataBase64`. A module whose `commandAllowlist` lists a command no plug-in may call is refused; ids no command has are listed as `unknownCommands` ([command calls](#command-calls)). |
| `plugin.capabilities` | `{}` | Reports supported manifest API levels, the WebAssembly ABI version, plug-in kinds, permission names, events and WebAssembly host imports. Works without an open document or an installed module. Use `plugin.inspect` to validate a specific module. A supported permission name does not grant that permission. |
| `plugin.inspect` | as `plugin.install`: `{"path"}` with optional `entry` and `archiveHash` for `.zip` archives, or `{"dataBase64", "name"?}` | Validates a module without installing it; returns the `plugin.list` entry it would have, plus `needsApproval` (true when installing it needs a person's approval), `needsReplace` (true when `plugin.install` needs `replace: true`), and the `commandAllowlist` ids no command has (`unknownCommands`) and those no plug-in may call (`refusedCommands`). |
| `plugin.remove` | `{"id"}` | Uninstalls, and deletes it from the `Plug-ins` folder with its [settings and cache](#settings-and-cache). |
| `plugin.clearCache` | `{"id"?}` | Deletes every entry in the [cache](#settings-and-cache) of plug-in `id`, or of every installed plug-in; settings stay. Returns `{"cleared": [id], "bytesFreed"}`. |
| `plugin.reload` | `{"path"?: "folder"}` (default: the preference folder) | Installs every `*.wasm` and `*.vcplugin` in a folder, the first 1,000 by file name; a bad module is reported and skipped, and so are an entry that is not a regular file, a heavy filter or exporter and a plug-in whose permissions the user hasn't granted (nobody was asked). Returns `{"folder", "loaded", "failed": [{file, error}], "leftOut"}`; `leftOut` counts the `*.wasm` and `*.vcplugin` files past the first 1,000, which were not tried. |
| `plugin.retry` | `{"file"?}` (a file `plugin.list`'s `failed` names; default: every one) | Loads a plug-in file that [didn't load](#plug-ins-that-didnt-load) again, with the same checks as the load it failed in. Returns `{"retried": [{file, loaded, id?, error?}]}`. |
| `plugin.generate` | `{"id", "params"?: {…}}` | Runs a [generator](#generators) and adds its art to the current layer as a new generated art object, selected. One undo step named after the plug-in. Returns `{"id", "plugin"}`. |
| `plugin.editGenerated` | `{"id"?: object, "params": {…}}` (default: the selected generated art object) | Runs the object's generator again with the saved parameters changed by `params` and replaces its art, one undo step; parameters that change nothing run nothing and make no undo step. Returns `{"id", "plugin", "changed"}`. |
| `plugin.generatedInfo` | `{"id"?: object}` (default: the selected one) | `{"id", "plugin", "name", "params", "state", "installed"}`: `state` is `"intact"`, `"damaged"` (its saved plug-in id, parameters, transforms or scales can't be read) or `"changed"` (its art doesn't match the hash its file gave). |

Live effects are applied like any effect: `effect.apply {"effect": "plugin.<id>", "params": {…}}`, edited with
`effect.setParams`, listed by `effect.list` (menu `Effect › Plug-ins`) and baked by Object › Expand Appearance.

### Plug-ins that didn't load

`plugin.list`'s `failed` lists each plug-in file that didn't load in this process, with why and where it was loaded
from (`from`: `"store"` for the `Plug-ins` folder, `"folder"` for the Additional Plug-ins Folder or the folder
`plugin.reload` loaded last). A file of the `Plug-ins` folder stays listed until it installs or the folder is loaded
again. The folder's files are the ones its last load report lists as failed, so a `plugin.reload` replaces them and
leaves the `Plug-ins` folder's files listed. A `plugin.reload` of the `Plug-ins` folder itself lists a file that failed
in both loads once, as a `"store"` file. Disabled plug-ins (listed in `disabled`, also a file turned off with
`plugin.setEnabled {"file"}` after it failed) and modules skipped because the plug-in with their id was installed or
removed elsewhere while they loaded are not listed.

`plugin.retry {"file"}` loads one of those files again, and `plugin.retry {}` loads all of them: a file of the
`Plug-ins` folder loads as that folder's files load at startup, and a folder file as `plugin.reload` loads it, with the
same permission and budget checks. A folder file's row in the folder report then moves to `loaded`, or keeps its new
error. Each row of the reply says whether this retry installed the file. Under automation read roots, a file outside
them is not read again and stays listed, and its row says why, naming the file and its folder by their names.
A file is checked again by its real path once it is open, so a link put in its place is not read where it leads outside
them. `plugin.list` then lists a file of the `Plug-ins` folder with a reason that names no path. FreeBSD does not give
the path of an open file, so there the path is looked up again and must lead to the open file, or the file is not read.
Installing or removing a plug-in whose module is stored in a file that didn't load, or a later load that installs it,
takes that file off the list. In Safe Mode `plugin.retry` returns an error. Object › Plug-ins › Plug-ins That Didn't
Load… lists the files by name with why, and its Retry All loads them again under the read roots the list opened
under; the status bar says how many loaded. The item is disabled while no plug-in failed to load.

An exporter adds a write-only format, `plugin.<id>`, which `document.formats` lists with its `plugin` id.
`document.export {"format": "plugin.<id>", "params"?: {…}, "path"?}` writes it, and so does a `path` ending in one of
its extensions that no built-in format has; `selectedOnly` hands it the selection, as for the built-in formats.

An importer adds a read-only format, `plugin.<id>`, which `document.formats` lists with its `plugin` id. `openExtensions`
holds the extensions File › Open opens with the importer (the lists below describe which are left out). `document.open
{"path"}` (or `{"name", "dataBase64"}`) opens a file with it when no built-in format reads the file, by its content or
by its extension, and the importer lists the file's extension; when several do, the one whose id sorts first opens it.
FreeHand extensions are shared with installed importers. When only the extension suggests FreeHand, an eligible
importer takes precedence. A recognised FreeHand header or product signature keeps the built-in reader, including
its input limit and its errors for damaged files. The same rule applies to placement among importers that set `place`.
`document.open {"importer": "plugin.<id>", "params"?: {…}}` names the importer, which must list the file's extension,
also one a built-in format reads (an importer that lists `svg` opens an `.svg` only this way). A damaged file of a
built-in format reports that format's error, and the file is not handed to an importer. The importer's objects become a
new document whose artboard is their bounds (at least 1 pt wide and high, and within ±4,000,000 pt); the document keeps
no path, so Save asks for a name. A file only an importer reads opens as a new document when it is dropped on the
canvas, unless an importer that places its files reads it (below). These rules are VectorCraft's own.

An importer whose manifest has `"place": true` also places its files. `document.formats` and `plugin.list` mark it with
`place: true`. `file.place`, `file.place.info` and `file.place.queue` read a file with it by the rules above, among the
importers that set `place`: when no built-in format reads the file, the first such importer by id that lists its
extension reads it, and `"importer": "plugin.<id>"` names one, which must set `place` and list the file's extension,
also one a built-in format reads. `"params"?: {…}` holds its parameters, which take their defaults when left out. The
importer is given at most 128 MiB of the file and `_context.mode` `"place"`, and returns its objects as it does for
File › Open. In the desktop app an importer that sets `readsParts` also places a file on disk of any size. Scripts keep
the limit, and some larger files need `importer`
([Reading a file in parts](#reading-a-file-in-parts-api-level-10)). The visible layers' objects are placed in the open document as one group named after the file,
from the bottom layer to the top, in each layer's listed object order. Without layers, objects keep their returned
order. The group uses the place, size or object `at`, `rect`, `replace` and `template` give, as one undo step;
guides are left out, and the group's box is the bounds of what the
other objects draw. The file is embedded whatever `link`
says, as a format that can't be linked is, and the reply's `linked` is `false`. A decline, invalid output, a trap or
Cancel places nothing and leaves the document and its undo steps as they were. An importer without `place` is not used
by File › Place, and naming it is an error. A file over the limit is refused from its size. With `importer`, a `path` is refused
before any of it is read and `dataBase64` before any of it is decoded. Without `importer`, the first 64 KiB of the file
are read or decoded first to look for a built-in format. The web's File › Place reads the picked file in the browser
before the 128 MiB limit applies. In the app, File › Place lists a placing importer's extensions under "All placeable
files" and a filter of its own, named after the importer. Extensions that a built-in format reads are left out of both,
and an importer that lists only such extensions gets no filter. On the web, a dropped file that no built-in format
reads, by its extension or its content, is placed on the canvas by the first placing importer by id that lists its
extension (the desktop opens a dropped document, as it does an SVG); a dropped file that a built-in format reads goes
to that format. The importer then runs with its parameters' defaults. A file placed with `importer` goes to that
importer without the import options File › Place shows for a text file, a DXF drawing, a PDF or a PSD file. These rules
are VectorCraft's own.

In the app, installed filters appear under **Object › Plug-ins**, next to **Install Plug-in…** and **Reload
Plug-ins**; live effects under **Effect › Plug-ins** and in the Appearance panel's effect menu. A plug-in with
parameters gets a dialog generated from its schema (numbers, whole numbers, checkboxes, dropdowns, text, lists
of numbers and colors, labelled, explained and sorted into sections as its manifest says) with a live preview; without
parameters it runs at once. A filter's dialog opens with the parameters that filter last ran with in the session,
else with its defaults; a [script's](#object-filters-in-scripts) runs don't change them. Object › Plug-ins starts with **Apply Last Filter** (`plugin.applyLastFilter`), which runs
the filter that last ran again with the same parameters on the selection, without its dialog, as one undo step, and
**Last Filter…** (`plugin.lastFilter`), which opens that filter's dialog with those parameters and runs on the current selection.
Switching to a different document closes the dialog.
Once a filter has run they read **Apply** followed by the filter's name and the filter's name with an
ellipsis. A run counts once it succeeds: from its menu item, its dialog's OK, a shortcut, `plugin.run` or a
`command.batch` step (each such step in the order the batch ran them, so the last one runs again), an Action Batch (`action.batch`) step once a file or data set
ran it, and a background run once its
result is applied. A preview, Cancel, a failed or canceled run, a filter that a
[script](#object-filters-in-scripts) ran, a plug-in's own commands and live effects don't count,
and neither does a batch step whose filter the batch installed when a later step of the batch installs or removes
that same plug-in, or reloads plug-ins. Both items are grayed out with no document open, before any filter ran, and once the filter that
ran last was removed, installed again (the same module too) or no longer takes those parameters as they are;
installing another plug-in keeps them. They don't need a selection: a filter given no objects can still add new ones. The parameters are
kept for the session only, for at most 64 filters. Where the two items sit, when they are grayed out and how long the
parameters are kept are VectorCraft's own rules. Edit › Keyboard Shortcuts lists each installed filter under Object ›
Plug-ins, where
it can be given a shortcut (`plugin:<id>`); the shortcut stays saved while the plug-in is removed and applies again
when it is reinstalled. Parameters too many for the window's height scroll inside the dialog, which keeps its
heading and buttons in view. Exporters are formats of **File › Export › Export As**, where Use Artboards is greyed out
(the plug-in writes the whole document); one with parameters asks for them in a dialog of the same kind once the file is
picked, and its Export button writes the file. Importers' files are listed under File › Open's "All readable files" and
under a filter of their own, named after the importer (other open dialogs, such as New from Template and Load Styles,
list only the files the built-in formats read). These lists leave out an importer's extensions that a built-in format
reads, and those File › Open installs, imports or loads as something else (`.wasm`, `.kys`, `.jsx`, presets, libraries
and swatch or graphic style libraries such as `.ase`). File › Open does not give those files to the importer, and Open
With does. **File › Open With** lists the installed importers by name (`file.openWith {"importer", "path"?,
"params"?}`), and each opens a file picked among its extensions with that importer (on the web, File › Open's picker
opens instead) and adds it to Open Recent. On the desktop the importer runs off the UI thread, and a run that takes a
while shows a progress window with Cancel, which stops it. An importer with parameters, given no `params`, asks for them
in a dialog of the same kind once the file is picked, and its Open button opens the file; File › Open runs an importer
with its parameters' defaults. Open Recent opens a file the way File › Open does: it does not remember the importer or
the parameters given to Open With. A built-in format reads the file if one can, and otherwise the first importer by id
that lists its extension reads it with its parameters' defaults. **File › Open** of a `.wasm` file installs a plug-in
too (on the web this is how plug-ins get in). A heavy filter asks before it is installed, and runs in the background
([below](#heavy-filters)). A heavy exporter asks too, and runs where the export runs ([heavy exporters](#heavy-exporters)). A plug-in that lists permissions asks for them before it is installed
([below](#permissions)).

VectorCraft's parameter dialogs for filters, plug-in commands, generators, importers, exporters and tools can save the
current values as a named preset. The Preset control also applies, renames and deletes saved presets. Presets are
stored in local VectorCraft preferences, separately for each plug-in dialog and each plug-in command. The web build
saves no preferences, so presets made there last until the page is closed or reloaded. After an update, new
parameters take their defaults and removed parameters are ignored. A preset with incompatible values stays in the open
Preset list, dimmed. It cannot be applied; right-click it there to rename or delete it. A preset doesn't hold
[chosen files](#chosen-files-api-level-8), and applying one leaves those chosen in the dialog as they are. A dialog
whose parameters are all files has no presets. A dialog that already declares a parameter named `preset` uses that
field for the plug-in.

### Generators

A plug-in of kind `generator` draws art from its parameters and is given no objects of the document. Its art goes into a **generated art object**: a group that keeps the plug-in's id and name, the parameters the
art was drawn with and the art itself, so the art can be drawn again when the parameters change.

- **Menus.** Installed generators are listed under **Object › Plug-ins** with the filters. One without parameters
  draws its art at once; one with parameters opens a dialog generated from its schema, and OK draws the art.
  **Object › Plug-ins › Edit Generated Art…** (`ui.editGeneratedArt`), enabled while one generated art object is
  selected, opens the same dialog with the parameters the object was drawn with, and OK draws it again.
- **Runs.** The generator is given `{"objects": []}` and its parameters with `_context.mode` `"generate"`
  ([Parameters](#parameters)), and returns new objects as a filter does (`{"objects": [...]}`, each without `id`), or
  `{"error": "…"}` to decline. It runs under its own instruction budget and the Plug-in Instruction Budget preference,
  and Cancel stops it as it stops a filter. Its output is checked before the document changes: an output with no
  objects, a key other than `objects` and `error`, an object with an `id`, an object the filter checks refuse, art
  outside the canvas and art past 16 MiB of JSON are errors, and the document is left as it was.
- **Parameters.** Given parameters are checked against the manifest: a name it doesn't declare, a value of the wrong
  type, a number outside its range (each number of a `numberList` too) and text longer than its `maxLength` are
  errors, and parameters left out take their defaults. The parameters a generated art object keeps are at most 64 KiB
  of JSON. `plugin.editGenerated`
  checks the parameters it is given the same way and takes the others from the object; saved parameters the plug-in
  no longer declares are dropped, and saved values outside a narrower range are brought into it.
- **Editing.** Drawing the art again replaces the group's art as one undo step named **Edit Generated Art**, placed
  as the object has been moved, scaled, rotated, reflected or sheared since it was drawn. The new art's stroke weights,
  dashes and effect distances are scaled as Scale Strokes & Effects scaled the old art's, and its pattern tiles are
  moved as Transform Patterns moved them. Object › Expand makes a generated art object an ordinary group of its art. A
  generated art object can't be drawn again while its plug-in isn't installed or is installed as a plug-in of another
  kind, or while its saved fields are damaged. The error names the plug-in when it is missing or of another kind, and
  the object's art stays as it is.
- **Files.** The native file keeps each generated art object's plug-in id, its name (at most 64 characters), the
  parameters, the transform since it was drawn, what its strokes and effects were scaled by and its pattern tiles
  transformed by (`strokeScale`, `effectScale`, `patternTransform`), and a SHA-256 of its art's JSON (`generated`).
  Opening a file never runs a plug-in: each object is drawn from the art the file holds. When its plug-in isn't
  installed or is a plug-in of another kind, when its saved plug-in id is not a plug-in id or its parameters,
  transforms or scales can't be read, or when its art doesn't match the hash, the art stays as the file has it and the
  open's warnings say so. The warnings name the plug-in, except for damaged fields, where they say that a generated
  art object's plug-in id or parameters are damaged. Saving writes the hash of the art as it is then, and an object whose
  saved fields were damaged is saved with `damaged: true`, so it still can't be drawn again after the file is opened
  again. A generated art object inside another one's art is saved as plain art, without its own settings. A file that
  has settings on such an object anyway opens with them left out, and the outer object reads as `changed`.
- **Permissions.** A generator implies `doc.write`, and a list of `permissions` must hold it.

These rules are VectorCraft's own.

### Commands

A filter or a live effect may declare commands of its own in its manifest (`commands`, [below](#manifest)). Each
becomes the command `plugin.<id>.<command>` while the plug-in is installed, and is gone once the plug-in is removed or
replaced by a module without it.

- **Menus.** A plug-in with commands is a submenu of **Object › Plug-ins** (a live effect: **Effect › Plug-ins**)
  named after the plug-in. The submenu holds the plug-in's own item, then its commands. A command with parameters has
  an ellipsis and opens a dialog for them, with a live preview, as a filter's own item does. A command whose manifest
  gives a `menu` is listed in that menu instead ([below](#placing-a-command-in-another-menu)), and one whose `menu`
  gives a `context` is also listed in the canvas or Layers panel context menu ([Context menus](#context-menus)).
- **Keyboard Shortcuts.** Edit › Keyboard Shortcuts lists each command under its menu, and the user can give it a
  shortcut. A manifest cannot give a command a shortcut.
- **Actions and agents.** A command run is recorded in an action like any other command and plays back with its
  parameters. `run`, MCP and `command.batch` call it as `plugin.<id>.<command>` with `{"ids"?: [...], "params"?: {…}}`
  (its parameters may also be top-level keys). MCP's `command_list` and `list_commands` list it, and `plugin.list`
  lists a plug-in's commands as `commands: [{id, command, label, params, paramsSchema, menu?}]`, with `menu` for a
  command whose manifest places it in another menu.
- **Runs.** The parameters are checked against the command's declarations before the plug-in runs. The plug-in runs
  through `vc_run` on the selection (or `ids`) as a filter run does, with `_context.mode` `"command"` and
  `_context.command` set to the command's id ([Parameters](#parameters)), and with the [document
  information](#document-information) its manifest's `context` lists, under the plug-in's
  [permissions](#permissions): a live effect with commands may also hold `doc.write` and `state`, which only its
  commands use. `ids` left out or null means the selection; an `ids` that is not a list of object ids is an error. One run
  is one undo step named after the command, and a run that changes nothing records none. A run that traps, runs out of its instruction budget or fails leaves the
  document and the undo history as they were, and the error starts with the plug-in's name and the command's label
  (`“Cmd Test” › Grow: …`).

#### Placing a command in another menu

At `api` 2 a command may name the menu it is listed in with `menu`: `{"path": [menu, …], "after"?: item}`. For
example, `"menu": {"path": ["Select"], "after": "Inverse"}` lists the command in the Select menu right after
Inverse.

- `path` is one of these menus, by their English labels: `["Edit"]`, `["Edit", "Edit Colors"]`, `["Object"]`,
  `["Object", "Transform"]`, `["Object", "Arrange"]`, `["Object", "Path"]`, `["Object", "Compound Path"]`,
  `["Object", "Clipping Mask"]`, `["Type"]`, `["Select"]`, `["Select", "Same"]`, `["Select", "Object"]`, `["Effect"]`
  and `["View"]`. The File, Window and Help menus, the application menu, Edit › Preferences and the submenus that list
  files, fonts, panels or plug-ins cannot be named. Any other `path`, a `menu` that is not an object or is given twice,
  a key other than `path`, `after` and `context`, and an `after` that is not 1–64 printable characters are refused when
  the module is installed, and the error names the command. `path` may be left out only when `context` is given
  ([Context menus](#context-menus)), and `after` needs `path`.
- `after` is the English label of a built-in item or submenu of that menu, with or without its closing ellipsis
  (`"Inverse"`). The command is listed right after it. An item that switches between two labels is matched by either
  of them (`"Show Edges"` and `"Hide Edges"`, `"Start Global Edit"` and `"Stop Global Edit"`). Without `after`, or when no
  built-in item of the menu has that label, the command is listed at the end of the menu, and the module still
  installs. Items of plug-ins are never matched.
- The item's label is the command's label followed by the plug-in's name in parentheses (`Low Area Closed Paths
  (Tidy)`). Keyboard Shortcuts, the command palette and `command_list` list the command under that menu with that
  label.
- A command stays in its plug-in's submenu, under its own label, when its label with the plug-in's name has the same
  letters and digits, ignoring case, as a built-in item or submenu of that menu (`Paste (in Place)` and Edit › Paste
  in Place, `Hide (Edges)` and View › Hide Edges; either label of one that switches between two), or as a command that
  a plug-in with a lower id, or an earlier command of the same plug-in, places in that menu. The desktop app and
  `vectorcraft-cli` give the same result. `plugin.list` then gives the command's `menu` with
  `"placed": false`.
- Commands of several plug-ins placed at the same spot are listed in plug-in id order, then in manifest order. A
  plug-in whose commands all name another menu is listed in Object › Plug-ins (or Effect › Plug-ins) as a single item,
  without a submenu. Commands without `menu` stay in the plug-in's submenu.
- A placed command leaves the menus when its plug-in is removed or replaced by a module without the command. Turning
  the plug-in off (`plugin.setEnabled`) removes it at the next launch.
- At `api` 1 a `menu` key, repeated or not, is ignored and the command stays in the plug-in's submenu.

#### Context menus

At `api` 2 a command's `menu` may also list it in the canvas context menu and in the menu of a Layers panel row, with
`context`: a list of `{"menu": "canvas" | "layers", "when"?: condition}`. For example,
`"menu": {"context": [{"menu": "canvas", "when": "typeObject"}, {"menu": "layers"}]}`. The command stays where `path`
puts it (or in its plug-in's submenu) as well.

- The canvas context menu lists the command while objects are selected, after Export Selection as Multiple Assets…, in a
  **Plug-ins** submenu that holds a submenu named after each plug-in, in plug-in id order. Its items are the commands in manifest
  order, under their own labels, with an ellipsis for a command with parameters. A row's menu in the Layers panel lists
  the same way after Collect for Export. Guide rows and blend spine rows list no plug-in commands. With no command
  listed there, the menu has no Plug-ins submenu.
- `when` is one of `"selection"` (one or more objects are selected, or rows clicked), `"oneObject"` (exactly one
  object that is not a layer), `"typeObject"` (one of them is a type object) and `"layerRow"` (every clicked row is a
  layer or sublayer; Layers panel only). Without `when` the item can always be chosen. While its condition fails, the
  item is shown dimmed.
- Choosing the item runs `plugin.<id>.<command>` as its other menu items do, with the same permissions, and one run is
  one undo step. On the canvas it runs on the selection. In the Layers panel it runs on the clicked row, or on every
  highlighted row when the clicked row is one of them, whatever is selected on the canvas; a layer or group row gives
  the run the objects in it. Both pass the objects as `ids`, so an action records them. A command with parameters
  opens its dialog first, and its preview and OK run on those objects. Nothing runs until an item is chosen.
- Each menu may be listed once in a command's `context`. A `context` that is not a list, an entry that is not an
  object or has a key other than `menu` and `when`, an unknown `menu` or `when`, `"layerRow"` for the canvas and a
  menu named twice are refused when the module is installed. A plug-in may list at most 8 commands in each context
  menu; the module is refused otherwise. Each error names the command and the key.
- `plugin.list` gives the command's `menu` with its `context`, and so does the `manifest` that `plugin.info` gives.
- At `api` 1 the key is ignored, as the rest of `menu` is.

**Preference folder.** Edit › Preferences › Plug-ins & Scratch Disks › *Additional Plug-ins Folder*: when set, every
`*.wasm` in that folder (not recursive) is installed at startup and whenever the preference changes (desktop builds;
the web build installs from bytes). On the desktop, Browse… beside the field picks the folder; the dialog refuses a
picked or typed folder whose contents can't be listed, and `prefs.set` refuses such a folder too. A folder load reads at
most 1,000 `.wasm` files, the first ones by file name (VectorCraft's own limit); its report counts the files left out
(`leftOut`). An entry that is not a regular file, such as a subfolder or a named pipe with a `.wasm` name, is listed in
the report and skipped, and the load does not wait on a named pipe. When an automation client confined to folders set the
preference, a file that is a link out of the folder is refused, in later sessions too.

**Loading.** On the desktop, the plug-ins in the `Plug-ins` folder and the Additional Plug-ins Folder load on up to four
worker threads and install in file-name order, whatever order their loads finish in; at most eight loaded modules wait
to be installed at once. When the desktop app starts, its window shows while they load, and they install as their loads
finish. Plug-in commands, commands that edit a document, exports, File › Open, control-channel requests and files
opened at launch wait for them first; view commands and queries chosen from a menu do not. Until then a live effect
whose plug-in is still loading is drawn as if it weren't there, and another window's `plugin.list` reports the folder
as `{"folder", "loading": true}`. A folder set later in Preferences, `vectorcraft-cli run` and `plugin.reload` wait for
the loads before they go on. A module whose load panics is skipped with a log record and listed as one that
[didn't load](#plug-ins-that-didnt-load), and the others install. So is a module whose read and load take 10 s or longer (VectorCraft's own limit), also one that would have
finished later, such as a module on a slow network share. The launch marker names every module still loading, so when
the app stops during the loads, the next launch's Safe Mode choice lists all of them. A module whose load panicked or
failed is no longer named; one past its 10 s limit is named until its load returns. A module is also skipped when the
plug-in with its id was installed or removed in another window while it loaded. A module from the `Plug-ins` folder
installs only when its file, read again on the worker thread after the module loaded, still holds that module, whatever
the file's modified time. When a file fails because no thread was left to load it, the Additional Plug-ins Folder is
loaded again the next time the preferences are applied. When the app quits while plug-ins are
loading, it waits for the modules already loading, for at most 10 s, before it exits. The web build loads one
module at a time.

Plug-ins are installed **per process**, not per document. Documents store a live effect as an ordinary effect record
(`{"id": "plugin.<id>", "params": {…}}`): while the plug-in is installed it is drawn, exported and expanded; without it
the object is drawn as if the effect weren't there, and the record is kept for when the plug-in comes back.

### Object filters in scripts

A script runs an installed object filter with `vc.run`, as in
`vc.run('plugin.run', {id: 'org.vectorcraft.example.desaturate', params: {amount: 50}})`, and an action that
`app.doScript` plays may hold a `plugin.run` step. `plugin.run` takes the parameters and returns the result that it
does outside a script. These are VectorCraft's own rules:

- The filter's changes, the edits of the commands it calls included, belong to the script run's one undo step. A run
  of the filter that fails puts its own changes back and throws an error the script can catch. An error that ends the
  script puts back everything the run changed in the documents.
- The filter does what its granted permissions allow and nothing more. A script can't install, approve, turn on or
  off, or remove a plug-in, and it can't run the other `plugin.*` commands, a plug-in's own commands
  (`plugin.<plug-in id>.<command id>`) included.
- [Settings and cache](#settings-and-cache) that the filter wrote stay written when the script fails or its step is
  undone, as they do when a `plugin.run` outside a script is undone.
- A filter that a script ran doesn't count for **Apply Last Filter** and **Last Filter…**, which keep the filter they
  had, and the filter's own dialog doesn't open with the parameters the script gave.

### Panels

A panel plug-in (`"kind": "panel"`) answers each event of its panel through `plugin.panelEvent`. With `doc.read` it is
given the selected paths and compound paths as a filter is, and with `state` the `documentData` kept with the document
under its id. A panel reads that data and does not change it: its output has no `documentData`, and its own `state` is
not saved with the document. Every event also hands it the event, what it kept at its last event and the panel's field values. It returns what the
panel shows, what it keeps and commands to run ([output](#output)). Each event runs a fresh instance with a light
filter's budget: the host keeps the panel's `state` (at most 4 MiB of JSON, not saved), hands it back with the next
event and forgets it when the plug-in is removed. Undo and Redo leave the `state` as it is and send no event of their
own.

- **Permissions.** A panel's manifest always lists its [permissions](#permissions), and `ui.panel` among them, so
  installing it in the desktop app asks the user, unless a grant is already recorded for this very module: the
  prompt shows the permissions and, for `commands`, every command it may run.
  A panel may also list `doc.read`, `state`, `commands` (at `api` 2), `progress`, `settings`, `cache` and `events`.
- **Commands.** A panel runs only the commands its `commandAllowlist` names, each by its exact id, and only those a
  plug-in may call at all ([command calls](#command-calls)): none that reads or writes a file or folder, changes the
  preferences (such as `object.blend.options` with nothing selected), uses the clipboard, opens or switches documents,
  runs a plug-in, a script or an action, or undoes. A manifest that names one is refused when it is installed. An
  answer whose commands include one its list doesn't name, or whose arguments name a file, a folder or a plug-in, or add a
  new swatch to a library, runs none of them. The commands run as one `command.batch` with `fileAccess: false`: one undo step, and when one fails
  all of them are rolled back, with what they changed outside the documents (paint defaults, a command's options for
  its next run), and the panel keeps what it kept. The batch is journaled, not the event, so replaying the
  journal needs no plug-in, and its entry keeps `fileAccess: false`, so the replay reads no file either. The app passes the view's active artboard with each event, so a command that
  acts on the active artboard (`select.allOnArtboard`, for one) acts on that artboard. A command can't refer to the results of the ones before it; most commands that make art
  select it, so the next one acts on it, but not all (`brush.freehand` leaves its shape unselected unless
  `keepSelected` is true), so what a command acts on depends on what the one before it left selected. `plugin.panelEvent` runs on its own: as a step of a `command.batch` or an action it
  is refused, and so is an answer with commands while a filter's run holds the documents.
- **Window › Plug-ins** lists the installed panels as panel `plugin:<id>`. Its items work as the Window menu's other
  panel items do (`window.panel {"panel": "plugin:<id>", "toggle": true}`): checked while the panel shows, an item
  hides it, else shows it, floating the first time, then where it was, with its group when they were hidden together.
  It docks, tabs and closes as any panel. `window.pluginPanel {id}` shows a panel and leaves it be when it shows.
  Both refuse a plug-in that isn't an installed panel, and both refuse to show a panel in Presentation Mode.
- **Events.** Closed or hidden, a panel forgets what it showed, and so does an open panel whose plug-in is installed
  again. Drawn for the first time since it opened or since then, it sends its plug-in an `open` event; a button clicked, a checkbox or dropdown changed, a text or number field committed and a
  file picked with a file field are events too, sent with the values of all its fields. A field the answer gives no
  value keeps the one it had. A field with no value from the answer or from before has the value it shows: `false` for a `bool`, `""` for a `string`, and 0 within its bounds for a `number` or
  `int`; a `choice` with none picked, and an `int` whose bounds hold no whole number, have none. A value the field
  can't show (another type, or a choice it doesn't offer) counts as no value, whether the answer gave it or an earlier
  one did. A `number` or `int` value, given by the answer or kept from an earlier one, is brought within the field's
  current `min` and `max`, and an `int`'s is rounded to a whole number first. Fields inside an item of a type the panel doesn't draw are not sent. A number field sends its
  value once a scrub or a run of wheel steps ends, not at each step. When another document becomes active, or File ›
  Revert replaces the document's content, a text field, a number field and a dropdown drop an edit that is not
  committed yet, and it is not sent. A change of the selection or the active artboard keeps it.
- **Files.** A file field hands the plug-in the file picked, never where it is: `{"type": "file", "target": "pick",
  "name": "data.csv", "dataBase64": "…"}`, the file's name without its folder and its bytes, at most 4 MiB. Cancelling
  sends nothing, and a file that can't be read or is larger sends nothing and says why under the panel. The event goes
  with the document the dialog was opened from in front again; when that document closed or was reverted meanwhile,
  nothing is sent.
- **Selection.** A panel whose manifest asks for them (`"panelEvents": ["selection"]`) is also sent `{"type":
  "selection"}` when the selection changed since its last event: another document came to the front, or other objects, or
  other anchors or segments of them, were selected (not edits to them). It is sent while the panel shows, once a drag or
  typing ends, and at most every quarter of a second. Its answer runs no commands: one with commands is refused, as they could change the selection
  again.
- **Document.** A panel that explicitly asks for `"panelEvents": ["document"]` is sent `{"type": "document"}`
  when the active document's settled persistent content changes, another document becomes active, or there is
  no longer an active document. Content follows `DocState::same_content`: ordinary artwork, resource and
  document settings edits count, including Undo and Redo when they change content. Transient selection,
  view and active-layer state and save timestamps do not count. The event follows the same interaction and
  text-edit deferral as selection events, and both share the quarter-second refresh budget. A panel subscribed
  to both can receive both events. Manual events receive the current input as usual. Automatic answers with
  commands are refused before their state or commands are applied. No additional document input is granted.
  Older hosts refuse installation of a manifest naming an unknown event, including this new name.
- **Theme.** A panel with `"panelEvents": ["theme"]` receives `{"type": "theme", "dark": true}`
  (or `false` for a light theme) when the effective interface theme changes while the panel is visible.
  Theme events share the automatic refresh interval and wait for interactions or typing to end.
  A theme event grants no additional permissions, and its answer may update the panel but may not run commands.
  Headless callers can exercise the same contract explicitly with `plugin.panelEvent`.

The panel draws the plug-in's last answer, the `items` of `panel`, top to bottom, scrolling when they are taller than
the panel, with the app's own controls:

| `type` | Draws | Keys |
|---|---|---|
| `heading`, `text` | a heading, a line of text | `text` |
| `separator` | a divider | |
| `button` | a button: a `click` event | `id`, `label`, `enabled`? (default true) |
| `file` | a button that opens a file dialog: a `file` event | `id`, `label`, `extensions`? (lower-case, without the dot; default: any file), `enabled`? |
| `string` | a text field | `id`, `label`?, `value`?, `multiline`? |
| `number`, `int` | a number field (`int`: whole numbers within `min` and `max`; with none between them, it sends no change), or a native slider beside it with `widget: "slider"` | `id`, `label`?, `value`?, `min`?, `max`?, `step`?, `unit`?, `widget`? |
| `bool` | a checkbox | `id`, `label`, `value`? |
| `choice` | a dropdown | `id`, `label`?, `options` (strings), `value`? |
| `row` | its `items` side by side | `items` |
| `group` | its `items` under a heading that folds | `label`, `items`, `open`? (default true) |

Numeric panel sliders were added at API level 6. A panel that requires them declares `"api": 6`, so older hosts
refuse it rather than silently showing a number field alone. They use the shared native slider and number field,
with the same name and unit. Typing keeps up to 12 decimal places independently of the slider's step; integers stay
whole. A held slider does not run the plug-in's action: its committed value sends one `change` event through the
existing panel transaction path. A change of the document, the selection or the active artboard discards a held
value, and so does File › Revert. A row without a slider drops a number that is not committed yet only when the
document changes or is reverted (**Events** above).

An explicitly requested slider needs finite `min` and `max` with a finite positive span, an `id` of 1–64 printable
UTF-8 bytes and, if supplied, a text `label` of at most 256 printable characters (empty uses the id). An integer
slider's bounds stay within −2^53 to 2^53 and must contain at least two whole numbers; its step is rounded to at
least one. A supplied `step` must be finite and positive, and the span divided by it must be finite. The host validates the slider descriptions among the same
500 items and 6 nesting levels it takes, folded groups included, before accepting the answer's commands or state.
Malformed slider output fails the event and leaves the previous valid view in place. This adds no permissions or
command authority. The host-drawn layout follows [1425sd's design proposal in #8278](https://github.com/storytold/vectorcraft/pull/8278).

A control without a `label` is named by its `id`. A field takes the `value` the answer gives it, else keeps the one it
had. The `id` that a `click`, `change` or `file` event names is 1 to 64 bytes of UTF-8: a control with a longer one is
drawn, but its events are refused. An item of another type is left out. At most 500 items are drawn, rows and groups
nested at most 6 deep. A failed event keeps the plug-in's last answer and says why under the panel. A field the user
edited keeps the edited value, so the panel can look different from before the event. A panel's text is the plug-in's, never translated. A panel
whose plug-in is removed closes.

The plug-in capability model proposed for PhotoCraft
([storytold/photocraft#662](https://github.com/storytold/photocraft/issues/662)) also has a declarative panel kind
drawn by the host. VectorCraft's differs in one way: the panel's events go to the plug-in, which answers with the
host's own commands from its `commandAllowlist`, rather than to commands the plug-in registers.

### Tools

A tool plug-in (`"kind": "tool"`, `"api": 8`) is a tool in the toolbar, and its answers can draw and change paths. At
`api` 10 they can also [move, turn, scale or shear the whole selection](#transforming-the-selection-api-level-10). It
never runs a command, and it sees a press, a drag, a release, an arrow key or a double click only while it is chosen.
With the permission `ui.hover` it also [follows the pointer](#hover-events-api-level-10) between presses. A tool is a WebAssembly module: a [JavaScript plug-in](#javascript-filters) can't be one.

```json
{"id": "org.example.burst", "name": "Burst", "version": "1.0.0", "kind": "tool", "api": 8,
 "permissions": ["doc.write", "ui.tool"], "toolGroup": "rectangle", "icon": "sparkles", "cursor": "crosshair",
 "params": {"rays": {"type": "int", "label": "Rays", "min": 3, "max": 200, "default": 12}}}
```

- `toolGroup` (required): the group of the toolbar the tool joins, by the id of the group's first tool: `pen`,
  `curvature`, `type`, `lineSegment`, `rectangle`, `circle`, `paintbrush`, `shaper`, `eraser`, `rotate`, `scale`,
  `width`, `freeTransform`, `shapeBuilder`, `perspectiveGrid`, `mesh`, `gradient`, `eyedropper`, `blend`, `dimension`,
  `symbolSprayer` or `columnGraph`.
- `icon`: one of the app's icons: `wrench` (the default), `brush`, `circle`, `compass`, `diamond`, `droplet`, `flag`,
  `flame`, `gauge`, `grid`, `network`, `pencil`, `pentagon`, `ruler`, `scan`, `sparkles`, `spline`, `square`, `stamp`,
  `star`, `target`, `triangle`, `wand` or `zigzag`.
- `iconSvg`: an icon the plug-in draws itself, shown in place of `icon` ([below](#a-tools-own-icon)).
- `cursor`: the pointer over the canvas: `crosshair` (the default), `arrow`, `pen` or `move`.
- `permissions` (required): `ui.tool`, and any of `doc.read`, which hands the tool the objects near the pointer and at
  `api` 10 the selection, `doc.write`, which lets it return `objects` and at `api` 10 a `transform`, and at `api` 10 `ui.hover`, which sends it
  [hover events](#hover-events-api-level-10). A tool without `doc.write` can only show guides. It may list no other
  permission, so installing a tool always asks the user, as a [panel](#panels) does.

**In the app.** The tool joins the end of its group in the toolbar, the All Tools drawer and Edit › Keyboard Shortcuts
when the plug-in is installed, and leaves them when it is removed. It shows the plug-in's name, followed by
`(Plug-in)` only when a built-in tool has the same name. A toolbar without the group (Basic leaves some out) does not show it, and the
All Tools drawer does. A toolbar the user edited is left as it is: the tool is dragged into it from the drawer, and keeps its place there while the plug-in is not
installed. In Safe Mode no tool is listed. Double-clicking the tool opens a dialog with its `params`; the values stay
its options, also after a restart. When another version of the plug-in is installed while the dialog is open, OK keeps
the values of the parameters the new manifest still declares, brought into its ranges, and a parameter whose value it no
longer takes gets its default. The dialog of a [generator](#generators) does the same.

**Events.** `vc_run` is called once for each event, in a fresh instance, and never to draw a frame. `params` holds the
tool's options and `"_context": {"mode": "tool"}`; `input` is:

```json
{"event": {"type": "drag", "press": [100, 100], "pos": [150, 120],
           "modifiers": {"shift": false, "alt": false, "cmd": false}, "pressure": 1,
           "steps": [0, 0], "tolerance": 4, "moved": true},
 "state": null, "objects": [], "objectsOmitted": false}
```

- `type`: `down` (a press), `drag` (the pointer moved or a modifier key changed with the button held), `key` (an arrow
  key was pressed with the button held), `up` (the release) or `doubleClick` (sent after the `down` and `up` of both
  clicks). Moving without the button held sends nothing, except to a tool with `ui.hover`
  ([hover events](#hover-events-api-level-10)). A `doubleClick` is a gesture of one event.
- `press` and `pos`: where the button was pressed and where the pointer is, in points, y down. They are the pointer's own
  position: nothing is snapped to guides, the grid or objects.
- `modifiers`: `alt` is Option on macOS, and `cmd` is Command on macOS and Ctrl elsewhere. A press made with `cmd` held
  goes to a selection tool, as with the built-in drawing tools, and sends the plug-in nothing until the next press, so
  `cmd` is true only when the key was pressed after the button. `pressure`: 0 to 1, 1 for a mouse.
- `steps`: arrow keys pressed since the press, Right less Left and Up less Down.
- `tolerance`: how near the pointer counts as on something at the current zoom, in points. `moved` turns true once the
  pointer was farther than that from the press, and stays true: a click is an `up` with `moved` false.
- `state`: what the tool returned as `state` last, `null` at first. The host keeps it for one document while the tool is
  chosen and its plug-in isn't replaced; it is not saved.
- `objects`: with `doc.read`, the paths and compound paths whose bounds are within 8 times `tolerance` of the press or
  the pointer, bottom first, as a [filter](#input) gets them and as they were at the press, with the anchors and
  segments picked then in `selected`. Hidden and locked objects, guides, clipping paths, objects on a locked artboard and, in isolation mode, objects outside the isolated one are left
  out. `objectsOmitted` is true when some did not fit the limits below; the topmost ones are kept, and the tool can't
  change the others. Without `doc.read` both keys are left out.
- `selection`: with `doc.read` at `api` 10, [what is selected](#transforming-the-selection-api-level-10).

**The answer.** Every key may be left out:

```json
{"objects": [{"path": {"subpaths": [{"closed": true, "anchors": [{"p": [100, 100]}, {"p": [150, 100]}, {"p": [100, 120]}]}]}}],
 "guides": [{"points": [[100, 100], [150, 120]], "closed": false, "dashed": true}],
 "state": {"corners": 3}}
```

- `objects`: what the gesture draws and changes as a whole so far, in the form of a filter's [output](#output): each
  event's list replaces the one before. An object without an `id` is new and needs a `path`; without
  `fills`, `strokes`, `effects` and `opacity` it takes the current fill and stroke. An object with the `id` of one the
  tool was given since the press changes that one. Objects left out stay as they are, so a tool can't delete one.
  The document shows the objects as a preview; the ones returned for `up` or `doubleClick` are kept, as one undo step
  named after the plug-in, and new ones are selected (unless Select Newly Drawn Objects is off). An `up` without
  `objects` draws nothing, and neither does one that changes nothing. New objects go where the
  built-in drawing tools put them, Draw Behind and Draw Inside included. In a list that also changes an object, whatever
  the drawing mode, a new object goes just above the object listed before it, or just below the first changed one when it
  is listed ahead of it.
- `transform`: at `api` 10, a [transform of the selection](#transforming-the-selection-api-level-10) in place of
  `objects`.
- `guides`: lines shown over the art until the next answer or the end of the gesture, with at least two points each.
  They are not part of the document.
- `state`: kept for the next event. Left out, the last one is kept; `null` forgets it.
- `error`: a message for the status bar. It takes the gesture back, as a failure does.

**When a gesture ends with nothing.** Escape, choosing another tool, switching to another document or an edit made from
elsewhere during the drag take the preview back and add no undo step. So does removing or replacing the plug-in during
the drag. A trap, a limit, an answer that can't be read, an object the tool was not given or may no longer change, and
`error` do the same and show why in the status bar, on the release too. After three failures in a row (gestures and
[hover events](#hover-events-api-level-10) together) the tool does not run again until it is chosen again or its plug-in
is replaced. A gesture that succeeds starts the count again; a hover event that succeeds takes back only the failed
hover events.

**Limits.** These are VectorCraft's own values, for each event:

| Limit | Value |
|---|---|
| Instructions | 20 M + 200 per input byte, for the module's start function, `vc_alloc` and `vc_run` together; 5 M + 200 per input byte for a [hover event](#hover-events-api-level-10) |
| Wall clock | 200 ms; 50 ms for a hover event |
| Linear memory | 64 MiB |
| Answer | 1 MiB of JSON, 1,000 `objects`, 256 `guides` with 10,000 points together |
| `state` | 64 KiB of JSON |
| Options | 64 KiB of JSON; a manifest whose defaults take more is refused |
| `objects` in the input | 64, with 64 KiB of JSON together; the search for ones that fit ends after 16 whose JSON was written and is too large (an object with more anchors than could fit is skipped unwritten and doesn't count) |
| `selection` in the input | 256 `objects` and 256 `anchors`, chosen from the first 200,000 anchors of the selection |

**Automation.** `tool.select {"tool": "plugin.<id>"}` chooses the tool, `tool.setOption {"key": "params", "value":
{"rays": 5}}` sets its options and keeps the ones not named (an unknown name or a value out of range is an error), and
the same pointer events as for any tool draw with it ([`pointer_gesture`](mcp.md) over MCP). The journal records the
objects a gesture returned, as `plugin.toolEdit {id, objects, select?}`, or the transform it returned, as
`object.transform`, so replaying it runs no plug-in code.
`plugin.toolEdit` is refused for a plug-in that isn't an installed tool with `doc.write`.

**On the web** a tool works the same way, under the same limits. Its events run on the page, not in a worker.

#### A tool's own icon

`iconSvg` (plug-in API level 10) is the text of a small SVG document. The tool shows it wherever it shows its icon: in
the toolbar and its flyouts, the All Tools drawer, Edit › Keyboard Shortcuts, toolbars made with New Toolbar and the
Command Palette.

```json
{"icon": "sparkles",
 "iconSvg": "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24' fill='none' stroke-width='1.5'><circle cx='12' cy='12' r='9' stroke='currentColor'/><path d='M12 5v14M5 12h14' stroke='orange'/><circle cx='12' cy='12' r='2.5' fill='teal'/></svg>"}
```

`fill` and `stroke` take `none`, `currentColor` or one of seven names. `currentColor` is the ink of the app's own icons,
and it is also the fill of a shape that names none. The drawing gives no color values: the app draws each name in one
shade for each choice of User Interface › Brightness. Each shade has a contrast of at least 3:1 on the backgrounds the
interface has at that brightness, so the shades for Medium Dark are pale.

| Name | Dark | Medium Dark | Medium Light | Light |
|---|---|---|---|---|
| `red` | `#fea6a0` | `#fdc8c9` | `#ac011a` | `#ac011a` |
| `orange` | `#fead55` | `#ffcd9c` | `#8d3d00` | `#a74a04` |
| `yellow` | `#fdd506` | `#fdd506` | `#6b550a` | `#746b17` |
| `green` | `#06da76` | `#1af486` | `#115702` | `#115702` |
| `teal` | `#52f0fd` | `#52f0fd` | `#05605a` | `#0d736a` |
| `blue` | `#82c5fd` | `#b3d9fe` | `#0256a9` | `#0256a9` |
| `purple` | `#d0affe` | `#edc7ff` | `#90108b` | `#90108b` |

Draw the main shape in `currentColor` and use `orange` and `blue` for accents. Keep `red` for errors and for tools that
remove something.

Do not tell two things apart by color alone. Some of the shades look alike to people with red-weak, green-weak or
blue-weak color vision, and the pale ones are close to each other for everyone, so give the parts different shapes too.

- Elements: `svg`, `g`, `path`, `rect`, `circle`, `ellipse`, `line`, `polyline` and `polygon`.
- Attributes: the ones that give a shape's geometry, `transform`, `fill`, `fill-rule`, `stroke`, `stroke-width`,
  `stroke-linecap`, `stroke-linejoin` and `stroke-miterlimit`. Numbers have no units. `width` and `height` on `svg` are
  ignored: the icon has the size of the button.
- `viewBox` is required and square, such as `0 0 24 24`.
- Limits: 16 KiB of text, 64 elements nested at most 8 deep, and 2,000 line and curve segments.

Anything else is refused when the plug-in is installed, and the error names it: scripts, links, images, text, styles,
classes, gradients, filters, opacity, other colors, and a drawing with no shape whose bounds reach into its `viewBox`. A
drawing that passes this check and still paints nothing there shows a placeholder square. A disabled tool's icon, and
one on a solid accent fill, is drawn in one ink.

A tool of any API level may give `iconSvg`. A version of VectorCraft from before API level 10 ignores the key and shows
`icon`, so keep `"api": 8` and give both keys to support those versions. With `"api": 10` they refuse the plug-in.

`ui.tool.list` and `plugin.list` give the tool's id, `plugin.<id>`, as the `icon` of a tool that draws its own, and
`plugin.list` has `"ownIcon": true`.

#### Transforming the selection (API level 10)

A tool with `doc.write` whose manifest gives `"api": 10` can answer an event of a gesture with a matrix that the host
applies to the whole selection, as the built-in transform tools do. This includes selected objects, the contents of
selected groups, and selected ruler guides.

```json
{"transform": {"matrix": [0, 1, -1, 0, 200, 0], "copy": false}}
```

- `matrix`: `[a, b, c, d, e, f]` maps the point `(x, y)` to `(a·x + c·y + e, b·x + d·y + f)`, in the points of `press`
  and `pos`, y down. It maps the selection as it was at the press, so each event's matrix replaces the one before. Its
  numbers must be finite and within ±4,000,000, and its determinant `a·d − b·c` must be at least 1e-12 or at most
  −1e-12. The matrix above turns the
  selection by 90 degrees about (100, 100).
- `copy`: `true` leaves the selection as it is and transforms a copy, which is then selected. The default is `false`.

The document shows the transform as a preview. With Real-time Drawing off, the document changes only on release.
An event without a `transform` takes the preview back. The transform returned for `up` or `doubleClick` is kept as one
undo step named after the plug-in, and Object › Transform › Transform Again repeats it. A transform that changes
nothing adds no undo step. An empty `objects` list is allowed with a `transform`. A nonempty `objects` list with a
`transform` is an error, as is a `transform` in the answer to a hover event. For `transform`, `objects` and `guides`,
`null` is the same as leaving the key out. The tool needs neither `doc.read` nor an object near the pointer.

On a path with anchors picked by the Direct Selection tool, the transform moves those anchors. It also moves any other
objects selected whole. With `copy` it copies the whole objects. The first `transform` of a gesture ends it with a
message in the status bar when nothing is selected, when a selected object is locked, hidden, on a locked artboard or
outside the isolated object, or when the selection changed since the press. These don't count toward the three failures
in a row after which the tool stops. A transform that would move something past the edge of the canvas does count.

With `doc.read`, `input` has `selection` in every event, hover events included:

```json
{"selection": {"count": 1, "guides": 0, "bounds": [10, 10, 90, 60],
               "objects": [{"id": 12, "type": "group", "bounds": [10, 10, 90, 60]},
                           {"id": 10, "type": "path", "bounds": [10, 10, 50, 60], "parent": 12},
                           {"id": 11, "type": "image", "bounds": [60, 10, 90, 40], "parent": 12}],
               "objectsOmitted": false,
               "anchors": [{"id": 10, "p": [10, 10]}], "anchorsOmitted": false}}
```

- `count` is the number of selected objects, excluding objects inside another selected object.
- `guides` is the number of selected ruler guides.
- `bounds` is `[left, top, right, bottom]` for the picked anchors and the objects selected whole, measured without
  strokes and effects. It is `null` when no objects are selected. Group and layer members hidden only by the view still
  contribute to the box.
- `objects` lists the selected objects and their drawn group and layer members level by level, with `parent` for the
  containing group or layer. It skips members hidden by the view, such as hidden path guides or template layers.
  `type` is `layer`, `group`, `path`, `compound`, `type`, `image`, `symbolInstance`, `blend`,
  `envelope`, `mesh`, `repeat`, `placedDocument`, `intertwine` or `guide`. `objectsOmitted` is true when some did not fit
  the [limits](#tools). These ids are for reading: only an object in the input's own `objects` can be changed by its id.
- `anchors` supplies snap points from the drawn paths in the selection, including paths inside groups and compound
  paths. It skips envelope contents and anchors hidden by a clipping mask inside the selection. It lists anchors within
  8 times `tolerance` of the press or the pointer, nearest first. When a path is selected on its own inside an unselected
  clipping group, its clipped-out anchors are included because the canvas marks all its points. `id` is the path or
  compound path, and `p` is where the canvas shows the anchor. `anchorsOmitted` is true when there may be more.

In a gesture, `selection` is as it was at the press; in a hover event it is as it is now.

#### Hover events (API level 10)

A tool whose `permissions` list `ui.hover` (`"api": 10`) is also called while no button is held, so that a tool made of
separate clicks can move a guide with the pointer and mark the anchor the next click would take. Without `ui.hover`, a
tool is never called for a move. `input` is:

```json
{"event": {"type": "hover", "pos": [150, 120],
           "modifiers": {"shift": false, "alt": false, "cmd": false}, "tolerance": 4},
 "state": {"pivot": [100, 100]}, "objects": [], "objectsOmitted": false}
```

- `type`: `hover` when the pointer moved, or when a modifier key or the view changed under it, and `hoverEnd` once when
  the pointer leaves the canvas after a `hover`. A `hoverEnd` has the `pos`, `modifiers` and `tolerance` of that
  `hover`. A tool chosen away or a press ends the hover without a `hoverEnd`.
- `state` is what the last event of either sort kept, and what a hover event keeps goes to the next press.
- `objects`: with `doc.read`, the objects near the pointer as a gesture gets them, as they are now, and
  [`selection`](#transforming-the-selection-api-level-10) beside it.
- `modifiers`: with `cmd` held, a press goes to a selection tool and not to the plug-in.

The answer has `guides` and `state` only: an object in `objects` is an error, and so is a `transform`. A hover event adds no undo step and
changes neither the document nor the selection. The guides show until the next answer, so an answer without `guides`
clears them. To mark an anchor, return a short closed guide around it, sized by `tolerance`, which keeps it as large on
the screen at every zoom:

```json
{"guides": [{"points": [[100, 100], [150, 120]], "dashed": true},
            {"points": [[146, 116], [154, 116], [154, 124], [146, 124]], "closed": true}]}
```

The app sends at most one `hover` a frame, for the latest position, and none for a position it already sent. It sends
none while a button is held or in Presentation Mode, which both clear the guides without a `hoverEnd`, over a panel, or
while a menu or another popup is open in the canvas's window. When the pointer moves over the canvas with a popup open, the tool gets
its `hoverEnd`; a popup counts from the frame after the one it opens in. A hover event has a smaller budget than the
events of a gesture ([limits](#tools)). A failure, including an `error`, clears the guides and counts toward the three
failures in a row after which the tool stops. The failure that stops the tool also discards `state` and shows its
message in the status bar. Other failures keep `state` and show no message. If a `hoverEnd` stops the tool, the message
shows at the next move or press. Over MCP, a `move` event of [`pointer_gesture`](mcp.md) outside a gesture is a hover,
even in Presentation Mode or with a popup open. A `leave` event after the `move` sends the `hoverEnd`. In the desktop
app's Presentation Mode, the next frame clears the guides without a `hoverEnd`.

## The sandbox

The host is [`wasmi`](https://github.com/wasmi-labs/wasmi), a pure-Rust WebAssembly interpreter (MIT OR Apache-2.0). It
builds for `wasm32-unknown-unknown` too, so plug-ins also run in the web build. Limits (`vectorcraft_plugins::Limits`,
defaults):

| Limit | Default | On violation |
|---|---|---|
| Host imports | none at API level 1; from level 2 on only the [host imports](#host-imports-api-level-2), and from level 8 on the one that reads [chosen files](#chosen-files-api-level-8), and from level 10 on the one that reads [the file being opened](#reading-a-file-in-parts-api-level-10): no WASI, file system, network, clock or randomness | module rejected at install, naming the import |
| Module size | 32 MiB | rejected |
| Linear memory | 512 MiB per instance (input and parameters: at most half) | `memory.grow` returns -1; oversized input or initial memory fails |
| Output | 64 MiB of JSON | `Limit("output size")` |
| Instructions (fuel) | 50 M per call + 4,000 per input byte for `vc_run`; an object filter with the [Large instruction budget](#instruction-budget-preference) 250 M + 4,000 per byte; a [heavy filter](#heavy-filters) 1 G + 4,000 per byte; an export or import 10 G + 4,000 per byte; a [heavy exporter](#heavy-exporters)'s export 100 G + 4,000 per byte; [storage calls](#settings-and-cache) and reads of [chosen files](#chosen-files-api-level-8) take one more for every 64 bytes they move | `Limit("instruction budget")` |
| Wall clock | 60 s per filter run, 5 s per live-effect run, 300 s per heavy filter run, export or import (checked every 20 M instructions, after each [storage call](#settings-and-cache) and with each MiB read of a [chosen file](#chosen-files-api-level-8); the web build reads the page's `performance.now()`) | `Limit("time budget")` |
| Chosen files | 32 files per run, 16 MiB per `vc_file_read` call, 64 MiB read per run, 4 runs at once (VectorCraft's own values) | more files can't be chosen; a read past a limit returns a negative code; OK is refused |
| Import input | The limit is 128 MiB (`vectorcraft_plugins::import::MAX_INPUT_BYTES`). It does not apply to a file on disk that the importer [reads in parts](#reading-a-file-in-parts-api-level-10). | A file over the limit does not open. If it was given by `path`, the host reads at most 128 MiB of it. |
| Import read | Each `vc_import_read` call can request up to 16 MiB. | A request over the limit returns `-3`. |
| Call depth | 1,024 frames | trap |
| Module shape | wasmi's strict limits (≤ 10,000 functions, 1 memory, …) | rejected |

An export runs where the export runs: with Background Export on, on the export's worker, whose Cancel stops the
plug-in between two of those 20 M-instruction slices or after a storage call; nothing is written then. An export that
a limit stops names the plug-in and the limit, with what this export had of the instruction and time budgets: `the
exporter “Plotter” stopped at its instruction budget (up to 10000480000 instructions for this export): no file was written`
(`document.export` and Export As alike; a cancelled export still reports `cancelled`). A document larger than the exporter takes
(half its memory budget) is not handed over: `the document is too large for the exporter “Plotter”: no file was written`. An import stops the same way when the
open it runs in is cancelled, and nothing opens then.

### Instruction budget preference

Preferences › Plug-ins & Scratch Disks › Plug-in Instruction Budget (`pluginInstructionBudget`, VectorCraft's own
setting) sets the instructions each object filter run gets, from the app, `plugin.run`, a plug-in's commands, scripts
and MCP alike:

- **Normal** (`normal`, the default): the limits in the table above, 50 M + 4,000 per input byte.
- **Large** (`large`): 250 M + 4,000 per input byte (`vectorcraft_plugins::LARGE_FUEL`, 5 times Normal). The 60 s time
  budget, the memory, output and call depth limits stay as they are.

A [heavy filter](#heavy-filters) keeps its 1 G and 300 s with either choice. Live effects, exporters and importers keep
their own budgets. A change applies to the next run of every installed filter, without installing it again. Cancel and
the time budget stop a run between two 20 M-instruction slices, or after a storage call, with either choice. `prefs.set {key:
"pluginInstructionBudget", value}` takes `normal` or `large` (or the labels Normal and Large) and refuses any other
value; a saved preferences file with another value reads as Normal.

### Live effects while a document opens

While the app draws a document on screen, the live-effect runs of its first view share a 2,000 ms budget
(`vectorcraft_plugins::deferred::OPENING_BUDGET_MS`, VectorCraft's own value), measured from the first run. Each run
takes the lesser of its 5 s limit and what is left of the budget; once the budget is spent no run starts, and a result
that comes back after it is not used. A stage left out this way, or one that times out, traps, returns output the host
refuses or has no plug-in, draws its input art unchanged and is deferred. The status bar then says how many stages
are deferred, and later drawings leave them as they are until their input or parameters change. Effect › Refresh
Deferred Effects (`effect.refreshDeferred`) runs them again with a fresh budget, and `effect.deferredStatus` lists
them with the reason (`budget`, `timeout`, `missing`, `failed`, `safeMode`). Each document has its own budget.
Exports, Expand Appearance and commands run every stage under the 5 s limit. The web build has the same budget,
measured with the page's `performance.now()`.

### Heavy filters

Some filters do heavy but legitimate work, such as routing a plotter's pen, packing shapes onto a sheet or running a
simulation, which a minute and 50 M instructions don't cover. Such a filter declares `"budget": "heavy"` in its
manifest (only a filter or an [exporter](#heavy-exporters) may: a live effect runs whenever the document is drawn, and
an importer has an import's budget). Each of its runs gets 1 G instructions (20 times a light run's) plus the 4,000 per input byte,
and 300 s (`vectorcraft_plugins::{HEAVY_FUEL, HEAVY_WALL_TIME_MS}`). Its output can't add to the budget: the host learns
how much there is only once the run has ended.

- **Installing asks first.** Install Plug-in… and File › Open show what the filter asks for, with its ID and file
  SHA-256, and install it once the user clicks OK (see [Permissions](#permissions) for who can). `plugin.install` refuses it without `allowHeavy: true`,
  and refuses `allowHeavy` from a request except in `vectorcraft-cli run` started with `--allow-plugin-grants`
  (`plugin.inspect` shows the budget beforehand). The desktop app and `vectorcraft-cli run` keep an approved filter
  in the `Plug-ins` folder and load it again at startup. The Additional Plug-ins Folder skips heavy filters with a note
  in its report, since loading a folder asks nobody.
- **It runs in the background.** Its dialog has no Preview. OK (or the menu item, without parameters) runs it on a
  thread of its own while editing goes on, shown in the status bar and, after a moment, in a progress window with
  Cancel (also Esc) and Continue in Background (`plugin.cancelRuns`, `plugin.hideRuns`). When it is done its result is
  applied as `plugin.run` with the same parameters and objects, as one undo step, unless the document, its
  selection (the picked anchors and segments included) or the plug-in changed meanwhile: then nothing changes, and the
  status bar says to run it again. A result that is ready while a tool press is held on the canvas waits for the
  release, and is dropped in the same way if the press or drag changed the document or its selection. A filter
  started in a document with type while the app reads the installed fonts for the first time shows `Loading fonts…`,
  starts when the type is laid out in them, and can be canceled meanwhile. On the web it
  runs in a worker of its own, under the same instruction budget and 300 s limit ([The web build](#the-web-build)).
- `plugin.run` itself runs a heavy filter where it is called, as it runs any filter: an MCP client waits for it, and
  its `notifications/cancelled` stops it. A script waits for it too: the app draws no frame and
  the script can't be stopped in it until the filter ends.

### Heavy exporters

Some exporters write a machine file that takes far more work than drawing the document, such as an embroidery machine's
stitches or a cutter's toolpath, which an export's 10 G instructions don't cover. Such an exporter declares `"budget":
"heavy"` in its manifest too. Each of its exports gets 100 G instructions (10 times an export's) plus the 4,000 per
byte of the document (`vectorcraft_plugins::export::HEAVY_FUEL`), wherever the export runs, in an export's 300 s, which
bounds it on a slow host. The Large instruction budget changes neither.

- **Installing asks first**, as for a heavy filter: the same dialog, `allowHeavy: true`, the `Plug-ins` folder and the
  Additional Plug-ins Folder all treat it the same way.
- **It runs where the export runs.** File › Export › Export As, Export for Screens and the Asset Export panel run it on
  the export's worker with Background Export on (the default), where the progress window's Cancel stops it. An export
  the app runs at once, on the web, which runs exports on the page ([the web build](#the-web-build)), or on the desktop
  with Background Export off, holds the window until it finishes or the 300 s clock stops it.
- `document.export`, and a control client's `wait: true`, run it where they are called, as `plugin.run` runs a heavy
  filter: the client waits for it.
- Hosts from before heavy exporters refuse the manifest when the plug-in is installed: an exporter that needs to
  install there too ships a light build as well.

### The web build

The web build checks plug-ins in Web Workers, and runs there the filters and plug-in commands that the menus and
their dialogs start, so that code of a plug-in does not run on the page (the last item below lists the runs that
still do). Trunk
builds the worker, `vectorcraft-plugin-worker` (`apps/vectorcraft-plugin-worker`), beside the app, and the page starts
one worker for each check and each run (`vectorcraft_plugins::worker` describes the messages).

- **Installing.** Install Plug-in… and File › Open send the module to a worker, which loads it as the desktop app
  does: its start function, `vc_abi_version` and `vc_manifest` run there. The page then makes the checks that run
  none of the module's code and installs it with the manifest the worker read. A module that fails in the worker is
  not installed, and the status bar says why. While a tool press is held on the canvas, the install, or the report of
  its failure, waits for the release, since either may open a dialog. `ui.installPlugin` with module bytes that no worker has checked yet
  returns `{"pending": true}` while the worker checks them, before it is known whether the install needs approval.
  The install then goes on in the app: an approval question, if one is needed, shows in its dialog, and the reply
  to that `ui.installPlugin` does not report it.
- **Running a filter.** A filter's item in Object › Plug-ins, a plug-in command, or OK in their dialog, runs the
  filter in a worker, shown in the status bar and the progress window as a heavy filter is. The dialogs have no
  Preview. A command's run is one undo step named after the command, as on the desktop. The page terminates the
  worker at once on Cancel, when the document or the plug-in changes before the run ends (the status bar says to run
  it again), and 5 s past the run's time budget when the worker has not answered (`Limit("time budget")`). The
  budget counts from when the page starts the worker, so the worker's start-up counts toward it.
- **Command calls.** A filter that calls commands sends each call to the page, which makes it and sends back the
  answer before the filter goes on. The calls and the output are one undo step. While it runs, every other command
  and edit is refused with "a plug-in is running: cancel it or wait for it to finish", and the progress window shows
  at once, with Cancel only. Cancel undoes the calls it made.
- At most 4 workers run at once; a fifth check or run is refused with "too many plug-ins are running or being checked:
  wait for one to finish". While a filter that calls commands runs, the message under **Command calls** shows instead.
  A worker that sends more than 8 messages between two frames (progress reports aside), a
  message the page can't read, or a message of another version is terminated, and the run fails.
- Other plug-in runs still run on the page: live effects, exporters, importers, [tools](#tools), and `plugin.run`,
  `plugin.inspect`, `plugin.install` and plug-in commands that automation runs as commands, which return their result when they end.

### Permissions

A manifest may list what the plug-in may do in `permissions`. `doc.read`, `doc.write` and `state` follow the
capability model proposed for PhotoCraft plug-ins
([storytold/photocraft#662](https://github.com/storytold/photocraft/issues/662)); the other names are VectorCraft's own:

| Permission | Kinds | What it allows |
|---|---|---|
| `doc.read` | filter, effect, exporter, panel, tool | Read the objects it is given, and the [document information](#document-information) its `context` lists. |
| `doc.write` | filter, effect with `commands`, generator, tool | Change, add and delete objects in the document. A tool changes only objects it was given and deletes none. |
| `state` | filter, effect with `commands`, panel | Keep data of its own with the document (`documentData`). A panel only reads it: what it keeps between events (its output's `state`) stays in the session and is not saved. |
| `effect.render` | effect | Change how the objects its effect is applied to are drawn. |
| `export.write` | exporter | Write the document as a file in its own format. |
| `import.read` | importer | Read files you open in its format and make documents from them. |
| `progress` | all but tool | Show its progress, see Cancel and write log lines through the [host imports](#host-imports-api-level-2). Needs `api` 2. |
| `settings` | all but tool | Keep settings of its own between runs and sessions ([settings and cache](#settings-and-cache)). Needs `api` 2. |
| `cache` | all but tool | Keep a cache of its own, which the user can clear ([settings and cache](#settings-and-cache)). Needs `api` 2. |
| `commands` | filter, panel | Run the commands its `commandAllowlist` lists on the document ([command calls](#command-calls), [panels](#panels)). Needs `api` 2. |
| `events` | all but tool | Run on its own when the selection, a document or a layer changes, for the `events` it names ([events](#events-api-level-2)). Needs `api` 2. |
| `ui.panel` | panel | Show a panel of its own in Window › Plug-ins ([panels](#panels)). |
| `ui.tool` | tool | Add a tool to the toolbar and follow clicks and drags on the canvas while it is chosen ([tools](#tools)). Needs `api` 8. |
| `ui.hover` | tool | Follow the pointer over the canvas while its tool is chosen, also with no button held ([hover events](#hover-events-api-level-10)). Needs `api` 10. |
| `files.read` | filter, effect with `commands` | Read the files a person chooses for a run in its dialog, for that run only ([chosen files](#chosen-files-api-level-8)). Needs `api` 8 and a parameter of type `file`. |

- A manifest without `permissions` gets the ones its kind implies, as plug-ins did before the key existed: a filter
  `doc.read`, `doc.write` and `state`; an effect `doc.read` and `effect.render`, and also `doc.write` and `state`
  when it declares [commands](#commands); an exporter `doc.read` and `export.write`; an importer `import.read`; a generator `doc.write`.
  Such a plug-in installs without a prompt. This rule is VectorCraft's own. A filter whose list is empty may do none of
  these, and also installs without a prompt.
- An effect, an exporter, an importer or a generator that lists permissions lists all of its implied ones (`doc.read`
  and `effect.render`; `doc.read` and `export.write`; `import.read`; `doc.write`). An effect with commands may add `doc.write` and
  `state`, which only its commands use. A filter may list any of its three, and `commands` with a `commandAllowlist`.
  A panel always lists `permissions`, with `ui.panel`, and may add `doc.read`, `state` and `commands` with a
  `commandAllowlist`, so installing a panel asks as installing any plug-in that lists permissions does.
  A tool always lists `permissions` too, with `ui.tool`, and may add `doc.read`, `doc.write` and `ui.hover` only.
  Any other kind may add `progress`, `settings`, `cache` and `events`, which no kind implies. A filter, and an effect
  with commands, may add `files.read`, which no kind implies either. An unknown name, a name listed twice, a name that
  doesn't apply to the kind, more than 16 names, `progress`, `settings`, `cache`, `commands` or `events` with an `api`
  below 2, or `files.read` with an `api` below 8 is refused when the module is installed, and the error names it.
- **Installing asks first.** Install Plug-in… and File › Open show the plug-in's name, id, version, the SHA-256 of
  the file and each permission in plain words, and install it once the user clicks OK, if the file still has the
  SHA-256 shown; Cancel installs nothing. The names shown have control and bidirectional characters escaped (`\u{202E}`)
  and are cut to 64 characters. Only a person can press its OK: `ui.dialog.confirm`, MCP's `answer_dialog` and injected
  input (`ui.key`, `ui.click`) are refused and the dialog stays open. Enter confirms it only when OK has the keyboard
  focus. `ui.dialog.set` can't change what it installs. OK stays disabled until the question has been on screen in the
  focused window for half a second (VectorCraft's own value, from the delay the security guidance at
  https://chromium.googlesource.com/chromium/src/+/refs/heads/main/docs/security/security-considerations-for-browser-ui.md
  gives for dialog boxes), so a click, Enter or Space, or a press begun before then, installs nothing. The half second
  starts over for every new question, even one that reads the same, and when the window gets the focus back. Cancel
  and Escape work at once. A module that would take the place of the installed plug-in with its id asks in the same
  dialog.
- **An install that automation asked for is not approved in its dialog.** When a control request, MCP, injected input,
  or a file dialog that one of them opened (even when the person picks the file there) leads to the approval dialog, its
  OK stays disabled, a confirm is refused even after the half second, and the dialog says that automation asked for the
  install. `ui.installPlugin` returns `{pending: "pluginInstall", approval: "personMustStartInstall"}`. Cancel still
  closes it. To install the plug-in, the person chooses Object › Plug-ins › Install Plug-in… and picks the file, or
  opens it with File › Open or drops it on the window: the module is inspected again and the new question waits its
  half second. A request's `replace: true` does not skip asking about taking another module's place. A module that
  needs no approval still installs at once from any request. This is VectorCraft's own rule.
- `plugin.install` refuses the module, naming the permissions it needs, unless this module already has a recorded grant
  (`plugin.inspect`'s `needsApproval` tells it beforehand). A request's `grant` is refused too: `plugin.install` takes
  it only with the approval the dialog gives. A `vectorcraft-cli run` started with `--allow-plugin-grants`
  takes `grant` and `allowHeavy` from any request; only the person starting the process can set that flag, and it
  doesn't apply to a running app. `mcp` doesn't take the flag: without a window, its server is confined to folders and
  has no plug-in store, so it reads no `grants.json`, and a
  module that lists permissions or asks for a heavy budget does not install there. Without the flag, `run`
  installs a module that lists permissions only when its hash is recorded in the shared `grants.json`.
  A person's approval in the desktop app records it, and so does a `grant` accepted under `--allow-plugin-grants`. A
  recorded grant counts as approved in later sessions without the flag and in the desktop app. With
  `VECTORCRAFT_NO_PREFS` set there is no store, and a `grant` accepted under the flag lasts for that session only.
  With `--allow-plugin-grants`, pass `hash` set to the `plugin.inspect` entry's `hash` so that the module installed is
  the one the user saw.
- The approval protects against plug-ins and automation clients (MCP, scripts and CLI requests): none of them can
  approve a module's permissions. VectorCraft's own code records a grant only after that approval and when it loads
  `grants.json`, and installs a module that lists permissions only under a grant recorded for this very module,
  also when it loads the Additional Plug-ins Folder. The approval does not protect against native code linked into
  VectorCraft or against another program running as the same user, which can change the files in the `Plug-ins`
  folder. `grants.json` carries a MAC made with a key kept in the system key store ([grants file
  integrity](#grants-file-integrity)), so a program that only edits the file can't add a grant to it; one running as
  the same user can still read the key or change VectorCraft. `--allow-plugin-grants` is a choice the person starting
  a headless session makes.
- **Replacing asks first.** When the file is another module than the plug-in installed with its id, or, with none
  installed, its id has settings and a cache in the `Plug-ins` folder, Install Plug-in… and File › Open show its id
  and SHA-256 and ask whether to install it in place of that plug-in, which gives it the settings and cache kept for
  the id. When the same module also needs its permissions or a heavy budget approved, the one approval dialog asks
  about all of them, and only a person can press its OK. `plugin.install` refuses such a module, naming it, unless
  `replace` is `true`, which an agent passes once the user agreed (`plugin.inspect`'s `needsReplace` tells it
  beforehand). The Additional Plug-ins Folder and `plugin.reload` do not ask.
- The grant is recorded with the plug-in's id, the module's hash and the permissions, in `grants.json` in the
  `Plug-ins` folder, and covers only that module. Installing the same bytes again needs no new approval. A module with
  other bytes asks again, even when it lists the same permissions, and does not get the id's settings and cache until
  it is approved. Until then, the installed module and its grant stay as they are; once it is approved, the grant
  records the new hash. When the new module or its grant can't be written to the `Plug-ins` folder, the folder keeps
  the old module and its grant, and the old module loads at the next start. If the write that puts the old module back
  fails as well, the folder holds the new module with the old grant, the grant does not cover that module, and the
  plug-in is skipped at the next start until it is approved again. When the folder held no module for that id, that
  write removes the new module; when the removal fails, the folder holds the new module and no grant covers it. In
  both cases a disabled plug-in is turned on, as for any install the folder holds. A grant whose hash is not 64 lower-case
  hexadecimal digits covers nothing. `plugin.remove` forgets the grant, and so does a successful `plugin.install` of a
  module that lists no permissions under that id, so the earlier bytes need a new approval. When `plugin.remove` can't
  remove the grant from `grants.json`, it returns an error, the plug-in stays installed, and a second `plugin.remove`
  tries again. The same happens when it can't delete the plug-in's stored module, and the grant stays in `grants.json`.
  A refused install leaves the grant, the plug-in installed with the id, the `Plug-ins` folder and the
  list of disabled plug-ins as they are. When another session installs a plug-in with the id or changes its grant
  while `plugin.install` checks a module, the install is refused, before anything is written to the `Plug-ins` folder,
  if the other plug-in would need `replace: true` or the changed grant no longer approves the module. A
  `plugin.remove` in another session waits until the install has written the `Plug-ins` folder, and then removes the
  module and its grant. Loading the `Plug-ins` folder or a plug-ins folder in another session waits for it too.
  Another process using the same `Plug-ins` folder, for example `vectorcraft-cli run` beside the app, waits as well: each
  window or process locks `disabled.lock` in the folder while it reads and changes the stored modules, `grants.json`,
  `disabled.json` and the plug-ins' settings and caches. An install therefore keeps a module with its own grant, and a
  grant or setting written in one process does not undo one written in another. When `disabled.lock` can't be
  locked, `plugin.install` and `plugin.remove` fail and change nothing, `plugin.setEnabled` keeps its change in the
  process until a later change can be saved, and loading the folder writes nothing to it. When
  an install of a module that lists no permissions can't
  write the module to the `Plug-ins` folder, or can't remove the grant from `grants.json`, the folder keeps the module
  it held and `grants.json` keeps the grant. The new module runs until the session ends. When the grant can't be
  removed and the module already stored can't be read back or written back, the new module stays in the folder, and
  the grant stops counting. The grant also stops counting when the folder held no module for that id. A
  `grants.json` larger than 1 MiB, or one that is neither a grants object nor a JSON list, grants nothing: the new
  module stays in the folder, and `plugin.remove` removes the plug-in. A `grants.json` that can't be opened or read counts as a grant that can't be
  removed. When VectorCraft loads the `Plug-ins` folder, it forgets any grant for an id whose stored module lists no
  permissions. When it can't remove that grant from `grants.json`, or can't read the file, the grant stops counting,
  including for the next load, which tries the removal again. When a later file in the folder holds a module with the
  same id that the forgotten grant covers, the grant is written back and that module installs. When the grant can't be
  written back, that module is skipped, and when the module doesn't install, the grant is removed again. A grant that
  stops counting in either of these cases
  does not count for any session in the same process that uses the same `Plug-ins` folder, by any path to it, until
  `grants.json` can be written for that plug-in, as when the plug-in is granted again. Another process on the same
  folder, for example `vectorcraft-cli run` beside the app, still reads `grants.json` as it is written. A grant for the
  same id kept in another `Plug-ins` folder counts. In Safe Mode, and for a stored module that the user disabled,
  VectorCraft does not read the module, and `grants.json` keeps the grant for its id. The Additional Plug-ins Folder
  and `plugin.reload` do not change the `Plug-ins` folder: when they leave a module that lists no permissions under an
  id, the process forgets its own grant for that id, and a grant kept in `grants.json` stays with the stored module it
  covers. An entry of `grants.json` that this version can't use (a permission it doesn't know, an invalid id) is
  skipped and stays in the file until its plug-in is granted again, replaced by a module that lists no permissions, or
  removed. When such an entry can't be removed from the file, `plugin.install` and `plugin.remove` treat it as a grant
  that can't be removed. A `grants.json` that is neither a grants object nor a JSON list is never overwritten, and
  the file is never written larger than 1 MiB, the most that is read. When a `Plug-ins` folder is in use, only the grants kept in it count for
  `plugin.install`, `plugin.inspect`, `plugin.reload` and the Additional Plug-ins Folder. At startup, a stored plug-in
  is skipped when no grant covers its bytes and the permissions it lists. The Additional Plug-ins Folder and
  `plugin.reload` install only plug-ins that such a grant covers, and report the others. A module without a
  `permissions` list, or with an empty one, needs no grant.
- The host enforces the grant on a filter run and a command run: without `doc.read` the filter is given no objects;
  without `state` its `documentData` is `null` and an output that sets it is refused; without `doc.write` an output that
  changes the document is refused. A refused output leaves the document as it was.
- `api` is the plug-in API level the manifest is written for: `1` (the default); `2`, which adds the [host
  imports](#host-imports-api-level-2), a filter's `inputs` ([reading type, images and
  symbols](#reading-type-images-and-symbols)) and a live effect's [`paintOutput`](#painted-live-effects); `3`, which
  adds a filter's `writes` ([writing type, images and symbols](#writing-type-images-and-symbols)), a painted live
  effect's [`appearanceOutput`](#opacity-blending-and-effects-on-pieces) and `context` ([document
  information](#document-information)); `4`, which adds an importer's [`outputKinds`](#importer-output-kinds);
  `5`, which adds a live effect's [overlay](#output); `6`, which adds numeric panel sliders; `7`, which adds
  filter and command [input scopes](#input); `8`, which adds [tools](#tools) and [chosen files](#chosen-files-api-level-8);
  `9`, which adds [explicit deletion of typed filter inputs](#deleting-typed-filter-inputs); and `10`, which adds a
  tool's [hover events](#hover-events-api-level-10), its [transform of the
  selection](#transforming-the-selection-api-level-10) and [its own icon](#a-tools-own-icon), and an importer's
  [`readsParts`](#reading-a-file-in-parts-api-level-10). A higher level is
  refused. `plugin.list` and `plugin.info` give it as `api`. `inputs` is not a permission: the objects it asks for are read under `doc.read`, which
  a filter that lists `inputs` must list in `permissions`, so installing it asks the user to grant them. `context` is
  not a permission either: it is read under `doc.read` in the same way, and the install prompt says that the plug-in
  reads the document's settings, artboards, layers and swatches. A level 2 effect that declares `paintOutput` needs no
  other permission than `doc.read` and `effect.render`.
- Parameter declarations are unchanged by permissions (`params`, below).

Every run gets a **fresh instance**, so no state survives between calls except what a plug-in writes to its
[settings and cache](#settings-and-cache). Traps, exhausted budgets, malformed modules, bad manifests, out-of-range
pointers, negative return codes and invalid output all become errors, and the document is left untouched: a filter's
output is checked completely before one edit applies it. A live effect that fails draws the object's geometry unchanged;
`plugin.info` reports why (`lastError`). A run that succeeds clears the error of a failed run. A check that finds every
swatch and pattern a painted result names clears only the error of a refused swatch or pattern.

wasmi is built with its *portable* (loop) dispatcher: the default tail-call dispatcher relies on LLVM
sibling-call optimisation, and when that doesn't happen a long-running module overflows the host stack, which aborts
the process instead of returning an error.

wasmi compiles each function when it is first called, and the instruction budget doesn't pay for that, so a run
takes as many instructions the first time as the next. Charged to the run, as wasmi charges by default, compiling
could fail it: when the 20 M-instruction slice the run was in ran out while a function compiled, wasmi ended the run
with an error rather than a pause the host resumes, and the run stopped with most of its budget left.

Drawing evaluates effects often, so live-effect results are cached by plug-in installation, parameters, input
geometry, fill rule, reference box and the paints the effect is given: a plug-in runs again only when one of them
changes. Failures are cached too. The swatches and patterns a painted result names are checked against the document
each time it is drawn, and a paint linked to a global swatch is drawn in that swatch's current color at its own tint.
A gradient stop with process `plates` is drawn in the color of the spot ink and the plates together. When the effect was
given a stop with the same swatch, tint and plates, the returned stop is drawn in that stop's color. When it was given
several such stops in different colors, the returned stop keeps its color if one of them has it, and is otherwise drawn
in the color of the ink and the plates together.

#### Grants file integrity

`grants.json` holds the grants in a JSON object, `{"version": 1, "generation": 3, "grants": [...], "mac": "..."}`.
`mac` is an HMAC-SHA-256 ([RFC 2104](https://www.rfc-editor.org/rfc/rfc2104)), in lower-case hexadecimal, of the
folder the file is in, the `generation` and the `grants` list written as compact JSON. The key is 32 random bytes that
VectorCraft makes when it records the first grant. VectorCraft keeps the key in the system key store, as the secret of
the account `hmac-sha256-v1` of the service `org.storytold.vectorcraft.plugin-grants`, written as 64 lower-case
hexadecimal digits, and never in a file:

- On macOS the key is in the user's Keychain.
- On Windows the key is a generic credential in Credential Manager.
- On Linux and the BSDs the key is in the Secret Service, for example GNOME Keyring. When its collection is locked,
  the desktop may ask to unlock it.

When VectorCraft can't connect to the key store, it tries again the next time it needs the key, so a key store that
starts after VectorCraft is used without a restart. VectorCraft reads the key from the key store each time it checks or
signs `grants.json`, so a key removed or replaced there is not used.

VectorCraft makes the key while it holds `vectorcraft-plugin-grant-key.lock` in `%LOCALAPPDATA%` on Windows, in the
temporary folder on macOS, and in `$XDG_RUNTIME_DIR` elsewhere. When that file can't be locked, or `%LOCALAPPDATA%` or
`$XDG_RUNTIME_DIR` is not set, no key is made, and approvals last for the session only, as when the key store can't be
reached.

The key store also keeps a generation for each `Plug-ins` folder, as a secret of 16 lower-case hexadecimal digits (the
generation as an 8-byte big-endian number) of the account `generation-v1-` followed by the SHA-256 of the folder's
resolved path in hexadecimal, in the same service. A key store that holds no generation for a folder counts as
generation 0. VectorCraft reads the generation from the key store only, never from `grants.json`. Each time VectorCraft writes a signed `grants.json`, in the folder's turn (`disabled.lock`), it first
raises the kept generation by two, then writes the file at the generation after the raised one, and then keeps that
generation. When it removes a signed `grants.json`, it raises the generation by two first. The kept generation never
goes down: when the file can't be written or removed after the raise, the generation stays raised, the file left in
place grants nothing, and each plug-in it names that lists permissions asks for approval again. VectorCraft checks
before the raise whether the signed file would be larger than 1 MiB; when it would, VectorCraft logs a warning and
leaves the file and the generation as they are, and the file keeps its grants. When the key store can't keep the generation of a write, the file
just written grants nothing, and the write reports a failure. That file is one generation past the kept one, so the
next raise by two moves past it. When the kept generation is within two of the largest 64-bit value, VectorCraft
logs a warning and leaves the file and the generation as they are.

VectorCraft compares the MAC in constant time. A `grants.json` without the MAC of its generation, its grants and its
folder, or at another generation than the one the key store keeps for the folder, grants nothing, and each plug-in it
names that lists permissions asks for approval again. This covers a file that an earlier version wrote (a plain JSON
list), a grant that another program edited or added, a file whose `mac` was removed or changed, a file copied from
another `Plug-ins` folder or another computer, an earlier copy of the file put back after a grant was revoked or the
file was removed, a write whose generation the key store didn't keep, a file left in place by a write or removal that
failed after the generation was raised, and a file whose key is no longer in the key store. The next approval replaces such a file with a signed file that holds that grant alone, making a key first when
the key store has none. When a grant is forgotten without an approval (`plugin.remove`, installing a module that lists
no permissions under that id, or a folder load that forgets the grant), VectorCraft raises the generation by two, then
takes that entry out of such a file and leaves the rest unsigned, so no earlier signed copy brings the entry back. It
also raises the generation by two when a grant is forgotten while there is no `grants.json`, or while the file in its
place grants nothing (no valid MAC, too large, or neither a grants object nor a JSON list) and has no entry to take out,
whenever the key store holds a key. A `generation` written into such a file has no effect on the raise. When the key
store can't raise the generation, VectorCraft logs a warning.

When the key store can't be reached (it is locked, or a headless Linux session has no Secret Service), no
`grants.json` grants anything and VectorCraft writes none: an approval lasts for the session only, the module stored
for the id is not replaced, and `plugin.remove` of a plug-in returns an error and leaves the plug-in installed, as for a
grant that can't be removed. This also happens when there is no `grants.json` or the file doesn't name the plug-in, when
the plug-in lists no permissions, and when its module is stored but isn't installed. The error says why the key store
can't be used. Start or unlock the key store and run `plugin.remove` again. To keep the plug-in from loading at the next
launch without a key store, run `plugin.setEnabled` with `"enabled": false`; it returns `"saved": true` when the choice
is stored.
While the key store can be reached, `plugin.remove` of an id that isn't installed deletes the module stored for it that
didn't load, such as one an earlier version's `grants.json` approved, and returns `{removed}`. With `VECTORCRAFT_NO_PREFS` set there is no plug-in store, and the web build keeps no grants file. The
MAC does not protect against another program running as the same user, which can read the key from the key store or
change VectorCraft itself.

## ABI v1

A plug-in is a core WebAssembly module (MVP + these post-MVP features: mutable globals, sign extension, saturating
conversions, multi-value, bulk memory, reference types, tail calls and extended constant expressions) with one memory,
these exports and no imports other than the [host imports](#host-imports-api-level-2) of API level 2. Before wasmi reads
a module, the host validates it with only these features on, and refuses a module that uses any other feature. The error
names the feature for SIMD, relaxed SIMD, memory64, multi-memory, custom page sizes, wide arithmetic, threads,
exceptions, function references and garbage collection. Integers are `i32` unless noted;
pointers are offsets into the module's memory.

| Export | Signature | Meaning |
|---|---|---|
| `memory` | memory | The module's linear memory. |
| `vc_abi_version` | `() -> i32` | Must return `1`. Needed only by a module without a `vc_manifest` custom section. |
| `vc_manifest` | `() -> i64` | `(len << 32) \| ptr` of the UTF-8 manifest JSON (≤ 64 KiB). Needed only by a module without a `vc_manifest` custom section. |
| `vc_alloc` | `(size) -> ptr` | A block of `size` bytes the host may write, or `0` on failure. Never freed: each run gets a fresh instance. |
| `vc_run` | `(input, input_len, params, params_len) -> i64` | Runs the plug-in on the input JSON with the parameters JSON; returns `(len << 32) \| ptr` of the output JSON, or a negative error code. |
| `vc_event` | `(event, event_len) -> i32` | Only in a module whose manifest lists [`events`](#events-api-level-2): reacts to the event JSON; returns `0` when it handled it, anything else when it failed. |

### Manifest section

A module may carry its [manifest](#manifest) in a [custom
section](https://webassembly.github.io/spec/core/binary/modules.html#custom-section) named `vc_manifest`, holding the
same UTF-8 JSON that the `vc_manifest` export returns, plus `"abi": 1`, the ABI version that `vc_abi_version` returns.
The host then reads the manifest from the section and loads the module without instantiating it: no start function,
`vc_abi_version`, `vc_manifest` or data segment initialization runs when the module is installed, inspected or loaded at
startup. The host checks the imports against the manifest's permissions, the exports `memory`, `vc_alloc` and `vc_run`
by their types, that the initial memory fits in the [linear memory limit](#the-sandbox), and that the module defines at
most 4 tables of at most 100,000 elements each. The module is instantiated for the first time when it runs, and a start
function then runs at the start of each run.

- A module with more than one `vc_manifest` section, or one longer than 64 KiB, is refused before the section's contents
  are decoded. A section that is not UTF-8, not JSON or not a valid manifest is refused too, and so is one whose
  manifest does not give `"abi": 1`.
- When a module has both the section and a `vc_manifest` export, the section is the manifest and the export is never
  called. Keep both to load in versions of VectorCraft that read only the export.
- A module without the section is loaded as before: the host instantiates it and calls `vc_abi_version` and
  `vc_manifest`.

### Host imports (API level 2)

A plug-in whose manifest gives `"api": 2` and lists the [permission](#permissions) an import needs may import these
functions from module `env` (the module a Rust or C toolchain gives `extern` functions by default). `vc_abi_version`
still returns `1`. `vc_progress`, `vc_cancelled` and `vc_log` need `progress`; the `vc_settings_*` imports need
`settings` and the `vc_cache_*` imports need `cache` ([settings and cache](#settings-and-cache)); `vc_call` and
`vc_call_result` need `commands` ([command calls](#command-calls)).

| Import | Signature | Meaning |
|---|---|---|
| `vc_progress` | `(done: i64, total: i64)` | `done` of `total` steps are finished; `total` 0 or less when not known. Negative values count as 0, and `done` is clamped to `total`. |
| `vc_cancelled` | `() -> i32` | `1` once the user cancelled the run or its time budget ran out, else `0`. |
| `vc_log` | `(level, ptr, len) -> i32` | Writes the UTF-8 text at `ptr` as a log line of `level` (0 error, 1 warning, 2 information, 3 debug). Returns `0` when written, `1` when the run's log budget is spent and the line was dropped, `-1` when the text doesn't lie inside the module's memory, `-2` when it is not UTF-8, `-3` for another level. |

- The host checks the imports when the module is installed: an import it doesn't offer, one with another signature,
  and one the manifest doesn't allow (an `api` below the import's level, or without its permission) refuse the module.
  The error names the import, and for one the manifest doesn't allow also the level and the permission it needs.
- A filter's or an exporter's progress is shown as a share: a heavy filter's progress window and the export's progress
  window draw a bar with a percentage, and Cancel there makes `vc_cancelled` return `1`. In the desktop app a light
  filter that lists `progress` runs in the background as a heavy one does, under its light budget, when it runs at once
  from Object › Plug-ins or its shortcut, or when OK runs it with Preview off; with Preview on, its dialog keeps the
  previewed run. A filter that also lists a `commandAllowlist` runs where it is called, since its command calls need
  the document, unless a person chose files for the run ([chosen files](#chosen-files-api-level-8)). A plug-in that
  checks `vc_cancelled` can stop early, and the host discards what it returns after the Cancel or after its time budget
  ran out; one that ignores it is still stopped by the instruction and time budgets.
  With a known total, a report is passed on only when it reaches another tenth of a percent; with an unknown total, each
  change of `done` is passed on. After 2,000 reports in a run, one change in 1,000 is passed on, and so is the first
  report after the total becomes known or unknown. A live effect's progress is not shown, since it is drawn as part of
  something else.
- Log lines go to the app's log (target `vectorcraft_plugins`) as `<plug-in id>: <text>`, with control and
  bidirectional characters escaped. The whole text must be UTF-8. A line shows its first 1,024 bytes, as at most 1,024
  characters with the escapes, and ends with `…` when it is cut. A run writes at most 200 lines and 32 KiB of shown
  text, and the host reads at most 1 MiB of log text in a run; past any of these, one "log truncated" line is written
  and the rest are dropped.

### Settings and cache

A plug-in with the `settings` permission keeps named values between runs and sessions, and one with `cache` keeps
named entries that the user can clear (#2191). It names each value by a key and never by a path. Each import takes
the key as `(key, key_len)`, the UTF-8 bytes at `key` in its memory:

| Import | Signature | Meaning |
|---|---|---|
| `vc_settings_get` | `(key, key_len, out, out_cap) -> i32` | The setting's length in bytes. When it fits in the `out_cap` bytes at `out`, its bytes are copied there; otherwise nothing is copied. |
| `vc_settings_set` | `(key, key_len, value, value_len) -> i32` | Sets the setting to the `value_len` bytes at `value`. Returns `0`. |
| `vc_settings_delete` | `(key, key_len) -> i32` | Removes the setting. Returns `0`. |
| `vc_cache_read` | `(key, key_len, out, out_cap) -> i32` | As `vc_settings_get`, for the cache entry. |
| `vc_cache_write` | `(key, key_len, value, value_len) -> i32` | As `vc_settings_set`, for the cache entry. |
| `vc_cache_clear` | `(key, key_len) -> i32` | Removes the cache entry; with `key_len` 0, every entry. Returns `0`. |

A call that fails returns `-1` when the key has no value, `-2` when a key, value or buffer doesn't lie inside the
module's memory, `-3` when the key is not a valid key, `-4` when the write would pass a cap (nothing changes), `-5`
when there is nowhere to keep anything, `-6` when reading or writing the file failed, and `-7` when the run has used
its 10,000 storage calls or its 1 GiB of storage reads and writes. Each call counts the bytes it reads and writes. A
settings call counts the whole settings file when it reads the file, and a set or delete also counts the whole file
when it writes the file; a cache call counts the entry it reads or writes. A read counts them even when the value
doesn't fit and nothing is copied. A call that would pass the 1 GiB returns `-7` before it reads or writes anything.
The bytes the calls count also cost the run one instruction of its budget for every 64 bytes (VectorCraft's own
value), counted over the whole run, so the 1 GiB costs about 16.8 M instructions. A get also pays at that rate for the
bytes it copies into the module's memory that it didn't count, such as a value answered from memory. A call stops
before a read or write of a file that the run's instructions can't pay for, and the run ends with
`Limit("instruction budget")`; a set or delete may already have read the settings file then. A call takes
instructions beyond the current 20 M-instruction slice only before Cancel and the time budget; after either, a read or
write that needs them doesn't happen. After every storage call the run checks its time budget and Cancel, and stops
if either has come. A read or write that would pass the 1 GiB still returns `-7`, whatever the instructions left.

The app keeps the settings in memory after the first call and reads `settings.json` again only when the file's size
or modified time differs from the last read or write. A get answered from memory reads no file and counts no bytes. A
set to the value the key already has writes nothing, and neither does a delete of a key that has no value. A delete
of the last setting removes the file and counts no written bytes. Every other successful set or delete writes the
file before the call returns. A cache call reads or writes the whole entry in memory in one step, up to 64 MiB, and
the run waits for it. A live effect runs while the art draws, so keep the entries it uses small.

- A key is 1 to 64 characters from `A-Z`, `a-z`, `0-9`, `_` and `-`, and is not a Windows device name (`CON`, `PRN`,
  `AUX`, `NUL`, `COM0` to `COM9`, `LPT0` to `LPT9`, in any case). Keys differ in case: `tile` and `Tile` are two.
- These caps are VectorCraft's own values: at most 256 settings of at most 64 KiB each, in a settings file of at most
  1 MiB; cache entries of at most 64 MiB each, at most 4,096 entries and 512 MiB per plug-in. The cache has no
  automatic eviction: a write past a cap fails with `-4`, and the plug-in or the user clears entries. A cache write
  also fails with `-4` when the `cache` folder holds more than 8,192 items; clearing the cache removes every file in
  it.
- The desktop app and `vectorcraft-cli run` keep them in a folder named from the id under `storage/` in the `Plug-ins`
  folder (ids that differ only in case get two folders): `settings.json` and a `cache` folder with one file per entry,
  named by the host. A settings file that is too large or doesn't parse is moved to `settings.unreadable.json`,
  replacing an earlier one there, and the settings start empty. A link in that folder is refused (`-5`). Writes go to a
  temporary file that then replaces the old one; a temporary file a failed write leaves in the `cache` folder does not
  count toward the caps, and clearing the cache removes it.
- A plug-in reaches only the storage of its own id. Replacing it with another module of the same id
  (`plugin.install` with `replace: true`, after the user agreed) keeps the storage; `plugin.remove` deletes it, and a
  run of the plug-in still going gets `-5` from every storage call after that. `plugin.remove` first renames the folder,
  adding `.removed` to its name (or `.removing` while a `.removed` folder holds settings an earlier removal kept). When
  that fails, `plugin.remove` fails and the plug-in stays installed with its storage as it was. Before VectorCraft
  deletes a renamed folder, it writes an empty file beside it with `.delete` added to the folder's name, and removes
  that file once the folder is gone. When that file can't be written, the folder is not deleted and is treated like any
  renamed folder without a `.delete` file (see below). Files that can't be deleted stay in the renamed folder with the
  `.delete` file beside it, where no plug-in reaches them. A later `plugin.remove` tries again to delete them when a
  plug-in with that id is installed or a storage folder for the id exists, and that deletion can fail too. For an id
  that isn't installed and has only such a folder, `plugin.remove` does not delete it and fails as not found. When
  `plugin.remove` can't remove the grant and can't rename the folder back either, its error names the renamed folder.
  The next load, install or `plugin.remove` of the plug-in renames a renamed folder that has no `.delete` file back
  while the plug-in has no folder of its own; when it has one, that folder is used and the renamed folder stays until
  `plugin.remove` deletes both. `plugin.remove` with the id of a plug-in that isn't installed deletes the storage kept
  for that id, when there is any. `plugin.clearCache` empties the cache and leaves the settings, and `plugin.list` and
  `plugin.info` give the cache's size as `cacheBytes`.
- Without a `Plug-ins` folder (the web build, and embedders that attach none) the storage calls return `-5`.

### Chosen files (API level 8)

A filter, or a command of a filter or live effect, may read files that a person chooses for one run (#2191). Its
manifest gives `"api": 8`, lists the permission `files.read` and has a parameter of type `file`:

```json
{"id": "org.example.chart", "name": "Chart", "kind": "filter", "api": 8,
 "permissions": ["doc.write", "files.read"],
 "params": {"data": {"type": "file", "label": "Data", "extensions": ["csv", "tsv"], "maxFiles": 4}}}
```

`extensions` lists the extensions the file dialog offers, at most 8, each 1 to 16 lower-case letters and digits without
the dot. Left out or `[]`, it offers every file. The list is an offer and not a check: a plug-in checks what it reads.
`maxFiles` is how many files the parameter holds, 1 (the default) to 32, and the `maxFiles` of one dialog's parameters
come to at most 32. A manifest with a `file` parameter and without `files.read`, or the other way around, is refused.

In the dialog the parameter is a row with Choose File… (Choose Files… when it holds several), the names of the chosen
files, and Clear once there are any. The person picks the files in the app's own file dialog, whose title names the
plug-in. OK then starts the run, which is given the files' handles, names and sizes in place of the parameter's value,
in the order they were chosen:

```json
{"data": [{"handle": 1, "name": "sales.csv", "size": 20480}], "_context": {"mode": "filter"}}
```

The list is empty when no file was chosen, and when `visibleWhen` hides the row as OK is pressed, whatever was chosen
before. A name has no folder, no control or bidirectional characters, and at most
255 characters. The plug-in is never told where a file is.

| Import | Signature | Meaning |
|---|---|---|
| `vc_file_read` | `(handle: i32, offset: i64, out: i32, out_cap: i32) -> i32` | Copies the file's bytes from `offset` on to the `out_cap` bytes at `out`. Returns how many it copied: `out_cap`, or fewer at the end of the file (`0` from the end on). |

A read that fails returns `-1` when the run was given no file with that handle or the plug-in was removed or replaced
since the run began, `-2` when the buffer doesn't lie inside the module's memory, `-3` when `out_cap` is over 16 MiB,
`-4` for a negative offset, `-5` when the run would have read more than 64 MiB of its files, and `-6` when reading the
file failed, also because the file is now too short to hold the bytes asked for. A shorter file is not noticed by a
read of bytes it still holds. A read that returns `-1` to `-5` copies nothing. Read a
file longer than 16 MiB in parts; of a file longer than 64 MiB, one run can read 64 MiB. The bytes cost one instruction
of the run's budget for every 64. A read that returns `-6` counts in full toward the 64 MiB and the budget. Cancel and
the time budget are checked before each MiB, so a read that the system holds up, as on a network drive that stopped
answering, ends only once the system answers.

- **The run goes on in the background.** OK with chosen files runs the filter or the command on a thread of its own,
  under the budget it has without them, so the window goes on while a file is slow to read. The run shows in the status
  bar and the progress window as a [heavy filter](#heavy-filters)'s does, and its output applies in the same way. When
  the plug-in's `context` has the `settings` or the `artboards` and another artboard is active by then, nothing changes
  either, and the status bar says to run it again. Cancel ends the run at once, also while the system holds up a read.
- **When OK is refused.** With chosen files, OK starts no run while another edit such as a drag is in progress, while a
  script runs, while a run that calls commands holds the documents, or while 4 runs with chosen files have not ended. A
  canceled run waiting for fonts frees its slot immediately. A canceled run that started counts until its thread exits.
  If the system is holding up a read, the thread waits for the system to answer. The dialog says why and keeps the files.
- **A filter that calls commands holds the documents while it runs.** Every other command and edit is refused with "a
  plug-in is running: cancel it or wait for it to finish". The current document and view stay in front, and no open
  document closes. Files dropped on the window are refused meanwhile, and a file picked in a file dialog that was
  already open is used once the run ends. The progress window shows without its usual delay, with Cancel only. While
  another dialog is open, the progress window does not show, and the filter's command calls and its output wait. Cancel
  puts the documents back as they were, and so does the app when the run has not ended 5 s past its time budget. An
  edit typed in the SVG Source panel before the run, and not applied yet, can still be applied after that.
- **The files are for that run only.** A handle has a meaning only in the run it was given to: another run's handles
  start at 1 again and name that run's own files. Nothing keeps the
  files: Preview is left out of a dialog with a `file` parameter, Apply Last Filter opens the dialog again for such a
  filter, and each dialog starts without files. When the plug-in is removed or replaced while its dialog is open, the
  dialog closes and drops them. While its run goes on, the read it is making finishes and every later one returns `-1`.
- **Only a person chooses them, and only a person's OK runs the plug-in with them.** `plugin.run`, plug-in commands,
  actions, scripts and MCP take only `[]` for the parameter, so a run they start reads no file. An action that recorded
  a run with chosen files stops at that step with an error that asks for the files to be chosen again. In the dialog,
  `ui.dialog.set` takes only `[]`, which clears the row. Choose File… and, while a row that is shown has files, OK are refused for
  `ui.dialog.confirm`, MCP's `answer_dialog` and injected input (`ui.key`, `ui.click`), and the dialog stays open.
- **What can't be chosen.** A folder, a link, a device, and VectorCraft's own data: its settings folder, its plug-in
  store, and the recovery copies in its default recovery folder and in the one Preferences names, also under another
  name of the same file. Copies left in a folder that Preferences named before are ordinary files. A file is refused
  when the system can't tell which file was opened, which folders those are or whether the file has other names. One
  with other names is also refused when those folders can't be searched for them in full. In a session with automation
  read roots, a file outside them is refused. The row says why, and the files chosen before stay.
- The file is opened when it is chosen, for reading only. A file that takes its place on disk afterward is not read. A
  file that is changed in place is read as it is during the run, up to the size it had when it was chosen.
- The web build has no chosen files: the row says so, and a run is given `[]`. Exporters, importers, generators, tools,
  panels (whose [file field](#panels) is given a file of at most 4 MiB) and [JavaScript filters](#javascript-filters) can't
  list `files.read`. In Safe Mode no plug-in runs.
- No plug-in can use the network. If a later API level adds network access, `files.read` together with it needs a
  security review of its own, since such a plug-in could send what it reads elsewhere.

### Reading a file in parts (API level 10)

An importer whose manifest gives `"api": 10` and `"readsParts": true` is handed no bytes of the file being opened:
`vc_run` gets an empty input (`input_len` is 0), `_context.size` holds the file's size in bytes, and the importer reads
the ranges it needs with a host import from module `env`:

| Import | Signature | What it does |
|---|---|---|
| `vc_import_read` | `(offset: i64, out: i32, out_cap: i32) -> i32` | copies the bytes from `offset` on of the file being opened into the `out_cap` bytes at `out`; returns how many it copied: `out_cap`, or fewer when the file ends first, `0` from its end on |

- The module imports `vc_import_read` exactly when its manifest sets `readsParts`; otherwise it is refused when it is
  installed. The import needs `import.read`, which every importer has, and no other permission.
- A call returns `-1` outside `vc_run` (from the start function or `vc_alloc`), `-2` for a buffer outside the module's
  memory, `-3` for an `out_cap` over 16 MiB, and `-4` for a negative offset. Such a call reads nothing.
- A file that can't be read any further, such as one that changed on disk since it was opened, ends the run, and no
  document opens and nothing is placed.
- A read costs an instruction for each 64 bytes it copies. The time budget and Cancel are checked with each MiB. The run
  gets instructions for the size of the file as any import does, counting at most 128 MiB of it.
- In the desktop app, `document.open {"path", "importer"}` and Open With leave the file on disk at any size.
  Without a named importer, `document.open {"path"}` and File › Open also leave a file of at most 64 KiB on disk.
  The first bytes already contain the whole file. Files over 64 KiB and up to 128 MiB are held in memory so the whole
  file can be checked for a built-in format. Files over 128 MiB stay on disk when the first 64 KiB are enough to choose
  the importer. The importer reads ranges the same way in either case.
- In the desktop app, `file.place {"path", "importer"}` and File › Place with a named importer hold a file of up to
  64 MiB in memory and leave a larger one on disk at any size. Without a named importer, a placed file of up to 128 MiB
  is held in memory, and a larger one stays on disk by the rule for `document.open`.
- A file given as data (`dataBase64`), or opened or placed in the web app, is held in memory, and the 128 MiB limit
  applies to it. A script's `document.open` and `file.place` read no file over 128 MiB.
- For a file over 128 MiB without a named importer, the first 64 KiB are checked for a built-in format. A file needs a
  named importer if it starts as a ZIP archive, has a possible FreeHand extension or first byte (`0x1C`), starts
  with `WL` and could be a legacy CDR drawing, or starts with escape sequences and printer job lines that take up all
  of the 64 KiB and could come before an HP-GL plot.

### Command calls

A filter whose manifest lists the `commands` permission and names commands in `commandAllowlist` runs those commands
on the document while it runs (#2186). It names each command by its id, as `command_list` lists it, and passes its
arguments as a JSON object, the params the command takes from any request:

| Import | Signature | Meaning |
|---|---|---|
| `vc_call` | `(id, id_len, args, args_len) -> i32` | Runs the command whose UTF-8 id is at `id` with the JSON object at `args` (`args_len` 0 means `{}`). Returns `0` when it ran, else a negative code. |
| `vc_call_result` | `(out, out_cap) -> i32` | The JSON result of the last call that ran: its length in bytes. When it fits in the `out_cap` bytes at `out`, its bytes are copied there; otherwise nothing is copied. `-10` when no call has a result, `-1` when the buffer doesn't lie inside the module's memory. |

`vc_call` returns `-1` when the id or the arguments don't lie inside the module's memory, `-2` when they are not UTF-8,
`-3` when the arguments are not a JSON object, `-4` when `commandAllowlist` doesn't list the id, `-5` when no command
has the id, `-6` when a plug-in may not call the command, `-7` when the command can't run now (nothing is selected),
`-8` when the command ran and failed, `-9` when a limit below is passed, and `-11` when nothing can be called (from
the module's start function, in a run that isn't a filter's run on a document or an [event](#events-api-level-2)
handler, or after a call in the run failed).

- Every code also fails the run, whatever the plug-in does next, and the error names the call and why it failed. The
  run's calls and its output are one undo step, named after the plug-in or its command. A run that fails, traps, runs
  out of budget or is canceled leaves every document, its selection and its history as they were.
- Each call runs on the document the run is for, with its params checked as any request's are, and sees what the calls
  before it changed: a `select.all` followed by `object.move` moves everything. The filter's own input is the one it
  was given when the run started; an edit still in progress (typing, or a shape being drawn) is kept as its own undo
  step before that input is made.
- A plug-in never calls a command that reads or writes a file or folder, uses the clipboard, changes preferences or
  the view, runs a script, an action or a plug-in (a `plugin.*` command, or arguments naming one, such as an
  `effect.apply` of `plugin.<id>`), opens, closes or switches documents, or undoes or redoes, whatever its manifest
  lists. The same goes for a command that changes a tool's options, keeps a drag's state or adds font names for the
  whole app, and for a command VectorCraft adds later until it has been checked for plug-in calls. Installing a
  manifest that lists such a command is refused, and the error names it; `plugin.inspect` lists them as
  `refusedCommands`.
- A call whose arguments hold a file or folder key (`path`, `paths`, `file`, `files`, `folder`, `folders`, `dir`,
  `directory`, `destinationFolder`, `sourceFolder` or `url`) at any depth, such as an effect's `textureImage.path`,
  returns `-6`; only a key that names part of the document in that command, as its own param, is let through. A
  command a plug-in calls can't read or write any file or folder. A `swatch.new` call that asks for a library
  (`addToLibrary` or `newLibrary`) returns `-6` too.
- An id in `commandAllowlist` that no command has installs, so a plug-in can list a command a later version adds;
  `plugin.install` and `plugin.inspect` list such ids as `unknownCommands`, and calling one returns `-5` (`-6` without
  `doc.read`).
- Without `doc.read`, every call of a listed id fails with `-6`, since a command's result describes the document.
  Without `doc.write`, a call that changes the document fails with `-6`.
- These limits are VectorCraft's own values: at most 1,000 calls a run, 8 MiB of arguments or result a call and 64 MiB
  of arguments and results a run. Each call costs 10,000 instructions of the run's budget, plus one for every 64 bytes
  of its arguments and its result, and the run checks Cancel and its time budget before and after each call.
- A filter that calls commands runs on the app's main thread, so it can't ask for a heavy budget: a manifest with
  `commandAllowlist` and `budget: "heavy"` is refused. A run with [chosen files](#chosen-files-api-level-8) goes on a
  thread of its own, and the main thread makes each call and hands back the answer. On the web it runs in a worker, and
  the page makes each call ([The web build](#the-web-build)).

### Events (API level 2)

A plug-in of any kind whose manifest gives `"api": 2`, lists the `events` permission and names events in `events`
exports `vc_event`, and VectorCraft calls it after each change of those kinds:

```json
{"id": "org.example.watch", "name": "Watch", "kind": "filter", "api": 2,
 "permissions": ["doc.read", "events"], "events": ["selection.changed", "document.saved"]}
```

| Event | When | The event JSON |
|---|---|---|
| `selection.changed` | The selection in a document changed: other objects, anchors or segments, or nothing (`count` 0). | `{"type", "document", "count", "ids", "truncated"}`: `ids` lists the selected objects, at most 2,048 of them (`truncated` is then `true`), and is `null` without `doc.read`. |
| `document.opened` | A file opened as a document (File › Open, Open Recent, New from Template). A new blank document is not one. | `{"type", "document"}` |
| `document.saved` | Save or Save As wrote the document's own file, or Save put an edited library graphic or text item back into its library. Save a Copy, a template and an export are not. | `{"type", "document"}` |
| `layer.changed` | The current layer changed, or a layer or sublayer was added, deleted, moved or given other options. | `{"type", "document", "layer", "reasons"}`: `layer` is the current layer's id (`null` when there is none), `reasons` lists any of `current`, `added`, `deleted`, `reordered` and `options`. `reordered` means a layer's or sublayer's place among the rows beside it changed, also when an object moved past it. |
| `document.changed` | Settled persistent content of any open document changed, as defined by `DocState::same_content`: artwork, resources and document settings, including Undo and Redo that change content. Transient selection, view, active-layer state and save timestamps do not count. | `{"type", "document"}` |
| `document.activated` | A different document became active, including a new document or the document revealed by closing the current one. | `{"type", "document"}` |
| `document.closed` | A previously observed open document closed, including a background document. | `{"type", "document"}` |

`document` is the numeric document identity for the session, including after it closes. No event carries a path, a file name
or the document's contents.

- VectorCraft calls `vc_event(event, event_len)` in a fresh instance with the UTF-8 event JSON in a block from
  `vc_alloc`, after the change has finished: after the command, after Undo or Redo, after the file was written or the
  document opened. Nothing happens while a drag is still being previewed, for a failed command, or for a command that
  leaves the document as it was (a Layer Options that sets the name it had). Installing a plug-in hands it no past
  events, also none that were waiting for the next delivery when it was installed. A change made to a document opened
  or created since the last delivery is an event at the next one, after that document's `document.opened`.
- Lifecycle events compare settled document identities after outer commands, batches and scripts, and at frontend
  observations. Selecting the same document again, moving tabs or shifting the active tab's index by closing a background
  tab does not activate a document. Closing the last document gives only its close, with no null activation. Each previously
  observed document that disappears gives one close. A document created and closed within one atomic batch or script gives
  no lifecycle transition if the settled identities are the same. Rolled-back switches and closes give no events.
  Installing an observer starts its lifecycle observation from the current settled state. Existing observers retain their
  pending events. Each committed lifecycle transition queues separately, even when delivery waits for a frame.
  Closes survive the document's disappearance, while waiting activations expire if their document closes.
  These events use the existing generic observer permission and read-only handler rules for every plug-in kind.
  Theme changes have no generic observer event. Panel refresh continues through its separate panel events.
- The selection changes of one document between two deliveries are one `selection.changed` with the state they ended
  with, its content changes are one `document.changed`, and its layer changes are one `layer.changed`; each document's events are separate. Content changes waiting for delivery are dropped if their document closes. The desktop app delivers
  in each frame, after the work that finished in the background and again at the end of the frame, after the canvas,
  panels, dialogs and window keys have run, so a burst of selection changes in one frame is one `selection.changed` and an idle window does
  not hold an event back. Requests through the control channel, and through MCP in remote mode, run in the desktop app
  and are delivered by the frame too, and several of them can run in one frame. `vectorcraft-cli` and headless MCP
  deliver after each request, also one that fails: a save in a `command.batch` whose later step fails still gives its
  `document.saved`. Opens and saves are each their own event, in order, and are delivered even when the
  document closed before the delivery. The opens and saves of a running script wait until its run ends, also
  through any delivery between its slices. The desktop app does not deliver while a script runs; a frontend that
  does can give its own opens and saves made while the run was paused before the script's earlier ones. A run that fails gives its saves and none of its opens. At most 32
  events wait; past that the oldest is dropped.
- A handler only reads. VectorCraft applies nothing it returns, and it is outside any undo step. With `commands` and a
  `commandAllowlist`, it may [call](#command-calls) these commands, when the allowlist also names them, on the active
  document: `dataset.list`, `graphicStyle.list`, `guide.list`, `image.info`, `object.blend.info`, `swatch.list`,
  `symbol.list`, `text.getRange`, `transparency.info` and `variable.list`. A call of any other command fails with `-6`
  before it runs, the error names the event (`a selection.changed handler only reads: …`), and the handler fails.
  Afterwards VectorCraft puts back every document, its selection, current layer and undo history, which document is
  active, and the session state a command call can change (paint defaults, the Appearance panel's active row,
  preferences); a call that changed a document is refused the same way. An event raised while a handler runs waits
  for the next delivery: handlers never run inside one another.
- A handler gets at most 5,000,000 instructions and 200 ms, or its plug-in's own budget when that is smaller, for the
  module's start function, `vc_alloc` and `vc_event` together; its settings, cache and log lines work as in a run.
  These limits are VectorCraft's own values. A handler that returns anything but `0`, traps or runs out of budget
  leaves the change it was told of as it is. Every failure goes to the log, and the first failure in a row also shows
  in the status bar; after 3 failures in a row, the plug-in gets no more events until VectorCraft
  starts again or a module is installed with its id again, the same module included. A warning or error line a handler writes with `vc_log`
  shows in the status bar after the plug-in's name. `plugin.info` gives `eventsOff` and `lastEventError`.
- In Safe Mode no handler runs. When no installed plug-in names an event, VectorCraft does not compare anything.

### Manifest

```json
{
  "id": "org.example.tidy",
  "name": "Tidy Paths",
  "version": "1.0.0",
  "kind": "filter",
  "author": "Example",
  "description": "What it does.",
  "params": {
    "amount": {"type": "number", "min": 0, "max": 100, "default": 50, "unit": "%"},
    "steps":  {"type": "int", "min": 1, "max": 16, "default": 4, "label": "Steps per curve"},
    "closed": {"type": "bool", "default": false},
    "mode":   {"type": "choice", "options": ["soft", "hard"], "default": "soft",
               "help": "Soft keeps the corners round; hard keeps them sharp."}
  }
}
```

- `id`: 1–64 characters from `A-Z a-z 0-9 . _ -` (reverse-DNS recommended). Installing a module with the same id
  replaces the old one. A live effect's effect id is `plugin.<id>`.
- `name`: the menu label, or an exporter's or importer's format name in Export As, Open and Open With (1–64 printable
  characters). `kind`: `"filter"` (object filter), `"effect"` (live effect), `"exporter"`, `"importer"`,
  `"generator"` ([generators](#generators)), `"panel"` ([panels](#panels)) or `"tool"` ([tools](#tools)). Exporters,
  importers, generators, panels and tools came after the first ABI v1 hosts, which refuse the kind when the plug-in is
  installed. A panel or a tool can't be `heavy`, and lists `permissions`.
- `toolGroup`, `icon`, `iconSvg` and `cursor` (tools only): where the tool goes and how it looks ([tools](#tools)).
- `budget` (filters and exporters only): `"light"` (the default) or `"heavy"`, for work that takes minutes ([heavy
  filters](#heavy-filters), [heavy exporters](#heavy-exporters)). Hosts from before it ignore the key, so there the
  filter gets a light run's budget. Hosts from before heavy exporters refuse `"heavy"` on an exporter at install.
- `api`: the plug-in API level, `1` when left out. `permissions`: what the plug-in may do, a list of names
  ([permissions](#permissions)); without it, what its kind implies.
- `inputs` (filters at `api` 2 or later): the kinds of object besides paths and compound paths the filter reads, any of
  `"type"`, `"image"` and `"symbolInstance"`, each at most once (`"inputs": ["type", "image"]`). Left out or `[]`, the
  filter gets paths and compound paths alone, as before. An unknown, repeated or wrongly typed entry, `inputs` on
  another kind, below `api` 2, or without a `permissions` list that holds `doc.read`, is refused when the plug-in is
  installed, and so is `api` 2 on hosts from before it.
- `writes` (filters at `api` 3 only): the kinds among `inputs` the filter may change ([writing type, images and
  symbols](#writing-type-images-and-symbols)), each at most once (`"writes": ["type"]`). Left out or `[]`, everything
  the filter reads stays read-only. An unknown, repeated or wrongly typed entry, a kind `inputs` doesn't list, `writes`
  on another kind, below `api` 3, or without `doc.write` in `permissions`, is refused when the plug-in is installed.
  Hosts from before `api` 3 refuse the manifest. A host at `api` 3 that doesn't read `writes` installs the filter,
  ignores the key and keeps everything the filter reads read-only, so an output that changes those objects is refused.
- `deleteInputs` (filters at `api` 9 or later): the typed kinds among `inputs` that the filter may
  [explicitly delete](#deleting-typed-filter-inputs). Each kind can appear once, and the filter needs
  `doc.read` and `doc.write`.
- `context` (filters, and live effects with `commands`, at `api` 3 only): the parts of the active document a run reads
  in `_context.document`, any of `"settings"`, `"artboards"`, `"layers"` and `"swatches"`, each at most once
  (`"context": ["artboards", "layers"]`). Left out or `[]`, a run gets none, as before. An unknown, repeated or wrongly
  typed entry, `context` on another kind or on a live effect without commands, below `api` 3, or without a
  `permissions` list that holds `doc.read`, is refused when the plug-in is installed, and so is `api` 3 on hosts from
  before it ([document information](#document-information)).
- `paintOutput` (live effects at `api` 2 only): `true` makes the effect return [painted pieces](#painted-live-effects)
  instead of geometry alone. `true` is the only value the key takes; `false`, `null`, another type, another kind or
  `api` 1 is refused when the module is installed, and the error names `paintOutput`. Without the key the effect returns
  geometry, at any level. Hosts at `api` 1 refuse the manifest for its `api`, so such an effect never draws unpainted
  there. A painted effect may say `"api": 3` without other changes.
- `appearanceOutput` (painted live effects at `api` 3 only): `true` lets the pieces, and the fills and strokes they
  return, carry [opacity, a blending mode and effects](#opacity-blending-and-effects-on-pieces). `true` is the only
  value the key takes; `false`, `null`, another type, an effect without `paintOutput`, another kind or an `api` below 3
  is refused when the module is installed, and the error names `appearanceOutput`. It needs no permission beyond
  `doc.read` and `effect.render`, which every live effect already has. Hosts at `api` 2 refuse the manifest for its
  `api`, so such an effect never draws without its looks.
- `outputKinds` (importers at `api` 4 only): the kinds of content besides paths and compound paths the importer
  returns, any of `"type"`, `"image"`, `"layer"` and `"artboard"`, each at most once (`"outputKinds": ["type",
  "layer"]`). Left out, `null` or `[]`, the importer returns paths and compound paths alone, as before. An unknown,
  repeated or wrongly typed entry, `outputKinds` on another kind, or below `api` 4 is refused when the plug-in is
  installed, and hosts from before level 4 refuse the manifest for its `api`. It needs no permission besides
  `import.read`. See [importer output kinds](#importer-output-kinds).
- `extensions` (exporters and importers only, and required): 1–8 file extensions, lower-case letters and digits
  without the dot (`["plt"]`); the first is the one Export As gives the file. A built-in format keeps an extension both
  list (`svg`): `document.export` then writes the exporter's format only when asked for by its format id, and
  `document.open` reads a file with the importer only when `importer` names it.
- `place` (importers only): `true` lets File › Place read the importer's files too ([using plug-ins](#using-plug-ins));
  `false`, the default, keeps it to File › Open. A value that isn't `true` or `false`, or the key on another kind, is
  refused when the plug-in is installed. It asks for no permission beyond `import.read`: the importer is given the file
  and its parameters alone, and the host places what it returns. Hosts from before the key ignore it, so there the
  importer opens its files and places none.
- `readsParts` lets an importer at `api` 10 [read its file in parts](#reading-a-file-in-parts-api-level-10) when set
  to `true`. The default is `false`, which gives the importer the whole file. The host accepts `false` on any kind and
  API level. It refuses `true` on another kind or below `api` 10 and refuses values that are not booleans.
- `commands` (filters and live effects; not heavy filters): up to 32 commands of the plug-in's own
  ([Commands](#commands)), each `{"id": "grow", "label": "Grow", "params"?: {…}, "menu"?: {…}}`. An `id` is 1–32
  characters from `a-z 0-9 _` that starts with a letter, and appears once. A `label` is 1–64 printable characters;
  menus show it with control and bidirectional characters escaped. `params` are declared as the plug-in's own `params`
  are. `menu` (`api` 2 and later; ignored at `api` 1) places the command in [another menu](#placing-a-command-in-another-menu)
  and lists it in [context menus](#context-menus).
  A malformed entry is refused when the module is installed, and the error names the command by its id (or its place,
  `[0]`).
- `commandAllowlist` (filters with the usual budget and panels, at `api` 2, and only with the `commands` permission,
  which needs it): the ids of the commands the filter may [call](#command-calls), or a panel's answers may
  [run](#panels), at most 256, each once (`"commandAllowlist":
  ["select.all", "object.move"]`). An id is 1–128 characters from `A-Z a-z 0-9 . _ -` that starts with a letter, with
  no empty part between dots. A malformed list is refused when the module is installed, and the error names the id.
- `events` (any kind at `api` 2, and only with the `events` permission, which needs it): the
  [events](#events-api-level-2) the plug-in reacts to, any of `"selection.changed"`, `"document.opened"`,
  `"document.saved"`, `"layer.changed"`, `"document.changed"`, `"document.activated"` and `"document.closed"`, each at most once. The module then exports `vc_event`. An unknown or
  repeated name, an entry that isn't a string, `api` 1, a list without the permission, the permission without a list,
  and a missing or wrongly typed `vc_event` are refused when the module is installed, and the error names the fault. Older hosts that lack `document.changed`, `document.activated` or `document.closed` refuse those names as unknown; the API level is unchanged.
- `panelEvents` (panels only): the events a panel asks for besides those of its fields, each once: `["selection", "document", "theme"]`
  ([panels](#panels)). An event this host doesn't know, or the key on another kind, refuses the plug-in.
- `translations`: the plug-in's text in other languages ([Translations](#translations)).
- `params`: in dialog order. Names are `[A-Za-z0-9_]`, not starting with `_`, and not `id`, `ids`, `params` or
  `preview`. The host validates the user's values before calling: missing values take the default, numbers are
  clamped to `min..max` (ints rounded), a wrong type or an unknown choice is an error. Numeric defaults are also clamped
  to their range, including the implicit zero default of an `int` parameter. Besides `number`, `int`, `bool` and
  `choice` there are `string` (`{"type": "string", "default": "", "maxLength": 256}`: a text field; longer text is cut
  to `maxLength`, at most 4,096 characters) and `numberList` (`{"type": "numberList", "min": 0, "max": 360, "default":
  [45, 135], "minItems": 1, "maxItems": 16}`: numbers typed separated by commas or spaces, each clamped to `min..max`; a
  list of too few or too many is an error, and `maxItems` is at most 256) and `color` (`{"type": "color", "default":
  "#3a7bd5"}`: a color button that opens a color picker; the default, black when left out, and a value given to
  `plugin.run` may be a color object as paints hold one or a hex string, and the plug-in always gets a color object, its
  components clamped, such as `{"model": "rgb", "r": 0.23, "g": 0.48, "b": 0.84}`; a hex string and the picker's choice
  are display colors, given as the working RGB color that shows as them, so in a working RGB space other than sRGB the
  numbers differ from the hex, and the alpha part of `#rrggbbaa` is left out) and, at `api` 8, `file` ([chosen files](#chosen-files-api-level-8)). Hosts from before
  `color` refuse a manifest that uses it. A plug-in declares up to 256
  parameters in total per parameter list. At most 64 ungrouped parameters may appear in any tab, counting shared
  ungrouped parameters toward each tab's limit. Without tabs the limit is 64 ungrouped parameters in the dialog.
  The 64 KiB manifest limit also applies.

Each parameter may also say how dialogs show it:

| Key | What the dialog does with it |
|---|---|
| `label` | Labels the field (1–64 characters). Without one, the label is the name spaced out (`rowSpacing` → Row Spacing). |
| `unit` | Shows the unit the value is in after it (1–16 characters, such as `mm` or `°`). Nothing is converted: the plug-in gets the number as typed. |
| `group` | Puts the parameter in a section that folds (1–64 printable characters). Within shared rows or each tab, parameters outside any group come first, then each group in the order it first appears. |
| `tab` | Optional title of a tab (1–64 printable characters). Parameters without a tab are shared above the tab strip. Tabs follow the order in which their original titles first appear, starting on the first tab. |
| `besideNext` | Optional boolean (default false). When true, pairs the field with the next declared field in the same original tab (or shared rows) and group (or ungrouped rows). The partner must exist and must not itself declare `besideNext: true`. |
| `help` | Shows what the parameter does when the pointer rests on its label (1–1,000 characters; line breaks allowed). |
| `helpUrl` | Opens this `https://` page (at most 512 bytes) from a button after the field. |
| `visibleWhen` | `{"pattern": ["lines", "crosshatch"], "outline": [true]}` shows the parameter only while each parameter it names (a checkbox or a choice declared before it) has one of the values listed and is shown itself. |
| `widget` | `"slider"` shows an `int` parameter as a slider over `min..max` with its number field, moving by 1. A `number` parameter with `min` below `max` always shows a slider with its field, with or without the key. The key needs `min` below `max`, and an `int`'s range within ±9,007,199,254,740,992; on any other parameter, or with another value, the manifest is refused at install, except for `"popupSlider"` on API 5 or later as described below. |

With `"api": 5` or later, `widget: "popupSlider"` puts the slider in a native popup opened from the number field. It supports bounded `number` and `int` parameters. You can still type a value directly, including fractional values for a `number`. Hosts without popup support reject the widget name at install.

Within each section, fields keep their declaration order. A pair uses at most two columns when both controls fit,
and wraps to successive rows in a narrow dialog. If a condition hides one member, the visible member uses its own
row and retains its original partner. Only the active tab's controls and shared controls appear at once.
Tab changes and conditional hiding preserve values. Preview, Reset and confirmation operate on the entire parameter
record, including inactive tabs, and automation may set fields on any tab subject to their existing visibility and
value validation. A hidden parameter still goes to the plug-in with its value, except that a hidden `file` parameter
goes as `[]`.

The presentation keys `tab` and `besideNext` do not change API level 5. Older hosts ignore these parameter keys
and display the original flat list of parameters using their existing group layout and individual rows.
For compatibility with those hosts, keep the older aggregate limit of 64 ungrouped parameters and omit
`translations.tabs` on hosts whose translation validator predates it.

The filter, live-effect and exporter dialogs use all of these keys. The Appearance panel lists the parameters of a
plug-in effect one per row and places ungrouped fields before the grouped sections.
Dialogs and menus show plug-in text with control and bidirectional characters escaped (`\u{202E}`).

#### Translations

`translations` gives the plug-in's text in other languages, keyed by language code. The app shows the text for its
interface language (Preferences › User Interface). Text a language leaves out comes from the same code without its
last part (`pt-BR`, then `pt`; `zh-Hant-TW`, then `zh-Hant`, then `zh`) and then from the manifest's own text. Codes
match without regard to case.

```json
"translations": {
  "de": {
    "name": "Pfade aufräumen",
    "params": {"mode": {"label": "Modus", "help": "Weich rundet die Ecken.", "options": {"soft": "Weich", "hard": "Hart"}}},
    "groups": {"Shape": "Form"},
    "commands": {"grow": {"label": "Vergrößern", "params": {"by": {"label": "Um"}}}}
  },
  "pt": {"name": "Arrumar caminhos"},
  "pt-BR": {"name": "Organizar caminhos"}
}
```

| Key | What it translates |
|---|---|
| `name` | The plug-in's name in Object › Plug-ins, Effect › Plug-ins, File › Open With, Edit › Keyboard Shortcuts, the command palette, the Appearance panel and dialog headings (1–64 characters). |
| `params` | By parameter name: its `label` (also for a parameter that gives none), `help` (only where the parameter gives one; line breaks allowed) and `options`, the label of each choice by the value it passes (1–64 characters each). |
| `groups` | By the `group` the parameters give: the section's heading. The section stays the same section in every language. |
| `tabs` | By the original `tab` title declared by a parameter, including command parameters: the displayed tab title (1–64 printable characters). Tab identity, order and selection use the original title and survive language changes. Missing titles use the language fallback above. |
| `commands` | By command id: its `label` and its parameters' text, as `params` gives it. |

The text is only shown. Command ids, parameter names and choice values are the same in every language, the plug-in
is given the values it declared, and `plugin.list`, `plugin.info` and errors use the manifest's own `name` and labels;
`plugin.inspect` and `plugin.info` give `translations` as declared. The install approval names the plug-in in the UI
language and, when that name is a translation, also shows the manifest's own name under its ID; what the approval
grants is still bound to the ID and file hash it shows.

A manifest gives at most 16 languages, inside its 64 KiB limit. Installing refuses the following, with an error that
names the key (such as `translations.de.params.mode.label`):

- a code that is not a language of 2 or 3 letters followed by parts of 2–8 letters and digits after a `-` (at most 35
  characters), or a language given twice;
- text longer than the field it translates allows, empty text, or text with a control character (a line break
  outside `help`), a character that changes the direction text runs in (`U+202A`–`U+202E`, `U+2066`–`U+2069`,
  `U+200E`, `U+200F`, `U+061C`) or a line or paragraph separator;
- a parameter, choice value, group, tab or command the manifest doesn't declare, `options` on a parameter that isn't a
  choice, two options of a choice with the same label, or a key not listed above.

Hosts from before `translations` ignore it and show the manifest's own text. The optional newer-schema
`translations.tabs` key is rejected by older hosts that validate translations but do not recognize tab titles.
Omit that key for those hosts. They display the parameters in their existing flat-list layout.

### Input

`input` is UTF-8 JSON: `{"objects": [...]}`. An object filter gets the selected paths and compound paths in paint
order (bottom first): the selected ones and those inside selected groups and layers; hidden, locked, guide (compound
guides too) and clipping paths are left out, and so are other kinds of object (type, images, symbols, live blends…),
which a filter never touches unless its manifest lists them in `inputs` ([reading type, images and
symbols](#reading-type-images-and-symbols)). With nothing selected the list is empty (a generator then adds its own
objects). A live effect gets one object: its geometry (`type`, `path`, `fillRule`, `bounds`) and its `fills` and
`strokes`, as a filter gets them (hosts from before these give geometry only). The paints are read only: an effect may
draw as wide as a stroke or use a fill's colour to decide its shape, but it changes only the geometry, unless it
declares `paintOutput` ([painted live effects](#painted-live-effects)).

At API level 7, a filter can declare `"inputScope": "activeLayer"` or `"inputScope": "document"`
with an explicit `doc.read` permission. The default is `"selection"`. Scoped filters can run without a
selection and receive eligible objects in paint order. The active layer scope includes its groups and
sublayers. Both scopes respect isolation and exclude hidden, locked, template, guide, and clipping
artwork. A command can override the manifest's scope, including by choosing `"selection"`. Explicit
`ids` take precedence, including an empty array. Replaying a newly recorded scoped run evaluates the scope again
against the current document. Switching documents closes an open scoped filter dialog.

An **exporter** gets something else: the native `.vectorcraft` document JSON without indentation, optional preview/PDF
renditions or save-preference metadata (the format is documented in
[`crates/format/src/lib.rs`](../crates/format/src/lib.rs)). That is every layer, object, appearance and effect record,
artboard, swatch and symbol, so an exporter reads whatever the document holds; it checks `version`, since a later host
may write a newer one. Images of 8 KiB or more are listed in `images` with their MIME type and `blob` but without their
data, which follows the JSON in a saved file; smaller ones keep their base64 `data`.

An **importer** gets the bytes of the file being opened, as they are (not JSON), at most 128 MiB of them.
An importer that sets `readsParts` gets no bytes and [reads the file in parts](#reading-a-file-in-parts-api-level-10).

```json
{"objects": [
  {"id": 12, "type": "path", "name": "Leaf",
   "path": {"subpaths": [{"closed": true, "anchors": [
     {"p": [10, 10]},
     {"p": [60, 10], "in": [45, 0], "out": [75, 20], "kind": "Smooth"},
     {"p": [35, 60]}]}]},
   "fillRule": "nonzero",
   "fills": [{"type": "solid", "color": {"model": "rgb", "r": 0.9, "g": 0.2, "b": 0.1}}],
   "strokes": [{"paint": {"type": "gradient", "gradient": {"kind": "Linear", "stops": [
       {"offset": 0, "color": {"model": "gray", "k": 0}},
       {"offset": 1, "color": {"model": "cmyk", "c": 0, "m": 0.5, "y": 1, "k": 0}}]}, "angle": 0},
     "width": 2, "join": "round", "cap": "butt", "miterLimit": 10}],
   "effects": [{"id": "distort.roughen", "params": {"detail": 10, "points": "smooth", "relative": true, "seed": 0,
     "size": 5}, "visible": true}],
   "opacity": 1,
   "bounds": [10, 0, 75, 60]}
]}
```

- `type`: `"path"` or `"compound"` (a compound path: `path` holds its members' subpaths, painted as one).
- `path`: VectorCraft's own path form. Each subpath is a run of anchors; `p` is the anchor, `in` / `out` its handles
  (absent: no handle), `kind` `"Smooth"` when the handles stay collinear. Coordinates are points, y down.
- `fills`, `strokes`: the object's fills and strokes in paint order (bottom first); `null` is no paint. A stroke has its
  `paint`, `width` in points, `join` (`"miter"`, `"round"` or `"bevel"`), `cap` (`"butt"`, `"round"` or `"square"`)
  and `miterLimit`. Paints use the native file format's form: `{"type": "solid", "color", "swatch"?, "tint"?}`,
  `{"type": "gradient", "gradient": {"kind": "Linear"|"Radial"|"Conic"|"Diamond"|"Freeform"|"Contour", "stops": [{offset,
  color, opacity, midpoint, swatch?, tint?, plates?}], "dither"?, "method"?: "Perceptual"|"HueClockwise"|"HueCounterclockwise",
  "spread"?: "Repeat"|"Reflect", "repeats"?: 1–100, "midpoints"?: "Smooth"}, "geom"?, "angle", "freeform"?, "contour"?: {"distance", "direction":
  "inward"|"outward", "corners"?: "sharp"}, "shape"?}`, `{"type": "pattern", "pattern", "xf"?}`. `shape` has the form of
  `geom` and gives a radial, conic or diamond gradient without a `geom` its aspect ratio and focal point on each object
  it fits; its vector is not used. Without `spread` the end colors
  carry on past the ends (`"Pad"`), without `repeats` the stops run once, and without `corners` an outward contour
  gradient goes round the corners of its shape. Colours are `{"model": "rgb", r, g, b}`,
  `{"model": "cmyk", c, m, y, k}`, `{"model": "gray", k}` (ink: 0 white, 1 black) or `{"model": "lab", l, a, b}`; components 0–1 except Lab's.
- `effects` (filters): the object's own effects in order, as its effect records: `id` (as `effect.list` lists it, or
  `plugin.<id>` for a live-effect plug-in), `params` and `visible`. Its fills' and strokes' own effects aren't listed.
- `bounds`: `[x0, y0, x1, y1]`, the geometric bounds (read only).
- `selected` (filters, panels and tools): what is picked on the object with Direct Selection, as
  `{"anchors": [[subpath, anchor], …], "segments": [[subpath, segment], …]}`. Both lists are always there and may be
  empty. The numbers count from 0 in the object's `path`: `[0, 2]` in `anchors` is `path.subpaths[0].anchors[2]`, and
  `[0, 2]` in `segments` is the segment from that anchor to the next one (in a closed subpath, the last segment goes back
  to anchor 0). An anchor at either end of a picked segment is not listed in `anchors`. An object without `selected` has
  no picked anchors or segments: it is selected whole, or was given to the plug-in in another way, such as `ids` or an
  input scope. `selected` is read only, and an output may leave it out or return it. Hosts from before `selected` never
  give it. When the objects, or the pixels and text of the ones among them, fit the input limit only without the
  picks, no object has `selected`, and the input has `"selectedOmitted": true` next to `objects`, which counts
  toward the limit too.

  After a filter's run or a tool's gesture, the anchors and segments picked on a returned path stay picked while the
  path has as many subpaths as before, each still open or closed and with as many anchors, so the next run or gesture
  is given them again. A path with other anchors, or with the same points in another order (a reversed path, or two
  subpaths that traded places), is selected whole. The picked members of a compound path, and its members selected
  whole beside them, stay selected in the same way while all its members keep their anchors. The host goes by the
  numbers: a path returned both moved and with its anchors in another order keeps the picks at their old numbers.

  Picking an anchor on a compound path's member selects the member, which a filter is not given on its own. When a
  filter is given the compound path, through `ids` or an input scope for example, its `selected` lists the picks on its
  members.

### Reading type, images and symbols

A filter whose manifest lists `inputs` also gets the selected objects of those kinds, in paint order among the paths
and under the same rules (hidden and locked ones, objects that clip a clip group, alone or inside a group that clips
it, and anything inside a symbol, a placed document or a live object are left out). They are never turned into
outlines, rectangles or the symbol's art. Each has `id`, `type`, `name` (when it has one), `bounds` (`null` until the
object has been laid out or drawn) and `transform`, `[a, b, c, d, e, f]` mapping its own space (text space, pixel space,
the symbol's art) into the document. In this example the character and paragraph styles are cut short; a filter gets
every attribute:

```json
{"objects": [
  {"id": 17, "type": "type", "bounds": [10, 38, 52, 52], "transform": [1, 0, 0, 1, 10, 50],
   "text": {"kind": "point", "vertical": false,
            "runs": [{"text": "Hello\nthere", "style": {"font_family": "Source Sans 3", "size": 12}}],
            "paragraphs": [{"justify": "Left"}, {"justify": "Center"}]},
   "truncated": false},
  {"id": 18, "type": "image", "bounds": [0, 0, 4, 2], "transform": [2, 0, 0, 2, 0, 0], "opacity": 1, "pixelSize": [2, 1],
   "colorMode": "rgb", "linked": false, "pixelsOmitted": false, "pixelsBase64": "AAAegGQAHoA="},
  {"id": 19, "type": "symbolInstance", "bounds": [100, 0, 110, 10], "transform": [1, 0, 0, 1, 100, 0],
   "symbolId": "Star", "overrides": {}}
]}
```

- Type (`"type"`): `text.kind` is `"point"`, `"area"` or `"path"`; `runs` are its text runs with their character
  attributes as the native file stores them (`inline` when a run is an inline graphic), and `paragraphs` holds one
  paragraph style per paragraph (the paragraphs are split at `\n`). No font data or glyph outlines are given. Type
  whose runs hold more than 256 KiB of UTF-8 text, or more than 4,096 runs or paragraphs, comes with `truncated:
  true` and empty `runs` and `paragraphs`. The runs and paragraphs of all the type in one input take at most 16 MiB
  of JSON: type whose runs and paragraphs don't fit what the type before it in paint order left comes with
  `truncated: true` too.
- An image (`"image"`): `opacity` is its opacity, 0 to 1; `pixelSize` is its width and height in pixels; `colorMode` is `"rgb"`, `"cmyk"`, `"gray"` or
  `"unknown"`, read from the image itself. An image whose corners Perspective Distort or Free Distort moved to a shape
  that is not a parallelogram also has `corners`, its pixel rectangle's corners on the page (top left, top right,
  bottom right, bottom left), and its `transform` is then the affine placement nearest them, the one that matches the
  perspective at the middle of its pixels. Corners that make a parallelogram are described by `transform` alone. An
  embedded image whose pixels take at most 1 MiB in base64 (443 × 443
  pixels fit) has them in `pixelsBase64`: straight RGBA, 8 bits a channel, row by row from the top, and
  `pixelsOmitted: false`. A CMYK image's pixels are its inks as sRGB, through the CMYK profile it embeds
  when an RGB document shows it through that one, else through the working CMYK profile. The host reads at
  most 16 different embedded CMYK profiles for one input, ones that can't convert included; an image that would show
  through another one has `pixelsOmitted: true`. The pixels
  of a gray or RGB image that embeds an ICC profile are converted from it to sRGB. The pixels of
  all the images in one input take at most 16 MiB in base64, and an image the host starts to decode takes its size
  from those 16 MiB even when decoding fails. A larger image, one whose pixels don't fit what the images before
  it in paint order left, and a linked image (`linked: true`) have `pixelsOmitted: true` and no pixels; the host checks
  an image's size before it decodes the image. An image of any size also has `pixelsOmitted: true` when its data is
  missing from the document, when its width or height is 0, when its data cannot be decoded (including a non-CMYK image
  whose decoder enforces the host's 64 MiB memory limit and needs more, and a TIFF the host rejects as too large), or
  when the dimensions in its data differ from `pixelSize`. A plug-in checks `pixelsOmitted` before it reads
  `pixelsBase64`, which is present only when `pixelsOmitted` is `false`. The host never reads a linked image's file for
  a filter and never gives its path.
- A symbol instance (`"symbolInstance"`): `symbolId` is the name of the symbol it shows, with `missing: true` when the
  document has no symbol of that name. `overrides` is `{}`.

Objects of a kind that the manifest's `writes` doesn't list are read only. The output must list each of them exactly
once, as `{"id": 17}` alone or exactly as it was given (numbers compare by value, so `1` and `1.0` are the same). An
image may leave out `opacity`, which hosts before `api` 3 don't give. An object of a kind that `writes` lists is also
listed exactly once, and its entry may give only the fields it changes ([writing type, images and
symbols](#writing-type-images-and-symbols)). An output deletes the paths and compound paths it leaves out
([output](#output)), but none of these objects. A changed or added field, one left out, an object listed twice or left
out, and a new object with one of these types are refused, and the document and undo history stay as they were: `objects[1] (id 17): read-only field 'text.runs[0].text' changed`, `objects (id 17): a read-only
object was left out`. The field is named with control and bidirectional characters escaped (`\u{202E}`), cut to 64
characters. New objects listed after one of them go just above it.

Every object in the input counts toward the half of the memory cap that the input and the parameters share, in paint
order, with its id, bounds, transform, name and picked anchors and segments. Type whose runs and
paragraphs don't fit what is left comes with `truncated: true`, and an image whose pixels don't fit comes with `pixelsOmitted: true`. When the other fields of one
of these objects don't fit what is left, the run fails before the plug-in starts, naming the object and the bytes it
needs: `plug-in exceeded its memory budget (object 17 needs 4200 bytes of input, 1000 left)`. A path or compound path
that doesn't fit fails it with `plug-in exceeded its memory budget (the selection is too large to hand over)` before
the objects after it are written. An output lists at most 100,000 objects, so a run given more than 100,000 of these
objects fails with `plug-in exceeded its object budget (more than 100000 read-only objects)`. An echo of them counts
toward the 64 MiB output cap.

### Writing type, images and symbols

A filter at `api` 3 whose manifest lists some of its `inputs` kinds in `writes`, with `doc.write` in its
`permissions`, may change the objects of those kinds it is given. It returns such an object as `{"id": 17}` alone,
exactly as given, or with the fields it changes; a field it leaves out keeps its value. Each kind takes these fields:

| Kind | Fields a filter may change |
|------|----------------------------|
| `type` | `name`, `transform`, `text.runs`, `text.paragraphs` |
| `image` | `name`, `transform`, `opacity` |
| `symbolInstance` | `name`, `transform`, `symbolId` |

```json
{"objects": [
  {"id": 17, "text": {"runs": [{"text": "Goodbye", "style": {"font_family": "Source Sans 3", "size": 14}}]}},
  {"id": 18, "transform": [2, 0, 0, 2, 50, 60], "opacity": 0.5},
  {"id": 19, "symbolId": "Moon"}
]}
```

- `name` is a string, or `null` for no name.
- `transform` is six finite numbers, each within ±4,000,000, that don't flatten the object to a line. The object moves
  by the change from its given transform, so an image's distorted corners move with it.
- `text.runs` replaces the type's runs: each is `{text, style, inline?}` with the character attributes as the native
  file stores them, and an attribute the host doesn't know is refused, as is a key of a fill or stroke that its `type`
  doesn't read. There is at least one run, at most 4,096, at most 4,096 paragraphs, and at most 256 KiB of UTF-8 text;
  the runs written in one output take at most 16 MiB. Every number in every run's style is
  checked against the range `charStyle.new` keeps it to, including a style one of the type's runs already has: size
  0.1 to 1296 pt, leading 0.1 to 5000 pt, tracking and kerning -1000 to 10000, horizontal and vertical scale 1 to
  10000 %, baseline shift -1296 to 1296 pt, rotation -360 to 360°, and the ranges `docs/mcp.md` gives for
  `charStyle.new` for the East Asian, Warichu and stroke attributes. A style that none of the type's runs has also needs a font family of 1 to 256
  printable characters, and fills and strokes that a path's appearance would take. Inline graphics stay where they
  were: the runs keep each `inline` run as it was given, in the same order. The characters of threaded type, and of
  type with ruby, can't change, though their attributes can. The runs and paragraphs of type given with
  `truncated: true` can't change.
- `text.paragraphs` holds one paragraph style per paragraph of the new text, each checked as `paraStyle.new` checks
  its attributes: indents and space before and after within ±1296 pt, the Hyphenation and Justification options in
  their ranges, at most 256 tab stops at 0 to 100,000 pt, and a custom Kinsoku set only by the name of one of the
  document's sets, whose characters the paragraph takes. A `text.paragraphs` list returned as it was given next to
  changed `text.runs` must also hold one style per paragraph of the new text. With `text.runs` alone, each paragraph keeps its style when
  the number of paragraphs stays the same. When runs add or join paragraphs, the host matches the old and new
  paragraphs by their text: a paragraph whose text is unchanged keeps its style, changed paragraphs take the styles of
  the paragraphs they replace in order, and a paragraph added between others takes the style of the one before it (of
  the next one at the start), without a list number. Apart from the paragraphs both texts start and end with, when
  the old paragraphs times the new ones pass 262,144, the host pairs them in order instead.
- `opacity` is a number from 0 to 1.
- `symbolId` names a symbol in the document. An instance that shows another symbol loses its overrides, as Replace
  Symbol does.

Every other field, including `type`, `bounds`, `text.kind` and an image's pixels, stays read-only, and objects of these
kinds can't be added or left out. To remove one, see [deleting typed filter inputs](#deleting-typed-filter-inputs). A changed read-only field or a value out of range refuses the whole output, naming
the object and the field (`objects[2] (id 18).opacity: must be a number from 0 to 1`), and the document and undo history
stay as they were. The changes of one run are one undo step, with the type laid out again; an output that changes
nothing records no undo step. The host never reads or gives a linked image's file when a filter writes.

### Deleting typed filter inputs

A filter at API level 9 can declare `deleteInputs` for the types of input it may delete, such as
`"deleteInputs": ["type", "image", "symbolInstance"]`. These kinds must also appear in `inputs`, and
the user must grant both `doc.read` and `doc.write`. To delete one, return an entry such as
`{"id": 17, "delete": true}` in the `objects` array. The ID must belong to a typed object the current
run received and must appear exactly once. Omitting a typed object or combining deletion with edits
refuses the entire filter output. A successful run applies deletions and other changes as one undo step.

### Document information

A filter, or a live effect with [commands](#commands), whose manifest lists `context` (plug-in API level 3) gets those
parts of the active document in `_context.document` on each filter or command run, whether or not anything is
selected. Drawing a live effect never gets them. The host reads them when the run starts, and they stay as read for
the whole run. `revision` is the document's revision at that time, so a plug-in that [calls commands](#command-calls)
can tell that a call changed the document. Only the sections the manifest lists are given:

```json
"document": {"revision": 7,
 "settings": {"name": "Poster.vectorcraft", "colorMode": "cmyk", "units": "Millimeters", "width": 612, "height": 792,
              "bleed": [9, 9, 9, 9], "rasterEffectsPpi": 300, "activeArtboard": 1},
 "artboards": [{"id": 1, "index": 0, "name": "Front", "rect": [0, 0, 612, 792], "active": true}],
 "layers": [{"id": 2, "parentId": null, "depth": 0, "name": "Art", "visible": true, "locked": false, "template": false,
             "color": "Light Blue", "sublayers": 1, "current": false},
            {"id": 5, "parentId": 2, "depth": 1, "name": "Notes", "visible": false, "locked": true, "template": false,
             "color": "Red", "sublayers": 0, "current": true}],
 "swatches": [{"name": "Brand Red", "kind": "color", "group": null, "global": true, "spot": false,
               "color": {"model": "cmyk", "c": 0, "m": 0.9, "y": 0.8, "k": 0}, "hex": "#e8392c"}]}
```

- `settings`: `name` is the document's name as its tab shows it, without its folder; `colorMode` is `"rgb"` or
  `"cmyk"`; `units` are the ruler units as `document.setup` names them; `width` and `height` are the active artboard's
  size in points (`null` without artboards); `bleed` is `[top, bottom, left, right]` in points; `rasterEffectsPpi` is
  the Document Raster Effects Settings resolution; `activeArtboard` is the active artboard's id.
  When the document has an assigned color profile name, `colorProfiles` gives its `rgb` and `cmyk` names.
  An unassigned or unavailable name is `null`. Check for the optional object before reading it.
- `artboards`: every artboard in the Artboards panel's order, with its `id`, which stays the same when artboards are
  reordered, its `index` (its place now), `name`, `rect` (`[x0, y0, x1, y1]` in the document points `bounds` uses) and
  `active`.
- `layers`: every layer and sublayer, depth first in document order: the bottom layer first, each layer followed by its
  sublayers, bottom first. `id` is the id layer commands take; `parentId` is the layer it is in (`null` at the top
  level); `depth` is 0 for a top-level layer. `visible`, `locked` and `template` are the layer's own settings, so a
  sublayer of a hidden layer keeps its own `visible`. `color` is the layer color's name or `#rrggbb`; `sublayers` counts
  the layers directly inside it; `current` marks the current layer. Objects are not listed.
- `swatches`: every swatch as `swatch.list` lists it (the swatches outside color groups, with the built-in Registration
  swatch after None, then each color group's): `name`, `kind`, `group`, `global`, `spot`, and for a color its `color` and `hex` (and `tintOf` and `tint`
  for a tint). A gradient swatch gives its gradient's kind and a pattern swatch its pattern's name, not their art.

The document information holds no file path or folder, no linked file, font file or placed document, and nothing from
another document. A document with more than 10,000 rows in the sections asked for (artboards, layers and sublayers,
and swatches together), or whose rows take more than 4 MiB of JSON, fails the run before the plug-in starts, with `the
document information the plug-in asks for is too large to hand over`, and the document stays as it was. Each row takes
1,000 instructions from the run's [instruction budget](#instruction-budget-preference), and the document information
counts toward the half of the memory cap that the input and the parameters share. These rules are VectorCraft's own.

### Parameters

`params` points at `params_len` bytes of UTF-8 JSON: the validated parameters, plus `_context`:

```json
{"amount": 50, "mode": "soft",
 "_context": {"mode": "filter", "bounds": [10, 0, 75, 60], "artboard": [0, 0, 612, 792], "documentData": {"pens": 4}}}
```

`mode` is `"filter"`, `"effect"`, `"export"`, `"import"`, `"place"`, `"panel"` (a [panel's](#panels) event), `"tool"` (a
[tool's](#tools) event) or `"command"` (a [command](#commands) run, whose
`command` is the command's id); `bounds` the selection's geometric bounds (a live effect: the reference box of the
effect, the object's bounds or those of the previous effect's result); `artboard` (filters) the artboard under the
selection's centre, else the first; `documentData` (filters) what the plug-in last kept with the document (`null` until
it keeps something; see Output); `document` (filters and commands whose manifest lists `context`) the [document
information](#document-information) asked for. A live effect's `item` says where it sits: `"object"` (one of the object's effects), or
`{"fill": i}` / `{"stroke": i}` (in the own effects of the object's `i`th fill or stroke, counted from the bottom as in
`fills` and `strokes`). An export's `_context` is `{"mode": "export", "extension": "plt", "name": "Poster", "fuel":
10000480000, "timeMs": 300000}` instead: the extension of the file being written (one the exporter lists) and its name
without the extension (the document's name when the export is not given a path), which some formats keep in their
header. `fuel` is the instructions this run may use, the export's budget plus 4,000 for each byte of this document, and
`timeMs` the milliseconds it may take ([the sandbox](#the-sandbox)). The run is stopped at whichever it reaches first,
with no file written, so an exporter that can estimate its own work declines with a message of its own (`{"error": …}`)
before it starts instead. `fuel` is exact; how much work fits in `timeMs` depends on the computer. Hosts from before
`fuel` and `timeMs` leave them out. An import's `_context` is `{"mode": "import", "extension": "plt", "name": "Poster",
"fuel": 10000480000, "timeMs": 300000}`: the extension of the file being opened, its name without the extension, and
the instructions and time the run may use, an import's budget plus 4,000 for each byte of the file, as for an export. An
importer that sets `readsParts` is also given `size`, the size of the file in bytes, and its instructions count at most
128 MiB of the file. A
place's `_context` is the same with `"mode": "place"`; the importer is given nothing of the document the file is placed
in.

### Output

The output is UTF-8 JSON in the input's shape: `{"objects": [...]}`. To decline with a message for the user, return
`{"error": "Select two paths."}`.

For an **object filter**, the output is the new state of the input objects:

- An object with the `id` of an input object updates it; keys it leaves out keep their value (`{"id": 12}` keeps the
  object as it is). `fills` and `strokes` set the object's fills and strokes in order: extra entries add fills (above
  the last one) or strokes, missing ones are removed; each stroke keeps its weight, join, cap and miter limit unless
  `width`, `join`, `cap` or `miterLimit` are given (a new one: 1 pt, miter join, butt cap, miter limit 10).
- `effects` replaces the object's own effects, in order: each `{id, params?, visible?}`. A record the object already had
  stays as it is; a new one is admitted as `effect.apply` admits it: an effect `effect.list` lists or an installed
  live-effect plug-in, with parameters it takes (filled in to their defaults; a plug-in's checked against its
  manifest), at most one 3D effect (its fills' and strokes' own effects counted), which must fit the object, and a
  Glass `textureImage` as Glass stores it (base64 of a PNG: a plug-in can't have the host read a file). A tool can
  then set up objects for a live effect in one step. The symbols a 3D effect's `graphics` and `mapArt` name must be in
  the document, unless a 3D effect of an object the plug-in can be given already names them (for a filter, before its
  calls), or generated art that maps a symbol is drawn again (the symbol may be renamed since); the new document an importer makes has none. A name in the
  output means the document's symbol of that name once the filter's calls have run. When it has none because a call
  renamed the symbol, the name the filter was given stands for the renamed symbol, unless a call also redefined the
  symbol's art: the output then has to give the new name. A symbol that a call deleted may still be named. Checking the
  symbol art that the visible 3D effects of one output map may take as much work as cutting 64,000,000 points at the
  objects' faces, reading or outlining an anchor of the art counting as 16. Building the solids and surfaces of the 3D
  effects one output adds may take 1,000,000,000 steps together: a face counts as 32, a point of an outline as 8, and an
  inflated shape takes about a million. The solid is built from the shape after the geometry effects listed before the 3D
  effect, which count too (each run of a live-effect plug-in as 25,000,000 steps). The visible 3D effects that an output
  makes build again count toward both limits as well. They are the ones an object keeps when the output changes its path,
  its text, the outline of its strokes, the kind of its paints, the effects before the 3D effect, or its opacity from or
  to 0, and the ones of the groups and layers around changed, new and deleted objects. Another color, pattern or gradient
  of the same kind counts only where a visible live-effect plug-in, which is given the paints, is on the object or on a
  group or layer around it. An object is drawn without its kept 3D effect when the effect can't be built from the new
  shape. An output past either limit is refused and nothing changes. One effect alone has only the limits `effect.apply`
  has.
- An object without an `id` is new and needs a `path`. It goes just above the object listed before it, or, listed
  before any input object, just below the first one listed after it. New objects take a path's defaults: no fills or
  strokes, full opacity.
- Input paths and compound paths missing from the output are deleted; type, images and symbol instances can't be left
  out ([reading type, images and symbols](#reading-type-images-and-symbols)). The order of the input objects themselves
  doesn't change.
- `type` turns a path into a compound path (one member per subpath) or back; `name: ""` clears the name.
- `guide: true` makes the object a guide, as View › Guides › Make Guides does (a compound path's members become
  guide paths), and `guide: false` a plain path again; `locked: true` locks it and `locked: false` unlocks it. Objects
  the run locked or made guides are left out of the selection that follows. Hosts from before these keys ignore them.
- A `path` returned as it was keeps a live shape live (a rectangle keeps its corner widgets); a changed one makes it a
  plain path.
- A compound path whose `path` is returned as it was, or left out, keeps its members as they are, hidden and locked
  ones included; a changed `path` replaces its members with one plain member per subpath. Each new member keeps only
  the id of the old member in its place: its name, live shape, opacity, blending mode, appearance, opacity mask and
  other settings of its own are reset to a new path's defaults. The host refuses a `path` with no anchor points, so return a
  compound path that has none without `path`. While a member is hidden, locked or a guide, or is not a path (its
  geometry is not in the input's `path`), the host refuses a changed `path` and `type: "path"` for it (a guide member
  is allowed when the output also sets `guide`). `guide` applies to every member, so `guide: false` on a compound path
  makes each of its guide members an ordinary path.
- The host compares a returned `path` with the input coordinate by coordinate, exactly. A JSON parser that does not
  read numbers back exactly as they were written (in Rust, `serde_json` without its `float_roundtrip` feature) can
  change the last digit of a coordinate, so leave `path` out when the geometry does not change.

The host validates everything before the document changes: coordinates must be finite and within ±4,000,000 pt, at
most 100,000 objects and 4,000,000 anchors, 256 fills, strokes or gradient stops; colours, opacities and offsets are
clamped into range, stroke weights to 0–1,000 pt and miter limits to 1–500; a pattern must exist in the document. A
gradient stop's four process `plates` are clamped to 0–1 as well: a value that is not a number becomes 0, and an
infinite one becomes 0 or 1 by its sign. A gradient's `aspect` is clamped to 0.005–327.67, the range of the gradient
commands (a conic one's may be negative, clamped by its size), and a contour gradient's `distance` that is not above 0 and at most
4,000,000 pt refuses the output. An `aspect` or `distance` past those limits that a gradient the plug-in was given
already has is taken as it is. A paint returned unchanged keeps its swatch link; any other paint is
unlinked, and each of its gradient stops then has no swatch, a tint of 1 and no `plates`. One refused effect record refuses the whole output.

A filter's output may also hold `documentData`: any JSON of at most 1 MiB, which replaces what the plug-in keeps with
the document (`null` removes it), in the same undo step as its objects. Settings that belong to the whole document
rather than to one object go there, such as the pens a plotter holds. A filter reads and writes only its own data. It
is the document's foreign data, as the perspective grid is: the native file keeps it in `document.unknown.pluginData`
under the plug-in's id, and hosts from before `documentData` keep it when they save. An exporter is given the whole
document, so it can read what every plug-in keeps there, not only its own. A live effect isn't given it: its geometry
is worked out from the object alone.

To report what a run did, a filter or a plug-in command adds `notice`: one string, such as
`{"objects": [...], "notice": "Selected 12 objects"}`. It needs no permission and no host import. Once the output is
applied, the desktop app and the web build show it in the status bar as `Plug-in “name”: notice`, the plug-in's name
first, and `plugin.run` and the plug-in command return it as `notice` in their result, with the plug-in's name as
`pluginName`. The host trims the white space around it, writes control, bidirectional and line
separator characters as `\u{202E}` escapes and cuts it at 200 characters, escapes included, ending it with `…`. Each run
reports at most one notice, and a later status message replaces it. A plug-in step of an action or a `command.batch`
shows its notice too; when several steps report one, the last of them shows. A `notice` that is not a string, or has no visible
character in the part the status bar shows, refuses the whole output, and nothing changes; white space, control characters and the invisible
characters that are not escaped (soft hyphen, zero-width and filler characters, variation selectors, tags) do not
count as visible. A run that declines, fails, is refused, is canceled or
finishes after the document changed shows none; an output that changes nothing still shows its notice. The status
bar translates the words around the notice, never the notice itself. A live effect's
`notice`, painted or not, is ignored without being checked, since the effect runs whenever its object is drawn. These limits are VectorCraft's own values. Hosts
from before `notice` ignore it.

For a **live effect**, the geometry of every returned object's `path` (their subpaths, in order) replaces the
object's; the rest is ignored (the object keeps its own appearance). An empty list removes the geometry. A live effect
that declares `paintOutput` returns painted pieces instead ([below](#painted-live-effects)).

A live effect whose manifest has `"api": 5` may also show an **overlay**: lines on the canvas beside its geometry, or
instead of it, such as a preview of how a machine will work the object (a pen's path, a cutter's passes) or
construction lines. They are for
the eyes only: the canvas draws them above the artwork, and nothing exports, prints, measures or hit-tests them. The
document doesn't hold them either: they are cached with the effect's result (`vectorcraft_plugins::overlay`). The canvas
shows those of the frame on screen, from the runs that drawing it made: it never runs a plug-in for them, so a heavy
document's overlays come with the render worker's frame, as its art does, and an object whose effect is
[deferred](#live-effects-while-a-document-opens) shows none until the effect runs. They show where the canvas draws
effects: not in Outline view nor in a layer whose Preview is off, but in a template layer, which stays in Preview,
unless View › Hide Template hides it. The canvas shows the overlays of effects on paths
and compound paths; effects on type, groups and symbols draw theirs nowhere yet, and an object with a [painted live
effect](#painted-live-effects) shows none: its pieces are drawn as objects of their own, and a painted result can't carry an overlay. The cache keeps overlays of at most
4,000,000 points in all: past them it lets the oldest results with an overlay go, and keeps the others, so a large
overlay doesn't make the other live effects run again. It starts over past 512 results.

```json
{"objects": [...], "overlay": {"format": "f32-polylines", "data": "<base64>"}}
```

Without `objects`, the geometry stays as it was. The data is padded base64 (`=` only at its end) of little-endian
binary, 4 bytes a coordinate:

| Field | Type | Meaning |
|---|---|---|
| count | `u32` | lines, at most 100,000 |
| each line: colour | 4 × `u8` | red, green, blue, alpha, not premultiplied |
| width | `f32` | in points, 0–1,000; 0 is one screen point wide at any zoom |
| n | `u32` | points, at least 2 |
| points | n × 2 × `f32` | x, y in the geometry's coordinates, finite and within ±4,000,000 pt |

An overlay holds at most 1,000,000 points, and nothing may follow its last line. An overlay that breaks a rule fails
the run as a bad `objects` would: the geometry is drawn unchanged and `plugin.info` says why (`lastError`). So does an
overlay from an effect whose manifest gives an `api` below 5. Hosts from before level 5 refuse the manifest for its
`api`, so an effect that returns an overlay, alone or with its objects, never runs where the overlay isn't read. The
canvas draws at most 100,000 points of overlays at a time, as it does for selection outlines.

#### Painted live effects

A live effect whose manifest has `"api": 2` and `"paintOutput": true` returns `{"objects": [...]}` too, but each entry
is a piece drawn by itself, in the order returned, with paints of its own:

```json
{"objects": [
  {"path": {…}, "fills": [{"type": "solid", "color": {"model": "rgb", "r": 0, "g": 0.6, "b": 0.3}}]},
  {"path": {…}, "fillRule": "evenodd", "strokes": [{"paint": null}, {"paint": {…}, "width": 4, "join": "round"}]},
  {"path": {…}}
]}
```

- `path` is required; `fillRule` defaults to the object's. `type` and `bounds` may be handed back as given and are
  ignored, as is a top-level `notice`. Any other key (`opacity`, `effects`, `guide`, `locked`, `name`, a top-level
  `documentData`…) refuses the result (an effect that declares `appearanceOutput` also takes `opacity`, `blend` and
  `effects`, [below](#opacity-blending-and-effects-on-pieces)), as does a key that a paint, its color, a gradient stop,
  a gradient's placement or contour, or a freeform point does not have, such as `opacity` on a solid paint.
- `fills` and `strokes` take the forms a filter returns ([Input](#input)). A piece without `fills` (or `strokes`) is
  painted with the ones the effect was given; an empty list paints none. Given ones replace the object's in order, as
  a filter's output sets them: an existing fill or stroke keeps its own effects, opacity and blending, and a new stroke
  starts at 1 pt, miter join, butt cap, miter limit 10.
- An effect on a fill (`_context.item` `{"fill": i}`) returns only `fills`, which replace that fill on each piece; an
  effect on a stroke returns only `strokes`. The object's other fills and strokes stay where they are.
- Each fill or stroke such an effect returns keeps the effects after it in that fill's or stroke's stack. A later
  live effect, and a later geometry effect on strokes, runs once on each of them in paint order: it is given the
  piece's `fills` and `strokes` with `_context.item` naming that one (`{"fill": 1}` for the second fill on the
  piece), and its result replaces only that fill or stroke. A run that fails, is refused, is deferred or would pass
  the budget leaves its own fill or stroke as it was, and the others still run.
- The effects after it in the stack apply to the pieces together, the reference box being the bounds of all of them.
  Bounds, raster effects, Pathfinder effects, compound shapes and Envelope Options › Distort Appearance use the pieces
  as they are drawn. Outside outline mode, an image is also hit where the pieces of its own fills and strokes paint; a
  path or compound path is hit-tested on its source path and appearance. On an object with no geometry effect of its
  own, Pathfinder effects and compound shapes use the object's path for an effect on a fill or stroke, as they do for
  every other effect on a fill or stroke; on an object that has one, they also use the pieces of a painted effect on a
  fill or stroke. A compound shape among the objects they combine gives the pieces of a painted effect in its own list,
  unless that list also has a visible Pathfinder effect other than Trap, and stays one shape when only its fills or
  strokes have a painted effect. A 3D effect later in the stack uses the object's input path when the pieces name a
  swatch or pattern.
  Each piece counts against the budget of the object's geometry effects as well as its anchors, so all the painted
  effects in a stack make at most 100,000 pieces together; a run whose pieces would pass the budget draws its input as
  it was.
- The result is checked whole before any of it is drawn: the limits of a filter's output (100,000 objects, 4,000,000
  anchors, 256 fills and 256 strokes per piece, 256 stops per gradient), finite numbers in range with nothing clamped
  (color components, tints, offsets, opacities, midpoints 0.13 to 0.87, stops in order of `offset`, `spread` one of
  its names, `repeats` a whole number from 1 to 100, a gradient's `aspect` 0.005 to 327.67 or, for a conic one, also
  -327.67 to -0.005, a contour gradient's `distance` above 0 and at most 4,000,000 pt, an `aspect` or a contour distance past those
  limits only where a gradient the effect was given has it, stroke widths 0 to 1,000 pt, miter limits 1 to 500), and every swatch a solid paint, gradient or stop links to and every
  pattern named in the document. A gradient stop's `plates` need that stop's own link to a spot swatch of the document;
  the gradient's `swatch` does not link its stops. One fault refuses the whole result: that step of the stack draws
  its input as it was, the effect record stays, and `plugin.info`'s `lastError` names the plug-in and the field, for
  example `Test Tone: plug-in output: objects[1].strokes[0].width: …`.
- The pieces are never written into the document while it is drawn, measured, previewed, saved or exported. PDF and SVG
  export draw them as the canvas does, from a copy of the document. Object › Expand Appearance writes each piece as an
  ordinary path or compound path with its fills and strokes, as one undo step. Object › Expand of gradient and pattern
  fills expands the fills of each piece, and leaves a piece with other paints as it is drawn.

An **exporter** returns `{"dataBase64": "…", "warnings"?: ["…"]}`: the file, in base64, which the host writes as it
is, and what the export left out or changed, for the user (at most 100 warnings of at most 500 characters each, shown
with the export's own). A decline (`{"error": …}`), a missing `dataBase64` or data that isn't base64 writes nothing.

An **importer** returns `{"objects": [...], "warnings"?: ["…"]}`: new paths and compound paths (no `id`) in the
filters' object form, checked as a filter's new objects are, with warnings capped as an exporter's are and shown with
the open's own. An output with no objects, with keys other than `objects`, `warnings` and `error`, or with an object
that fails the checks opens nothing, and neither does a decline (`{"error": …}`). An importer that places its files
returns the same output when `_context.mode` is `"place"`; an output that fails, or whose objects other than guides draw
nothing of any width or height, places nothing.

A **panel** is given something else as its input: `{"event": {"type": "click", "target": "add"}, "state": …,
"values": {"width": 40}, "objects": [...]}` (the event is `open`, `click`, `change`, `file` or `selection`,
[panels](#panels); the objects as a filter gets them, with `doc.read`, else none). Its `_context` is `{"mode": "panel",
"documentData": …}`: what is kept with the active document under its id, with `state`, as a filter's, which a panel
reads and cannot change. It returns `{"panel": {…},
"state"?: …, "commands"?: [{"command": "shape.rectangle", "params"?: {…}}]}`: `panel` is what the panel shows
(`{"items": [...]}`), `state` what it keeps until its next event (left out: what it kept; `null`: nothing), and at most
256 commands, in order, each one its `commandAllowlist` names. A decline or an invalid output runs nothing and keeps the
state as it was. When a command warns (`dataset.select` when no object is bound to a variable the data set has a value for), the
status bar shows the first such warning, as it does for a `command.batch` step.

#### Importer output kinds

An importer at `api` 4 whose manifest lists [`outputKinds`](#manifest) may return more than paths. The host checks the
whole output before it makes the document, and one entry that fails a check opens nothing; the error names the entry
(`objects[2]`, `layers[0]`) and the limit or field. Content of a kind the manifest doesn't list is refused, and the
error names the kind. An importer that lists no kinds is read as before, and the keys below are errors for it.

```json
{
  "objects": [
    {"type": "type", "text": "Hello", "fontFamily": "Source Sans 3", "fontStyle": "Bold", "fontSize": 24,
     "fill": {"type": "solid", "color": {"model": "rgb", "r": 0, "g": 0, "b": 1}}, "transform": [1, 0, 0, 1, 10, 40]},
    {"type": "image", "pixelSize": [2, 1], "pixelsBase64": "/wAA/wAA/4A=", "transform": [10, 0, 0, 10, 0, 100]},
    {"type": "path", "path": {"subpaths": [{"closed": true, "anchors": [{"p": [0, 0]}, {"p": [10, 0]}, {"p": [10, 10]}]}]}}
  ],
  "layers": [{"name": "Art", "objects": [1, 2]}, {"name": "Words", "visible": false, "locked": true, "objects": [0]}],
  "artboards": [{"name": "Front", "rect": [0, 0, 200, 100]}, {"name": "Back", "rect": [220, 0, 200, 100]}]
}
```

- `"type": "type"` (kind `type`) uses the document's Normal Character Style with the face, size and fill
  it gives: `text` (at most 1,048,576 bytes of UTF-8, a `\n` between paragraphs, no control characters other than
  line breaks and tabs), `fontFamily`, `fontStyle` (left out: the family's regular style), `fontSize` (0.1–1296 pt),
  `fill` (a color or a gradient, in the filters' paint form; left out: black), `transform` and `name`. The first
  baseline starts at the origin of the type's own space for point type. Supply `frame: [x, y, width, height]`
  to create rectangular area type in that same local space. The frame must have positive dimensions and bounded
  endpoints. The existing transform maps the frame into the document. Older hosts refuse the unknown `frame` field.
  To create type on a path, supply `onPath: {path, start?, end?}`. The baseline uses the native path form with one
  continuous subpath of positive length, in the type's local space. Brackets are fractions of its length. Start
  defaults to 0, and an omitted end uses the open path's end or one turn around a closed path. On an open path the
  start may be negative, with leading glyphs before the start of the baseline hidden. A closed path can wrap when
  its end fraction is less than its start. Use either `frame` or `onPath` for a text object. Older hosts refuse `onPath`.
  A font that isn't installed keeps its name, and the open
  reports it as missing. All the type of one output holds at most 16,777,216 bytes of text.
- `"type": "image"` (kind `image`) is an image embedded in the document, stored as a PNG of its pixels: `pixelSize`
  (width and height, 1–16,384 each), `pixelsBase64` (straight RGBA, 8 bits a channel, rows from the top, exactly 4 ×
  width × height bytes in padded base64), `transform` (from pixel space, one unit a pixel, into the document) and
  `name`. All the images of one output hold at most 33,554,432 bytes of RGBA. The host checks both limits from the
  sizes the images give, and the length of `pixelsBase64`, before it decodes any pixels.
  Optional `linkedPath` names an image beside the imported file or in a subfolder, using forward slashes. The supplied
  pixels serve as its preview. The host follows the link through the normal document link rules. When the import has
  no source path, the supplied pixels are embedded. Older hosts reject the unknown field.
- `transform` is six finite numbers `[a, b, c, d, e, f]` within ±4,000,000 that don't flatten the object; left out,
  the identity. Type or an image that then reaches more than 4,000,000 pt from the origin is refused.
- `layers` (kind `layer`): one or more top-level layers, bottom first, with at most 256 layers total including
  sublayers. Each layer has a `name`, `visible` (default `true`) and `locked` (default `false`). A layer may use
  either `objects`, the indexes of its objects in increasing order, or `children`, an ordered array mixing object
  indexes and complete layer objects. Each array is in paint order, bottom first. With `children`, indexes may
  appear in any order, for example `{"name":"Outer","children":[2,{"name":"Inside","objects":[0]},1]}`.
  The two fields are mutually exclusive even when null. Null `children` is invalid; omitted fields, null
  `objects` or an empty array denote an empty layer. Every object index must be a nonnegative integer below
  the length of the top-level `objects` array, and every object must occur exactly once across the entire
  layer forest. The same name, flag and unknown-field checks apply to sublayers. Layers may nest at most
  32 levels, and the assembled native tree, including compound-path members, must also fit the native
  32-level limit. Excess depth refuses the entire output. Without `layers`, every object goes in one layer.
  Without explicit artboards, the imported objects determine the bounds, including art in hidden layers.
- `artboards` (kind `artboard`): 1–100 artboards, each with a `name` used once and a `rect`, `[x, y, width, height]`
  with a width and height above 0. Each computed endpoint must differ from its origin and remain within
  ±4,000,000. They replace the one artboard around the art.
- A `name` (of type, an image, a layer or an artboard) and a font's family and style are each 1–256 characters, not
  only spaces, without control characters or characters that change the direction of text.
- An output whose `objects` is empty opens as a blank document when it has `layers` or `artboards`.
- To place (`_context.mode` `"place"`), the objects of the visible layers are placed in one group with their type and
  images. Visible sublayers become groups at their original positions in paint order. A hidden layer and
  all its descendants are excluded, even when a descendant is marked visible. Native placement locking
  behavior applies to these groups. Artboards are left out. Without layers, all objects are placed. Transformed art past the destination document's coordinate limit on either axis (±4,000,000 pt on a standard
  canvas, ±1,000,000,000 pt on an infinite canvas) is rejected before the edit, including template placement.
- Imported paths require `path` geometry and cannot include an `id`, at every plug-in API level.

#### Opacity, blending and effects on pieces

A painted live effect whose manifest also has `"api": 3` and `"appearanceOutput": true` may give each piece, and each
fill and stroke the piece returns, three more keys:

```json
{"objects": [
  {"path": {…}, "opacity": 0.5, "blend": "Multiply", "effects": [{"id": "path.offsetPath", "params": {"offset": 4}}],
   "fills": [{"type": "solid", …}, {"paint": {"type": "solid", …}, "opacity": 0.25, "blend": "Screen"}],
   "strokes": [{"paint": {…}, "width": 2, "effects": [{"id": "stylize.dropShadow"}]}]}
]}
```

- `opacity` is a number from 0 to 1 (nothing is clamped). `blend` is one of `Normal`, `Darken`, `Multiply`,
  `ColorBurn`, `Lighten`, `Screen`, `ColorDodge`, `Overlay`, `SoftLight`, `HardLight`, `Difference`, `Exclusion`, `Hue`,
  `Saturation`, `Color` and `Luminosity`, spelled exactly so. `effects` is a list of at most 16 effect records
  `{"id", "params"?, "visible"?}`, and one result carries at most 4,096 of them over all its pieces, fills and strokes.
- A fill that carries any of them is written `{"paint": <paint>, "opacity"?, "blend"?, "effects"?}`; a fill without
  them may stay a bare paint. A stroke takes them beside its `paint`, `width`, `join`, `cap` and `miterLimit`.
- An effect record names a built-in effect that `effect.list` lists, other than a 3D effect or a Pathfinder effect
  (`pathfinder.*`, which has nothing to combine on a piece's one path), with parameters that effect takes, each of the
  type of its default, within the range `effect.list` gives for it, where it gives one, and one of the choices it
  lists for it, where it lists them (Roughen's `points` is `"smooth"` or `"corner"`). Curves' `points` is
  `"x,y x,y …"` or `[[x, y], …]`, each number from 0 to 255, and a Transform's `copies` and `reference` are whole numbers. The values
  `effect.apply` checks for one effect are checked the same way: an SVG filter's `xml`, `scale`, `origin`, `axes` and
  `name`, a Warp's `version`, a `color` (`"#rrggbb"`, `[r, g, b]` with each component from 0 to 1, or a color object
  whose RGB, CMYK or Gray components are each from 0 to 1, or whose Lab `l` is from 0 to 100 and `a` and `b` are any
  finite numbers), a Levels or Curves `channel` and a Radial Blur's
  center. A Drop Shadow's, Inner Glow's or Outer Glow's `mode` must name a blend mode (`"multiply"`, `"color-burn"`).
  Omitted parameters take the effect's defaults. On a fill or stroke only raster effects are taken, and only from an effect in the object's stack:
  the fills or strokes that an effect on a fill or a stroke returns take `opacity` and `blend` but no `effects` (its
  pieces still take them). A plug-in effect (`plugin.<id>`), this effect's own included, is refused, so the effects a
  piece carries never run a plug-in.
- Left out, a piece's opacity is 100%, its blending mode Normal and its effects none; a fill or stroke keeps
  the opacity, blending and effects it would have without the keys. Given, a piece's opacity multiplies the object's,
  and its effects and a fill's or stroke's come after the ones it already has. The object's own opacity, blending mode
  and later effects still apply once to all the pieces together.
- A piece's geometry effects reshape it before the effects after this one in the object's stack, which then run on
  the reshaped piece once. Its raster effects draw on the piece, and those listed before a Transform effect follow it
  as an object's do: a Drop Shadow before a scale of 200% draws at twice its offset. What the geometry effects make
  counts against the budget of the object's geometry effects, with the pieces: each piece's effects run within what
  the pieces and the pieces before it leave of it. When a piece's effects would go past that, or a Transform effect
  would make fewer copies than it asks for, the pieces after it are not built, none of the effect's pieces are drawn,
  and the object, or the fill or stroke the effect is on, draws the geometry it was given.
- A bad value refuses the whole result as any other fault does, naming the field: for example
  `objects[1].blend: unknown blending mode; …` or `objects[0].fills[1].effects[2]: plug-in effects are not allowed in
  returned effects`. Without `appearanceOutput`, the three keys are refused as before.
- The effect stays live: the document holds only the effect record, and the looks are drawn, exported and expanded
  (Object › Expand Appearance) as the pieces are.

## Writing a plug-in in Rust

[`crates/plugins/example`](../crates/plugins/example) is a complete object filter, **Desaturate**: it moves every
colour of the selection towards grey, in each colour's own model, using `serde_json` (no imports, no WASI). It hands
each object back without its `path`, so the geometry stays exactly as it was. Build it with:

```sh
rustup target add wasm32-unknown-unknown
crates/plugins/example/build.sh      # cargo build --release --target wasm32-unknown-unknown
```

The script also refreshes `crates/plugins/tests/fixtures/desaturate.wasm`, the test fixture built from that source.

### Check a filter in a disposable profile

From the checkout root, run the bundled Desaturate fixture with a built or downloaded CLI:

```sh
python3 examples/plugin-fixture/check.py /path/to/vectorcraft-cli
```

The example runs two independent headless sessions in temporary profiles. The first
inspects and installs the bundled filter, draws a synthetic document, and checks that
the fill becomes gray, the geometry stays the same, and one Undo restores the object.
The second checks that an explicit permission grant is refused by default.

Use the same pattern for your filter's fixtures. Give each case fresh synthetic input,
inspect the module with `plugin.inspect`, and use `document.node` before and after
the run to assert the properties your filter promises. Keep refusal checks in a fresh
session. Run examples only with modules you intend to execute.
The crate is not a workspace member. It puts its manifest in the [manifest section](#manifest-section) with a byte
array static marked `#[unsafe(link_section = "vc_manifest")]` (the Rust Reference's
[`link_section`](https://doc.rust-lang.org/reference/abi.html#the-link_section-attribute)), and keeps the
`vc_manifest` export for older hosts. Any language that targets core WebAssembly works (C, Zig, AssemblyScript,
WAT…), as long as the module imports nothing but the host imports: in Rust, `std` on `wasm32-unknown-unknown` is fine as
long as it never touches WASI. `vectorcraft_plugins::wat::module` is the skeleton of a plug-in in WebAssembly text,
which the tests build their plug-ins from, and `wat::sectioned` the same plug-in with its manifest in the [manifest
section](#manifest-section) and no `vc_abi_version` or `vc_manifest` export (in WebAssembly text, a custom section is
written `(@custom "vc_manifest" "…")`); `wat::echo_exporter` is an exporter whose file is its input or its parameters
(with a base64 encoder written out in WebAssembly text), which the tests read back what the host hands a plug-in with,
and `wat::when_given` a plug-in whose output depends on whether its input or parameters hold a given text, which shows
in a live effect's geometry. `wat::reporting` and `wat::cooperating` build level 2 plug-ins that import the host
functions.

[`crates/plugins/example-panel`](../crates/plugins/example-panel) is a complete [panel](#panels), **CSV Rows**: its file
field hands it a CSV file, and its Place Text button makes a text variable and a text frame bound to it for each of
the file's text columns and a data set for each of its rows (`variable.define`, `text.create`, `variable.bind`,
`dataset.new`, `dataset.select`). A first column headed `Name` names the rows and is no text column, and neither is
a column with an empty header or one starting with `#`, `@` or `%` (visibility, image and graph variables); Place
Text makes no frame for them. Previous Row and Next Row step the document through the rows (`dataset.prev`,
`dataset.next`), one undo step per click. Its manifest names those commands in `commandAllowlist`, so installing it
asks for `ui.panel` and `commands` and lists them. It reads nothing of the document, so Place Text always makes new
variables and data sets: in a document that already has one with the same name, the click runs nothing and the panel
says why. A row the file leaves unnamed is named `Row <n>`, or `Row <n> (2)` and so on when another row has that
name. A file with more than 32 text columns or 128 rows, with two rows it gives the same name, with two text columns of the same name, with a column or row name longer than 255 characters, with rows that
take more than the 4 MiB the panel may keep, or with a quoted cell that isn't closed, is refused when it loads. `crates/plugins/example-panel/build.sh` builds it, File › Open of the
`.wasm` installs it, and **Window › Plug-ins › CSV Rows** shows its panel. It is not a workspace member either.

[`crates/plugins/tests/fixtures/example-tool`](../crates/plugins/tests/fixtures/example-tool) is a complete
[tool](#tools), **Burst**: a drag from the center draws a burst of rays out to the pointer, Shift turns it by steps of
45 degrees, the Up and Down arrow keys add and take away a ray during the drag, and dashed guides show the circles the
rays reach. With Alt held, the drag turns the selection about the press instead. With no button held, a small square
marks the center a press would take. It lists `doc.write`, `ui.tool`
and `ui.hover` only, and draws its own icon. `crates/plugins/tests/fixtures/example-tool/build.sh` builds it, File ›
Open of the `.wasm` installs it, and the tool is then in the Rectangle tool's group. It is not a workspace member.

## JavaScript filters

An object filter may also be written in JavaScript (ECMAScript 5.1, the language VectorCraft's scripts use). The
plug-in is two files in one folder: a manifest, `<name>.vcplugin`, and the `.js` file it names in `script`.

```json
{"id": "org.example.tint", "name": "Tint Blue", "kind": "filter", "runtime": "js", "script": "tint.js",
 "params": {"blue": {"type": "number", "min": 0, "max": 1, "default": 1}}}
```

```js
function run(input, params) {
  return {objects: input.objects.map(function (o) {
    return {id: o.id, fills: [{type: "solid", color: {model: "rgb", r: 0, g: 0, b: params.blue}}]};
  })};
}
```

The manifest has the keys of a module's [manifest](#manifest), with `"runtime": "js"` and `script`, a file name of 1 to
128 bytes ending in `.js`, without a folder or `:`, and not starting with `.`. Left out, `runtime` is WebAssembly, so
existing modules load as before; a module's own manifest may not give `"js"`. A JavaScript plug-in is a filter (`kind`
`"filter"`), and of the host's [permissions](#permissions) it may list `progress` but not `settings`, `cache`,
`commands`, `events` or `files.read`, so it has no `commandAllowlist`, no `events` and no parameter of type `file`.

`plugin.install {path}` and `plugin.inspect {path}` take the `.vcplugin` file, and File › Open and `plugin.reload`
install it like a `.wasm` file. With Preferences › Plug-ins & Scratch Disks › Plug-ins › Look Inside ZIP Archives on
(off by default), Install Plug-in… also offers `.zip` files, and `plugin.install {path, entry?, archiveHash?}` and
`plugin.inspect {path, entry?, archiveHash?}` read a `.wasm` or `.vcplugin` entry of a `.zip` archive of at most 64 MiB and 4,096
entries, with a `.vcplugin` entry's script from the same folder of the archive. `entry` names the plug-in when the
archive holds several, and Install Plug-in… then asks which one to install. `archiveHash` checks the lowercase hexadecimal SHA-256 of the
whole archive, while `hash` checks the plug-in module. Both archive options require a `.zip` path without `dataBase64`.
The module read from the archive is
approved and stored like a plug-in file. The host refuses a manifest without `script`, with `source`, or with a `runtime` other
than `"js"`, and refuses a manifest file over 64 KiB or a script over 8 MiB by its size before reading it; under
automation read roots the script must be inside them too. The host reads the two files into one JSON object, the
manifest with the script's text in `source`: `plugin.install {dataBase64}` takes that object, the `Plug-ins` folder keeps
it as the plug-in's file, and `hash` is its SHA-256, so a changed manifest or script needs a new approval. Installing
parses the script and runs none of it; a syntax error is an install error with its line and column.

Each run gets a new interpreter with its own heap, so nothing one run defines or changes, the built-ins' prototypes
included, reaches the next. The script's top level runs, then `run(input, params)` is called with the parsed
[input](#input) and [parameters](#parameters), and what it returns is written as JSON and checked
as a module's [output](#output) is, before anything in the document changes. The global object holds the language's
built-ins and `vc`:

| Member | What it is |
|---|---|
| `vc.input`, `vc.params` | The input and parameter JSON as text. |
| `vc.progress(done, total)` | As `vc_progress` ([host imports](#host-imports-api-level-2)); with `progress` only. |
| `vc.cancelled()` | `true` once the user cancelled or the time budget ran out; with `progress` only. |
| `vc.log(level, text)` | Writes a log line as `vc_log` does: `level` 0 (error) to 3 (debug), `true` when written and `false` when the run's log budget dropped it; with `progress` only. |

The realm has no `$`, `File`, `Folder`, `app`, `#include` or other part of the script runner, no file, network or
command access, and no clock: `Date.now()` is `NaN`. A run gets a filter's instruction budget (one budget for the top
level and the call, plus the budget per byte of input) and wall-clock budget, checked between slices of 1,000,000
instructions, where Cancel stops it too; its heap is at most the interpreter's default heap and the plug-in's memory cap (512 MiB), whichever is smaller, and
the input and the parameters share an eighth of the heap, as they share [half the memory
cap](#reading-type-images-and-symbols) of a WebAssembly filter: past it, pixels, text and picks are left out, and paths
that still don't fit fail the run with the memory-budget error for a selection too large to hand over. A thrown error, a limit, a missing `run`, a result that is not an object JSON can write, or an
output larger than 64 MiB fails the run, and the document and undo history stay as they were. The error names the
plug-in, its script and, for an error in the script, the line and column, for example `plug-in exceeded its
instruction budget (org.example.tint, tint.js line 3, column 5)`.

## Performance

The interpreter costs roughly 10–100× native speed per instruction. Filters handle a selection in one call, so a
plug-in that parses and writes JSON with `serde_json` takes milliseconds for hundreds of paths. Live effects run once
per change of their input, parameters or paints (results are cached), not per frame.

## Not in v1

- Tools that make or change type, images or symbol instances or that delete objects, a drawing surface a panel paints itself, and placed importer files that stay linked to their source
  file.
- Writing files a person names, reading a folder they choose, and network access.
- Filters that add or delete type, images or symbol instances or change their pixels and other fields (a filter at
  `api` 3 changes [some of their fields](#writing-type-images-and-symbols)).
