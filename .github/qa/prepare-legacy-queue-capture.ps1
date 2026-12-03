$ErrorActionPreference = 'Stop'
$upstream = [IO.File]::ReadAllText((Resolve-Path -LiteralPath 'fixture/.github/qa/windows-postscript-capture.ps1'))
$kitStart = $upstream.IndexOf('$kit = Get-Item')
$kitEnd = $upstream.IndexOf('Start-Service Spooler')
if ($kitStart -lt 0 -or $kitEnd -le $kitStart) { throw 'The verified queue fixture preamble changed.' }
$native = $upstream.Remove($kitStart, $kitEnd - $kitStart)
$native = $native.Replace('Craft PS capture', 'Craft QA legacy')
$upstreamCases = 'foreach ($case in ''baseline'', ''range'') {'
$layoutCases = @'
foreach ($case in 'all-baseline', 'all-candidate', 'range-baseline', 'range-candidate', 'mono-baseline', 'mono-candidate') {
            if ($case -eq 'mono-baseline') {
                try {
                    Set-PrintConfiguration -PrinterName $queue -Color:$false -ErrorAction Stop
                    $configuration = Get-PrintConfiguration -PrinterName $queue
                    if ($configuration.Color -ne $false) { throw 'The driver did not retain the monochrome default.' }
                    $configuration | Select-Object Color, PaperSize | ConvertTo-Json |
                        Set-Content -LiteralPath (Join-Path $folder.FullName 'mono-configuration.json')
                } catch {
                    $_ | Out-String | Set-Content -LiteralPath (Join-Path $folder.FullName 'mono-unavailable.txt')
                    break
                }
            }
'@
if (!$native.Contains($upstreamCases)) { throw 'The verified queue fixture case list changed.' }
$native = $native.Replace($upstreamCases, $layoutCases)
$kitCall = '& $kit.FullName submit $case $queue | Tee-Object -FilePath (Join-Path $folder.FullName "$case-receipt.log")'
$appCall = @'
$env:VECTORCRAFT_CAPTURE_QUEUE = $queue
$env:VECTORCRAFT_CAPTURE_DRIVER = $model.Key
$env:VECTORCRAFT_CAPTURE_CASE = $case
$env:VECTORCRAFT_CAPTURE_REPORT = $folder.FullName
& $exe.FullName printing::legacy_queue_capture::capture_legacy_queue_through_the_vectorcraft_print_service --exact --ignored --nocapture 2>&1 |
    Tee-Object -FilePath (Join-Path $folder.FullName "$case-receipt.log")
if (!$LASTEXITCODE -and !(Select-String -LiteralPath (Join-Path $folder.FullName "$case-receipt.log") -SimpleMatch 'test result: ok. 1 passed')) {
    throw 'The exact app capture test did not run.'
}
'@
if (!$native.Contains($kitCall)) { throw 'The verified queue fixture submission changed.' }
$native = $native.Replace($kitCall, $appCall)
$file = Join-Path $env:RUNNER_TEMP 'vectorcraft-legacy-queue.ps1'
[IO.File]::WriteAllText($file, $native)
$exe = Get-Item -LiteralPath './vectorcraft-test-bin/vectorcraft-print-test.exe'
& $file
