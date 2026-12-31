# Windows Sandbox guest only. Invoked by the generated smoke.wsb at sign-in.
param([Parameter(Mandatory = $true)][ValidatePattern('^[0-9A-Fa-f]{64}$')][string] $ExpectedHash)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if ($PSScriptRoot -ne 'C:\ShayFindInput' -or -not (Test-Path -LiteralPath 'C:\ShayFindResults' -PathType Container)) {
    throw 'Use prepare_sandbox.ps1 on the host. This script belongs inside the disposable guest.'
}

$report = [ordered]@{
    result = 'running'
    os = (Get-ItemPropertyValue -LiteralPath 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion' -Name CurrentBuild)
    sha256 = $ExpectedHash
    step = 'verify package'
    passed = @()
}
function Write-TrialReport {
    $report | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath 'C:\ShayFindResults\smoke.json' -Encoding UTF8
}
function Complete-TrialStep([string] $NextStep) {
    $report.passed += $report.step
    $report.step = $NextStep
    Write-TrialReport
}
function Invoke-TrialMode([string] $Mode) {
    $child = Start-Process -FilePath $exe -WorkingDirectory $app -ArgumentList $Mode -WindowStyle Hidden -PassThru
    if (-not $child.WaitForExit(180000)) { throw "Timeout in $Mode" }
    if ($child.ExitCode -ne 0) { throw "$Mode returned exit code $($child.ExitCode)" }
}
function Wait-TrialControl([string] $AutomationId, [string] $Name = '') {
    $condition = [System.Windows.Automation.PropertyCondition]::new(
        [System.Windows.Automation.AutomationElement]::AutomationIdProperty, $AutomationId)
    $clock = [Diagnostics.Stopwatch]::StartNew()
    while ($clock.Elapsed.TotalSeconds -lt 45) {
        if ($tray.HasExited -or $palette.HasExited) { throw 'The application exited during the UI test.' }
        $element = $window.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $condition)
        if ($null -ne $element -and -not $element.Current.IsOffscreen -and $element.Current.IsEnabled -and
            (-not $Name -or $element.Current.Name -eq $Name)) {
            return $element
        }
        Start-Sleep -Milliseconds 200
    }
    throw "Visible control missing or not ready: $AutomationId"
}
function Invoke-TrialButton([string] $AutomationId) {
    $element = Wait-TrialControl $AutomationId
    $element.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
}

try {
    Write-TrialReport
    $zip = Join-Path $PSScriptRoot 'Core.zip'
    if ((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne $ExpectedHash) {
        throw 'Unexpected archive digest.'
    }
    # Extract, render and index only on the guest's disposable local disk.
    $work = Join-Path $env:TEMP ('SF ' + [Guid]::NewGuid().ToString('N').Substring(0, 8))
    New-Item -ItemType Directory -Path $work | Out-Null
    $env:SHAYFIND_TEST_HOME = Join-Path $work 'synthetic-state'
    $env:PATH = "$env:SystemRoot\System32;$env:SystemRoot"
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [IO.Compression.ZipFile]::ExtractToDirectory($zip, $work)
    $app = Join-Path $work 'ShayFind'
    $exe = Join-Path $app 'ShayFind.exe'
    foreach ($file in @('ShayFind.exe', 'python\pythonw.exe', 'search\server.py', 'models\search\mini\model_quantized.onnx')) {
        if (-not (Test-Path -LiteralPath (Join-Path $app $file) -PathType Leaf)) { throw "Missing $file" }
    }
    if (Get-ChildItem -LiteralPath (Join-Path $app 'models\search') | Where-Object { $_.Name -ne 'mini' }) {
        throw 'Unexpected optional assets in the core package.'
    }

    Complete-TrialStep 'waiting for your Windows runtime choice'
    # Run the unmodified desktop entry point first, before any diagnostic launch.
    Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
    $tray = Start-Process -FilePath $exe -WorkingDirectory $app -PassThru
    $clock = [Diagnostics.Stopwatch]::StartNew()
    do {
        if ($tray.HasExited) { throw 'Runtime terms declined or app exited before Home.' }
        Start-Sleep -Milliseconds 250
        $palette = Get-Process -Name ShayFind -ErrorAction SilentlyContinue |
            Where-Object { $_.Path -eq $exe -and $_.MainWindowTitle -eq 'ShayFind' -and $_.MainWindowHandle -ne [IntPtr]::Zero } |
            Select-Object -First 1
    } until ($null -ne $palette -or $clock.Elapsed.TotalSeconds -gt 600)
    if ($null -eq $palette) { throw 'No visible ShayFind window.' }
    Complete-TrialStep 'normal launch'
    $window = [System.Windows.Automation.AutomationElement]::FromHandle($palette.MainWindowHandle)
    Wait-TrialControl 'FirstFolder' | Out-Null
    Wait-TrialControl 'HomeButton' 'Home' | Out-Null
    Complete-TrialStep 'folder manager and Home'
    Invoke-TrialButton 'FoldersButton'
    Wait-TrialControl 'NoFolders' | Out-Null
    Invoke-TrialButton 'HomeButton'
    Wait-TrialControl 'FirstFolder' | Out-Null
    Complete-TrialStep 'model list and Home'
    Invoke-TrialButton 'ModelsButton'
    Wait-TrialControl 'ModelCount' '0 of 4 installed' | Out-Null
    Invoke-TrialButton 'HomeButton'
    Wait-TrialControl 'FirstFolder' | Out-Null
    Complete-TrialStep 'clean exit'
    if (-not $palette.CloseMainWindow() -or -not $tray.WaitForExit(30000) -or $tray.ExitCode -ne 0) {
        throw 'The desktop did not close cleanly.'
    }
    Complete-TrialStep 'hidden layout and navigation'
    Invoke-TrialMode '--self-test'
    Complete-TrialStep 'synthetic indexing and search'
    Invoke-TrialMode '--test-service'
    Complete-TrialStep 'complete'
    $report.result = 'passed'
    Write-TrialReport
}
catch {
    $report.result = 'failed'
    $report.error = $_.Exception.Message
    Write-TrialReport
    exit 1
}
