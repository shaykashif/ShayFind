# Run by check_package.py in its disposable working directory. Always choose Exit.
[CmdletBinding()]
param()
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$app = (Resolve-Path -LiteralPath .).Path
$state = [IO.Path]::GetFullPath($env:SHAYFIND_TEST_HOME)
if ((Split-Path -Parent $state) -ne (Split-Path -Parent $app) -or
    (Test-Path -LiteralPath $state) -or
    -not (Test-Path -LiteralPath (Join-Path $app 'WINDOWS-RUNTIME.txt'))) {
    throw 'Run this check through check_package.py with a new disposable profile.'
}
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$exe = Join-Path $app 'ShayFind.exe'
$child = Start-Process -FilePath $exe -WorkingDirectory $app -PassThru -WindowStyle Hidden
try {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    $condition = [System.Windows.Automation.PropertyCondition]::new(
        [System.Windows.Automation.AutomationElement]::ProcessIdProperty, $child.Id)
    $id = [System.Windows.Automation.AutomationElement]::AutomationIdProperty
    $scope = [System.Windows.Automation.TreeScope]::Descendants
    do {
        if ($child.HasExited) { throw "Unexpected exit during startup: $($child.ExitCode)" }
        Start-Sleep -Milliseconds 180
        $window = [System.Windows.Automation.AutomationElement]::RootElement.FindFirst(
            [System.Windows.Automation.TreeScope]::Children, $condition)
        if ($null -eq $window) { continue }
        $exitButton = $window.FindFirst($scope, [System.Windows.Automation.PropertyCondition]::new($id, 'Decline'))
        $accept = $window.FindFirst($scope, [System.Windows.Automation.PropertyCondition]::new($id, 'Agree'))
        if ($null -ne $exitButton -and $null -ne $accept) {
            if ($exitButton.Current.Name -ne 'Exit' -or $accept.Current.Name -ne 'I agree') {
                throw 'Unexpected first-run controls.'
            }
            $exitButton.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
            if (-not $child.WaitForExit(15000) -or $child.ExitCode -ne 0) {
                throw 'Exit from first-run screen failed.'
            }
            if (Test-Path -LiteralPath $state) { throw 'Declining should leave the profile untouched.' }
            Write-Output 'First launch and decline passed. No consent recorded and no catalog created.'
            return
        }
    } until ($timer.Elapsed.TotalSeconds -gt 25)
    throw 'First-run controls were not available in this session.'
} finally {
    if (-not $child.HasExited) {
        [void]$child.CloseMainWindow()
        if (-not $child.WaitForExit(5000)) { $child.Kill() }
    }
    $child.Dispose()
}
