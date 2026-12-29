# Run on a Windows test PC with Interview Monk closed. Leaves the app open for inspection.
param([string]$Exe = (Join-Path $PSScriptRoot '..\artifacts\Interview-Monk-Windows-x64.exe'))
$ErrorActionPreference = 'Stop'
$env:PSModulePath = "$PSHOME\Modules;$env:PSModulePath"
$version = (Get-Item -LiteralPath $Exe).VersionInfo.ProductVersion
if (!$version) { throw 'The launcher is missing its release version.' }
$runtimeKey = 'Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
foreach ($key in @("HKLM:\Software\WOW6432Node\$runtimeKey", "HKCU:\Software\$runtimeKey")) {
    if (Test-Path $key) { Write-Host "Pre-existing WebView2: $((Get-ItemProperty $key).pv)" }
}
if (Get-Process -Name interview_monk -ErrorAction SilentlyContinue) {
    throw 'Close Interview Monk first to avoid testing an existing instance.'
}
$folder = New-Item -ItemType Directory -Path (Join-Path $env:TEMP ("Monk test folder " + [guid]::NewGuid()))
$copy = Join-Path $folder.FullName 'Interview-Monk-Windows-x64.exe'
$originalPath = $env:Path
try {
    Copy-Item -LiteralPath $Exe -Destination $copy
    $env:Path = "$env:SystemRoot\System32;$env:SystemRoot"
    foreach ($tool in 'rustc.exe','cargo.exe','node.exe','npm.cmd','makensis.exe','cl.exe') {
        if (Get-Command $tool -ErrorAction SilentlyContinue) { throw "Unexpected build tool: $tool" }
    }
    Write-Host 'Testing the single EXE with only Windows directories on PATH.'
    $launcher = Start-Process -FilePath $copy -WorkingDirectory $folder.FullName -PassThru
    if (!$launcher.WaitForExit(300000)) { throw 'Launcher timed out.' }
    if ($launcher.ExitCode -ne 0) { throw "Launcher failed: $($launcher.ExitCode)" }
    $deadline = (Get-Date).AddSeconds(60)
    do {
        Start-Sleep -Seconds 1
        $app = Get-Process -Name interview_monk -ErrorAction SilentlyContinue |
            Where-Object { $_.Path -like "$env:LOCALAPPDATA\Interview Monk\OneClick\*\interview_monk.exe" } |
            Select-Object -First 1
        if ($app -and $app.Responding) {
            $web = Get-CimInstance Win32_Process -Filter "ParentProcessId=$($app.Id) AND Name='msedgewebview2.exe'"
            if ($web) {
                Start-Sleep -Seconds 4
                $app.Refresh()
                if (!$app.HasExited -and $app.Responding) {
                    $inner = Get-Item -LiteralPath $app.Path
                    if ($inner.VersionInfo.ProductVersion -ne $version) { throw 'Unexpected app version.' }
                    $hash = (Get-FileHash -LiteralPath $app.Path -Algorithm SHA256).Hash
                    if ($inner.Directory.Name -ne $hash.Substring(0,16)) { throw 'App payload checksum mismatch.' }
                    $probe = Start-Process -FilePath $app.Path -ArgumentList '--check-webview2' -PassThru -WindowStyle Hidden
                    if (!$probe.WaitForExit(15000) -or $probe.ExitCode -ne 0) { throw 'WebView2 loader check failed.' }
                    Write-Host "Version $version, app SHA256 $hash"
                    Write-Host "PASS: one-click app and WebView2 started. Process $($app.Id)"
                    return
                }
            }
        }
    } while ((Get-Date) -lt $deadline)
    throw 'The app and WebView2 did not start together.'
} finally {
    $env:Path = $originalPath
    if (Test-Path -LiteralPath $copy) { Remove-Item -LiteralPath $copy -ErrorAction SilentlyContinue }
    if (!(Get-ChildItem -LiteralPath $folder.FullName -Force)) { Remove-Item -LiteralPath $folder.FullName }
}
