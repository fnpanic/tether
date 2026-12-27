# Elevated: TetherQS across a restart, and blocked input on an installed host, in the customer's session of
# the test VM (apps/desktop/e2e/vm-restart-e2e.mjs, vm-block-e2e.mjs).
#   -Action prepare : the VM's own start of TetherQS at sign-in off (it would hide the result), its web view
#                     answers on port 9333 however it is started
#   -Action state   : RESULT {"boot":unix time,"signedin":…,"runs":TetherQS with a window's process,"entries":[start entries that name TetherQS]}
#   -Action signout : what a restart that never came leaves (an entry written now), then sign out; the customer
#                     is signed in again by itself
#   -Action restore : undo prepare and signout
#   -Action option -Value Y|N : "Allow blocking mouse and keyboard" of the installed Tether
#   -Action input   : RESULT {"at":the pointer before,"mouse":…,"key":…,"program":…}: what arrives in the customer's
#                     session from the VM's own mouse and keyboard and from another program there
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
      # The number as written by after_restart.rs (mark).
      $up = [int]((Get-Date) - (Get-CimInstance Win32_OperatingSystem).LastBootUpTime).TotalSeconds
      Set-ItemProperty "$cv\RunOnce" -Name 'Tether-QS' -Value "`"$qs`" --after-restart $([DateTimeOffset]::UtcNow.ToUnixTimeSeconds() - [Math]::Min(60, $up -shr 1))"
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
      Remove-Item $d -Recurse -Force -ErrorAction SilentlyContinue
      New-Item -ItemType Directory -Force $d | Out-Null
      icacls $d /grant 'customer:(OI)(CI)M' | Out-Null
      # Looks at what arrives, not at what SendInput returns: that is 1 while the input is blocked, too.
      Set-Content "$d\probe.ps1" -Encoding UTF8 @'
Add-Type -ReferencedAssemblies System.Drawing -TypeDefinition 'using System; using System.Drawing; using System.Runtime.InteropServices; public static class P {
  [StructLayout(LayoutKind.Sequential)] public struct M { public int dx, dy; public uint data, flags, time; public IntPtr extra; }
  [StructLayout(LayoutKind.Sequential)] public struct I { public uint type; public M m; }
  [DllImport("user32.dll")] static extern uint SendInput(uint n, I[] i, int size);
  [DllImport("user32.dll")] static extern bool GetCursorPos(out Point p);
  [DllImport("user32.dll")] static extern short GetAsyncKeyState(int k);
  public static string Pos() { Point p; if (!GetCursorPos(out p)) throw new Exception("no cursor"); return p.X + "," + p.Y; }
  public static bool Shift() { return GetAsyncKeyState(16) != 0; }
  public static void Move(int dx) { var i = new I[1]; i[0].m.dx = dx; i[0].m.flags = 1; SendInput(1, i, Marshal.SizeOf(typeof(I))); } }'
$d = 'C:\Users\Public\tether-block'
$at = [P]::Pos()
[P]::Move($(if ([int]$at.Split(',')[0] -gt 500) { -200 } else { 200 })); Start-Sleep -Milliseconds 300
$from = [P]::Pos()
$r = @{ at = $at; program = $from -ne $at; mouse = $false; key = $false }
[void][P]::Shift()
Set-Content "$d\ready" ''
for ($i = 0; $i -lt 1200 -and -not (Test-Path "$d\stop"); $i++) {
  if ([P]::Pos() -ne $from) { $r.mouse = $true }
  if ([P]::Shift()) { $r.key = $true }
  Start-Sleep -Milliseconds 50
}
Set-Content "$d\out.tmp" ($r | ConvertTo-Json -Compress); Rename-Item "$d\out.tmp" out.txt
'@
      $a = New-ScheduledTaskAction -Execute 'powershell.exe' -Argument "-NoProfile -WindowStyle Hidden -ExecutionPolicy Bypass -File $d\probe.ps1"
      Register-ScheduledTask -TaskName 'tether-block' -Action $a -Principal (New-ScheduledTaskPrincipal -UserId customer -LogonType Interactive) -Force | Out-Null
      Start-ScheduledTask -TaskName 'tether-block'
      for ($i = 0; $i -lt 60 -and -not (Test-Path "$d\ready"); $i++) { Start-Sleep -Milliseconds 500 }
      if (-not (Test-Path "$d\ready")) { Stop-ScheduledTask -TaskName 'tether-block' } # started too late: no answer
    }
  }
  if ($Action -eq 'input') {
    # The VM's own mouse and keyboard, as the person in front of it uses them.
    $c = Get-CimInstance -Namespace root\virtualization\v2 -ClassName Msvm_ComputerSystem -Filter "ElementName='tether-bench'"
    $m, $kb = 'Msvm_SyntheticMouse', 'Msvm_Keyboard' | ForEach-Object { Get-CimInstance -Namespace root\virtualization\v2 -ClassName $_ -Filter "SystemName='$($c.Name)'" }
    $sent = foreach ($x in 300, 700) { (Invoke-CimMethod -InputObject $m -MethodName SetAbsolutePosition -Arguments @{ horizontalPosition = $x; verticalPosition = 700 }).ReturnValue; Start-Sleep -Milliseconds 300 }
    $sent = @($sent) + @(foreach ($b in 0x2A, 0xAA) { (Invoke-CimMethod -InputObject $kb -MethodName TypeScancodes -Arguments @{ scancodes = [byte[]]$b }).ReturnValue; Start-Sleep -Milliseconds 300 }) # left Shift
    $r = Invoke-Command -VMName 'tether-bench' -Credential $cred -ScriptBlock {
      $d = 'C:\Users\Public\tether-block'
      Start-Sleep -Milliseconds 500
      Set-Content "$d\stop" ''
      for ($i = 0; $i -lt 40 -and -not (Test-Path "$d\out.txt"); $i++) { Start-Sleep -Milliseconds 500 }
      Get-Content "$d\out.txt" -ErrorAction SilentlyContinue
      Unregister-ScheduledTask -TaskName 'tether-block' -Confirm:$false
      Remove-Item $d -Recurse -Force -ErrorAction SilentlyContinue
    }
    # Input that was never sent, or never looked for, must not count as blocked.
    if ("$sent" -ne '0 0 0 0') { throw "Hyper-V did not send the input: $sent" }
    if (-not $r) { throw 'no answer from the probe' }
    "RESULT $r"
  }
} catch { "FAILED: $($_.Exception.Message)" }
