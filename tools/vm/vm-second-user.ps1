# Elevated: a second Windows user in the test VM (apps/desktop/e2e/vm-two-users-e2e.mjs).
#   -Action setup : standard user "second" with a new password, Remote Desktop on for the local subnet, the
#                   first user's session disconnected; prints RESULT <password>
#   -Action start : TetherQS in that user's session, devtools 9336 -> VM port 9336; -SameId: with the ID the
#                   customer's TetherQS stored, as up to 0.7.0
#   -Action state : sessions, TetherQS processes with their owner and session, "moved to" lines of the log
#   -Action stop  : sign the user out, Remote Desktop off again, user and profile removed, the first user back on the screen
param([ValidateSet('setup', 'start', 'state', 'stop')][string]$Action = 'state', [switch]$SameId)
try {
  $cfg = Get-Content 'C:\vms\payload\bench.json' | ConvertFrom-Json
  $cred = New-Object PSCredential('bench', (ConvertTo-SecureString $cfg.password -AsPlainText -Force))
  $pw = 'Aa1' + [guid]::NewGuid().ToString('N').Substring(0, 16)
  Invoke-Command -VMName 'tether-bench' -Credential $cred -ArgumentList $Action, $pw, [bool]$SameId -ScriptBlock {
    param($Action, $pw, $SameId)
    $ts = 'HKLM:\System\CurrentControlSet\Control\Terminal Server'
    $rule = 'Test RDP second user'
    if ($Action -eq 'setup') {
      $sec = ConvertTo-SecureString $pw -AsPlainText -Force
      if (Get-LocalUser second -ErrorAction SilentlyContinue) { Set-LocalUser second -Password $sec } else { New-LocalUser second -Password $sec -PasswordNeverExpires | Out-Null; Add-LocalGroupMember -SID S-1-5-32-545 -Member second }
      Add-LocalGroupMember -SID S-1-5-32-555 -Member second -ErrorAction SilentlyContinue
      Set-ItemProperty $ts fDenyTSConnections 0
      # No privacy questions at the first sign-in.
      New-Item 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\OOBE' -Force | Set-ItemProperty -Name DisablePrivacyExperience -Value 1
      Remove-NetFirewallRule -DisplayName $rule -ErrorAction SilentlyContinue
      New-NetFirewallRule -DisplayName $rule -Direction Inbound -Protocol TCP -LocalPort 3389, 9336 -RemoteAddress LocalSubnet -Action Allow | Out-Null
      netsh interface portproxy add v4tov4 listenport=9336 listenaddress=0.0.0.0 connectport=9337 connectaddress=127.0.0.1 | Out-Null
      # Windows 11 shows one user at a time: with the first one on the screen, the second would have to answer
      # "Another user is signed in". Disconnected as by "Switch user", their programs go on.
      query user | Select-String 'console' | ForEach-Object { if ("$_" -match '\s(\d+)\s+Active') { tsdiscon $Matches[1] } }
      "RESULT $pw"
    }
    if ($Action -eq 'start') {
      $from = 'C:\Users\customer\AppData\Roaming\Tether-QS\config\Tether-QS.toml'
      $dir = 'C:\Users\second\AppData\Roaming\Tether-QS\config'
      # The VM starts a TetherQS at every sign-in: not that one, it has made its own ID already.
      Get-CimInstance Win32_Process -Filter "Name='TetherQS.exe'" | Where-Object { (Invoke-CimMethod -InputObject $_ -MethodName GetOwner).User -eq 'second' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }
      Start-Sleep 2
      if ($SameId) {
        Remove-Item (Split-Path $dir) -Recurse -Force -ErrorAction SilentlyContinue
        New-Item -ItemType Directory -Force $dir | Out-Null
        Get-Content $from | Where-Object { $_ -match '^(enc_)?id\s*=' } | Set-Content "$dir\Tether-QS.toml" -Encoding ASCII
        icacls 'C:\Users\second\AppData\Roaming\Tether-QS' /grant 'second:(OI)(CI)F' /T | Out-Null
      }
      # The VM's default profile names a proxy that is gone; to a test relay on a port of its own there is no way round it.
      Set-ItemProperty "Registry::HKEY_USERS\$((Get-LocalUser second).SID)\Software\Microsoft\Windows\CurrentVersion\Internet Settings" ProxyEnable 0
      Set-Content C:\Users\Public\Downloads\start-qs2.cmd "@echo off`r`nset WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9337`r`nstart `"`" `"C:\Users\Public\Downloads\TetherQS.exe`"" -Encoding ASCII
      Register-ScheduledTask -TaskName 'qs2' -Action (New-ScheduledTaskAction -Execute 'C:\Users\Public\Downloads\start-qs2.cmd') -Principal (New-ScheduledTaskPrincipal -UserId second -LogonType Interactive) -Force | Out-Null
      Start-ScheduledTask 'qs2'; Start-Sleep 5; Unregister-ScheduledTask 'qs2' -Confirm:$false
      'RESULT started'
    }
    if ($Action -eq 'state') {
      'RESULT'
      query user
      Get-CimInstance Win32_Process -Filter "Name='TetherQS.exe'" | ForEach-Object { "qs $($_.ProcessId) session $($_.SessionId) $((Invoke-CimMethod -InputObject $_ -MethodName GetOwner).User)" }
      Get-ChildItem 'C:\Users\second\AppData\Roaming\Tether-QS\log' -Recurse -Filter *.log -ErrorAction SilentlyContinue | Select-String 'moved to' | ForEach-Object { $_.Line }
    }
    if ($Action -eq 'stop') {
      Get-CimInstance Win32_Process -Filter "Name='TetherQS.exe'" | Where-Object { (Invoke-CimMethod -InputObject $_ -MethodName GetOwner).User -eq 'second' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }
      query user | Select-String '^\s*second\s' | ForEach-Object { if ("$_" -match '\s(\d+)\s+(Active|Disc)') { logoff $Matches[1] } }
      Start-Sleep 5
      Set-ItemProperty $ts fDenyTSConnections 1
      Remove-NetFirewallRule -DisplayName $rule -ErrorAction SilentlyContinue
      netsh interface portproxy delete v4tov4 listenport=9336 listenaddress=0.0.0.0 | Out-Null
      Get-CimInstance Win32_UserProfile | Where-Object LocalPath -eq 'C:\Users\second' | Remove-CimInstance
      Remove-LocalUser second; Remove-Item C:\Users\Public\Downloads\start-qs2.cmd -ErrorAction SilentlyContinue
      # The first user back on the screen: only SYSTEM may do that without their password.
      query user | Select-String '^\s*customer\s' | ForEach-Object { if ("$_" -match '\s(\d+)\s+Disc') {
        Register-ScheduledTask -TaskName 'con1' -User SYSTEM -Action (New-ScheduledTaskAction -Execute tscon.exe -Argument "$($Matches[1]) /dest:console") -Force | Out-Null
        Start-ScheduledTask 'con1'; Start-Sleep 3; Unregister-ScheduledTask 'con1' -Confirm:$false
      } }
      'RESULT stopped'
      query user
    }
  }
} catch { "FAILED: $($_.Exception.Message)" }
