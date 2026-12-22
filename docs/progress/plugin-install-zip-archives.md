# Installing plug-ins from .zip archives (#13034)

Preferences › Plug-ins & Scratch Disks › Plug-ins › Look Inside .zip Archives (`pluginZipArchives`) is off by
default. While it is on, Object › Plug-ins › Install Plug-in… on the desktop also offers `.zip` files.
`plugin.install` and `plugin.inspect` take a `.zip` `path` with an optional `entry` that names the `.wasm` or
`.vcplugin` entry to install. An archive with one plug-in installs it, and one with several opens Install Plug-in
from Archive (dialog `pluginArchive`), which lists the plug-ins and installs the one picked. Install passes the listed
archive's SHA-256 as `archiveHash` in both cases, so an archive changed after listing installs nothing. A `.vcplugin`
entry's script is read from the same folder of the archive and must be a regular file entry.

The archive is read only up to 64 MiB and 4,096 entries, and each entry only up to the module, manifest or script
limit. Entries whose names leave the archive (`..`, an absolute path), contain backslashes, or mark AppleDouble
metadata (a `__MACOSX` path component or a file name starting with `._`) are skipped. An archive with a plug-in
entry that is a symbolic link, named pipe, device or socket, or with two entries of one name, is refused. A plug-in read from an archive goes through the
same SHA-256, permission, heavy-budget and replacement checks as a plug-in file. While the preference is off, a
`.zip` path is an error and Install Plug-in… offers plug-in files only. The web build does not read archives.

Tests cover the preference in both states, an archive with one plug-in and with several, `entry` and `archiveHash`
errors, a JavaScript plug-in's script lookup, plug-in and script entries that are not regular files, entries that leave the
archive, a named pipe, the entry limit, the picker's file types, the dialog's Install and Cancel, an archive changed while the dialog is
open, and the read roots of the request that opened it.
