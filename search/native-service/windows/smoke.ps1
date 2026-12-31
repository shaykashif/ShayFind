# Runs on a fresh Windows runner with only PowerShell and the ZIP + checksum.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Output,
    [switch]$PrivateBuild
)
$ErrorActionPreference = 'Stop'
$Output = (Resolve-Path -LiteralPath $Output).Path
$name = 'ShayFind-native-windows-x86_64.zip'
if ($PrivateBuild) {
    if ($env:GITHUB_ACTIONS) { throw 'CI must test the release archive' }
    $folder = Join-Path $Output 'private'
} else {
    $archive = Join-Path $Output $name
    $sha = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash
    $expected = (Get-Content -LiteralPath "$archive.sha256" -Raw).Trim()
    if ($expected -ne "$sha  $name") { throw 'SHA-256 checksum does not match the Windows archive' }
    if ((Get-Item -LiteralPath $archive).Length -ge 100000000) { throw 'Windows download exceeds budget' }
    $folder = Join-Path $Output 'clean'
    if (Test-Path -LiteralPath $folder) { throw 'Choose a fresh test folder' }
    [IO.Compression.ZipFile]::ExtractToDirectory($archive, $folder)
}
$app = Join-Path $folder 'ShayFind'
foreach ($file in @(
    'ShayFind.exe','ShayFindService.exe','ShayFindWhisper.dll','ShayFind.exe.config',
    'onnxruntime.dll','pdfium.dll','libcrypto-3.dll','msvcp140.dll','msvcp140_1.dll',
    'vcruntime140.dll','vcruntime140_1.dll','models/search/mini/model_quantized.onnx',
    'models/search/mini/tokenizer.json','LICENSE','README.md','WINDOWS-RUNTIME.txt',
    'THIRD-PARTY-NOTICES.txt','OPTIONAL-MODELS.txt','licenses/redistributables.txt'
)) {
    if (!(Test-Path -LiteralPath (Join-Path $app $file) -PathType Leaf)) { throw "Missing $file" }
}
foreach ($item in Get-ChildItem -LiteralPath $folder -Recurse -Force) {
    if ($item.Name -match '\.(py[dcw]?|whl|zip|pdb)$|^python(.*\.(exe|dll)|$)' -or
        ($item.Extension -eq '.exe' -and $item.Name -notin 'ShayFind.exe','ShayFindService.exe')) {
        throw "Unexpected runtime component $($item.Name)"
    }
}

# The WPF test renders the palette off screen. The transport test launches the
# shipped service, indexes synthetic Unicode filenames, searches and forgets them.
$temp = Join-Path $Output ("Smoke profile " + [guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($temp)
foreach ($test in '--self-test', '--test-service') {
    $info = [Diagnostics.ProcessStartInfo]::new()
    $info.FileName = Join-Path $app 'ShayFind.exe'
    $info.ArgumentList.Add($test)
    $info.WorkingDirectory = $temp
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.WindowStyle = [Diagnostics.ProcessWindowStyle]::Hidden
    foreach ($key in @($info.Environment.Keys)) {
        if ($key -match '^(SHAYFIND_|PYTHON|VIRTUAL_ENV|CONDA_)') { [void]$info.Environment.Remove($key) }
    }
    $info.Environment['SHAYFIND_TEST_HOME'] = Join-Path $temp 'catalog'
    $info.Environment['TEMP'] = $temp
    $info.Environment['TMP'] = $temp
    $info.Environment['PATH'] = "$env:SystemRoot\System32;$env:SystemRoot"
    $process = [Diagnostics.Process]::Start($info)
    try {
        if (!$process.WaitForExit(120000)) {
            $process.Kill($true)
            throw "Desktop $test timed out"
        }
        if ($process.ExitCode) {
            Get-ChildItem -LiteralPath $app -Filter '*-test-error.txt' -File | Get-Content
            throw "Desktop $test failed with exit code $($process.ExitCode)"
        }
        Write-Host "Passed $test with isolated profile and system-only PATH"
    } finally {
        $process.Dispose()
    }
}
foreach ($preview in Get-ChildItem -LiteralPath $app -Filter 'preview-*' -File) {
    if ($preview.Extension -in '.png', '.ico') { Remove-Item -LiteralPath $preview.FullName }
}
Write-Host 'Windows x64 desktop and Rust service smoke checks passed.'
