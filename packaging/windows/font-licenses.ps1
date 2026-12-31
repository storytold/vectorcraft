# The license files in the Windows packages: the fonts' and the others that NOTICE names. Dot-sourced
# by package.ps1 and nightly.ps1; packaging/env.sh does the same for the other packages.

# The repository paths of the license files that NOTICE names, except the fonts' ones. A missing or
# empty file is an error. packaging/env.sh has the same list.
function Get-NoticeLicenses([string] $RepositoryRoot) {
  $folder = Join-Path $RepositoryRoot 'licenses'
  $paths = @(Get-ChildItem -LiteralPath $folder -File -Recurse -Name -ErrorAction Stop | Sort-Object |
      ForEach-Object { 'licenses/' + $_.Replace('\', '/') })
  if ($paths.Count -eq 0) { throw "$folder has no files" }
  foreach ($path in $paths + @('assets/icons/LICENSE-lucide.txt', 'docs/brand/LICENSE-brand.txt')) {
    $license = Get-Item -LiteralPath (Join-Path $RepositoryRoot $path) -ErrorAction SilentlyContinue
    if ($license -isnot [IO.FileInfo] -or $license.Length -eq 0) { throw "the license file $path is missing or empty" }
    $path
  }
}

# Copy the license files that NOTICE names into $Destination, at the same paths.
function Copy-NoticeLicenses([string] $RepositoryRoot, [string] $Destination) {
  foreach ($path in @(Get-NoticeLicenses $RepositoryRoot)) {
    $target = Join-Path $Destination $path
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $target) | Out-Null
    Copy-Item -LiteralPath (Join-Path $RepositoryRoot $path) -Destination $target
  }
}

# Append the license files that NOTICE names to the NOTICE copy $Notice, each under its path.
function Add-NoticeLicenses([string] $RepositoryRoot, [string] $Notice) {
  $target = (Resolve-Path -LiteralPath $Notice).ProviderPath
  $paths = @(Get-NoticeLicenses $RepositoryRoot)
  $output = [IO.File]::Open($target, [IO.FileMode]::Append)
  try {
    foreach ($path in $paths) {
      $license = (Resolve-Path -LiteralPath (Join-Path $RepositoryRoot $path)).ProviderPath
      foreach ($bytes in [Text.Encoding]::UTF8.GetBytes("`n===== $path =====`n`n"), [IO.File]::ReadAllBytes($license)) {
        $output.Write($bytes, 0, $bytes.Length)
      }
    }
  } finally { $output.Dispose() }
}

# Copy the license of each assets/fonts family to "$Prefix<family>.txt". A face without a license is an error.
function Copy-BundledFontLicenses([string] $RepositoryRoot, [string] $Prefix) {
  $folder = Join-Path $RepositoryRoot 'assets\fonts'
  if (-not (Test-Path -LiteralPath $folder -PathType Container)) { return }
  foreach ($font in Get-ChildItem -LiteralPath $folder -File | Where-Object { $_.Extension -match '^\.[ot]t[fc]$' }) {
    $family = ($font.BaseName -split '-')[0]
    $license = Get-Item -LiteralPath (Join-Path $folder "OFL-$family.txt") -ErrorAction SilentlyContinue
    if ($license -isnot [IO.FileInfo] -or $license.Length -eq 0) { throw "$($font.Name) has no license (assets/fonts/OFL-$family.txt)" }
    Copy-Item -LiteralPath $license.FullName -Destination "$Prefix$family.txt"
  }
}

# Copy the license of each family folder in a craft-fonts `fonts` folder to OFL-<family folder>.txt.
# A folder with a font and no license is an error.
function Copy-CraftFontLicenses([string] $Fonts, [string] $Destination) {
  foreach ($family in Get-ChildItem -LiteralPath $Fonts -Directory) {
    $license = Get-Item -LiteralPath (Join-Path $family.FullName 'OFL.txt') -ErrorAction SilentlyContinue
    if ($license -is [IO.FileInfo] -and $license.Length -gt 0) {
      Copy-Item -LiteralPath $license.FullName -Destination (Join-Path $Destination "OFL-$($family.Name).txt")
    }
    elseif (Get-ChildItem -LiteralPath $family.FullName -File -Recurse | Where-Object { $_.Extension -match '^\.[ot]t[fc]$' }) {
      throw "$($family.FullName) has no license (OFL.txt)"
    }
  }
}
