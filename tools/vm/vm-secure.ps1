# Elevated: lock screen, administrator prompt and a browser field in the customer's session of the
# test VM (apps/desktop/e2e/vm-secure-e2e.mjs).
#   -Action lock    : lock the customer's session
#   -Action browser : Edge with one text field; -Action read: its text, base64 of UTF-8
#   -Action state   : locked=, consent=, admincmd= (a cmd.exe of the administrator in the customer's session),
#                     bench= (that administrator is signed in at the screen)
#   -Action stop    : close what this started; restarts the VM (automatic sign-in) if it was locked
param([ValidateSet('lock', 'browser', 'read', 'state', 'stop')][string]$Action = 'state')
try {
  $cfg = Get-Content 'C:\vms\payload\bench.json' | ConvertFrom-Json
  $cred = New-Object PSCredential('bench', (ConvertTo-SecureString $cfg.password -AsPlainText -Force))
  Invoke-Command -VMName 'tether-bench' -Credential $cred -ArgumentList $Action -ScriptBlock {
    param($Action)
    $d = 'C:\Users\Public\tether-secure'
    $run = {
      param($exe, $arg)
      Register-ScheduledTask -TaskName 'tether-secure' -Action (New-ScheduledTaskAction -Execute $exe -Argument $arg) -Principal (New-ScheduledTaskPrincipal -UserId customer -LogonType Interactive) -Force | Out-Null
      Start-ScheduledTask -TaskName 'tether-secure'
      Start-Sleep 4
      Unregister-ScheduledTask -TaskName 'tether-secure' -Confirm:$false
    }
    $owned = { param($name, $user) @(Get-CimInstance Win32_Process -Filter "Name='$name'" | Where-Object { (Invoke-CimMethod -InputObject $_ -MethodName GetOwner -ErrorAction SilentlyContinue).User -eq $user }) }
    $edge = { Get-CimInstance Win32_Process -Filter "Name='msedge.exe'" | Where-Object { $_.CommandLine -like '*tether-secure*' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue } }
    if ($Action -eq 'lock') { & $run 'rundll32.exe' 'user32.dll,LockWorkStation'; 'RESULT locked' }
    if ($Action -eq 'browser') {
      Get-Process msedge -ErrorAction SilentlyContinue | Stop-Process -Force # no window of another run on top
      New-Item -ItemType Directory -Force $d | Out-Null
      icacls $d /grant 'customer:(OI)(CI)M' | Out-Null
      Set-Content "$d\field.html" -Encoding UTF8 '<!doctype html><meta charset="utf-8"><title>-</title><textarea autofocus style="position:fixed;inset:0;font-size:24px" oninput="document.title=btoa(unescape(encodeURIComponent(this.value)))"></textarea>'
      $exe = "${env:ProgramFiles(x86)}\Microsoft\Edge\Application\msedge.exe"
      & $run $exe "--user-data-dir=$d\profile --remote-debugging-port=9555 --no-first-run --start-maximized --app=file:///C:/Users/Public/tether-secure/field.html"
      'RESULT started'
    }
    if ($Action -eq 'read') { "RESULT $((Invoke-RestMethod 'http://127.0.0.1:9555/json' | Where-Object { $_.url -like '*field.html' })[0].title)" }
    if ($Action -eq 'state') {
      $sid = (Get-Process explorer -IncludeUserName | Where-Object { $_.UserName -like '*\customer' })[0].SessionId
      $cmd = @(& $owned 'cmd.exe' 'bench' | Where-Object { $_.SessionId -eq $sid })
      "RESULT locked=$([bool](Get-Process LogonUI -ErrorAction SilentlyContinue | Where-Object SessionId -eq $sid)) consent=$([bool](Get-Process consent -ErrorAction SilentlyContinue)) admincmd=$($cmd.Count -gt 0) bench=$([bool](quser 2>$null | Select-String '^\s*>?bench\s.*\s(Active|Aktiv)\s'))"
    }
    if ($Action -eq 'stop') {
      & $edge
      $restart = [bool](Get-Process LogonUI -ErrorAction SilentlyContinue) -or [bool](Get-Process explorer -IncludeUserName -ErrorAction SilentlyContinue | Where-Object { $_.UserName -like '*\bench' })
      & $owned 'cmd.exe' 'bench' | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
      Start-Sleep 1
      Remove-Item $d -Recurse -Force -ErrorAction SilentlyContinue
      if ($restart) { shutdown /r /t 1 | Out-Null }
      "RESULT stopped restart=$restart"
    }
  }
} catch { "FAILED: $($_.Exception.Message)" }
