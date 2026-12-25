# Elevated: a window in the customer's session of the test VM that writes down what is typed into it
# (apps/desktop/e2e/vm-console-e2e.mjs).
#   -Action start -Kind line|psreadline|terminal|form -Layout de|us
#       line: ReadLine in a classic console, psreadline: the PowerShell prompt there (put '<text>'),
#       terminal: ReadLine in Windows Terminal (portable, unpacked in C:\Users\Public\wt), form: a normal text field
#   -Action read : what has arrived, base64 of UTF-8
#   -Action stop : close it, English layout again
param([ValidateSet('start', 'read', 'stop')][string]$Action = 'read', [string]$Kind = 'line', [string]$Layout = 'us')
try {
  $cfg = Get-Content 'C:\vms\payload\bench.json' | ConvertFrom-Json
  $cred = New-Object PSCredential('bench', (ConvertTo-SecureString $cfg.password -AsPlainText -Force))
  Invoke-Command -VMName 'tether-bench' -Credential $cred -ArgumentList $Action, $Kind, $Layout -ScriptBlock {
    param($Action, $Kind, $Layout)
    $d = 'C:\Users\Public\tether-console'
    $run = {
      param($body)
      Set-Content "$d\go.ps1" $body -Encoding UTF8
      $a = New-ScheduledTaskAction -Execute 'powershell.exe' -Argument "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File $d\go.ps1"
      Register-ScheduledTask -TaskName 'tether-console' -Action $a -Principal (New-ScheduledTaskPrincipal -UserId customer -LogonType Interactive) -Force | Out-Null
      Start-ScheduledTask -TaskName 'tether-console'
      Start-Sleep 7
      Unregister-ScheduledTask -TaskName 'tether-console' -Confirm:$false
    }
    $close = { Get-CimInstance Win32_Process | Where-Object { $_.CommandLine -like '*tether-console\in-*' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue } }
    New-Item -ItemType Directory -Force $d | Out-Null
    icacls $d /grant 'customer:(OI)(CI)M' | Out-Null
    if ($Action -eq 'start') {
      & $close
      Remove-Item "$d\out.txt", "$d\ready" -ErrorAction SilentlyContinue
      Set-Content "$d\in-line.ps1" -Encoding UTF8 '[Console]::InputEncoding = [Text.Encoding]::Unicode; Set-Content C:\Users\Public\tether-console\ready 1; while ($true) { $l = [Console]::ReadLine(); [IO.File]::AppendAllText("C:\Users\Public\tether-console\out.txt", $l + "`n") }'
      Set-Content "$d\in-prompt.ps1" -Encoding UTF8 'function global:put($t) { [IO.File]::AppendAllText("C:\Users\Public\tether-console\out.txt", $t + "`n") }; Set-Content C:\Users\Public\tether-console\ready 1'
      Set-Content "$d\in-form.ps1" -Encoding UTF8 @'
Add-Type -AssemblyName System.Windows.Forms
$f = New-Object Windows.Forms.Form; $f.Text = 'tether-console'; $f.WindowState = 'Maximized'
$t = New-Object Windows.Forms.TextBox; $t.Multiline = $true; $t.Dock = 'Fill'; $f.Controls.Add($t)
$t.add_TextChanged({ [IO.File]::WriteAllText('C:\Users\Public\tether-console\out.txt', $t.Text.Replace("`r", '') + "`n") })
$f.add_Shown({ Set-Content C:\Users\Public\tether-console\ready 1 })
[Windows.Forms.Application]::Run($f)
'@
      $ps = 'powershell.exe -NoProfile -ExecutionPolicy Bypass'
      $start = switch ($Kind) {
        'line' { "Start-Process conhost.exe -ArgumentList '$ps -File $d\in-line.ps1' -WindowStyle Maximized" }
        'psreadline' { "Start-Process conhost.exe -ArgumentList '$ps -NoExit -File $d\in-prompt.ps1' -WindowStyle Maximized" }
        'terminal' { "Start-Process (Get-ChildItem C:\Users\Public\wt -Recurse -Filter WindowsTerminal.exe)[0].FullName -ArgumentList '-M $ps -File $d\in-line.ps1'" }
        'form' { "Start-Process powershell.exe -ArgumentList '-NoProfile -ExecutionPolicy Bypass -File $d\in-form.ps1' -WindowStyle Hidden" }
      }
      $lang = if ($Layout -eq 'de') { 'de-DE' } else { 'en-US' }
      & $run "Set-WinUserLanguageList $lang -Force`r`nStart-Sleep 2`r`n$start"
      for ($i = 0; $i -lt 60 -and -not (Test-Path "$d\ready"); $i++) { Start-Sleep 1 }
      Start-Sleep 3 # the prompt after it
      if (-not (Test-Path "$d\ready")) { throw "$Kind did not start" }
      "RESULT started: $((Get-CimInstance Win32_Process | Where-Object { $_.CommandLine -like '*tether-console\in-*' } | ForEach-Object Name) -join ',')"
    }
    if ($Action -eq 'read') { "RESULT $(if (Test-Path "$d\out.txt") { [Convert]::ToBase64String([IO.File]::ReadAllBytes("$d\out.txt")) })" }
    if ($Action -eq 'stop') { & $close; & $run 'Set-WinUserLanguageList en-US -Force'; Remove-Item $d -Recurse -Force; 'RESULT stopped' }
  }
} catch { "FAILED: $($_.Exception.Message)" }
