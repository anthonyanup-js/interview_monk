# Developer packaging only. The generated EXE never calls PowerShell or Cargo.
$ErrorActionPreference = 'Stop'
# npm launched from PowerShell 7 can omit Windows PowerShell's built-in modules.
$env:PSModulePath = "$PSHOME\Modules;$env:PSModulePath"
$root = Split-Path $PSScriptRoot -Parent
$tools = Join-Path $root 'src-tauri\target\one-click-tools'
New-Item -ItemType Directory -Force -Path $tools | Out-Null

function Get-BuildDownload([string]$Uri, [string]$Destination) {
    Write-Host "Downloading $Uri"
    & "$env:SystemRoot\System32\curl.exe" --fail --location --silent --show-error --retry 3 --proto '=https' --output $Destination $Uri
    if ($LASTEXITCODE -ne 0) { throw "Download failed: $Uri" }
}

# Use the same NSIS release as the Tauri CLI, without building a setup wizard.
$compiler = Join-Path $tools 'nsis-3.13\Bin\makensis.exe'
if (!(Test-Path -LiteralPath $compiler)) {
    $zip = Join-Path $tools 'nsis-3.13.zip'
    Get-BuildDownload 'https://github.com/tauri-apps/binary-releases/releases/download/nsis-3.13/nsis-3.13.zip' $zip
    if ((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne 'BA63DFFC4410EE89193E1CB5A41989991BD77C61068DA17E3156D136B7B0B3D8') {
        throw 'NSIS archive checksum mismatch.'
    }
    Expand-Archive -LiteralPath $zip -DestinationPath $tools -Force
}

$runtimePath = Join-Path $tools 'MicrosoftEdgeWebView2RuntimeInstallerX64.exe'
if (!(Test-Path -LiteralPath $runtimePath)) {
    $temp = Join-Path $tools 'WebView2-download.exe'
    Get-BuildDownload 'https://go.microsoft.com/fwlink/?linkid=2124701' $temp
    Move-Item -LiteralPath $temp -Destination $runtimePath
}
$runtime = Get-Item -LiteralPath $runtimePath
$signature = Get-AuthenticodeSignature -LiteralPath $runtime.FullName
if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch 'CN=Microsoft Corporation,') {
    Remove-Item -LiteralPath $runtimePath
    throw 'The offline WebView2 installer does not have a valid Microsoft signature.'
}
$app = Join-Path $root 'src-tauri\target\release\interview_monk.exe'
$reader = [IO.BinaryReader]::new([IO.File]::OpenRead($app))
try {
    $reader.BaseStream.Position = 60
    $reader.BaseStream.Position = $reader.ReadInt32() + 4
    if ($reader.ReadUInt16() -ne 0x8664) { throw 'An x64 Windows build is required.' }
} finally {
    $reader.Dispose()
}
$version = (Get-Content (Join-Path $root 'package.json') -Raw | ConvertFrom-Json).version
if ($version -notmatch '^\d+\.\d+\.\d+$' -or (Get-Item $app).VersionInfo.ProductVersion -ne $version) {
    throw 'The app product version must match package.json.'
}
$id = (Get-FileHash -LiteralPath $app -Algorithm SHA256).Hash.Substring(0,16)
$dir = New-Item -ItemType Directory -Path (Join-Path $root 'artifacts') -Force
$output = Join-Path $dir.FullName 'Interview-Monk-Windows-x64.exe'
& $compiler /V2 "/DVERSION=$version" "/DAPP=$app" "/DBUILDID=$id" "/DWEBVIEW=$($runtime.FullName)" "/DOUTPUT=$output" "$root\src-tauri\windows\one-click.nsi"
if ($LASTEXITCODE -ne 0) { throw 'Could not build one-click EXE.' }
if ((Get-Item -LiteralPath $output).Length -lt $runtime.Length) { throw 'Missing embedded runtime.' }
Write-Host "Copy only this file to the other PC: $output"
