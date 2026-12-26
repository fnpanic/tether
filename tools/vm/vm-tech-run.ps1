# Elevated: run the technician app INSIDE the VM, in the logged-on customer's session (nothing opens
# on the host PC). Profile "vm-tech" (own identity, own single-instance lock), WebView2 debugging on
# 127.0.0.1:9232, port proxy 0.0.0.0:9235 -> 9232 for the host's test.
#   run-elevated.ps1 vm-tech-run.ps1 -Exe C:\cargo-target\tether\release\tether.exe   copy the build
#   run-elevated.ps1 vm-tech-run.ps1 -Connect 123456789 [-Password pw]                start a session
#   run-elevated.ps1 vm-tech-run.ps1 -Stop                                             end it
param([string]$Exe = '', [string]$Connect = '', [string]$Password = '', [switch]$Stop)
Start-Transcript -Path 'C:\vms\vm-tech-run.log' -Force | Out-Null
try {
  $cfg = Get-Content 'C:\vms\payload\bench.json' | ConvertFrom-Json
  $cred = New-Object PSCredential('bench', (ConvertTo-SecureString $cfg.password -AsPlainText -Force))
  $s = New-PSSession -VMName 'tether-bench' -Credential $cred
  $dir = 'C:\Users\Public\TetherTech'
  if ($Exe) {
    Invoke-Command -Session $s -ArgumentList $dir -ScriptBlock {
      param($dir)
      New-Item -ItemType Directory -Force $dir | Out-Null
      Get-CimInstance Win32_Process -Filter "Name='tether.exe'" | Where-Object { $_.ExecutablePath -like "$dir*" } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }
      Start-Sleep 1
    }
    Copy-Item $Exe -Destination (Join-Path $dir 'tether.exe') -ToSession $s -Force
    Invoke-Command -Session $s -ArgumentList $dir -ScriptBlock {
      param($dir)
      $exe = Join-Path $dir 'tether.exe'
      "@echo off`r`nset TETHER_PROFILE=vm-tech`r`nset WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9232`r`nstart `"`" `"$exe`" %*`r`n" | Set-Content -Encoding ascii (Join-Path $dir 'start.cmd')
      netsh interface portproxy delete v4tov4 listenport=9235 listenaddress=0.0.0.0 2>$null | Out-Null
      netsh interface portproxy add v4tov4 listenport=9235 listenaddress=0.0.0.0 connectport=9232 connectaddress=127.0.0.1 | Out-Null
      Get-NetFirewallRule -DisplayName 'Test CDP tech' -ErrorAction SilentlyContinue | Remove-NetFirewallRule
      New-NetFirewallRule -DisplayName 'Test CDP tech' -Direction Inbound -Protocol TCP -LocalPort 9235 -RemoteAddress LocalSubnet -Action Allow | Out-Null
      # The PC's address changes when it restarts: the rule for TetherQS must not name the old one.
      Set-NetFirewallRule -DisplayName 'Test CDP' -RemoteAddress LocalSubnet -ErrorAction SilentlyContinue
      "installed: $((Get-Item $exe).VersionInfo.ProductVersion)"
    }
  }
  if ($Stop -or $Connect) {
    Invoke-Command -Session $s -ArgumentList $dir -ScriptBlock {
      param($dir)
      schtasks /end /tn TetherTechE2E 2>$null | Out-Null
      Get-CimInstance Win32_Process -Filter "Name='tether.exe'" | Where-Object { $_.ExecutablePath -like "$dir*" } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }
      'stopped'
    }
  }
  if ($Connect) {
    if ($Connect -notmatch '^\d{6,12}$') { throw "bad id $Connect" }
    Invoke-Command -Session $s -ArgumentList $dir, $Connect, $Password -ScriptBlock {
      param($dir, $id, $sessionPw)
      $start = Join-Path $dir 'start.cmd'
      $launcher = Join-Path $dir 'run-pw.cmd'
      $run = "`"$start`" --connect $id"
      # -Password: handed over in the environment (--password-env), never on a command line; the
      # one-off launcher holding it is deleted once the app has started.
      if ($sessionPw) {
        "@echo off`r`nset TETHER_E2E_PW=$sessionPw`r`ncall `"$start`" --connect $id --password-env TETHER_E2E_PW`r`n" | Set-Content -Encoding ascii $launcher
        $run = "`"$launcher`""
      }
      # Interactive only (no stored password): runs in the logged-on customer's session.
      schtasks /create /tn TetherTechE2E /tr $run /sc once /st 00:00 /ru customer /it /f 2>&1 | Out-String
      schtasks /run /tn TetherTechE2E 2>&1 | Out-String
      Start-Sleep 4
      Remove-Item $launcher -ErrorAction SilentlyContinue
      "running: $(@(Get-CimInstance Win32_Process -Filter "Name='tether.exe'" | Where-Object { $_.ExecutablePath -like "$dir*" }).Count)"
      "started --connect $id"
    }
  }
} catch { "FAILED: $($_.Exception.Message)" } finally { Stop-Transcript | Out-Null }
