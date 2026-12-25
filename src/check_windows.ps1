param(
    [Parameter(Mandatory)][string]$Ae,
    [Parameter(Mandatory)][string]$Editor,
    [Parameter(Mandatory)][string]$Version
)
$ErrorActionPreference = 'Stop'
$reported = & $Ae --version
if ($reported -ne $Version) { throw "ae reports '$reported', expected '$Version'" }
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
"$reported and the Editor run on Windows"
