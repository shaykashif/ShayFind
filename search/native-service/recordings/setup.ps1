# Build a small C ABI adapter to the pinned CPU runtime in Recordings.
$ErrorActionPreference='Stop'
$deps = Join-Path $PSScriptRoot deps
$commit = '9682411cc1fe1251617838ea02e70fa91112159b'
$source = Join-Path $deps "CTranslate2-$commit\include"
$ct2 = Join-Path $PSScriptRoot '../../../.search-env/Lib/site-packages/ctranslate2/ctranslate2.dll'
$vswhere = Join-Path ([Environment]::GetFolderPath('ProgramFilesX86')) 'Microsoft Visual Studio/Installer/vswhere.exe'
$vs = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (!$vs) {throw 'MSVC build tools are required for the Recordings adapter'}
$vc = (Get-ChildItem -Directory -LiteralPath (Join-Path $vs 'VC/Tools/MSVC') | Sort-Object Name -Descending | Select-Object -First 1).FullName
$bin = Join-Path $vc 'bin/Hostx64/x64'
$kits = (Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows Kits\Installed Roots').KitsRoot10
$kit = (Get-ChildItem -Directory -LiteralPath (Join-Path $kits 'Include') | Where-Object {Test-Path (Join-Path $_.FullName 'um/windows.h')} | Sort-Object Name -Descending | Select-Object -First 1).Name
if (!$kit) {throw 'Windows SDK not found'}
[IO.Directory]::CreateDirectory($deps) | Out-Null
Push-Location $deps
try {
    if (!(Test-Path -LiteralPath 'headers.zip')) {
        Invoke-WebRequest "https://codeload.github.com/OpenNMT/CTranslate2/zip/$commit" -OutFile headers.zip
    }
    if ((Get-FileHash headers.zip).Hash -ne '3BEFD566AA4117CB71BED56BB9C0F80783BF673564989920DA544EF66D95D038') {throw 'Unexpected CTranslate2 headers'}
    $archive = [IO.Compression.ZipFile]::OpenRead((Resolve-Path 'headers.zip').Path)
    try {
        foreach ($entry in $archive.Entries) {
            if ($entry.FullName.StartsWith("CTranslate2-$commit/include/") -and $entry.Name) {
                $path = [IO.Path]::GetFullPath($entry.FullName,$deps)
                if (!$path.StartsWith("$source\")) {throw 'Unexpected include path'}
                [IO.Directory]::CreateDirectory((Split-Path -Parent $path)) | Out-Null
                [IO.Compression.ZipFileExtensions]::ExtractToFile($entry,$path,$true)
            }
        }
    } finally {$archive.Dispose()}
    if (!(Test-Path -LiteralPath $ct2)) {
        $wheel = (Get-Content -Raw "$PSScriptRoot/../../pack_wheels.json" | ConvertFrom-Json).recordings |
            Where-Object name -eq ctranslate2
        Invoke-WebRequest $wheel.url -OutFile 'ct2.zip'
        if ((Get-FileHash 'ct2.zip').Hash -ne $wheel.sha256) {throw 'Unexpected CTranslate2 archive'}
        $archive = [IO.Compression.ZipFile]::OpenRead((Resolve-Path 'ct2.zip').Path)
        try {
            $ct2 = Join-Path $deps 'ctranslate2.dll'
            [IO.Compression.ZipFileExtensions]::ExtractToFile($archive.GetEntry('ctranslate2/ctranslate2.dll'),$ct2,$true)
        } finally {$archive.Dispose()}
    }
    if ((Get-FileHash -LiteralPath $ct2).Hash -ne 'C0292B83BE37BB9A4897ECC09DF3CD71841F7B9B74184B13FECC0B054CDAA3F3') {throw 'Expected CTranslate2 4.9.5 x64'}
    $exports = & "$bin/dumpbin.exe" /nologo /exports $ct2
    if ($LASTEXITCODE) { throw 'Could not read the CTranslate2 exports' }
    $symbols = foreach ($line in $exports) {
        if ($line -match '^\s+\d+\s+[0-9A-F]+\s+[0-9A-F]+\s+(\?\S*ctranslate2@@\S*)') { $Matches[1] }
    }
    @('LIBRARY ctranslate2.dll', 'EXPORTS') + $symbols | Set-Content -LiteralPath ct2.def -Encoding ascii
    & "$bin/lib.exe" /nologo /def:ct2.def /machine:x64 /out:ct2.lib
    if ($LASTEXITCODE) {throw 'Could not generate the CTranslate2 import library'}
    $options = @(
        '/nologo','/MD','/EHsc','/std:c++17','/O2','/LD','/utf-8','/DNDEBUG',"/I$source","/I$vc/include",
        "/I$kits/Include/$kit/ucrt","/I$kits/Include/$kit/um","/I$kits/Include/$kit/shared",
        "$PSScriptRoot/adapter.cpp",'/link',"/LIBPATH:$vc/lib/x64","/LIBPATH:$kits/Lib/$kit/ucrt/x64",
        "/LIBPATH:$kits/Lib/$kit/um/x64",'ct2.lib','/OUT:ShayFindWhisper.dll'
    )
    & "$bin/cl.exe" @options
    if ($LASTEXITCODE) {throw 'Could not build the CTranslate2 adapter'}
} finally {
    Pop-Location
}
