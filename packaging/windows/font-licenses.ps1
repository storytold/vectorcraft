# The fonts' license files in the Windows packages. Dot-sourced by package.ps1 and nightly.ps1;
# packaging/env.sh does the same for the other packages.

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
