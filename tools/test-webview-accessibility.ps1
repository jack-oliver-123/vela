# Verify the same controls through Windows UI Automation when CDP is unavailable.
param([int]$AppPid, [string]$ProfileDir)
$ErrorActionPreference = 'Stop'
if ($env:RUNNER_ENVIRONMENT -ne 'github-hosted') { throw 'Requires a hosted runner' }
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$process = Get-Process -Id $AppPid
Write-Host "Vela window: $($process.MainWindowTitle), responding: $($process.Responding)"
Get-Process -Name msedgewebview2 -ErrorAction SilentlyContinue | Select-Object Id, ProcessName
$window = [System.Windows.Automation.AutomationElement]::FromHandle($process.MainWindowHandle)

function Get-VelaElements {
    $window.FindAll([System.Windows.Automation.TreeScope]::Descendants,
        [System.Windows.Automation.Condition]::TrueCondition)
}

function Invoke-VelaControl([string]$Label) {
    $deadline = [datetime]::UtcNow.AddSeconds(10)
    do {
        foreach ($item in Get-VelaElements) {
            if ($item.Current.Name -ne $Label) { continue }
            $pattern = $null
            if ($item.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$pattern)) {
                $pattern.Invoke()
                return
            }
            if ($item.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$pattern)) {
                $pattern.Select()
                return
            }
        }
        Start-Sleep -Milliseconds 250
    } while ([datetime]::UtcNow -lt $deadline)
    throw "Missing interactive control: $Label"
}

function Wait-VelaText([string]$Text, [bool]$Present) {
    $deadline = [datetime]::UtcNow.AddSeconds(10)
    do {
        $names = ((Get-VelaElements).Current.Name -join '')
        if ($names.Contains($Text) -eq $Present) { return $names }
        Start-Sleep -Milliseconds 250
    } while ([datetime]::UtcNow -lt $deadline)
    throw "Unexpected visibility of $Text"
}

Invoke-VelaControl '设置'
Invoke-VelaControl '关于'
$null = Wait-VelaText $ProfileDir $true
Invoke-VelaControl '运行环境体检'
$text = Wait-VelaText '"unconfigured"' $true
$start = $text.IndexOf('{')
$report = $text.Substring($start, $text.LastIndexOf('}') - $start + 1) | ConvertFrom-Json
foreach ($key in 'acp', 'mcp') {
    if ($report.$key.status -ne 'unconfigured' -or $null -eq $report.$key.profiles -or $report.$key.profiles.Count -ne 0) {
        throw "Unexpected $key configuration"
    }
}
Invoke-VelaControl '关闭'
$null = Wait-VelaText '运行环境体检' $false
