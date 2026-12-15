$ErrorActionPreference = "Stop"
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$connection = Get-NetTCPConnection -LocalPort $clientPort -RemotePort $serverPort -State Established |
    Where-Object { [Net.IPAddress]::IsLoopback([Net.IPAddress]::Parse($_.LocalAddress)) -and [Net.IPAddress]::IsLoopback([Net.IPAddress]::Parse($_.RemoteAddress)) }
if (@($connection).Count -ne 1) { return }
$program = (Get-Process -Id $connection.OwningProcess).Path
if (!$program) { return }
$info = [Diagnostics.FileVersionInfo]::GetVersionInfo($program)
$product = $info.ProductName
if (!$product) { $product = $info.FileDescription }
if (!$product) { return }
$computer = $env:COMPUTERNAME
if (!$computer) { $computer = [Environment]::MachineName }
$metadata = @{ product = $product; computer = $computer }
Add-Type -AssemblyName System.Drawing
$icon = [Drawing.Icon]::ExtractAssociatedIcon($program)
if ($icon) {
    $bitmap = $icon.ToBitmap()
    $stream = [IO.MemoryStream]::new()
    $bitmap.Save($stream, [Drawing.Imaging.ImageFormat]::Png)
    $metadata.png = [Convert]::ToBase64String($stream.ToArray())
    $stream.Dispose()
    $bitmap.Dispose()
    $icon.Dispose()
}
ConvertTo-Json -Compress -InputObject $metadata
