$ErrorActionPreference = 'Stop'
$upstream = [IO.File]::ReadAllText((Resolve-Path -LiteralPath 'fixture/.github/qa/windows-postscript-capture.ps1'))
$kitStart = $upstream.IndexOf('$kit = Get-Item')
$kitEnd = $upstream.IndexOf('Start-Service Spooler')
if ($kitStart -lt 0 -or $kitEnd -le $kitStart) { throw 'The verified queue fixture preamble changed.' }
$native = $upstream.Remove($kitStart, $kitEnd - $kitStart).Replace('Craft PS capture', 'Craft QA options')
$cases = 'foreach ($case in ''baseline'', ''range'') {'
$replacement = @'
try {
            Set-PrintConfiguration -PrinterName $queue -Color:$false -ErrorAction Stop
            Get-PrintConfiguration -PrinterName $queue | Select-Object Color, PaperSize | ConvertTo-Json |
                Set-Content -LiteralPath (Join-Path $folder.FullName 'queue-monochrome.json')
        } catch {
            $_ | Out-String | Set-Content -LiteralPath (Join-Path $folder.FullName 'queue-monochrome-unavailable.txt')
        }
        foreach ($case in 'monochrome', 'color') {
'@
$beginCall = $native.IndexOf('& $kit.FullName submit')
if (!$native.Contains($cases) -or $beginCall -lt 0) { throw 'The verified submission fixture changed.' }
$endCall = $native.IndexOf('Capture-File $port $queue', $beginCall)
if ($endCall -le $beginCall) { throw 'The verified capture call changed.' }
$appCall = @'
$env:VECTORCRAFT_CAPTURE_QUEUE = $queue
            $env:VECTORCRAFT_CAPTURE_CASE = $case
            $env:VECTORCRAFT_CAPTURE_REPORT = $folder.FullName
            $stdOut = Join-Path $folder.FullName "$case-stdout.txt"
            $stdErr = Join-Path $folder.FullName "$case-stderr.txt"
            $child = Start-Process -FilePath $exe -ArgumentList '--qa-vector-print-job-options' -WindowStyle Hidden -Wait -PassThru -RedirectStandardOutput $stdOut -RedirectStandardError $stdErr
            if ($child.ExitCode -ne 0) { throw "VectorCraft failed for $case (exit $($child.ExitCode)): $(Get-Content -Raw -LiteralPath $stdErr)" }
            $reply = Get-Content -Raw -LiteralPath (Join-Path $folder.FullName "$case.json") | ConvertFrom-Json
            if ($reply.outcome -eq 'refused') {
                if ($case -ne 'monochrome' -or (Test-Path -LiteralPath $port) -or (Get-PrintJob -PrinterName $queue)) {
                    throw 'Expected a monochrome refusal before anything reached the queue.'
                }
                continue
            }

'@
$native = $native.Remove($beginCall, $endCall - $beginCall).Insert($beginCall, $appCall).Replace($cases, $replacement)
$exe = [IO.Path]::Combine($env:CARGO_TARGET_DIR, 'debug', 'vectorcraft.exe')
if (!(Test-Path -LiteralPath $exe -PathType Leaf)) { throw "The captured app executable is missing at $exe" }
$file = Join-Path $env:RUNNER_TEMP 'vectorcraft-explicit-job-options.ps1'
[IO.File]::WriteAllText($file, $native)
& $file
