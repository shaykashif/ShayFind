<#
.SYNOPSIS
    Prepare an offline Windows Sandbox smoke test for a trusted ShayFind Core ZIP.
.DESCRIPTION
    Run from the project root, for example
    .\search\release\prepare_sandbox.ps1 -CoreZip .\runs\ShayFind-Core-Windows-x64.zip

    Open the generated smoke.wsb on a PC with Windows Sandbox already installed.
    Keep the generated directories in place until the sandbox is closed. The guest
    waits for you to review the runtime terms, then runs the remaining checks.
    Read results\smoke.json on the host for the
    outcome. Generate a fresh directory per run to avoid stale reports.

    This script only stages files. It does not enable or start Windows Sandbox.
    Neither the project tree nor any existing folder is shared with the guest.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string] $CoreZip,
    [string] $OutDirectory = (Join-Path $PSScriptRoot ("..\..\runs\sandbox-" + [Guid]::NewGuid().ToString("N")))
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Resolve-ShayFindLocalPath([string] $Name) {
    $full = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Name)
    if ($full -notmatch '^[a-z]:\\' -or [IO.DriveInfo]::new([IO.Path]::GetPathRoot($full)).DriveType -ne 'Fixed') {
        throw 'Use a local fixed disk for the archive and staging directory.'
    }
    return $full
}

$source = Resolve-ShayFindLocalPath $CoreZip
$target = Resolve-ShayFindLocalPath $OutDirectory
if (-not (Test-Path -LiteralPath $source -PathType Leaf) -or [IO.Path]::GetExtension($source) -ne '.zip') {
    throw 'Specify a trusted local Core ZIP.'
}
if (Test-Path -LiteralPath $target) { throw 'Choose a new staging directory for this test.' }

$assets = Join-Path $target 'input'
$results = Join-Path $target 'results'
New-Item -ItemType Directory -Path $target | Out-Null
New-Item -ItemType Directory -Path $assets, $results | Out-Null
$copy = Join-Path $assets 'Core.zip'
Copy-Item -LiteralPath $source -Destination $copy
$hash = (Get-FileHash -LiteralPath $copy -Algorithm SHA256).Hash
if ($hash -ne (Get-FileHash -LiteralPath $source -Algorithm SHA256).Hash) { throw 'Archive changed during staging.' }
$utf8 = [Text.UTF8Encoding]::new($false)
$guest = [IO.File]::ReadAllText((Join-Path $PSScriptRoot 'smoke_guest.ps1'))
[IO.File]::WriteAllText((Join-Path $assets 'smoke_guest.ps1'), $guest, $utf8)
$config = @"
<Configuration>
  <Networking>Disable</Networking>
  <vGPU>Disable</vGPU>
  <ClipboardRedirection>Disable</ClipboardRedirection>
  <AudioInput>Disable</AudioInput>
  <VideoInput>Disable</VideoInput>
  <PrinterRedirection>Disable</PrinterRedirection>
  <MappedFolders>
    <MappedFolder>
      <HostFolder>$([Security.SecurityElement]::Escape($assets))</HostFolder>
      <SandboxFolder>C:\ShayFindInput</SandboxFolder>
      <ReadOnly>true</ReadOnly>
    </MappedFolder>
    <MappedFolder>
      <HostFolder>$([Security.SecurityElement]::Escape($results))</HostFolder>
      <SandboxFolder>C:\ShayFindResults</SandboxFolder>
      <ReadOnly>false</ReadOnly>
    </MappedFolder>
  </MappedFolders>
  <LogonCommand>
    <Command>powershell.exe -NoLogo -NoProfile -NonInteractive -ExecutionPolicy RemoteSigned -File C:\ShayFindInput\smoke_guest.ps1 -ExpectedHash $hash</Command>
  </LogonCommand>
</Configuration>
"@
$wsb = Join-Path $target 'smoke.wsb'
[IO.File]::WriteAllText($wsb, $config, $utf8)
Write-Output "Prepared $wsb"
Write-Output "SHA256 $hash"
Write-Output "Review the runtime terms in the guest. The test will not select a choice for you."
Write-Output "After running the sandbox, read $results\smoke.json"
