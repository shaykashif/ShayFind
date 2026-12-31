# Dot-source in a Windows x64 build shell. No PATH or registry changes persist.
# CPython binary dependencies, tag openssl-bin-3.5.10, Visual C++ AMD64.
& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    $revision = 'ef8a8d56d8eb5285bef39a1c6c9887f48b9b9d58'
    $digest = '8FBBE70A2BB6407D183322AFC9C10085F85B08823C406C192C27A338D5DF23E3'
    $deps = Join-Path $PSScriptRoot 'deps'
    $base = Join-Path $deps 'amd64'
    $stamp = Join-Path $base 'ready.txt'
    if (!(Test-Path -LiteralPath $stamp) -or (Get-Content -LiteralPath $stamp -Raw).Trim() -ne $digest) {
        New-Item -ItemType Directory -Force -Path $deps | Out-Null
        $zip = [IO.Path]::GetTempFileName()
        try {
            Invoke-WebRequest -Uri "https://codeload.github.com/python/cpython-bin-deps/zip/$revision" -OutFile $zip
            if ((Get-FileHash -LiteralPath $zip).Hash -ne $digest) { throw 'Unexpected OpenSSL archive' }
            $prefix = "cpython-bin-deps-$revision/amd64"
            tar -xf $zip -C $deps --strip-components 1 "$prefix/include" "$prefix/libcrypto.lib" "$prefix/libcrypto-3.dll" "$prefix/LICENSE.txt"
            if ($LASTEXITCODE) { throw 'OpenSSL extraction failed' }
        } finally {
            Remove-Item -LiteralPath $zip -Force
        }
        Set-Content -LiteralPath $stamp -Value $digest -Encoding Ascii
    }
    $dll = Join-Path $base 'libcrypto-3.dll'
    $lib = Join-Path $base 'libcrypto.lib'
    if ((Get-FileHash -LiteralPath $dll).Hash -ne '2E9C9FC7863E9EEB8BC5A75B6E149425FE89E55BD6215928DAEEDBA495BAA01A' -or
        (Get-FileHash -LiteralPath $lib).Hash -ne '8CB9D4B7D286C1AC1707428266930A1AC8A707F9A9F45F243A00463425961A3B') {
        throw 'OpenSSL DLL or import library does not match the pinned build'
    }
    $env:OPENSSL_LIB_DIR = $base
    $env:OPENSSL_INCLUDE_DIR = Join-Path $base 'include'
    if ($env:PATH.Split(';') -notcontains $base) { $env:PATH = "$base;$env:PATH" }
}
