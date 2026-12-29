# The installed app with its Windows service in the test VM (apps/desktop/e2e/vm-service-e2e.mjs).
#   -Action begin  : checkpoint "before-service-e2e"; the VM must be off and stays off
#   -Action end    : back to that checkpoint, which is then removed; the VM is off again
#   -Action start / stop / restart : start and restart wait for the signed-in user and print the address
# Hyper-V writes the checkpoint beside the VM's disk: "begin" needs an account that may write there (C:\vms:
# an elevated shell). Without a checkpoint nothing that changes the VM runs.
# With -NoCheckpoint, where Hyper-V cannot write one, these two take its place, and nothing else runs between them:
#   -Action save    -File <here.json> : the start state into that file, Tether's data copied aside in the VM
#   -Action restore -File <here.json> : everything back, also after an interrupted run. While anything differs, or there
#                    is no start state to compare with, it fails and keeps the copies and the start state; -Accept: look at
#                    the differences first, this deletes both
#   -Action copy   -File <here> -To <there>
#   -Action exec   -File <script.ps1>  : run it as the VM's administrator (elevated, session 0)
#   -Action user   -File <script.ps1> [-User customer] [-Exe <powershell.exe under another name>]:
#                    run it without elevation in the session of that signed-in user
#   -Action keys   -Codes 'E0 4B E0 CB 1C 9C' : scan codes on the VM's console (reach prompts)
#   -Action click  -Codes '960 540' : the left mouse button there on the VM's screen, in pixels
# Every action ends with RESULT and the output. Scripts may hold test passwords: delete them afterwards.
param([ValidateSet('begin', 'end', 'start', 'stop', 'restart', 'save', 'restore', 'copy', 'exec', 'user', 'keys', 'click')][string]$Action, [string]$File = '', [string]$To = '',
  [string]$User = 'customer', [string]$Exe = 'powershell.exe', [string]$Codes = '', [string]$Checkpoint = 'before-service-e2e', [switch]$NoCheckpoint, [switch]$Accept)
$vm = 'tether-bench'
try {
  $cfg = Get-Content 'C:\vms\payload\bench.json' | ConvertFrom-Json
  $cred = New-Object PSCredential('bench', (ConvertTo-SecureString $cfg.password -AsPlainText -Force))
  # From inside: turning it off from here loses what was just written.
  function Stop-Bench { if ((Get-VM $vm).State -ne 'Off') { Stop-VM $vm -Force; while ((Get-VM $vm).State -ne 'Off') { Start-Sleep 2 } } }
  function Start-Bench {
    for ($i = 0; $i -lt 90; $i++) {
      # Again and again: a PC short of memory refuses it for a while.
      if ((Get-VM $vm).State -eq 'Off') { try { Start-VM $vm -ErrorAction Stop } catch { $why = $_.Exception.Message } }
      Start-Sleep 3
      $ip = (Get-VMNetworkAdapter -VMName $vm).IPAddresses | Where-Object { $_ -match '^\d+\.' } | Select-Object -First 1
      # The shell of whoever signs in automatically.
      if ($ip -and (Invoke-Command -VMName $vm -Credential $cred -ErrorAction SilentlyContinue { [bool](Get-Process explorer -ErrorAction SilentlyContinue) })) { return $ip }
    }
    throw "nobody signed in within the time $why"
  }
  function Invoke-AsUser($who, $with, $text) {
    Invoke-Command -VMName $vm -Credential $cred -ArgumentList $who, $with, $text {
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
  $undo = Join-Path $PSScriptRoot 'vm-service-undo.ps1'
  $list = 'cmdkey /list | Out-String'
  if ($NoCheckpoint) {
    if ($Action -in 'begin', 'end') { throw 'save and restore take the place of begin and end' }
    if ($Action -in 'copy', 'exec', 'user' -and -not (Invoke-Command -VMName $vm -Credential $cred { Test-Path 'C:\service-test-saved\complete' })) { throw 'nothing was saved: nothing is changed without a way back' }
  } elseif ($Action -in 'save', 'restore') { throw 'only with -NoCheckpoint' }
  elseif ($Action -in 'copy', 'exec', 'user' -and -not (Get-VMSnapshot -VMName $vm -Name $Checkpoint -ErrorAction SilentlyContinue)) { throw "no checkpoint ${Checkpoint}: nothing is changed without a way back" }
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
    'save' {
      if (Test-Path $File) { throw "$File exists: -Action restore first" }
      # The state is written here before the first copy is made there.
      $state = ''
      Invoke-Command -VMName $vm -Credential $cred -FilePath $undo -ArgumentList 'save' -ErrorAction Stop | ForEach-Object { if (-not $state) { $state = "$_"; [IO.File]::WriteAllText($File, $state) } }
      if (-not (Invoke-Command -VMName $vm -Credential $cred { Test-Path 'C:\service-test-saved\complete' })) { throw 'the copies are not complete' }
      "saved: $([Math]::Round((Invoke-Command -VMName $vm -Credential $cred { (Get-ChildItem C:\service-test-saved -Recurse -File -Force | Measure-Object Length -Sum).Sum }) / 1MB)) MB in the VM"
      Add-Content "$File.customer" ((Invoke-AsUser 'customer' 'powershell.exe' $list) -join "`n")
    }
    'restore' {
      # The test's own entries only; the customer signs in by itself after a start.
      if (Invoke-Command -VMName $vm -Credential $cred { Test-Path 'C:\service-test-saved\complete' }) {
        Invoke-AsUser 'customer' 'powershell.exe' "cmd /c 'cmdkey /delete:`"refresh-token vmtest 0.Tether sign-in`"'" | Out-Null
        Invoke-Command -VMName $vm -Credential $cred { cmd /c 'cmdkey /delete:"refresh-token vmtest 0.Tether sign-in"' } | Out-Null
        $now = Invoke-AsUser 'customer' 'powershell.exe' $list
      }
      $r = Invoke-Command -VMName $vm -Credential $cred -FilePath $undo -ArgumentList 'undo' -ErrorAction Stop
      $r
      # Nothing to undo: saving failed before anything was changed, or all is back already.
      if ((Test-Path $File) -and $r -notcontains 'nothing to undo') {
        $a = [IO.File]::ReadAllText($File) | ConvertFrom-Json
        $b = Invoke-Command -VMName $vm -Credential $cred -FilePath $undo -ArgumentList 'state' -ErrorAction Stop | ConvertFrom-Json
        # Windows' own token for this sign-in ("Saved for this logon only") comes and goes; no restart keeps it.
        if ($now -and (Test-Path "$File.customer")) { $a.credentials += @((Get-Content "$File.customer") -match 'Target:' -notmatch 'SSO_POP_Device'); $b.credentials += @($now -split '\r?\n' -match 'Target:' -notmatch 'SSO_POP_Device') }
        $d = @(foreach ($p in $a.PSObject.Properties.Name) {
            Compare-Object @($a.$p | ForEach-Object { "$_".Trim() }) @($b.$p | ForEach-Object { "$_".Trim() }) | Sort-Object InputObject | ForEach-Object { "$(if ($_.SideIndicator -eq '<=') { 'before' } else { 'now   ' }) ${p}: $($_.InputObject)" }
          })
        $d
        "differences: $($d.Count)"
        if ($d -and -not $Accept) { throw "the VM is not as before: the copies stay in C:\service-test-saved, the start state in $File`n$($d -join "`n")" }
      } elseif ($r -contains 'undone' -and -not $Accept) { throw "no start state in ${File}: not compared, the copies stay in C:\service-test-saved" }
      "copies left: $(Invoke-Command -VMName $vm -Credential $cred -FilePath $undo -ArgumentList 'done' -ErrorAction Stop)"
      foreach ($f in $File, "$File.customer") { if (Test-Path $f) { Move-Item $f "$f.last" -Force } }
    }
    'copy' { $s = New-PSSession -VMName $vm -Credential $cred; Copy-Item $File -Destination $To -ToSession $s -Force -ErrorAction Stop; Remove-PSSession $s; 'copied' }
    'exec' {
      # A "throw" over there is only an error message here: the last line says that the script got to its end.
      $o = @(Invoke-Command -VMName $vm -Credential $cred -ErrorVariable e -ScriptBlock ([scriptblock]::Create((Get-Content $File -Raw) + "`n'END-OF-SCRIPT'")))
      if ("$($o[-1])" -ne 'END-OF-SCRIPT') { throw "the script stopped: $($e | Select-Object -Last 1)" }
      $o | Select-Object -SkipLast 1 | Out-String -Width 4000
    }
    'user' { Invoke-AsUser $User $Exe (Get-Content $File -Raw) }
    'click' {
      $c = Get-CimInstance -Namespace root\virtualization\v2 -ClassName Msvm_ComputerSystem -Filter "ElementName='$vm'"
      $m = Get-CimInstance -Namespace root\virtualization\v2 -ClassName Msvm_SyntheticMouse -Filter "SystemName='$($c.Name)'"
      $x, $y = $Codes -split ' '
      (Invoke-CimMethod -InputObject $m -MethodName SetAbsolutePosition -Arguments @{ horizontalPosition = [int]$x; verticalPosition = [int]$y }).ReturnValue
      (Invoke-CimMethod -InputObject $m -MethodName ClickButton -Arguments @{ buttonIndex = [uint32]1 }).ReturnValue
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
