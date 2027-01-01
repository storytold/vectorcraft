# Hosting VectorCraft's web build in a page

## Document fonts beside the web build

Serve an optional `fonts/manifest.txt` beside the web app. Each line lists a font in
craft-fonts manifest format, or its short form `family | style | fonts/file.ttf`.
For example:

```text
My Family | Regular | fonts/MyFamily-Regular.ttf
My Family | Bold | fonts/MyFamily-Bold.otf
```

The full manifest can include the SHA-256 field to verify the file. Paths are relative
to the app and stay inside its `fonts/` directory. TTF, OTF, TTC and OTC files are
supported. Font collections need only one download even when several faces are listed.

The fonts load in the background after the app starts and become available in its
document font menus and existing text as they arrive. The optional manifest is limited
to 256 KiB and 256 distinct files, with a 64 MiB per-file limit and a 256 MiB total
download budget per app session. A failed file is skipped. Automatic web fonts and manifest fonts
have their own loading path, separate from the session upload budget for the file picker and page API.

A page can run VectorCraft's web build and act as its file system: it opens files in the app, and
it stores what the app saves and exports, which would otherwise be browser downloads. The
messages are the contract every Craft app's web build speaks, from
[`craft-web-host`](https://github.com/storytold/craft-libs/tree/main/crates/web-host)
(storytold/craft-libs#358), with the `vectorcraft:` prefix. VectorCraft's side is
`apps/vectorcraft-web/src/host.rs`.

The page command API, `window.vectorcraft` (`apps/vectorcraft-web/src/api.rs`, from
[`craft-web-api`](https://github.com/storytold/craft-libs/tree/main/crates/web-api)), sits beside
these messages and drives the app by its commands.

## Turning it on

Hosting is opt-in. Without either switch, nothing changes: saves and exports download as usual.

- **In a frame:** load the app with `?host=parent` in an `<iframe>` on the page's own origin.
  Messages go through `postMessage`. Only the parent window is heard and answered, and only when
  it is on the same origin: with a parent on another origin, or no parent at all, the app runs
  as if unhosted.
- **In the page's own document:** put `data-host="page"` on the app's canvas
  (`<canvas id="vectorcraft_canvas" data-host="page">`). Messages are `CustomEvent`s of the
  message's type dispatched on the canvas, the fields in `detail`; they don't bubble. If the app
  loses its graphics and starts again, it runs on a new canvas with the same `id` and
  `data-host`, so a page dispatches to `document.getElementById("vectorcraft_canvas")` each time,
  and hears the app's messages with a capturing listener on the document
  (`document.addEventListener("vectorcraft:save", listener, true)`), which hears either canvas.

`?host=parent` wins when both are given.

## Messages

| Type | Direction | Fields | Meaning |
|---|---|---|---|
| `vectorcraft:ready` | app → host | `version`, `appVersion`, `file: false` | the app runs: send a file now |
| `vectorcraft:open` | host → app | `name`, `bytes` | open this file |
| `vectorcraft:fonts` | host → app | `indexes` | the fonts the page supplies: its whole set of font indexes |
| `vectorcraft:save` | app → host | `name`, `bytes`, `saveAs: false` | a file the app would download: store it |
| `vectorcraft:dirty` | app → host | `dirty` | whether any open document has unsaved changes |
| `vectorcraft:failed` | app → host | `error` | the app couldn't start or gave up on its graphics, or a message from the host was refused |

- **Opening.** `bytes` is an `ArrayBuffer` or a `Uint8Array`. VectorCraft reads bytes, so `ready`
  says `file: false`: a `vectorcraft:open` with `file` (a `File` or `Blob`), even beside `bytes`,
  is refused with `vectorcraft:failed`, and one with neither isn't heard. One over 512 MiB, by the
  data's own length, is refused the same way before it is copied into the app, and so is one the
  app hasn't the memory to copy or whose bytes it couldn't read (a `Uint8Array` whose buffer was
  transferred away or shrank past it). An `ArrayBuffer` already transferred away isn't heard. The `name` is
  cleaned of folders and control characters, and its extension chooses how the file is read
  (`.svg`, `.pdf`, `.ai`, `.vectorcraft`, …), so one without a name, or whose name cleans to
  nothing, is refused too. The bridge keeps the first 255 characters of the cleaned name.
  Send a name of at most 255 characters, including its extension, so the app receives it whole.
  With `window.vectorcraft.openFile`, a cleaned name longer than 255 characters opens the document
  untitled even with the preference on. Its first Save asks for a name and a format.
  The file opens as `window.vectorcraft.openFile`
  opens one, as the page's script: what needs the person (installing a plug-in) still waits for
  them. A file that can't be read shows its error in the app; the host isn't told. By default the
  opened document has no file of its own, so its first Save asks for a name and a format. With
  Preferences › File Handling › Save Files Opened by the Host Page Back Under Their Name
  (`hostSaveInPlace`, off by default) on, the document keeps the file's name (without folders),
  and Save posts `vectorcraft:save` under that name in the file's format without asking, as Save
  does for a file opened from disk. A file in a format Save doesn't write (`.png`, `.dxf`, a
  template), a PDF opened in part, or a `.ai` file without VectorCraft's document still asks for a
  name and a format, and one that opened with something left out asks before it is replaced. A
  file whose name another open document already saves under opens untitled. Save of a document
  whose name another open document also saves under asks, suggesting a numbered name
  (`figure-2.svg`) that no open document uses. The app checks the suggestion again after any
  follow-up options or confirmation dialog and asks again if another document took the name.
  An automatic save to the hosting page checks every filename it will write, including companion
  files. If a name is taken or too long, the app stops before writing any files.
  The app compares names as received by the host. It takes the last path component, removes
  control characters, trims surrounding whitespace, and keeps up to 255 characters. Save As
  and Save a Copy still ask. A PDF's pages never open linked in the web build.
- **Saving.** Every file the app would otherwise download comes as `vectorcraft:save`: Save,
  Save As, Save a Copy and exports alike, each under its own name (`logo.vectorcraft`,
  `logo.png`), with `saveAs: false`; the host tells them apart by name. A save is done once it is
  posted: VectorCraft sends no `id` and waits for no `saved`, so the document counts as saved
  even if the host later fails to store it. With `?host=parent` the bytes come as a transferred
  `ArrayBuffer`. A page script that turns on `window.vectorcraft.captureDownloads(true)` takes
  the files first; those aren't posted. The page has to read them: a save fails once too many
  captured files are unread ([control protocol](control-protocol.md#in-the-browser-windowvectorcraft)).

  Pending as of 2026-12-22 UTC, PR #12630 proposes distinguishing a primary document's accepted Save As
  or first adopted filename from ordinary saves, copies, exports and companion files. Hosts should
  continue to use the current `saveAs: false` contract until that change lands.
- **Unsaved changes.** `dirty` is sent when it changes (the first frame sends `false`, and in page
  mode the first frame after a graphics restart sends it again), also while the tab is hidden.
- **Once.** `ready` is sent once: if the app loses its graphics and starts again, its documents
  stay and `ready` isn't sent again (in page mode `dirty` is, as above). If it can't start again,
  it sends `failed`, whose `error` says whether the unsaved changes are kept in the browser for a
  reload to get back.
- **Fonts.** `vectorcraft:fonts` lets a page offer a font library without sending every file. See
  [Supply fonts on demand](#supply-fonts-on-demand).
- **The rest of the contract.** `host`, `saved` and `handoff-done` change nothing, and an
  `attach-pdf` is answered with `failed` (open a PDF with `vectorcraft:open`); one missing a
  field the contract requires (`bytes`, a whole `page` from 1, three `insertion` numbers, a
  positive `width` and `height`), or carrying a `file` (even beside `bytes`), isn't heard.

## Add document fonts

The Type menu's Add Font Files command opens the browser's file picker for
TTF, OTF, TTC and OTC files. The chosen fonts become available to document text
and font menus.

The app keeps the chosen files in the browser, in the IndexedDB database
`vectorcraft-fonts` of the site that serves the app, and loads them at the next
visit after the first frame. It does not send them anywhere. The tabs of the
site share them. Type > Added Fonts lists them, with Remove and Remove All; a
removed font stays in use until the page reloads. If the browser refuses the
storage (it is full or turned off, or an `<iframe>` on another site may not use
it), the font works until the page reloads and the status line says that it was
not kept. A browser can delete a site's storage when the disk is nearly full,
and a private window deletes it when the window closes. At startup, the app
skips a kept font that is larger than what is left of the 256 MiB session budget
(see below). The font stays in the browser, and the status line says "Kept fonts
not loaded" with the number of fonts and the name and reason of the first one.

A script running in the app's page can also register bytes it already has. These
fonts last until the page reloads and are not kept in the browser, so the page
adds them again after each load:

```js
const result = vectorcraft.addFont("MyFamily-Regular.ttf", fontBytes);
console.log(result.added);
```

`fontBytes` is a Uint8Array. The method returns an object with an `added`
field containing the number of new faces. It throws an Error for an invalid
file, a duplicate, or a file over the byte limit.
Each font file is limited to 64 MiB. Fonts added through the picker, fonts added
with `vectorcraft.addFont`, and kept fonts loaded at startup share a 256 MiB
session budget. The catalog holds up to 1,000 added face records. A collection
with new faces uses one record for each readable face in the file.
If any selected file exceeds 64 MiB, the web app's picker rejects the selection
before reading. It can read files up to that size even when the session is full,
so you can pick a font already in use to keep it in the browser. After reading,
the app skips new fonts that would exceed the 256 MiB session budget. The status
line shows how many files were skipped and names the first one with the reason.
The app does not install these fonts into the
operating system.

## Supply fonts on demand

A page can list its fonts and let the app fetch only the ones a document uses
([RFC-0034](https://github.com/storytold/craft-contrib/blob/main/rfcs/0034-host-fonts.md)). After
each `vectorcraft:ready`, send every index the page has:

```js
editor.contentWindow.postMessage(
  { type: "vectorcraft:fonts", indexes: [{ url: "https://example.com/fonts/index.json", sha256: "…" }] },
  location.origin,
);
```

- **Indexes.** 1 to 16, each `{bytes}` or `{url, sha256}` with an https URL, in
  [craft-font-index](https://github.com/storytold/craft-font-index) format, JSON or gzipped JSON,
  and at most 32 MiB, both as sent and once unzipped. Each message replaces the set before it. It is
  taken whole or not at all: a set with an index that can't be fetched or read changes nothing, and
  is answered with `vectorcraft:failed`, whose `error` starts `fonts:`. The last set that can be
  used stands, even if an earlier one arrives after it: that one is dropped unread, with no message.
  A family is left out, with no message, when its `license` isn't one of the open licenses
  craft-font-index names, and so is a font collection (`.ttc`, `.otc`).
- **Faces.** When type in an open document uses a listed family in a style the index lists, the app
  fetches that one file from the URLs the index gives, in order, until one works. It fetches four at
  once, and refuses a file over 64 MiB. Until a face arrives, its type shows in another font. When it
  arrives the type is laid out again; the document isn't marked as changed.
- **Checks.** A file must match the index's size and SHA-256 and hold the family, style and
  PostScript name the index gives. A file that fails isn't used. The status line names the font, and
  sending the set again tries it again.
- **Requests.** Index and font requests send no referrer, and cookies only to the page's own origin.
  Another origin has to allow the request with CORS. When a font or index download is interrupted
  after at least 64 KiB arrived, the app asks for the rest. Another origin has to expose
  `Content-Range` for that; otherwise the download starts again, once. If less arrived, that URL has
  failed.

Commands, scripts, plug-ins and agents can't add an index.

## An example host

```html
<iframe id="editor" src="/vectorcraft/index.html?host=parent"></iframe>
<script>
  const editor = document.getElementById("editor");
  window.addEventListener("message", async (event) => {
    if (event.source !== editor.contentWindow || event.origin !== location.origin) return;
    const message = event.data;
    switch (message.type) {
      case "vectorcraft:ready": {
        const bytes = await (await fetch("/files/logo.svg")).arrayBuffer();
        editor.contentWindow.postMessage({ type: "vectorcraft:open", name: "logo.svg", bytes }, location.origin, [bytes]);
        break;
      }
      case "vectorcraft:save":
        await fetch(`/files/${encodeURIComponent(message.name)}`, { method: "PUT", body: message.bytes });
        break;
      case "vectorcraft:dirty":
        document.title = message.dirty ? "• Logo" : "Logo";
        break;
      case "vectorcraft:failed":
        console.error(message.error);
        break;
    }
  });
</script>
