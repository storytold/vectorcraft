# Windows installation policy checks

New installations default to the current account under `Programs\ArtCraft\<App>`.
The first setup page offers installation for everyone. Scope is selected before duplicate
checks and directory costing. An update uses the existing context's remembered exact folder;
`INSTALLFOLDER` supplied explicitly is never replaced. It is a secure MSI property so the
chosen folder reaches the elevated installer. Silent machine updates pass `ALLUSERS=1`.
A cross-context copy is refused; changing context means uninstalling the old copy first.

App registration follows the selected context. Existing optional shortcuts and file-handler
choices stay app-owned. No new cleanup operation or model/settings migration is introduced.
Packaged resources remain package-owned; separately downloaded shared models are not caches
and are outside this installer's ownership.

The Start menu and desktop shortcuts are plain links to `vectorcraft.exe` and show the icon
embedded in it, so a taskbar pin made from one does not depend on the MSI's ProductCode, which
every update changes.
Windows takes a pin off the taskbar when the shortcut that it was made from is deleted. An update
leaves the old version's shortcuts and replaces them, so the pin stays. An uninstall deletes them.
VectorCraft has to be pinned again in two cases:

- After the first update from 0.27.0 or older. Those releases delete their shortcuts during an update.
- After the app's own updater moves a per-user copy to an install for everyone. The move uninstalls
  the per-user copy first.

Windows Installer names an all-users shortcut `vectorcraft` when it replaces one, so after such an
update the shortcut can read `vectorcraft` in lowercase.

The property `INSTALLDESKTOPSHORTCUT` decides about the desktop shortcut:

| Value on the `msiexec` command line | First installation | Update |
|---|---|---|
| none, or `""` | The shortcut is created. | The shortcut is kept if `VectorCraft.lnk` is still on the desktop, and is not created again if it was deleted. |
| `1` | The shortcut is created. | The shortcut is created. |
| `0` | No shortcut is created. | The shortcut of the old version is deleted. |
| any other value | The installer stops with a message. | The installer stops with a message. |

The update looks on the user's desktop in an installation for one account, and on the common desktop in
one for everyone. The box in the setup wizard starts with the same choice, and the user can change it.
An update with the box cleared deletes the desktop shortcut that the old version installed. A version
that stops installing a shortcut has to delete it in the same way.

An update removes the old version and installs the new one in one transaction. If the update fails,
Windows Installer puts the old version and its shortcuts back.

## File types

The package registers VectorCraft for its own file types, under `HKCU` in an installation for one
account and under `HKLM` in one for everyone:

| Key under `Software` | Use |
|---|---|
| `Classes\VectorCraft.Document` (`.vectorcraft`, `.drawcraft`), `Classes\VectorCraft.Template` (`.vctemplate`) | The name of the file type, its icon and its open command. |
| `Classes\<extension>`, default value | The program that a double-click opens while the user has not chosen another one. |
| `Classes\<extension>\OpenWithProgids` | VectorCraft in the Open with menu of the extension. |
| `Classes\Applications\vectorcraft.exe` | The name, icon and open command of the program itself under Open with. It has no `SupportedTypes` key, which would take VectorCraft out of the Open with window for the formats that the key does not list. |
| `RegisteredApplications` and `Classes\Applications\vectorcraft.exe\Capabilities` | VectorCraft on the Default apps page of Windows Settings. |

It does not register `.ai` or any other format that VectorCraft opens but does not own.

An uninstall removes these values, except the default value of each extension. Another program may
have replaced that value, and Windows Installer does not compare a value before it removes it.
Windows ignores the value when the type that it names is no longer registered.

An installation for one account replaces what an older copy left in
`HKCU\Software\Classes\Applications\vectorcraft.exe` and in the default value of each extension. An
installation for everyone writes `HKLM` only, and a value for the same key in `HKCU` has priority over
it. Neither changes the record of the default app that a user chose in Windows, nor a type that Windows
made itself for a program picked by hand, such as `vectorcraft_auto_file`. If a file still opens an old
copy, choose VectorCraft again with Open with > Choose another app.

Every copy whose program is named `vectorcraft.exe`, a portable or nightly one included, shares the
entry `Applications\vectorcraft.exe`. If a user chose such a copy by hand for a format, an installation
for the same account makes that choice open the installed copy, and an uninstall removes the entry. The
user then has to choose the other copy again.

The installer does not notify Explorer of the change. Explorer may show the icon and the type name only
after a restart.

## Repeatable metadata tests

On Windows with WiX 5.0.2 and its matching UI/Util extensions:

```powershell
./packaging/windows/test-install-policy.ps1 -OutputDirectory ./target/install-policy-tests
```

The script builds x64, x86 and arm64 packages with deliberately non-executable payloads. It
uses the actual package source and compiled database. A safe Windows Installer session checks
24 scope/registration/maintenance cases, remembered and explicit custom folders, sequencing,
upgrade identity and the registration and shortcut inventory recorded in `install-policy.json`.
It fails on a shortcut that is advertised or names an MSI icon, on an update that does not remove the
old version first and inside its transaction, and when uninstalling the old version during an update
deletes its shortcuts. It evaluates the desktop shortcut choice for first installations and updates,
in both scopes, with and without the wizard, and fails if `INSTALLDESKTOPSHORTCUT` has a default value. The desktop
searches themselves do not run. It also fails on a file command without quotes, on a file type that is not in the
`fileTypes` list of `install-policy.json`, on an advertised file type, on a `SupportedTypes` key, on a
package that deletes the key of an extension or one of its subkeys, or a key that other programs share,
such as `Classes\SystemFileAssociations` or `App Paths`, and on an uninstall that removes the default value
of an extension. The script adds or changes a row in a copy of each package so that it breaks one of these
rules, once for each case, and fails if the check accepts a copy.
The release packaging script runs the compiled checker before signing. Packaging CI runs the
small fixture builds without compiling the Rust application.

Never install or distribute the `NOT-INSTALLABLE.msi` fixtures as an app. Passing these checks
does not prove real installation, elevation, legacy-version upgrades, registry writes, optional
shortcut/menu behaviour, cancellation, rollback or uninstall. Those still require the real
payload in an authorised clean Windows test environment. Cross-architecture metadata is not
execution evidence on those architectures. Existing open installer/association PRs must be
reconciled before publication. Nothing here changes macOS/Linux native packaging conventions.
