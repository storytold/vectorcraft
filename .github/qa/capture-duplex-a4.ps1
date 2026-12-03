$ErrorActionPreference = 'Stop'
if ($env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $env:RUNNER_OS -ne 'Windows') {
    throw 'This capture requires a disposable GitHub-hosted Windows runner.'
}
$exe = [IO.Path]::Combine($env:CARGO_TARGET_DIR, 'debug', 'vectorcraft.exe')
if (!(Test-Path -LiteralPath $exe -PathType Leaf)) { throw "Missing application executable: $exe" }
$output = New-Item -ItemType Directory 'captured-duplex-a4'
$package = New-Item -ItemType Directory (Join-Path $env:RUNNER_TEMP 'konica-a4-duplex-package')
$cab = Join-Path $package.FullName 'kmmodel.cab'
# The same exact WHQL package examined in craft-libs #4958.
Invoke-WebRequest 'https://catalog.s.download.windowsupdate.com/d/msdownload/update/driver/drvs/2024/12/ee5c05ce-8868-4a0e-8057-f052afbc6450_8dd496baea495258d226709f6c31684c469baaf7.cab' -OutFile $cab
if ((Get-FileHash -LiteralPath $cab).Hash -ne '7823C2C01A7B51D887C2FA2C8CA7B66739580029B3E98D0B310326431D9C68DE') { throw 'CAB hash mismatch' }
expand.exe '-F:*' $cab $package.FullName
if ($LASTEXITCODE) { throw 'Could not expand the signed driver package' }
$catalog = Get-AuthenticodeSignature -LiteralPath (Join-Path $package.FullName 'kmmodel.cat')
$catalog | Select-Object Status,@{ Name = 'Signer'; Expression = { $_.SignerCertificate.Subject } } |
    ConvertTo-Json | Set-Content -LiteralPath (Join-Path $output.FullName 'signature.json')
if ($catalog.Status -ne 'Valid' -or $catalog.SignerCertificate.Subject -notmatch 'CN=Microsoft Windows Hardware Compatibility Publisher,') {
    throw 'Invalid WHQL catalog signature'
}
$model = 'KONICA MINOLTA A4 Multi Model PS-PPD Type 2'
$inf = Join-Path $package.FullName 'kmmodel.inf'
if (!(Select-String -LiteralPath $inf -Pattern $model -SimpleMatch -Quiet)) { throw 'Expected model absent from signed package' }
pnputil.exe /add-driver $inf
if ($LASTEXITCODE) { throw 'Could not stage the signed A4 model' }
$staged = @(Get-WindowsDriver -Online | Where-Object { [IO.Path]::GetFileName($_.OriginalFileName) -eq 'kmmodel.inf' -and $_.ProviderName -like '*KONICA*' })
if ($staged.Count -ne 1) { throw 'Expected exactly one installed Konica Minolta package' }
Start-Service Spooler
Add-PrinterDriver -Name $model -InfPath $staged[0].OriginalFileName
Get-PrinterDriver -Name $model | Select-Object Name,MajorVersion,Manufacturer,DataFile,InfPath |
    ConvertTo-Json | Set-Content -LiteralPath (Join-Path $output.FullName 'driver.json')

$queue = "Craft QA duplex A4 $env:GITHUB_RUN_ID-$env:GITHUB_RUN_ATTEMPT"
$port = Join-Path $output.FullName 'incoming.prn'
$env:VECTORCRAFT_CAPTURE_QUEUE = $queue
$env:VECTORCRAFT_CAPTURE_REPORT = $output.FullName

# Read both stored tickets and driver capabilities in Windows PowerShell, where System.Printing is available.
$readDefaults = @'
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Printing, ReachFramework
$name = $env:VECTORCRAFT_CAPTURE_QUEUE
$configuration = Get-PrintConfiguration -PrinterName $name
$server = [System.Printing.LocalPrintServer]::new()
$queue = $server.GetPrintQueue($name)
function Fingerprint($ticket) {
    if (!$ticket) { return $null }
    $stream = $ticket.GetXmlStream()
    $hash = [Security.Cryptography.SHA256]::Create()
    try { return [BitConverter]::ToString($hash.ComputeHash($stream)).Replace('-', '') }
    finally { $hash.Dispose(); $stream.Dispose() }
}
try {
    $queue.Refresh()
    [ordered]@{
        Color = $configuration.Color
        Collate = $configuration.Collate
        PaperSize = $configuration.PaperSize.ToString()
        DuplexingMode = $configuration.DuplexingMode.ToString()
        DefaultDuplex = [string]$queue.DefaultPrintTicket.Duplexing
        UserDuplex = [string]$queue.UserPrintTicket.Duplexing
        DefaultTicket = Fingerprint $queue.DefaultPrintTicket
        UserTicket = Fingerprint $queue.UserPrintTicket
        AdvertisedDuplex = @($queue.GetPrintCapabilities().DuplexingCapability | ForEach-Object { $_.ToString() } | Sort-Object)
    } | ConvertTo-Json -Compress
} finally {
    $queue.Dispose()
    $server.Dispose()
}
'@
$reader = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($readDefaults))
function Snapshot($name) {
    $result = powershell.exe -NoProfile -EncodedCommand $reader
    if ($LASTEXITCODE) { throw 'Could not read the A4 queue defaults' }
    $result | Set-Content -LiteralPath (Join-Path $output.FullName "$name.json")
    $result
}

$portAdded = $false
$queueAdded = $false
try {
    Add-PrinterPort -Name $port
    $portAdded = $true
    Add-Printer -Name $queue -PortName $port -DriverName $model
    $queueAdded = $true
    $installed = Get-Printer -Name $queue
    if ($installed.Shared -or $installed.PortName -ne $port -or $installed.DriverName -ne $model) {
        throw 'The printer is not exclusive to the private file port'
    }
    Set-PrintConfiguration -PrinterName $queue -PaperSize A4 -DuplexingMode TwoSidedLongEdge
    $before = Snapshot 'defaults-before'
    $settings = $before | ConvertFrom-Json
    if ($settings.PaperSize -ne 'A4' -or $settings.DuplexingMode -ne 'TwoSidedLongEdge' -or
        'TwoSidedLongEdge' -notin $settings.AdvertisedDuplex -or 'TwoSidedShortEdge' -notin $settings.AdvertisedDuplex) {
        throw 'The isolated A4 queue did not expose both duplex edges and retain its long-edge default'
    }
    foreach ($case in 'simplex', 'long-edge', 'short-edge') {
        if ((Test-Path -LiteralPath $port) -or (Get-PrintJob -PrinterName $queue)) { throw 'The private queue is not empty' }
        $env:VECTORCRAFT_CAPTURE_CASE = $case
        $stdOut = Join-Path $output.FullName "$case-stdout.txt"
        $stdErr = Join-Path $output.FullName "$case-stderr.txt"
        $child = Start-Process -FilePath $exe -ArgumentList '--qa-vector-print-duplex' -WindowStyle Hidden -Wait -PassThru -RedirectStandardOutput $stdOut -RedirectStandardError $stdErr
        if ($child.ExitCode -ne 0) { throw "VectorCraft failed for $case (exit $($child.ExitCode)): $(Get-Content -Raw -LiteralPath $stdErr)" }
        $reply = Get-Content -Raw -LiteralPath (Join-Path $output.FullName "$case.json") | ConvertFrom-Json
        if ($reply.outcome -eq 'refused') {
            if ((Test-Path -LiteralPath $port) -or (Get-PrintJob -PrinterName $queue)) { throw 'Queue activity after a claimed refusal' }
        } elseif ($reply.outcome -eq 'submitted') {
            $deadline = [DateTime]::UtcNow.AddSeconds(50)
            $capture = Join-Path $output.FullName "$case.prn"
            while ([DateTime]::UtcNow -lt $deadline) {
                if ((Test-Path -LiteralPath $port -PathType Leaf) -and !(Get-PrintJob -PrinterName $queue)) {
                    try {
                        $file = [IO.File]::Open($port, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::None)
                        try { $length = $file.Length } finally { $file.Dispose() }
                        if ($length -gt 0) { Move-Item -LiteralPath $port -Destination $capture; break }
                    } catch [IO.IOException] {}
                }
                Start-Sleep -Milliseconds 250
            }
            if (!(Test-Path -LiteralPath $capture)) { throw "No complete file arrived on the private port for $case" }
        } else {
            throw "Unexpected outcome for $($case): $($reply.message)"
        }
        if ((Snapshot "$case-defaults-after") -ne $before) { throw "Stored queue or user settings changed after $case" }
    }
} finally {
    if ($queueAdded) { Remove-Printer -Name $queue }
    if ($portAdded) {
        $localPort = Get-PrinterPort | Where-Object Name -eq $port
        if ($localPort) { Remove-PrinterPort -InputObject $localPort }
    }
    Remove-PrinterDriver -Name $model
}
