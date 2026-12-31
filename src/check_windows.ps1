param(
    [Parameter(Mandatory)][string]$Ae,
    [Parameter(Mandatory)][string]$Forge,
    [Parameter(Mandatory)][string]$Editor,
    [Parameter(Mandatory)][string]$Version
)
$ErrorActionPreference = 'Stop'
foreach ($program in @{ ae = $Ae; forge = $Forge }.GetEnumerator()) {
    $reported = & $program.Value --version | Out-String
    if ($reported.Trim() -ne "$($program.Key) $Version") { throw "$($program.Key) reports '$reported', expected '$($program.Key) $Version'" }
}

$reader = [IO.BinaryReader]::new([IO.File]::OpenRead((Resolve-Path $Editor)))
try {
    $null = $reader.BaseStream.Seek(0x3c, 'Begin')
    $null = $reader.BaseStream.Seek($reader.ReadUInt32() + 96, 'Begin')
    $stack = $reader.ReadUInt64()
} finally {
    $reader.Dispose()
}
if ($stack -lt 16MB) { throw "the Editor reserves $stack bytes of main thread stack, expected at least $(16MB)" }

$key = [Security.Cryptography.ECDsa]::Create([Security.Cryptography.ECCurve+NamedCurves]::nistP256)
$request = [Security.Cryptography.X509Certificates.CertificateRequest]::new('CN=unpaired', $key, 'SHA256')
$created = $request.CreateSelfSigned([DateTimeOffset]::UtcNow.AddDays(-1), [DateTimeOffset]::UtcNow.AddDays(1))
$unpaired = [Security.Cryptography.X509Certificates.X509Certificate2]::new($created.Export('Pfx'))

$data = Join-Path ([IO.Path]::GetTempPath()) ([Guid]::NewGuid())
$log = "$data-forge.txt"
$listening = Join-Path $data 'listening.json'
New-Item -ItemType Directory $data | Out-Null
$process = Start-Process $Forge -ArgumentList '--data', "`"$data`"", '--listen', '127.0.0.1:0', '--log', "`"$log`"" -PassThru
$null = $process.Handle
try {
    $address = $null
    $deadline = [DateTime]::UtcNow.AddSeconds(60)
    while (-not $process.HasExited -and -not $address -and [DateTime]::UtcNow -lt $deadline) {
        Start-Sleep -Milliseconds 200
        if (Test-Path $listening) { $address = (Get-Content $listening -Raw | ConvertFrom-Json).address }
    }
    if ($process.HasExited) { throw "Forge exited with $($process.ExitCode) before it listened: $(Get-Content $log -Raw)" }
    if (-not $address) { throw "Forge did not start listening: $(Get-Content $log -Raw)" }
    $answer = Invoke-WebRequest "https://$address/state" -Certificate $unpaired -SkipCertificateCheck -SkipHttpErrorCheck -TimeoutSec 30
    if ($answer.StatusCode -ne 401) { throw "Forge answered $($answer.StatusCode) to an unpaired device, expected 401: $(Get-Content $log -Raw)" }
} finally {
    Set-Content (Join-Path $data 'forge.stop') $process.Id -NoNewline
    $stopped = $process.WaitForExit(30000)
    if (-not $stopped) { $process.Kill() }
}
if (-not $stopped) { throw "Forge did not stop: $(Get-Content $log -Raw)" }
if ($process.ExitCode -ne 0) { throw "Forge stopped with $($process.ExitCode): $(Get-Content $log -Raw)" }

$data = Join-Path ([IO.Path]::GetTempPath()) ([Guid]::NewGuid())
$errors = "$data-errors.txt"
New-Item -ItemType Directory $data | Out-Null
$env:ARTISAN_EDITOR_DATA = $data
$env:ARTISAN_AQUA_FIXTURE_DIR = $data
$env:ARTISAN_AQUA_WIDTH = '1100'
$env:ARTISAN_AQUA_HEIGHT = '760'
$process = Start-Process $Editor -ArgumentList '--source-encoded' -PassThru -RedirectStandardError $errors
$null = $process.Handle
$deadline = [DateTime]::UtcNow.AddSeconds(60)
while (-not $process.HasExited -and $process.MainWindowHandle -eq 0 -and [DateTime]::UtcNow -lt $deadline) {
    Start-Sleep -Milliseconds 200
    $process.Refresh()
}
if ($process.HasExited) { throw "the Editor exited with $($process.ExitCode) before it opened: $(Get-Content $errors -Raw)" }
if ($process.MainWindowHandle -eq 0) { $process.Kill(); throw "the Editor opened no window: $(Get-Content $errors -Raw)" }
$crashed = $process.WaitForExit(5000)
if ($crashed) { throw "the Editor exited with $($process.ExitCode) after it opened: $(Get-Content $errors -Raw)" }
$null = $process.CloseMainWindow()
if (-not $process.WaitForExit(30000)) { $process.Kill(); throw 'the Editor did not close' }
$failures = Get-Content $errors -Raw
if ($process.ExitCode -ne 0 -or $failures) { throw "the Editor closed with $($process.ExitCode): $failures" }
"ae, Forge and the Editor $Version run on Windows"
