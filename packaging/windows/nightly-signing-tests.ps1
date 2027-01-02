param(
  [Parameter(Mandatory=$true)][string] $FixtureRoot,
  [string] $PackagingRoot = $PSScriptRoot,
  [switch] $PhaseGuardOnly
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PackagingRoot 'nightly.ps1') -FunctionsOnly
$sign = Join-Path $PackagingRoot 'sign.ps1'
$names = @('WINDOWS_CERTIFICATE','WINDOWS_CERTIFICATE_PASSWORD','AZURE_TENANT_ID','AZURE_CLIENT_ID','AZURE_CLIENT_SECRET','AZURE_SIGNING_ENDPOINT','AZURE_SIGNING_ACCOUNT','AZURE_CERT_PROFILE')
function Clear-SigningFixtures { foreach ($name in $names) { [Environment]::SetEnvironmentVariable($name, $null) } }
function Assert-Policy([bool] $Value, [string] $Message) { if (-not $Value) { throw $Message } }
function Invoke-Refusal([scriptblock] $Operation, [string] $Message) {
  $errorText = ''
  try { & $Operation | Out-Null } catch { $errorText = $_.Exception.Message }
  Assert-Policy ($errorText.Contains($Message)) "expected refusal: $Message; got: $errorText"
}
function global:cargo { $global:SigningFixtureCargoCalls++; throw 'FIXTURE_COMPILER_BOUNDARY' }
function global:Invoke-WebRequest { throw 'fixture must not perform signing downloads' }
$global:SigningFixtureCargoCalls = 0
if (-not [IO.Path]::IsPathRooted($FixtureRoot)) { throw 'use an owned absolute FixtureRoot' }
$root = Join-Path $FixtureRoot ('signing-policy-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $root | Out-Null
# The producer checks the prepared identity against the checked-out commit and the original run's
# date (`nightly.ps1` Assert-NightlySource) before it reaches Cargo, so the fixture names both. A
# made-up commit like `aaaa…` fails that check first, and the boundary case never runs.
$repo = (Resolve-Path (Join-Path $PackagingRoot '..\..')).Path
$head = "$(git -C $repo rev-parse HEAD)".Trim()
if ($LASTEXITCODE -ne 0 -or $head -cnotmatch '^[0-9a-f]{40}$') { throw 'the signing suite needs the checked-out commit' }
$stamp = '20261124'
$date = "$($stamp.Substring(0, 4))-$($stamp.Substring(4, 2))-$($stamp.Substring(6, 2))"
$version = "0.24.1-nightly.$stamp.12345.1.g$($head.Substring(0, 12))"
$env:VECTORCRAFT_VERSION = $version
$env:VECTORCRAFT_BUILD_SHA = $head
$env:VECTORCRAFT_BUILD_DATE = $date
function Invoke-Build([switch] $BuildOnly) {
  $arguments = @{Arch='x64';Version=$version;Target='x86_64-pc-windows-msvc';TargetDir=$root;Dist=(Join-Path $root 'dist')}
  if ($BuildOnly) { $arguments.BuildOnly = $true }
  & (Join-Path $PackagingRoot 'nightly.ps1') @arguments
}
try {
  Clear-SigningFixtures
  Invoke-Refusal { Invoke-Build } 'requires -BuildOnly'
  Assert-Policy ($global:SigningFixtureCargoCalls -eq 0) 'default mode invoked Cargo'
  Write-Output 'PASS: explicit-build-phase-required'
  if ($PhaseGuardOnly) { return }

  foreach ($name in @('WINDOWS_CERTIFICATE','WINDOWS_CERTIFICATE_PASSWORD','AZURE_CLIENT_SECRET')) {
    Clear-SigningFixtures
    [Environment]::SetEnvironmentVariable($name, 'generated-fixture-not-a-secret')
    Invoke-Refusal { Invoke-Build -BuildOnly } 'Compilation must not receive signing credentials'
    Assert-Policy ($global:SigningFixtureCargoCalls -eq 0) 'key-bearing compilation reached Cargo'
  }
  Write-Output 'PASS: credentials-rejected-before-compilation'

  Clear-SigningFixtures
  Invoke-Refusal { Invoke-Build -BuildOnly } 'FIXTURE_COMPILER_BOUNDARY'
  Assert-Policy ($global:SigningFixtureCargoCalls -eq 1) 'clean compilation did not reach the mocked compiler boundary'
  Assert-Policy (-not (Test-Path (Join-Path $root 'dist'))) 'mocked compilation produced an artifact'
  Write-Output 'PASS: secret-free-build-reaches-only-mocked-boundary'

  Clear-SigningFixtures
  Invoke-Refusal { & $sign -Required -CheckOnly } 'Nightly signing is required'
  $env:AZURE_CLIENT_SECRET = 'generated-partial-fixture'
  Invoke-Refusal { & $sign -Required -CheckOnly } 'Nightly signing is required'
  Write-Output 'PASS: required-signer-refuses-missing-and-partial-configuration'

  Clear-SigningFixtures
  $env:WINDOWS_CERTIFICATE = 'generated-presence-fixture-not-a-certificate'
  & $sign -Required -CheckOnly
  Clear-SigningFixtures
  foreach ($name in $names | Where-Object { $_.StartsWith('AZURE_') }) { [Environment]::SetEnvironmentVariable($name, 'generated-presence-fixture') }
  & $sign -Required -CheckOnly
  Clear-SigningFixtures
  Write-Output 'PASS: supported-configuration-presence-without-signing'

  # The unsigned message is captured here, so it does not become an annotation of this job.
  $optInFile = Join-Path $root 'opt-in-sentinel.exe'
  [IO.File]::WriteAllText($optInFile, 'generated sentinel, not a real executable')
  $savedActions = $env:GITHUB_ACTIONS
  try {
    $env:GITHUB_ACTIONS = 'true'
    $env:CRAFT_ALLOW_UNSIGNED = $null
    $default = (& $sign $optInFile) -join "`n"
    Assert-Policy ($default.Contains('::warning::Windows signing secrets not set')) "unsigned output without the opt-in must warn; got: $default"
    $env:CRAFT_ALLOW_UNSIGNED = '1'
    $optedIn = (& $sign $optInFile) -join "`n"
    Assert-Policy ($optedIn.Contains('::notice::Windows signing secrets not set')) "opted-in unsigned output must be a notice; got: $optedIn"
    Assert-Policy (-not $optedIn.Contains('::warning::')) "opted-in unsigned output must not warn; got: $optedIn"
    foreach ($value in @('true', '0', 'yes')) {
      $env:CRAFT_ALLOW_UNSIGNED = $value
      Invoke-Refusal { & $sign $optInFile } 'CRAFT_ALLOW_UNSIGNED must be 1 or unset'
    }
  } finally {
    $env:CRAFT_ALLOW_UNSIGNED = $null
    $env:GITHUB_ACTIONS = $savedActions
  }
  Write-Output 'PASS: opted-in-unsigned-output-is-a-notice'

  # Load the policy function without signing. These objects are not crypto evidence.
  . $sign -CheckOnly
  foreach ($value in @($null, [pscustomobject]@{Status='NotSigned';SignerCertificate='fixture'}, [pscustomobject]@{Status='HashMismatch';SignerCertificate='fixture'}, [pscustomobject]@{Status='Valid';SignerCertificate=$null})) {
    Invoke-Refusal { Assert-AuthenticodeSignature $value } 'valid Authenticode signature'
  }
  Assert-AuthenticodeSignature ([pscustomobject]@{Status='Valid';SignerCertificate='generated-public-certificate-placeholder'})
  Write-Output 'PASS: required-signature-policy-rejects-invalid-or-missing-signer'

  $file = Join-Path $root 'owned-sentinel.exe'
  [IO.File]::WriteAllText($file, 'generated sentinel, not a real executable')
  $before = (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash
  # With GITHUB_ACTIONS set, sign.ps1 prints its unsigned-files warning as a workflow annotation.
  # The test clears it for this call, reads the warning from the warning stream and restores it.
  $actions = $env:GITHUB_ACTIONS
  $env:GITHUB_ACTIONS = $null
  try { $signOutput = @(& $sign -Files $file 3>&1) } finally { $env:GITHUB_ACTIONS = $actions }
  $warnings = @($signOutput | Where-Object { $_ -is [Management.Automation.WarningRecord] })
  Assert-Policy ($warnings.Count -eq 1 -and $warnings[0].Message.Contains('Windows signing secrets not set')) 'optional stable policy did not warn about unsigned files'
  Assert-Policy (-not ($signOutput | Where-Object { "$_".StartsWith('::') })) 'optional stable policy printed a workflow command'
  Assert-Policy ((Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash -ceq $before) 'optional stable policy changed unsigned bytes'
  Write-Output 'PASS: stable-optional-policy-preserves-owned-bytes'
} finally {
  Clear-SigningFixtures
  Remove-Item -LiteralPath $root -Recurse -Force
}
