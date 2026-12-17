param(
    [string]$AppId = "com.ej-anthony_anup.interview_monk"
)

$ErrorActionPreference = "Stop"

$principal = New-Object Security.Principal.WindowsPrincipal(
    [Security.Principal.WindowsIdentity]::GetCurrent()
)
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw "Run this script from an elevated PowerShell window."
}

function Invoke-Icacls {
    param([Parameter(ValueFromRemainingArguments = $true)][string[]]$Arguments)
    & icacls @Arguments | Out-Null
    if ($LASTEXITCODE -ne 0) {
        throw "icacls failed with exit code $LASTEXITCODE for arguments: $($Arguments -join ' ')"
    }
}

$base = Join-Path $env:ProgramData $AppId
$profiles = Join-Path $base "profiles"

New-Item -ItemType Directory -Path $profiles -Force | Out-Null
if (-not (Test-Path -LiteralPath $profiles -PathType Container)) {
    throw "Could not create $profiles"
}

# Machine-wide base directory: administrators and SYSTEM can manage it; users can
# traverse and read, but cannot rename, delete, or replace the profiles folder.
Invoke-Icacls $base /inheritance:r
Invoke-Icacls $base /remove "*S-1-5-32-545"
Invoke-Icacls $base /grant:r "*S-1-5-18:(OI)(CI)F" "*S-1-5-32-544:(OI)(CI)F" "*S-1-5-32-545:(OI)(CI)RX"

# Shared reservation directory: users may create files and list/read entries, but
# inherit only read/execute on child files. Deleting or replacing another user's
# marker requires directory delete rights, which Users are not granted.
Invoke-Icacls $profiles /inheritance:r
Invoke-Icacls $profiles /remove "*S-1-5-32-545"
Invoke-Icacls $profiles /grant:r "*S-1-5-18:(OI)(CI)F" "*S-1-5-32-544:(OI)(CI)F" "*S-1-5-32-545:(OI)(CI)RX"
Invoke-Icacls $profiles /grant "*S-1-5-32-545:(WD,AD)"

Write-Host "Provisioned profile reservation directory: $profiles"
