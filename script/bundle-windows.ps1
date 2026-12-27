# Packages a compiled Grove executable as a portable Windows folder and zip.
# Usage: powershell -NoProfile -ExecutionPolicy Bypass -File script/bundle-windows.ps1 [-Profile release|debug]
param(
    [ValidateSet("release", "debug")]
    [string]$Profile = "release"
)

$ErrorActionPreference = "Stop"
$repositoryDir = Split-Path -Parent $PSScriptRoot
$binary = Join-Path $repositoryDir "target/$Profile/grove.exe"
if (-not (Test-Path -LiteralPath $binary -PathType Leaf)) {
    throw "missing target/$Profile/grove.exe; build it with cargo build --profile $Profile --package grove"
}

$bytes = [IO.File]::ReadAllBytes($binary)
$peOffset = [BitConverter]::ToInt32($bytes, 0x3c)
$machine = [BitConverter]::ToUInt16($bytes, $peOffset + 4)
$arch = switch ($machine) {
    0xaa64 { "arm64" }
    0x8664 { "x64" }
    default { throw ("unsupported PE machine 0x{0:x4}" -f $machine) }
}

$bundleRoot = Join-Path $repositoryDir "target/bundle"
$packageName = "Grove-windows-$arch"
$packageDir = Join-Path $bundleRoot $packageName
if (Test-Path -LiteralPath $packageDir) {
    Remove-Item -LiteralPath $packageDir -Recurse -Force
}
New-Item -ItemType Directory -Force -Path $packageDir | Out-Null
Copy-Item -LiteralPath $binary -Destination (Join-Path $packageDir "Grove.exe")
$license = Join-Path $repositoryDir "LICENSE"
if (Test-Path -LiteralPath $license -PathType Leaf) {
    Copy-Item -LiteralPath $license -Destination (Join-Path $packageDir "LICENSE.txt")
}

$zip = Join-Path $bundleRoot "$packageName.zip"
if (Test-Path -LiteralPath $zip) {
    Remove-Item -LiteralPath $zip -Force
}
Compress-Archive -Path (Join-Path $packageDir "*") -DestinationPath $zip -CompressionLevel Optimal

$hash = (Get-FileHash -LiteralPath (Join-Path $packageDir "Grove.exe") -Algorithm SHA256).Hash.ToLowerInvariant()
Write-Output $packageDir
Write-Output $zip
Write-Output "sha256=$hash"
