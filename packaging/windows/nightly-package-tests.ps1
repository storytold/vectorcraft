param([Parameter(Mandatory=$true)][string] $FixtureRoot)
. (Join-Path $PSScriptRoot 'nightly.ps1') -FunctionsOnly
function Assert([bool] $Value, [string] $Message) { if (-not $Value) { throw $Message } }
$spec = Get-NightlyArchiveSpec '0.24.1-nightly.20261124.17.1.gabcdef012345' 'x64'
Assert ($spec.Archive -eq 'vectorcraft-0.24.1-nightly.20261124.17.1.gabcdef012345-windows-x86_64-nightly.zip') 'wrong nightly artifact name'
Assert ($spec.Executables.Count -eq 1 -and $spec.Executables[0] -eq 'vectorcraft.exe') 'nightly must not ship the unqualified CLI'
Assert ($spec.AppId -eq 'ai.storyteller.vectorcraft.nightly-v1') 'nightly identity is not distinct'
foreach ($arch in @('x86', 'arm64')) {
  $refused = $false
  try { Get-NightlyArchiveSpec '0.24.1' $arch | Out-Null } catch { $refused = $true }
  Assert $refused 'unsupported target was accepted'
}
foreach ($bad in @('', '0.24.1', '../other', '0.24.1/elsewhere')) {
  $refused = $false
  try { Get-NightlyArchiveSpec $bad 'x64' | Out-Null } catch { $refused = $true }
  Assert $refused 'unsafe artifact version was accepted'
}
Assert-NightlyFlavor 'VectorCraft Nightly' 'VectorCraft 0.24.1-nightly.20261124.17.1.gabcdef012345 (nightly-v1)' '0.24.1-nightly.20261124.17.1.gabcdef012345'
foreach ($pair in @(@('VectorCraft', 'VectorCraft 0.24.1 (nightly-v1)'), @('VectorCraft Nightly', 'VectorCraft 0.24.1'))) {
  $refused = $false
  try { Assert-NightlyFlavor $pair[0] $pair[1] '0.24.1-nightly.20261124.17.1.gabcdef012345' } catch { $refused = $true }
  Assert $refused 'stable or mismatched build flavor was accepted'
}
$sha = 'abcdef0123456789abcdef0123456789abcdef01'
$good = '0.24.1-nightly.20261124.17.1.gabcdef012345'
Assert-NightlySource $good $sha '2026-11-24' $sha ''
$cases = @(
  @('missing commit', $good, '', '2026-11-24', $sha, ''),
  @('short commit', $good, 'abcdef012345', '2026-11-24', $sha, ''),
  @('uppercase commit', $good, $sha.ToUpper(), '2026-11-24', $sha.ToUpper(), ''),
  @('version names another commit', '0.24.1-nightly.20261124.17.1.g000000000000', $sha, '2026-11-24', $sha, ''),
  @('missing date', $good, $sha, '', $sha, ''),
  @('date differs from version', $good, $sha, '2026-11-25', $sha, ''),
  @('other commit checked out', $good, $sha, '2026-11-24', ('0' * 40), ''),
  @('dirty tree', $good, $sha, '2026-11-24', $sha, ' M apps/vectorcraft/src/main.rs')
)
foreach ($case in $cases) {
  $refused = $false
  try { Assert-NightlySource $case[1] $case[2] $case[3] $case[4] $case[5] } catch { $refused = $true }
  Assert $refused "source identity accepted: $($case[0])"
}
Write-Output 'nightly packaging spec, target/version refusal, source identity and flavor-binding tests passed'

# Exercise the SAME production notice copier with the real repository layout, then inspect a ZIP.
if (-not $FixtureRoot -or -not [IO.Path]::IsPathRooted($FixtureRoot)) { throw 'supply an owned absolute -FixtureRoot for the notices/ZIP regression' }
$testRoot = Join-Path $FixtureRoot ("nightly-notices-" + [Guid]::NewGuid().ToString('N'))
try {
  $repo = Join-Path $testRoot 'app'
  $fontRepo = Join-Path $testRoot 'craft-fonts'
  $family = Join-Path $fontRepo 'fonts\ExampleFamily'
  $stage = Join-Path $testRoot 'stage'
  New-Item -ItemType Directory -Force -Path $repo, $family, $stage | Out-Null
  $rootNames = @('README.md', 'LICENSE', 'LICENSE-MIT', 'LICENSE-APACHE', 'NOTICE', 'ATTRIBUTION.md', 'ASSETS.md')
  foreach ($name in $rootNames) { Set-Content -LiteralPath (Join-Path $repo $name) -Value "root-notice-$name" }
  Set-Content -LiteralPath (Join-Path $family 'OFL.txt') -Value 'font-notice-example'
  # A face of the repository and a craft-fonts family with the same name.
  $assets = Join-Path $repo 'assets\fonts'
  New-Item -ItemType Directory -Force -Path $assets | Out-Null
  Set-Content -LiteralPath (Join-Path $assets 'ExampleFamily-Regular.ttf') -Value 'face'
  Set-Content -LiteralPath (Join-Path $assets 'OFL-ExampleFamily.txt') -Value 'bundled-notice-example'
  # The flat archive has the texts of these files at the end of NOTICE.
  $noticeLicenses = @('licenses/example/LICENSE', 'assets/icons/LICENSE-lucide.txt', 'docs/brand/LICENSE-brand.txt')
  foreach ($path in $noticeLicenses) {
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent (Join-Path $repo $path)) | Out-Null
    Set-Content -LiteralPath (Join-Path $repo $path) -Value "text-of-$path"
  }
  Copy-NightlyNotices $repo $fontRepo $stage
  $lines = @(Get-Content -LiteralPath (Join-Path $stage 'NOTICE'))
  Assert ($lines[0] -ceq 'root-notice-NOTICE') 'the nightly NOTICE does not start with the repository text'
  foreach ($path in $noticeLicenses) {
    $header = [Array]::IndexOf($lines, "===== $path =====")
    Assert ($header -gt 0 -and $lines[$header + 2] -ceq "text-of-$path") "the nightly NOTICE has no text of $path"
  }
  foreach ($name in @($rootNames) + @('OFL-ExampleFamily.txt', 'OFL-bundled-ExampleFamily.txt')) {
    Assert (Test-Path -LiteralPath (Join-Path $stage $name)) "missing staged notice $name"
  }
  Assert ((Get-Content -LiteralPath (Join-Path $stage 'OFL-bundled-ExampleFamily.txt')) -ceq 'bundled-notice-example') 'wrong license of the repository face'
  # Both font sources require a nonempty license.
  $refusedStage = Join-Path $testRoot 'refused'
  New-Item -ItemType Directory -Force -Path $refusedStage | Out-Null
  $unlicensedFamily = Join-Path $fontRepo 'fonts\Unlicensed'
  foreach ($pair in @(
    @((Join-Path $assets 'Unlicensed-Regular.ttf'), (Join-Path $assets 'OFL-Unlicensed.txt')),
    @((Join-Path $unlicensedFamily 'Unlicensed-Regular.otf'), (Join-Path $unlicensedFamily 'OFL.txt')),
    @((Join-Path $unlicensedFamily 'static\Unlicensed-Regular.otf'), (Join-Path $unlicensedFamily 'OFL.txt'))
  )) {
    $font, $license = $pair
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $font) | Out-Null
    Set-Content -LiteralPath $font -Value 'face'
    $message = ''
    try { Copy-NightlyNotices $repo $fontRepo $refusedStage } catch { $message = "$_" }
    Assert ($message.Contains('has no license')) "a font without a license was accepted: $font"
    [IO.File]::WriteAllBytes($license, [byte[]]@())
    $message = ''
    try { Copy-NightlyNotices $repo $fontRepo $refusedStage } catch { $message = "$_" }
    Assert ($message.Contains('has no license')) "a font with an empty license was accepted: $font"
    Remove-Item -LiteralPath $font, $license
  }
  Remove-Item -LiteralPath $unlicensedFamily -Recurse
  $message = ''
  try { Copy-NightlyNotices $repo $testRoot $refusedStage } catch { $message = "$_" }
  Assert ($message.Contains('CRAFT_FONTS_DIR has no fonts directory')) 'a font repository without a fonts directory was accepted'
  Remove-Item -LiteralPath (Join-Path $repo 'licenses\example\LICENSE')
  $message = ''
  try { Copy-NightlyNotices $repo $fontRepo $refusedStage } catch { $message = "$_" }
  Assert ($message.Contains('licenses has no files')) 'an empty licenses folder was accepted'
  Set-Content -LiteralPath (Join-Path $repo 'licenses\example\LICENSE') -Value 'license'
  $lucide = Join-Path $repo 'assets\icons\LICENSE-lucide.txt'
  foreach ($break in @({ [IO.File]::WriteAllBytes($lucide, [byte[]]@()) }, { Remove-Item -LiteralPath $lucide })) {
    & $break
    $message = ''
    try { Copy-NightlyNotices $repo $fontRepo $refusedStage } catch { $message = "$_" }
    Assert ($message.Contains('LICENSE-lucide.txt is missing or empty')) 'an empty or missing license file was accepted'
  }
  # The stable packages: each license file that the repository's NOTICE names is at that path.
  $sourceRoot = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
  $docs = Join-Path $testRoot 'docs'
  New-Item -ItemType Directory -Force -Path (Join-Path $docs 'assets\fonts') | Out-Null
  Copy-NoticeLicenses $sourceRoot $docs
  Copy-BundledFontLicenses $sourceRoot (Join-Path $docs 'assets\fonts\OFL-')
  $noticeText = [IO.File]::ReadAllText((Join-Path $sourceRoot 'NOTICE'))
  $named = @([regex]::Matches($noticeText, '(?<![\w./:-])(?:licenses/[\w./-]+|(?:[\w.-]+/)+(?:LICENSE|OFL)-[\w.-]+)') | ForEach-Object { $_.Value.TrimEnd('.') })
  foreach ($path in @('licenses/craft-cdr/LICENSE-kaitai.txt', 'assets/icons/LICENSE-lucide.txt')) { Assert ($path -cin $named) "NOTICE does not name $path" }
  foreach ($path in $named) {
    $files = @($path)
    if ($path.EndsWith('/')) { $files = @(Get-ChildItem -LiteralPath (Join-Path $sourceRoot $path) -File -Recurse -Name | ForEach-Object { "$path$_" }) }
    Assert ($files.Count -gt 0) "NOTICE names an empty folder: $path"
    foreach ($file in $files) { Assert (Test-Path -LiteralPath (Join-Path $docs $file) -PathType Leaf) "the package has no $file" }
  }
  $zip = Join-Path $testRoot 'notices.zip'
  Compress-Archive -Path (Join-Path $stage '*') -DestinationPath $zip
  $archive = [IO.Compression.ZipFile]::OpenRead($zip)
  try {
    $names = @($archive.Entries | ForEach-Object { $_.FullName })
    foreach ($name in @($rootNames) + @('OFL-ExampleFamily.txt', 'OFL-bundled-ExampleFamily.txt')) { Assert ($name -in $names) "missing archived notice $name" }
    foreach ($forbidden in @('portable.txt', 'vectorcraft-cli.exe')) { Assert ($forbidden -notin $names) "unexpected payload $forbidden" }
    $entry = $archive.GetEntry('OFL-ExampleFamily.txt')
    $reader = [IO.StreamReader]::new($entry.Open())
    try { Assert ($reader.ReadToEnd().Contains('font-notice-example')) 'wrong font license bytes in ZIP' } finally { $reader.Dispose() }
  } finally { $archive.Dispose() }
} finally {
  if (Test-Path -LiteralPath $testRoot) { Remove-Item -LiteralPath $testRoot -Recurse -Force }
}
Write-Output 'nightly mock-repository root and font notices are present in stage and ZIP'

# The source state comes from git itself: the checked-out commit, then a dirty tree.
$gitRoot = Join-Path $FixtureRoot ("nightly-source-" + [Guid]::NewGuid().ToString('N'))
try {
  New-Item -ItemType Directory -Force -Path $gitRoot | Out-Null
  git -C $gitRoot init -q; git -C $gitRoot -c user.name=fixture -c user.email=fixture@invalid commit -q --allow-empty -m fixture
  if ($LASTEXITCODE -ne 0) { throw 'cannot create the git fixture' }
  $head = (git -C $gitRoot rev-parse HEAD).Trim()
  $state = Get-NightlySourceState $gitRoot
  Assert ($state.Head -ceq $head -and -not $state.Status) 'clean checkout not reported as clean at HEAD'
  $version = '0.24.1-nightly.20261124.17.1.g' + $head.Substring(0, 12)
  Assert-NightlySource $version $head '2026-11-24' $state.Head $state.Status
  Set-Content -LiteralPath (Join-Path $gitRoot 'untracked.txt') -Value 'dirty'
  $state = Get-NightlySourceState $gitRoot
  $refused = $false
  try { Assert-NightlySource $version $head '2026-11-24' $state.Head $state.Status } catch { $refused = $true }
  Assert $refused 'a dirty checkout was accepted'
} finally {
  if (Test-Path -LiteralPath $gitRoot) { Remove-Item -LiteralPath $gitRoot -Recurse -Force }
}
Write-Output 'nightly source state is read from git and a dirty checkout is refused'

& (Join-Path $PSScriptRoot 'build-stage-tests.ps1') -FixtureRoot $FixtureRoot
