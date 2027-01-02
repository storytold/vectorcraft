<#
.SYNOPSIS
  Build non-executable installer metadata fixtures; never install them.
#>
param(
  [Parameter(Mandatory = $true)] [string] $OutputDirectory,
  [ValidateSet('x64','x86','arm64')] [string[]] $Architectures = @('x64','x86','arm64')
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$root = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$policy = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot 'install-policy.json') | ConvertFrom-Json
[void](New-Item -ItemType Directory -Force -Path $OutputDirectory)
$output = (Resolve-Path -LiteralPath $OutputDirectory).Path
$checker = Join-Path $PSScriptRoot 'check-install-policy.ps1'
Add-Type -AssemblyName System.Drawing
# The tables that a package without such rows does not have, as the Windows Installer documentation defines them.
$tables = @{
  Extension = 'CREATE TABLE `Extension` (`Extension` CHAR(255) NOT NULL, `Component_` CHAR(72) NOT NULL, `ProgId_` CHAR(255), `MIME_` CHAR(64), `Feature_` CHAR(38) NOT NULL PRIMARY KEY `Extension`, `Component_`)'
  RemoveRegistry = 'CREATE TABLE `RemoveRegistry` (`RemoveRegistry` CHAR(72) NOT NULL, `Root` SHORT NOT NULL, `Key` CHAR(255) NOT NULL, `Name` CHAR(255), `Component_` CHAR(72) NOT NULL PRIMARY KEY `RemoveRegistry`)'
}
# Root 0 is HKEY_CLASSES_ROOT. The component PolicyCase does not exist, so it is not a permanent one.
$refusals = @(
  @{ name = 'desktop-shortcut-default'; table = 'Property'; message = 'INSTALLDESKTOPSHORTCUT must have no default value'
     insert = 'INSERT INTO `Property` (`Property`, `Value`) VALUES (''INSTALLDESKTOPSHORTCUT'', ''1'')' }
  @{ name = 'desktop-shortcut-search'; table = 'RegLocator'; message = 'The search UserDesktopLink for EXISTINGDESKTOPSHORTCUT_USER must look for'
     insert = 'UPDATE `RegLocator` SET `Name` = ''Personal'' WHERE `Signature_` = ''UserDesktopLink''' }
  @{ name = 'old-desktop-shortcut-search'; table = 'RegLocator'; message = 'The search OldUserDesktopShortcut for OLDUSERDESKTOPSHORTCUT must look for'
     insert = 'UPDATE `RegLocator` SET `Name` = ''Personal'' WHERE `Signature_` = ''OldUserDesktopShortcut''' }
  @{ name = 'desktop-shortcut-search-off'; table = 'InstallExecuteSequence'; message = 'The desktop shortcut needs the action AppSearch in both sequences'
     insert = 'UPDATE `InstallExecuteSequence` SET `Condition` = ''0'' WHERE `Action` = ''AppSearch''' }
  @{ name = 'desktop-shortcut-owner'; table = 'Shortcut'; message = 'The desktop shortcut must be in the component'
     insert = 'UPDATE `Shortcut` SET `Component_` = ''VectorcraftApp'' WHERE `Shortcut` = ''DesktopShortcut''' }
  @{ name = 'desktop-shortcut-removal'; table = 'RemoveFile'; message = 'An update without a desktop shortcut must delete the one of the old version'
     insert = 'UPDATE `RemoveFile` SET `Component_` = ''DesktopShortcut'' WHERE `DirProperty` = ''OLDDESKTOPSHORTCUT''' }
  @{ name = 'classes-root-type'; table = 'Registry'; message = "The package registers the file type '.ai'"
     insert = 'INSERT INTO `Registry` (`Registry`, `Root`, `Key`, `Value`, `Component_`) VALUES (''PolicyCase'', 0, ''.ai'', ''VectorCraft.Document'', ''PolicyCase'')' }
  @{ name = 'system-type'; table = 'Registry'; message = "The package registers the file type '.ai'"
     insert = 'INSERT INTO `Registry` (`Registry`, `Root`, `Key`, `Name`, `Value`, `Component_`) VALUES (''PolicyCase'', 0, ''SystemFileAssociations\.ai'', ''PolicyCase'', ''1'', ''PolicyCase'')' }
  @{ name = 'all-files'; table = 'Registry'; message = "The package registers the file type '*'"
     insert = 'INSERT INTO `Registry` (`Registry`, `Root`, `Key`, `Name`, `Value`, `Component_`) VALUES (''PolicyCase'', 0, ''*\OpenWithList'', ''PolicyCase'', ''1'', ''PolicyCase'')' }
  @{ name = 'not-permanent'; table = 'Registry'; message = 'An uninstall must keep the default value of an extension'
     insert = 'INSERT INTO `Registry` (`Registry`, `Root`, `Key`, `Value`, `Component_`) VALUES (''PolicyCase'', 0, ''.vectorcraft'', ''VectorCraft.Document'', ''PolicyCase'')' }
  @{ name = 'uninstall-deletes-subkey'; table = 'Registry'; message = 'An uninstall must not delete the shared key'
     insert = 'INSERT INTO `Registry` (`Registry`, `Root`, `Key`, `Name`, `Component_`) VALUES (''PolicyCase'', 0, ''.vectorcraft\OpenWithProgids'', ''*'', ''PolicyCase'')' }
  @{ name = 'uninstall-deletes-parent'; table = 'Registry'; message = 'An uninstall must not delete the shared key'
     insert = 'INSERT INTO `Registry` (`Registry`, `Root`, `Key`, `Name`, `Component_`) VALUES (''PolicyCase'', 0, ''SystemFileAssociations'', ''*'', ''PolicyCase'')' }
  @{ name = 'advertised-type'; table = 'Extension'; message = 'The package must register file types in the Registry table'
     insert = 'INSERT INTO `Extension` (`Extension`, `Component_`, `Feature_`) VALUES (''ai'', ''PolicyCase'', ''PolicyCase'')' }
  @{ name = 'install-deletes-key'; table = 'RemoveRegistry'; message = 'The package must not delete the shared key'
     insert = 'INSERT INTO `RemoveRegistry` (`RemoveRegistry`, `Root`, `Key`, `Name`, `Component_`) VALUES (''PolicyCase'', 0, ''.vectorcraft'', ''-'', ''PolicyCase'')' }
  @{ name = 'install-deletes-subkey'; table = 'RemoveRegistry'; message = 'The package must not delete the shared key'
     insert = 'INSERT INTO `RemoveRegistry` (`RemoveRegistry`, `Root`, `Key`, `Name`, `Component_`) VALUES (''PolicyCase'', 2, ''Software\Classes\.vectorcraft\OpenWithProgids'', ''-'', ''PolicyCase'')' }
  @{ name = 'install-deletes-parent'; table = 'RemoveRegistry'; message = 'The package must not delete the shared key'
     insert = 'INSERT INTO `RemoveRegistry` (`RemoveRegistry`, `Root`, `Key`, `Name`, `Component_`) VALUES (''PolicyCase'', 2, ''Software\Classes\SystemFileAssociations'', ''-'', ''PolicyCase'')' }
  @{ name = 'install-deletes-app-paths'; table = 'RemoveRegistry'; message = 'The package must not delete the shared key'
     insert = 'INSERT INTO `RemoveRegistry` (`RemoveRegistry`, `Root`, `Key`, `Name`, `Component_`) VALUES (''PolicyCase'', 2, ''Software\Microsoft\Windows\CurrentVersion\App Paths'', ''-'', ''PolicyCase'')' }
  @{ name = 'install-removes-other-value'; table = 'RemoveRegistry'; message = "The package removes a value of the file type '.ai'"
     insert = 'INSERT INTO `RemoveRegistry` (`RemoveRegistry`, `Root`, `Key`, `Component_`) VALUES (''PolicyCase'', 0, ''.ai'', ''PolicyCase'')' }
)
# Add or change one row of a package, and add its table when the package does not have it.
function Add-PackageRow([string] $Path, [string] $Table, [string] $Insert) {
  $installer = $null; $database = $null
  try {
    $installer = New-Object -ComObject WindowsInstaller.Installer
    # Mode 1 (msiOpenDatabaseModeTransact) saves the changes at Commit.
    $database = $installer.OpenDatabase($Path, 1)
    $missing = $true
    $view = $database.OpenView('SELECT `Name` FROM `_Tables`')
    try {
      [void]$view.Execute()
      while ($null -ne ($record = $view.Fetch())) {
        try {
          if ($record.GetType().InvokeMember('StringData', 'GetProperty', $null, $record, @(1)) -eq $Table) { $missing = $false }
        } finally { [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($record) }
      }
    } finally {
      [void]$view.Close()
      [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($view)
    }
    foreach ($sql in @($(if ($missing) { $tables[$Table] }), $Insert)) {
      if (-not $sql) { continue }
      $view = $database.OpenView($sql)
      try { [void]$view.Execute() }
      finally {
        [void]$view.Close()
        [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($view)
      }
    }
    [void]$database.Commit()
  } finally {
    foreach ($com in @($database, $installer)) {
      if ($null -ne $com) { [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($com) }
    }
  }
}
foreach ($arch in $Architectures) {
  $stage = Join-Path $output $arch
  [void](New-Item -ItemType Directory -Force -Path $stage)
  foreach ($name in $policy.payloads) {
    $destination = Join-Path $stage $name
    [void](New-Item -ItemType Directory -Force -Path ([IO.Path]::GetDirectoryName($destination)))
    Set-Content -LiteralPath $destination -Encoding Ascii -Value 'NON-EXECUTABLE MSI METADATA TEST FIXTURE'
  }
  foreach ($folder in @('docs','models','notices','fonts')) {
    $path = Join-Path $stage $folder
    [void](New-Item -ItemType Directory -Force -Path $path)
    Set-Content -LiteralPath (Join-Path $path "$folder-fixture.txt") -Value 'Metadata test fixture, not a user file or model.'
  }
  foreach ($model in @('metadata-one.rten','metadata-two.rten')) {
    Set-Content -LiteralPath (Join-Path (Join-Path $stage 'models') $model) -Encoding Ascii -Value 'NON-EXECUTABLE MODEL METADATA FIXTURE'
  }
  foreach ($spec in @(@('banner.bmp',493,58),@('dialog.bmp',493,312))) {
    $bitmap = [Drawing.Bitmap]::new($spec[1],$spec[2],[Drawing.Imaging.PixelFormat]::Format24bppRgb)
    try { $bitmap.Save((Join-Path $stage $spec[0]),[Drawing.Imaging.ImageFormat]::Bmp) }
    finally { $bitmap.Dispose() }
  }
  Set-Content -LiteralPath (Join-Path $stage 'licence.rtf') -Encoding Ascii -Value '{\rtf1 Metadata test fixture.}'
  $sources = @($policy.sources | ForEach-Object { Join-Path $PSScriptRoot $_ })
  $msi = Join-Path $stage "$($policy.id)-NOT-INSTALLABLE.msi"
  $extensions = @($policy.extensions | ForEach-Object { '-ext'; "WixToolset.$_.wixext" })
  & wix build @sources -arch $arch @extensions `
    -culture en-US -d 'Version=0.0.1' -d 'DisplayVersion=0.0.1-metadata-test' `
    -d "BinDir=$stage" -d "IconPath=$(Join-Path $root $policy.icon)" `
    -d "DocsDir=$(Join-Path $stage 'docs')" -d "FontsDir=$(Join-Path $stage 'fonts')" -d "ModelsDir=$(Join-Path $stage 'models')" `
    -d "AppNoticesDir=$(Join-Path $stage 'notices')" -d 'HasCraftFontLicences=1' -d 'HasCli=1' `
    -d "BannerBmp=$(Join-Path $stage 'banner.bmp')" -d "DialogBmp=$(Join-Path $stage 'dialog.bmp')" `
    -d "UiBannerBmp=$(Join-Path $stage 'banner.bmp')" -d "UiDialogBmp=$(Join-Path $stage 'dialog.bmp')" `
    -d "LicenseRtf=$(Join-Path $stage 'licence.rtf')" -o $msi @($policy.localization | ForEach-Object { '-loc'; Join-Path $PSScriptRoot $_ })
  if ($LASTEXITCODE -ne 0) { throw "WiX validation failed for $arch (exit $LASTEXITCODE)." }
  $shell = (Get-Process -Id $PID).Path
  & $shell -NoProfile -ExecutionPolicy Bypass -File $checker -MsiPath $msi
  if ($LASTEXITCODE -ne 0) { throw "Compiled installer policy failed for $arch (exit $LASTEXITCODE)." }
  # Copies of the package with one added or changed row. The check must refuse each copy with the message of the rule that it breaks.
  foreach ($case in $refusals) {
    $copy = Join-Path $stage "$($policy.id)-REFUSED-$($case.name)-NOT-INSTALLABLE.msi"
    Copy-Item -LiteralPath $msi -Destination $copy -Force
    Add-PackageRow $copy $case.table $case.insert
    # The command prints the message itself: the error display of PowerShell breaks long lines.
    $command = "try { & '$($checker.Replace("'", "''"))' -MsiPath '$($copy.Replace("'", "''"))' } catch { 'REFUSED ' + `$_.Exception.Message }"
    $answer = @(& $shell -NoProfile -ExecutionPolicy Bypass -Command $command) -join "`n"
    if (-not $answer.Contains("REFUSED $($case.message)")) { throw "The policy check must refuse the case '$($case.name)' for $arch, and it answered: $answer" }
  }
  Write-Output "PASS $arch metadata-only package. This is not an executable installer."
}
