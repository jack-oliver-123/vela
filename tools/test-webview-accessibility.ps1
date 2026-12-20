# Verify the same controls through Windows UI Automation when CDP is unavailable.
param([int]$AppPid, [string]$ProfileDir, [string]$Mission)
$ErrorActionPreference = 'Stop'
if ($env:RUNNER_ENVIRONMENT -ne 'github-hosted') { throw 'Requires a hosted runner' }
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$process = Get-Process -Id $AppPid
$deadline = [datetime]::UtcNow.AddSeconds(30)
while (!$process.MainWindowHandle -and [datetime]::UtcNow -lt $deadline) {
    Start-Sleep -Milliseconds 250
    $process.Refresh()
}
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
            if (!$item.Current.IsEnabled -or $item.Current.Name -ne $Label) { continue }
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

if ($Mission) {
    $tasks = @(Get-Content -Raw -LiteralPath $Mission | ConvertFrom-Json)
    if ($tasks.Count -ne 3) { throw 'Expected three managed worktrees' }
    function Open-Worktree($Task) {
        Invoke-VelaControl '待办收件箱'
        Invoke-VelaControl '工作树'
        $deadline = [datetime]::UtcNow.AddSeconds(12)
        do {
            foreach ($item in Get-VelaElements) {
                $name = $item.Current.Name
                if ($name.StartsWith($Task.title) -and $name.Contains($Task.path) -and
                    $name.Contains("WEB_PORT $($Task.ports.WEB_PORT)")) {
                    $item.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
                    $null = Wait-VelaText '显示已分配的端口' $false
                    return
                }
            }
            Start-Sleep -Milliseconds 250
        } while ([datetime]::UtcNow -lt $deadline)
        throw "No matching worktree and port for $($Task.title)"
    }
    foreach ($task in $tasks) {
        Open-Worktree $task
        $null = Wait-VelaText '消息草稿' $true
        $edit = Get-VelaElements | Where-Object { $_.Current.Name -eq '消息草稿' } | Select-Object -First 1
        $edit.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue("写文件 $($task.title)")
        Invoke-VelaControl '发送'
        $null = Wait-VelaText '需要你的批准' $true
        Write-Host "Waiting for approval on $($task.title)"
    }
    $choices = @('允许一次','拒绝','停止')
    foreach ($i in 2,0,1) {
        Open-Worktree $tasks[$i]
        $null = Wait-VelaText "写文件 $($tasks[$i].title)" $true
        Invoke-VelaControl $choices[$i]
        $null = Wait-VelaText '需要你的批准' $false
        Invoke-VelaControl '休眠'
        $null = Wait-VelaText '唤醒' $true
    }
    exit 0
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
