# Elevated: TetherQS across a restart, and blocked input on an installed host, in the customer's session of
# the test VM (apps/desktop/e2e/vm-restart-e2e.mjs, vm-block-e2e.mjs).
#   -Action prepare : the VM's own start of TetherQS at sign-in off (it would hide the result), its web view
#                     answers on port 9333 however it is started
#   -Action state   : RESULT {"boot":unix time,"signedin":…,"runs":TetherQS with a window's process,"entries":[start entries that name TetherQS]}
#   -Action signout : what a restart that never came leaves (an entry written now), then sign out; the customer
#                     is signed in again by itself
#   -Action restore : undo prepare and signout
#   -Action option -Value Y|N : "Allow blocking mouse and keyboard" of the installed Tether
#   -Action input   : RESULT 1 a program in the customer's session can move the mouse, RESULT 0 it is blocked
param([ValidateSet('prepare', 'state', 'signout', 'restore', 'option', 'input')][string]$Action = 'state', [ValidateSet('Y', 'N')][string]$Value = 'N')
try {
  $cfg = Get-Content 'C:\vms\payload\bench.json' | ConvertFrom-Json
  $cred = New-Object PSCredential('bench', (ConvertTo-SecureString $cfg.password -AsPlainText -Force))
  Invoke-Command -VMName 'tether-bench' -Credential $cred -ArgumentList $Action, $Value -ScriptBlock {
    param($Action, $Value)
    $sid = (Get-LocalUser customer).SID.Value
    $hive = "Registry::HKEY_USERS\$sid"
    $cv = "$hive\Software\Microsoft\Windows\CurrentVersion"
    $logon = 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon'
    $qs = 'C:\Users\Public\Downloads\TetherQS.exe'
    if ($Action -eq 'prepare') {
      Remove-ItemProperty "$cv\Run" -Name TetherQS -ErrorAction SilentlyContinue
      Set-ItemProperty "$hive\Environment" -Name WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS -Value '--remote-debugging-port=9333'
      'RESULT prepared'
    }
    if ($Action -eq 'state') {
      $entries = foreach ($k in 'Run', 'RunOnce') {
        (Get-Item "$cv\$k" -ErrorAction SilentlyContinue).Property | ForEach-Object { "$k\$_ = $((Get-ItemProperty "$cv\$k").$_)" }
      }
      'RESULT ' + (@{
        boot = [DateTimeOffset]::new((Get-CimInstance Win32_OperatingSystem).LastBootUpTime).ToUnixTimeSeconds()
        signedin = [bool](Get-Process explorer -IncludeUserName -ErrorAction SilentlyContinue | Where-Object UserName -like '*\customer')
        runs = [bool](Get-Process TetherQS -ErrorAction SilentlyContinue)
        entries = @($entries | Where-Object { $_ -like '*TetherQS*' })
      } | ConvertTo-Json -Compress)
    }
    if ($Action -eq 'signout') {
      Get-Process TetherQS -ErrorAction SilentlyContinue | Stop-Process -Force
      Set-ItemProperty $logon ForceAutoLogon '1'
      New-Item "$cv\RunOnce" -ErrorAction SilentlyContinue | Out-Null
      Set-ItemProperty "$cv\RunOnce" -Name 'Tether-QS' -Value "`"$qs`" --after-restart $([DateTimeOffset]::UtcNow.ToUnixTimeSeconds())"
      logoff (Get-Process explorer -IncludeUserName | Where-Object UserName -like '*\customer')[0].SessionId
      'RESULT signed out'
    }
    if ($Action -eq 'restore') {
      Remove-ItemProperty $logon ForceAutoLogon -ErrorAction SilentlyContinue
      Remove-ItemProperty "$hive\Environment" -Name WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS -ErrorAction SilentlyContinue
      Remove-ItemProperty "$cv\RunOnce" -Name 'Tether-QS' -ErrorAction SilentlyContinue
      Set-ItemProperty "$cv\Run" -Name TetherQS -Value 'C:\Users\Public\Downloads\start-qs.cmd'
      'RESULT restored'
    }
    if ($Action -eq 'option') {
      & 'C:\Program Files\Tether\tether.exe' --option enable-block-input $Value | Out-Null
      Start-Sleep 2
      "RESULT $((& 'C:\Program Files\Tether\tether.exe' --option enable-block-input | Out-String).Trim())"
    }
    if ($Action -eq 'input') {
      $d = 'C:\Users\Public\tether-block'
      New-Item -ItemType Directory -Force $d | Out-Null
      icacls $d /grant 'customer:(OI)(CI)M' | Out-Null
      Remove-Item "$d\out.txt" -ErrorAction SilentlyContinue
      # SendInput returns 0 while another program blocks the input. One pixel to the right and back.
      Set-Content "$d\probe.ps1" -Encoding UTF8 @'
Add-Type -TypeDefinition 'using System; using System.Runtime.InteropServices; public static class P {
  [StructLayout(LayoutKind.Sequential)] public struct M { public int dx, dy; public uint data, flags, time; public IntPtr extra; }
  [StructLayout(LayoutKind.Sequential)] public struct I { public uint type; public M m; }
  [DllImport("user32.dll", SetLastError = true)] static extern uint SendInput(uint n, I[] i, int size);
  public static uint Move(int dx) { var i = new I[1]; i[0].m.dx = dx; i[0].m.flags = 1; return SendInput(1, i, Marshal.SizeOf(typeof(I))); } }'
$r = [P]::Move(1); [void][P]::Move(-1)
Set-Content 'C:\Users\Public\tether-block\out.txt' $r
'@
      $a = New-ScheduledTaskAction -Execute 'powershell.exe' -Argument "-NoProfile -WindowStyle Hidden -ExecutionPolicy Bypass -File $d\probe.ps1"
      Register-ScheduledTask -TaskName 'tether-block' -Action $a -Principal (New-ScheduledTaskPrincipal -UserId customer -LogonType Interactive) -Force | Out-Null
      Start-ScheduledTask -TaskName 'tether-block'
      for ($i = 0; $i -lt 40 -and -not (Test-Path "$d\out.txt"); $i++) { Start-Sleep -Milliseconds 500 }
      Start-Sleep -Milliseconds 300
      $r = Get-Content "$d\out.txt" -ErrorAction SilentlyContinue
      Unregister-ScheduledTask -TaskName 'tether-block' -Confirm:$false
      Remove-Item $d -Recurse -Force -ErrorAction SilentlyContinue
      "RESULT $r"
    }
  }
} catch { "FAILED: $($_.Exception.Message)" }
