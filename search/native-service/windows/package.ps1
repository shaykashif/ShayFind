# Run in PowerShell 7 from a Windows x64 checkout. Tooling is build-only.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Output,
    [string]$Service,
    [switch]$PrivateBuild
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$root = (Resolve-Path "$PSScriptRoot/..").Path
$repo = (Resolve-Path "$root/../..").Path
$Output = [IO.Path]::GetFullPath($Output, (Get-Location).Path)
$beta = Join-Path $repo 'runs/ShayFind-Core-Windows-x64.zip'
if ([Environment]::OSVersion.Platform -ne 'Win32NT' -or ![Environment]::Is64BitProcess) {
    throw 'Build with x64 PowerShell on Windows'
}
if ($PrivateBuild -and !$Service) { throw 'Use -PrivateBuild only with -Service for local performance tests.' }
if ($Service) { $Service = (Resolve-Path -LiteralPath $Service).Path }
if ($env:GITHUB_ACTIONS -and ($Service -or $PrivateBuild)) { throw 'CI must build the service from the checkout.' }
if ((Get-FileHash -LiteralPath $beta).Hash -ne 'CD142E90AAC628A6BDF8273A75C341442654282E73A16D5D0C5F6B22B1BFF831') {
    throw 'Missing or invalid published beta archive'
}
[void][IO.Directory]::CreateDirectory($Output)
$build = Join-Path $Output 'build'
if (Test-Path -LiteralPath $build) { throw 'Use a fresh output directory' }

# Isolate the SDK inputs, build tools and artifacts from the release. Reuse
# the verified OpenSSL and CTranslate2 setup scripts without writing into
# the checkout or consulting a developer's virtual environment.
$inputs = Join-Path $build 'source/search/native-service'
foreach ($folder in 'store', 'recordings') {
    [void][IO.Directory]::CreateDirectory("$inputs/$folder")
    Copy-Item -LiteralPath "$root/$folder/setup.ps1" -Destination "$inputs/$folder/"
}
Copy-Item -LiteralPath "$root/recordings/adapter.cpp" -Destination "$inputs/recordings/"
Copy-Item -LiteralPath "$root/../pack_wheels.json" -Destination "$inputs/../"
. "$inputs/store/setup.ps1"
& "$inputs/recordings/setup.ps1"

if (!$Service) {
    if (!$env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR = Join-Path $build 'target' }
    $target = [IO.Path]::GetFullPath($env:CARGO_TARGET_DIR,(Get-Location).Path)
    $env:CARGO_TARGET_DIR = $target
    $cargoHome = if ($env:CARGO_HOME) { (Resolve-Path $env:CARGO_HOME).Path } else { Join-Path $env:USERPROFILE '.cargo' }
    $env:CARGO_ENCODED_RUSTFLAGS = @(
        "--remap-path-prefix=$cargoHome=cargo",
        "--remap-path-prefix=$repo=source",
        "--remap-path-prefix=$target=build",
        '-Clink-arg=/PDBALTPATH:ShayFindService.pdb'
    ) -join [char]31
    $env:CMAKE_TOOLCHAIN_FILE = Join-Path $root 'aom.cmake'
    $env:LIB_AOM_DECODE_WIDTH_LIMIT = '20000'
    $env:LIB_AOM_DECODE_HEIGHT_LIMIT = '20000'
    if (!(Get-Command perl.exe -ErrorAction SilentlyContinue)) {
        $env:CMAKE_PROGRAM_PATH = Join-Path $env:ProgramFiles 'Git/usr/bin'
    }
    $vswhere = Join-Path ([Environment]::GetFolderPath('ProgramFilesX86')) 'Microsoft Visual Studio/Installer/vswhere.exe'
    $vs = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationVersion
    if ($vs -like '18.*') { $env:CMAKE_GENERATOR='Visual Studio 18 2026' }
    elseif ($vs -like '17.*') { $env:CMAKE_GENERATOR='Visual Studio 17 2022' }
    & cmake --version
    if ($LASTEXITCODE) {throw 'Install CMake with Visual Studio generator support.'}
    & cargo build --release --locked --manifest-path "$root/Cargo.toml" --bin ShayFindService
    if ($LASTEXITCODE) {throw 'Native service build failed'}
    $Service = Join-Path $target 'release/ShayFindService.exe'
}

& dotnet build "$root/../desktop/ShayFind.csproj" --configuration Release --nologo --artifacts-path "$build/ui" -p:ShayFindLegacy=true -p:ShayFindNative=true -p:Version=0.2.0-rc.1 -p:IncludeSourceRevisionInInformationalVersion=false
if ($LASTEXITCODE) {throw 'WPF release build failed'}
$desktop = @(Get-ChildItem -LiteralPath "$build/ui/bin" -Filter ShayFind.exe -File -Recurse)
if ($desktop.Count -ne 1) {throw 'Expected one Windows desktop executable'}
$argsStage = @('-I', '-B', "$PSScriptRoot/stage.py", $Output, $Service, $desktop[0].FullName, $inputs)
if ($PrivateBuild) { $argsStage += '--private-build' }
& python @argsStage
if ($LASTEXITCODE) {throw 'Windows package validation failed'}
