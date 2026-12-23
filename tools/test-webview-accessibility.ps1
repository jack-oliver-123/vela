# Verify the same controls through Windows UI Automation when CDP is unavailable.
param(
    [int]$AppPid,
    [string]$ProfileDir,
    [string]$Mission,
    [string]$ApprovalTask,
    [string]$OtherTask,
    [string]$EvidenceDir
)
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
    Write-Host "Looking for control: $Label"
    $deadline = [datetime]::UtcNow.AddSeconds(15)
    do {
        foreach ($item in Get-VelaElements) {
            if (!$item.Current.IsEnabled -or $item.Current.Name -ne $Label) { continue }
            $pattern = $null
            if ($item.Current.ControlType -eq [System.Windows.Automation.ControlType]::Text) { continue }
            if ($Label -eq '工作树' -and $item.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern, [ref]$pattern)) {
                if ($pattern.Current.ToggleState -eq 'Off') { $pattern.Toggle() }
                return
            }
            if ($item.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$pattern)) {
                $pattern.Select()
                return
            }
            if ($item.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$pattern)) {
                try {
                    $pattern.Invoke()
                } catch {
                    # UIA can lose the element as React removes it. Never replay a
                    # click. Each caller must observe the expected next state.
                    Write-Warning "UIA lost $Label during invoke: $_"
                }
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

if ($ApprovalTask) {
    Add-Type -AssemblyName System.Drawing
    Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class VelaWindowCapture {
    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")]
    public static extern bool GetWindowRect(IntPtr hWnd, out RECT rect);
}
"@
    function Get-VelaButtonControls {
        Get-VelaElements | Where-Object {
            $_.Current.ControlType -eq [System.Windows.Automation.ControlType]::Button
        }
    }
    function Get-VelaButtons {
        Get-VelaButtonControls | Where-Object { $_.Current.IsEnabled }
    }
    function Wait-VelaButton([string]$Label, [bool]$Present = $true) {
        $deadline = [datetime]::UtcNow.AddSeconds(15)
        do {
            $found = @(Get-VelaButtons | Where-Object { $_.Current.Name -eq $Label }).Count -gt 0
            if ($found -eq $Present) { return }
            Start-Sleep -Milliseconds 250
        } while ([datetime]::UtcNow -lt $deadline)
        throw "Unexpected button visibility: $Label (expected $Present)"
    }
    function Invoke-VelaButtonContaining([string]$Text) {
        $deadline = [datetime]::UtcNow.AddSeconds(15)
        do {
            foreach ($item in Get-VelaButtons) {
                if ($item.Current.Name -like "*$Text*") {
                    $pattern = $null
                    if ($item.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$pattern)) {
                        try { $pattern.Invoke() } catch { Write-Warning "UIA lost $Text during invoke: $_" }
                        return
                    }
                }
            }
            Start-Sleep -Milliseconds 250
        } while ([datetime]::UtcNow -lt $deadline)
        throw "Missing button containing: $Text"
    }
    function Set-VelaValue([string]$Label, [string]$Value) {
        $deadline = [datetime]::UtcNow.AddSeconds(15)
        do {
            $item = Get-VelaElements | Where-Object { $_.Current.Name -eq $Label } | Select-Object -First 1
            if ($item) {
                $pattern = $null
                if ($item.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern, [ref]$pattern)) {
                    $pattern.SetValue($Value)
                    return
                }
            }
            Start-Sleep -Milliseconds 250
        } while ([datetime]::UtcNow -lt $deadline)
        throw "Missing value control: $Label"
    }
    function Wait-VelaIdle {
        $deadline = [datetime]::UtcNow.AddSeconds(15)
        do {
            $names = @(Get-VelaButtonControls | ForEach-Object { $_.Current.Name })
            if (($names -contains '发送') -and ($names -notcontains '插话') -and ($names -notcontains '排队')) { return }
            Start-Sleep -Milliseconds 250
        } while ([datetime]::UtcNow -lt $deadline)
        throw 'Vela did not return to idle'
    }
    function Send-VelaPrompt([string]$Text) {
        Wait-VelaIdle
        Set-VelaValue '消息草稿' $Text
        Wait-VelaButton '发送'
        Invoke-VelaControl '发送'
    }
    function Wait-VelaCard([bool]$Present) {
        Wait-VelaText '需要你的批准' $Present
    }
    function Approve-VelaWithText {
        Set-VelaValue '消息草稿' '允许这一次'
        Wait-VelaButton '允许这一次'
        Invoke-VelaControl '允许这一次'
        Wait-VelaCard $false
        Wait-VelaIdle
    }
    function Save-VelaScreenshot([string]$Name) {
        if (!$EvidenceDir) { return }
        New-Item -ItemType Directory -Force -Path $EvidenceDir | Out-Null
        $process.Refresh()
        $hwnd = $process.MainWindowHandle
        $rect = New-Object VelaWindowCapture+RECT
        if (![VelaWindowCapture]::GetWindowRect($hwnd, [ref]$rect)) { throw 'GetWindowRect failed' }
        $width = $rect.Right - $rect.Left
        $height = $rect.Bottom - $rect.Top
        if ($width -le 0 -or $height -le 0) { throw 'Invalid Vela window bounds' }
        $bitmap = New-Object System.Drawing.Bitmap($width, $height)
        $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
        try {
            $graphics.CopyFromScreen($rect.Left, $rect.Top, 0, 0, $bitmap.Size)
            $path = Join-Path $EvidenceDir "$Name.png"
            $bitmap.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
            Write-Host "Saved approval evidence: $path"
        } finally {
            $graphics.Dispose()
            $bitmap.Dispose()
        }
    }

    $null = Wait-VelaText '新建会话' $true
    Invoke-VelaButtonContaining $ApprovalTask
    $null = Wait-VelaText '消息草稿' $true
    Wait-VelaIdle

    Send-VelaPrompt '审批写入'
    Wait-VelaCard $true
    $null = Wait-VelaText 'kernel:write_file:approval.txt' $true
    $null = Wait-VelaText 'NATIVE_APPROVAL' $true
    $null = Wait-VelaText '需要确认后继续。' $true
    Save-VelaScreenshot 'approval-write-card'
    Approve-VelaWithText
    Save-VelaScreenshot 'approval-write-allowed'

    Send-VelaPrompt '审批写入拒绝'
    Wait-VelaCard $true
    $null = Wait-VelaText 'kernel:write_file:approval-denied.txt' $true
    Save-VelaScreenshot 'approval-write-deny-card'
    Invoke-VelaControl '拒绝'
    Wait-VelaCard $false
    $null = Wait-VelaText '用户拒绝' $true
    Wait-VelaIdle
    Save-VelaScreenshot 'approval-write-denied'

    Send-VelaPrompt '审批创建'
    Wait-VelaCard $true
    $null = Wait-VelaText '创建任务：审批创建任务' $true
    $null = Wait-VelaText '引擎：vela-builtin' $true
    Save-VelaScreenshot 'approval-create-card'
    Approve-VelaWithText
    $null = Wait-VelaText '审批创建任务' $true
    Save-VelaScreenshot 'approval-create-allowed'

    Send-VelaPrompt "审批跨任务读取 $OtherTask"
    Wait-VelaCard $true
    $null = Wait-VelaText "kernel:vela_task:task:$OtherTask" $true
    Save-VelaScreenshot 'approval-cross-task-card'
    Approve-VelaWithText
    Save-VelaScreenshot 'approval-cross-task-allowed'

    Send-VelaPrompt '审批创建拒绝'
    $null = Wait-VelaText '禁止建任务' $true
    Wait-VelaIdle
    Save-VelaScreenshot 'approval-rule-denied'
    Write-Host 'PASS: Windows desktop approval gates verified creation, cross-task read, write, text approval, button denial and rule denial'
    exit 0
}

if ($Mission) {
    $tasks = @(Get-Content -Raw -LiteralPath $Mission | ConvertFrom-Json)
    if ($tasks.Count -ne 3) { throw 'Expected three managed worktrees' }
    $null = Wait-VelaText '新建会话' $true
    $null = Wait-VelaText '待办收件箱' $true
    Start-Sleep -Milliseconds 750
    function Open-Worktree($Task) {
        Write-Host "Opening $($Task.title)"
        Invoke-VelaControl '待办收件箱'
        $null = Wait-VelaText '当前环境中待处理' $true
        Invoke-VelaControl '工作树'
        $null = Wait-VelaText '显示已分配的端口' $true
        $deadline = [datetime]::UtcNow.AddSeconds(12)
        do {
            foreach ($item in Get-VelaElements) {
                $name = $item.Current.Name
                if ($item.Current.ControlType -eq [System.Windows.Automation.ControlType]::Button -and
                    $name.StartsWith($Task.title) -and $name.Contains($Task.path) -and
                    $name.Contains("WEB_PORT $($Task.ports.WEB_PORT)")) {
                    Invoke-VelaControl $name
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
        $edit.SetFocus()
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
        $null = Wait-VelaText '休眠任务' $true
        Invoke-VelaControl '休眠任务'
        $null = Wait-VelaText '唤醒任务' $true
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
