# The installed app with its Windows service in the test VM (apps/desktop/e2e/vm-service-e2e.mjs).
#   -Action begin  : checkpoint "before-service-e2e"; the VM must be off and stays off
#   -Action end    : back to that checkpoint, which is then removed; the VM is off again
#   -Action start / stop / restart : start and restart wait for the signed-in user and print the address
# Hyper-V writes the checkpoint beside the VM's disk: "begin" needs an account that may write there (C:\vms:
# an elevated shell). Without a checkpoint nothing that changes the VM runs.
#   -Action signin : the VM's administrator signs in by itself from now on; restarts. Only "end" undoes it.
#   -Action copy   -File <here> -To <there>
#   -Action exec   -File <script.ps1>  : run it as the VM's administrator (elevated, session 0)
#   -Action user   -File <script.ps1> [-User customer] [-Exe <powershell.exe under another name>]:
#                    run it without elevation in the session of that signed-in user
#   -Action keys   -Codes 'E0 4B E0 CB 1C 9C' : scan codes on the VM's console (reach prompts)
# Every action ends with RESULT and the output. Scripts may hold test passwords: delete them afterwards.
param([ValidateSet('begin', 'end', 'start', 'stop', 'restart', 'signin', 'copy', 'exec', 'user', 'keys')][string]$Action, [string]$File = '', [string]$To = '',
  [string]$User = 'customer', [string]$Exe = 'powershell.exe', [string]$Codes = '', [string]$Checkpoint = 'before-service-e2e')
$vm = 'tether-bench'
try {
  $cfg = Get-Content 'C:\vms\payload\bench.json' | ConvertFrom-Json
  $cred = New-Object PSCredential('bench', (ConvertTo-SecureString $cfg.password -AsPlainText -Force))
  # From inside: turning it off from here loses what was just written.
  function Stop-Bench { if ((Get-VM $vm).State -ne 'Off') { Stop-VM $vm -Force; while ((Get-VM $vm).State -ne 'Off') { Start-Sleep 2 } } }
  function Start-Bench {
    if ((Get-VM $vm).State -eq 'Off') { Start-VM $vm }
    for ($i = 0; $i -lt 90; $i++) {
      Start-Sleep 3
      $ip = (Get-VMNetworkAdapter -VMName $vm).IPAddresses | Where-Object { $_ -match '^\d+\.' } | Select-Object -First 1
      # The shell of whoever signs in automatically.
      if ($ip -and (Invoke-Command -VMName $vm -Credential $cred -ErrorAction SilentlyContinue { [bool](Get-Process explorer -ErrorAction SilentlyContinue) })) { return $ip }
    }
    throw 'nobody signed in within the time'
  }
  if ($Action -in 'copy', 'exec', 'user', 'signin' -and -not (Get-VMSnapshot -VMName $vm -Name $Checkpoint -ErrorAction SilentlyContinue)) { throw "no checkpoint ${Checkpoint}: nothing is changed without a way back" }
  $out = switch ($Action) {
    'begin' {
      if ((Get-VM $vm).State -ne 'Off') { throw 'the VM runs: shut it down first' }
      if (Get-VMSnapshot -VMName $vm -Name $Checkpoint -ErrorAction SilentlyContinue) { throw "checkpoint $Checkpoint exists: run -Action end first" }
      $type = (Get-VM $vm).CheckpointType
      Set-VM $vm -CheckpointType Standard # "Disabled" would refuse it
      try { Checkpoint-VM $vm -SnapshotName $Checkpoint -ErrorAction Stop } finally { Set-VM $vm -CheckpointType $type }
    }
    'end' {
      $c = Get-VMSnapshot -VMName $vm -Name $Checkpoint -ErrorAction Stop
      if ((Get-VM $vm).State -ne 'Off') { Stop-VM $vm -TurnOff -Force }
      $type = (Get-VM $vm).CheckpointType
      Restore-VMSnapshot $c -Confirm:$false -ErrorAction Stop
      Remove-VMSnapshot $c -ErrorAction Stop
      while ((Get-VM $vm).OperationalStatus -match 'Merging|Snapshot') { Start-Sleep 2 } # the same words in every language
      Set-VM $vm -CheckpointType $type
      "$((Get-VM $vm).State), checkpoints: $(@(Get-VMSnapshot -VMName $vm).Name -join ', ')"
    }
    'start' { Start-Bench }
    'stop' { Stop-Bench; (Get-VM $vm).State }
    'restart' { Stop-Bench; Start-Bench }
    'signin' {
      Invoke-Command -VMName $vm -Credential $cred -ArgumentList $cfg.password {
        param($pw)
        $k = 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon'
        Set-ItemProperty $k AutoAdminLogon '1'; Set-ItemProperty $k DefaultUserName 'bench'; Set-ItemProperty $k DefaultPassword $pw
      }
      Stop-Bench; Start-Bench
    }
    'copy' { $s = New-PSSession -VMName $vm -Credential $cred; Copy-Item $File -Destination $To -ToSession $s -Force -ErrorAction Stop; Remove-PSSession $s; 'copied' }
    'exec' { Invoke-Command -VMName $vm -Credential $cred -FilePath $File | Out-String -Width 4000 }
    'user' {
      Invoke-Command -VMName $vm -Credential $cred -ArgumentList $User, $Exe, (Get-Content $File -Raw) {
        param($user, $exe, $text)
        $d = 'C:\Users\Public\tether-service'; $n = "$d\" + [guid]::NewGuid().ToString('N').Substring(0, 8)
        New-Item -ItemType Directory -Force $d | Out-Null
        icacls $d /grant '*S-1-5-32-545:(OI)(CI)M' | Out-Null
        Set-Content "$n.ps1" $text -Encoding UTF8
        # The result appears under its name only when it is complete.
        $run = "& '$n.ps1' *>&1 | Out-String -Width 4000 | Set-Content '$n.tmp' -Encoding UTF8; Rename-Item '$n.tmp' '$n.txt'"
        $t = "svc-$(Split-Path $n -Leaf)"
        Register-ScheduledTask $t -Action (New-ScheduledTaskAction -Execute $exe -Argument "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -Command `"$run`"") -Principal (New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive) -Force | Out-Null
        Start-ScheduledTask $t
        for ($i = 0; $i -lt 240 -and -not (Test-Path "$n.txt"); $i++) { Start-Sleep -Milliseconds 500 }
        Unregister-ScheduledTask $t -Confirm:$false
        if (Test-Path "$n.txt") { Get-Content "$n.txt" -Raw } else { "no result from $user" }
        Remove-Item "$n.*" -Force -ErrorAction SilentlyContinue
      }
    }
    'keys' {
      $c = Get-CimInstance -Namespace root\virtualization\v2 -ClassName Msvm_ComputerSystem -Filter "ElementName='$vm'"
      $kb = Get-CimInstance -Namespace root\virtualization\v2 -ClassName Msvm_Keyboard -Filter "SystemName='$($c.Name)'"
      foreach ($b in $Codes -split ',') {
        (Invoke-CimMethod -InputObject $kb -MethodName TypeScancodes -Arguments @{ scancodes = [byte[]]@($b.Trim() -split ' ' | ForEach-Object { [Convert]::ToByte($_, 16) }) }).ReturnValue
        Start-Sleep -Milliseconds 300
      }
    }
  }
  'RESULT'
  $out
} catch { "FAILED: $($_.Exception.Message)" }
