param(
    [string]$VectorCraftCli = 'vectorcraft-cli',
    [string]$Qpdf = 'qpdf'
)

$ErrorActionPreference = 'Stop'
$tempRoot = (Resolve-Path -LiteralPath ([IO.Path]::GetTempPath())).ProviderPath
$tempPath = Join-Path $tempRoot ([IO.Path]::GetRandomFileName())
$temp = New-Item -ItemType Directory -Path $tempPath
$previousNoPrefs = $env:VECTORCRAFT_NO_PREFS
$previousConfig = $env:VECTORCRAFT_CONFIG_DIR
try {
    $env:VECTORCRAFT_NO_PREFS = '1'
    $env:VECTORCRAFT_CONFIG_DIR = $temp.FullName
    $original = Join-Path $temp.FullName 'packaging.ai'
    $fixture = Join-Path $temp.FullName 'packaging-without-native.ai'
    $steps = @(@{
        command = 'document.save'
        params = @{
            path = $original
            format = 'ai'
            modified = $null
        }
    })
    ConvertTo-Json -InputObject $steps -Depth 5 -Compress |
        & $VectorCraftCli --safe-mode run --in (Join-Path $PSScriptRoot 'packaging.svg') --commands -
    if ($LASTEXITCODE -ne 0) { throw 'VectorCraft failed to generate the fixture.' }

    # Exercise opening the editing copy by removing VectorCraft's native document attachment.
    & $Qpdf '--remove-attachment=vectorcraft-editing.vectorcraft' --deterministic-id $original $fixture
    if ($LASTEXITCODE -ne 0) { throw 'QPDF failed to remove the native attachment.' }
    Move-Item -LiteralPath $fixture -Destination (Join-Path $PSScriptRoot 'packaging.ai') -Force
} finally {
    $env:VECTORCRAFT_NO_PREFS = $previousNoPrefs
    $env:VECTORCRAFT_CONFIG_DIR = $previousConfig
    $resolvedTemp = (Resolve-Path -LiteralPath $temp.FullName).ProviderPath
    if ($resolvedTemp -ceq $tempPath -and
        -not ((Get-Item -LiteralPath $resolvedTemp -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        Remove-Item -LiteralPath $resolvedTemp -Recurse -Force
    }
}
