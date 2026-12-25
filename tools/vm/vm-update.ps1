# The unattended update (docs/unattended.md, "Testing the updates") in the test VM: refused, waiting,
# rolled back, installed; then --set-password. Debug builds with test keys only. The web server runs in
# the VM itself, so nothing listens on the host.
#   vm-run.ps1 vm-update.ps1 -Dir C:\upd [-Only corrupt,good]
# <Dir>: test-admin.key, test-updater.key (test_index keys), test_index.exe, and old.exe (0.7.90),
# new.exe (0.7.91), broken.exe (0.7.92, --server exits at once). -Keep leaves Tether installed.
# -Only session -Tech <tether.exe>: the update waits for a real session, held by that technician app on
# an invisible desktop here, and installs once it has ended.
param([Parameter(Mandatory)][string]$Dir, [string]$Only = '', [string]$Tech = '', [switch]$Keep)
$ErrorActionPreference = 'Stop'
$script:fail = 0
function Write-Case($name, $ok, $detail) {
  if (-not $ok) { $script:fail++ }
  "$(if ($ok) { 'PASS' } else { 'FAIL' })  $name  $detail"
}
function Test-Wanted($name) { -not $Only -or ($Only -split ',') -contains $name }
$s = $null
try {
  $cfg = Get-Content 'C:\vms\payload\bench.json' | ConvertFrom-Json
  $cred = New-Object PSCredential('bench', (ConvertTo-SecureString $cfg.password -AsPlainText -Force))
  $s = New-PSSession -VMName 'tether-bench' -Credential $cred

  # Helpers inside the VM; they stay defined in the session.
  $helpers = {
    $dir = 'C:\Program Files\Tether'; $exe = "$dir\tether.exe"; $upd = "$dir\update"; $state = "$upd\state.json"
    function Get-Ver { if (Test-Path $exe) { (& $exe --version | Out-String).Trim() } else { '' } }
    function Get-Hosts { @(Get-CimInstance Win32_Process -Filter "Name='tether.exe'" | Where-Object { $_.CommandLine -match '--server' }).Count }
    function Get-Windows { @(Get-CimInstance Win32_Process -Filter "Name='tether.exe'" | Where-Object { $_.CommandLine -notmatch '--(service|server|cm)' }).Count }
    function Get-Svc { [string](Get-Service Tether -ErrorAction SilentlyContinue).Status }
    function Get-UpdLog([datetime]$since) {
      $roots = 'C:\Windows\System32\config\systemprofile\AppData\Roaming\Tether', 'C:\Windows\ServiceProfiles\LocalService\AppData\Roaming\Tether', 'C:\ProgramData\Tether'
      foreach ($f in Get-ChildItem $roots -Recurse -Filter *.log -ErrorAction SilentlyContinue | Where-Object LastWriteTime -ge $since) {
        foreach ($l in Get-Content $f.FullName -ErrorAction SilentlyContinue) {
          if ($l -match '(\d{4}-\d\d-\d\d \d\d:\d\d:\d\d)' -and [datetime]$Matches[1] -ge $since.AddSeconds(-1) -and ($l -match 'unattended update|the update failed|back in place|cannot put|hosts again|starting the setup|installed and hosts')) { $l }
        }
      }
    }
    # A fresh attempt: no state, service restarted. Returns the time before the restart.
    function Restart-Try {
      $t = Get-Date
      if (Test-Path $state) { Remove-Item $state -Force }
      Restart-Service Tether -Force
      $t
    }
    function Wait-Log([datetime]$since, [string]$pattern, [int]$seconds) {
      for ($end = (Get-Date).AddSeconds($seconds); (Get-Date) -lt $end; Start-Sleep 3) {
        $l = @(Get-UpdLog $since)
        if ($l -match $pattern) { return $l }
      }
      @(Get-UpdLog $since)
    }
    function Get-StateFile { if (Test-Path $state) { Get-Content $state -Raw } else { '' } }
  }
  Invoke-Command -Session $s $helpers

  function Publish($file, $version, [string[]]$options) {
    & "$Dir\test_index.exe" publish $Dir windows-x86_64 "$Dir\$file" $version @options | Out-Null
    if ($LASTEXITCODE) { throw "test_index: $LASTEXITCODE" }
    $sub = 'www\download\stable\technician\windows-x86_64'
    $name = "Tether_${version}_x64-setup.exe"
    $kind = "$version $($options -contains 'corrupt')"
    if ($script:served -ne $kind) { Copy-Item "$Dir\$sub\$name" -Destination "C:\bench\upd\$sub\$name" -ToSession $s -Force; $script:served = $kind }
    Copy-Item "$Dir\www\download\stable\releases.json" -Destination 'C:\bench\upd\www\download\stable\releases.json' -ToSession $s -Force
  }

  Invoke-Command -Session $s {
    if (Test-Path $exe) { throw 'Tether is already installed in the VM; uninstall it first' }
    New-Item -ItemType Directory -Force C:\bench\upd\www\download\stable\technician\windows-x86_64 | Out-Null
  }
  $mine = $true
  Copy-Item "$Dir\old.exe" -Destination C:\bench\upd\old.exe -ToSession $s -Force
  Invoke-Command -Session $s {
    # Static files only, on this machine only.
    @'
$l = New-Object Net.HttpListener; $l.Prefixes.Add('http://127.0.0.1:8000/'); $l.Start()
while ($true) {
  $c = $l.GetContext(); $r = $c.Response
  try {
    $p = 'C:\bench\upd\www' + ($c.Request.Url.AbsolutePath -replace '/', '\')
    Add-Content C:\bench\upd\hits.log "$(Get-Date -Format s) $($c.Request.HttpMethod) $($c.Request.Url.AbsolutePath) $(Test-Path $p -PathType Leaf)"
    if ($p -notmatch '\.\.' -and (Test-Path $p -PathType Leaf)) { $b = [IO.File]::ReadAllBytes($p); $r.ContentLength64 = $b.Length; $r.OutputStream.Write($b, 0, $b.Length) } else { $r.StatusCode = 404 }
  } catch {} finally { try { $r.Close() } catch {} }
}
'@ | Set-Content -Encoding ascii C:\bench\upd\serve.ps1
    # Before the restart below: services see machine variables only after one.
    [Environment]::SetEnvironmentVariable('TETHER_DEV_API', 'http://127.0.0.1:8000', 'Machine')
    schtasks /create /tn TetherUpdServe /tr 'powershell -NoProfile -ExecutionPolicy Bypass -File C:\bench\upd\serve.ps1' /sc onstart /ru SYSTEM /rl highest /f | Out-Null
  }
  Publish 'new.exe' '0.7.91' @('halted')
  # From inside: Restart-VM is a reset and loses what was just written to the registry.
  $boot = { (Get-CimInstance Win32_OperatingSystem).LastBootUpTime }
  $before = Invoke-Command -Session $s $boot
  Invoke-Command -Session $s { shutdown /r /t 1 /f }
  Remove-PSSession $s -ErrorAction SilentlyContinue; $s = $null
  for ($i = 0; -not $s; $i++) {
    Start-Sleep 5
    try {
      $s = New-PSSession -VMName 'tether-bench' -Credential $cred
      if ((Invoke-Command -Session $s $boot) -le $before) { Remove-PSSession $s; $s = $null }
    } catch { $s = $null; if ($i -gt 40) { throw } }
  }
  Invoke-Command -Session $s $helpers
  Start-Sleep 20
  $r = Invoke-Command -Session $s {
    $p = Start-Process C:\bench\upd\old.exe -ArgumentList '/S' -Wait -PassThru
    Start-Process $exe -ArgumentList '--install-service'
    for ($i = 0; $i -lt 60 -and ((Get-Svc) -ne 'Running' -or -not (Get-Hosts)); $i++) { Start-Sleep 1 }
    Start-Sleep 5
    # This runs in session 0, like a deployment: no window or tray icon may stay behind there.
    $left = Get-Windows
    @{ code = $p.ExitCode; left = $left; ver = Get-Ver; svc = Get-Svc; hosts = Get-Hosts; id = (& $exe --get-id | Out-String).Trim() }
  }
  $id = $r.id
  Write-Case 'install' ($r.ver -eq '0.7.90' -and $r.svc -eq 'Running' -and -not $r.left) "$($r.ver) $($r.svc) hosts=$($r.hosts) windows=$($r.left)"

  # Offers that must leave the old version in place. Third: what the log must say ('' = nothing at all).
  $quiet = @(
    @('corrupt', @('corrupt'), 'unattended update: 0\.7\.91: '),
    @('halted', @('halted'), ''),
    @('expired', @('expired'), ''),
    @('ramp', @('ramp'), '')
  )
  foreach ($q in $quiet) {
    if (-not (Test-Wanted $q[0])) { continue }
    Publish 'new.exe' '0.7.91' $q[1]
    $r = Invoke-Command -Session $s -ArgumentList $q[2] {
      param($want)
      $t = Restart-Try
      $l = Wait-Log $t $(if ($want) { $want } else { 'installing' }) 100
      @{ ver = Get-Ver; svc = Get-Svc; log = $l; state = Get-StateFile; asked = [bool](Get-Content C:\bench\upd\hits.log | Where-Object { $_ -match 'releases.json True' -and [datetime]($_ -split ' ')[0] -ge $t.AddSeconds(-1) }) }
    }
    $said = if ($q[2]) { [bool]($r.log -match $q[2]) } else { -not ($r.log -match 'installing') }
    Write-Case $q[0] ($r.ver -eq '0.7.90' -and $r.asked -and $said -and $r.state -notmatch '"installs":[1-9]') "asked=$($r.asked) state=$($r.state) | $($r.log -join ' / ')"
  }

  if (Test-Wanted 'policy') {
    Publish 'new.exe' '0.7.91' @()
    $r = Invoke-Command -Session $s {
      New-Item 'HKLM:\SOFTWARE\Policies\Tether' -Force | Out-Null
      Set-ItemProperty 'HKLM:\SOFTWARE\Policies\Tether' PolicyJson '{"update.enabled":{"state":"off"}}'
      $t = Restart-Try; $l = Wait-Log $t 'installing' 100
      Remove-Item 'HKLM:\SOFTWARE\Policies\Tether' -Recurse
      @{ ver = Get-Ver; log = $l }
    }
    Write-Case 'policy' ($r.ver -eq '0.7.90' -and -not ($r.log -match 'installing')) "$($r.log -join ' / ')"
  }

  if (Test-Wanted 'inuse') {
    Publish 'new.exe' '0.7.91' @()
    $r = Invoke-Command -Session $s {
      Register-ScheduledTask TetherUpdUi -Action (New-ScheduledTaskAction -Execute $exe) -Principal (New-ScheduledTaskPrincipal -UserId customer -LogonType Interactive) -Force | Out-Null
      Start-ScheduledTask TetherUpdUi
      Start-Sleep 12
      $open = Get-Windows
      $t = Restart-Try; $l = Wait-Log $t 'waits until|installing' 100
      $o = @{ open = $open; ver = Get-Ver; log = $l; state = Get-StateFile }
      # Closed again while no update may run: the next cases start from here.
      Stop-Service Tether -Force
      Get-Process tether -ErrorAction SilentlyContinue | Stop-Process -Force
      schtasks /delete /tn TetherUpdUi /f | Out-Null
      $o
    }
    Write-Case 'inuse' ($r.open -and $r.ver -eq '0.7.90' -and [bool]($r.log -match 'waits until')) "windows=$($r.open) state=$($r.state) | $($r.log -join ' / ')"
  }

  if (Test-Wanted 'junction') {
    Publish 'new.exe' '0.7.91' @()
    $r = Invoke-Command -Session $s {
      Stop-Service Tether -Force -ErrorAction SilentlyContinue
      Get-Process tether -ErrorAction SilentlyContinue | Stop-Process -Force
      if (Test-Path $upd) { Remove-Item $upd -Recurse -Force }
      New-Item -ItemType Directory -Force C:\bench\elsewhere | Out-Null
      Set-Content C:\bench\elsewhere\keep.txt 'x'
      New-Item -ItemType Junction -Path $upd -Target C:\bench\elsewhere | Out-Null
      $t = Restart-Try; $l = Wait-Log $t 'unattended update: 0\.7\.91: ' 100
      $o = @{ ver = Get-Ver; log = $l; kept = (@(Get-ChildItem C:\bench\elsewhere).Name -join ',') }
      cmd /c rmdir $upd
      $o
    }
    Write-Case 'junction' ($r.ver -eq '0.7.90' -and $r.kept -eq 'keep.txt' -and -not ($r.log -match 'starting the setup')) "folder=$($r.kept) | $($r.log -join ' / ')"
  }

  if (Test-Wanted 'broken') {
    Publish 'broken.exe' '0.7.92' @()
    $r = Invoke-Command -Session $s {
      $t = Restart-Try; $l = Wait-Log $t 'hosts again' 420
      Start-Sleep 5
      @{ ver = Get-Ver; svc = Get-Svc; hosts = Get-Hosts; log = $l; state = Get-StateFile; id = (& $exe --get-id | Out-String).Trim() }
    }
    Write-Case 'broken' ($r.ver -eq '0.7.90' -and $r.svc -eq 'Running' -and $r.hosts -ge 1 -and $r.id -eq $id -and $r.log -match 'hosts again: true' -and $r.state -match '"installs":1') "$($r.ver) $($r.svc) hosts=$($r.hosts) state=$($r.state) | $($r.log -join ' / ')"
  }

  if ($Tech -and (Test-Wanted 'session')) {
    Publish 'new.exe' '0.7.91' @()
    $pw = 'Aa1-' + [guid]::NewGuid().ToString('N')
    Invoke-Command -Session $s -ArgumentList $pw { param($pw) $pw | & $exe --set-password | Out-Null }
    $env:TETHER_PROFILE = 'host-tech'; $env:TETHER_E2E_PW = $pw
    $p = [int](& "$PSScriptRoot\..\..\apps\desktop\e2e\hidden-run.ps1" -Exe $Tech -Args "--connect $id --password-env TETHER_E2E_PW" | Select-Object -Last 1)
    Start-Sleep 20
    # The restart cuts the session; the technician's app reconnects before most first checks (5-60 s).
    $r = Invoke-Command -Session $s { $t = Restart-Try; $l = Wait-Log $t 'waits until|installing' 100; Start-Sleep 20; @{ t = $t; ver = Get-Ver; log = @(Get-UpdLog $t); state = Get-StateFile } }
    Write-Case 'session' ($r.ver -eq '0.7.90' -and [bool]($r.log -match 'waits until') -and -not ($r.log -match 'installing')) "state=$($r.state) | $($r.log -join ' / ')"
    Stop-Process -Id $p -Force
    $r = Invoke-Command -Session $s -ArgumentList $r.t { param($t) $l = Wait-Log $t '0\.7\.91 is installed$' 420; @{ ver = Get-Ver; svc = Get-Svc; log = $l } }
    Write-Case 'session-ended' ($r.ver -eq '0.7.91' -and $r.svc -eq 'Running') "$($r.ver) $($r.svc) | $($r.log -join ' / ')"
  }

  if (Test-Wanted 'good') {
    Publish 'new.exe' '0.7.91' @()
    $r = Invoke-Command -Session $s {
      # Nobody signed in: only the logon screen.
      foreach ($l in (quser 2>$null | Select-Object -Skip 1)) { if ($l -match '\s(\d+)\s+(Active|Disc)') { logoff $Matches[1] } }
      Start-Sleep 10
      $users = @(quser 2>$null | Select-Object -Skip 1).Count
      $t = Restart-Try; $l = Wait-Log $t '0\.7\.91 is installed$' 420
      # Who may write in the folder: SYSTEM S-1-5-18, Administrators S-1-5-32-544, TrustedInstaller.
      $acl = Get-Acl $upd
      $others = $acl.Access | Where-Object { $_.AccessControlType -eq 'Allow' -and ($_.FileSystemRights -band [Security.AccessControl.FileSystemRights]'Write, Delete, ChangePermissions, TakeOwnership') } |
        ForEach-Object { try { $_.IdentityReference.Translate([Security.Principal.SecurityIdentifier]).Value } catch { [string]$_.IdentityReference } } | Where-Object { $_ -notin 'S-1-5-18', 'S-1-5-32-544', 'S-1-3-0' -and $_ -notlike 'S-1-5-80-*' }
      @{ users = $users; ver = Get-Ver; svc = Get-Svc; hosts = Get-Hosts; log = $l; state = Get-StateFile; id = (& $exe --get-id | Out-String).Trim(); others = ($others -join ','); left = (@(Get-ChildItem $upd).Name -join ',') }
    }
    Write-Case 'good' (-not $r.users -and $r.ver -eq '0.7.91' -and $r.svc -eq 'Running' -and $r.hosts -ge 1 -and $r.id -eq $id -and -not $r.state) "signed in=$($r.users) $($r.ver) $($r.svc) hosts=$($r.hosts) state=$($r.state) left=$($r.left) | $($r.log -join ' / ')"
    Write-Case 'good-acl' (-not $r.others) "others that may write: '$($r.others)'"
  }

  if (Test-Wanted 'password') {
    $good = 'Aa1-' + [guid]::NewGuid().ToString('N')
    $r = Invoke-Command -Session $s -ArgumentList $good {
      param($good)
      $o = [ordered]@{}
      $good | & $exe --set-password | Out-Null; $o['good 0'] = $LASTEXITCODE
      'abc' | & $exe --set-password 2>&1 | Out-Null; $o['weak 7'] = $LASTEXITCODE
      '' | & $exe --set-password 2>&1 | Out-Null; $o['empty 2'] = $LASTEXITCODE
      & $exe --password $good 2>&1 | Out-Null; $o['old command 2'] = $LASTEXITCODE
      # As SYSTEM, the way a deployment tool runs it.
      "`$p = '$good'; `$p | & '$exe' --set-password | Out-Null; Set-Content C:\bench\upd\sys.txt `$LASTEXITCODE" | Set-Content C:\bench\upd\setpw.ps1
      schtasks /create /tn TetherUpdPw /tr 'powershell -NoProfile -ExecutionPolicy Bypass -File C:\bench\upd\setpw.ps1' /sc once /st 00:00 /ru SYSTEM /f 2>$null | Out-Null
      Remove-Item C:\bench\upd\sys.txt -ErrorAction SilentlyContinue
      schtasks /run /tn TetherUpdPw | Out-Null
      for ($i = 0; $i -lt 40 -and -not (Test-Path C:\bench\upd\sys.txt); $i++) { Start-Sleep 1 }
      $o['system 0'] = [string](Get-Content C:\bench\upd\sys.txt -ErrorAction SilentlyContinue)
      Remove-Item C:\bench\upd\setpw.ps1; schtasks /delete /tn TetherUpdPw /f | Out-Null
      New-Item 'HKLM:\SOFTWARE\Policies\Tether' -Force | Out-Null
      Set-ItemProperty 'HKLM:\SOFTWARE\Policies\Tether' PolicyJson '{"security.permanent-password":{"state":"off"}}'
      $good | & $exe --set-password 2>&1 | Out-Null; $o['policy 5'] = $LASTEXITCODE
      Remove-Item 'HKLM:\SOFTWARE\Policies\Tether' -Recurse
      Stop-Service Tether -Force; Get-Process tether -ErrorAction SilentlyContinue | Stop-Process -Force
      $good | & $exe --set-password 2>&1 | Out-Null; $o['stopped 9'] = $LASTEXITCODE
      Start-Service Tether
      $o
    }
    $bad = @($r.Keys | Where-Object { [string]$r[$_] -ne ($_ -split ' ')[-1] })
    Write-Case 'password' ($bad.Count -eq 0) (($r.Keys | ForEach-Object { "$_ -> $($r[$_])" }) -join ', ')
  }
} catch { $script:fail++; "FAILED: $($_.Exception.Message) (line $($_.InvocationInfo.ScriptLineNumber))" }
finally {
  if ($s -and $mine -and -not $Keep) {
    $r = Invoke-Command -Session $s {
      schtasks /end /tn TetherUpdServe 2>$null | Out-Null; schtasks /delete /tn TetherUpdServe /f 2>$null | Out-Null
      [Environment]::SetEnvironmentVariable('TETHER_DEV_API', $null, 'Machine')
      if (Test-Path "$dir\uninstall.exe") { Start-Process "$dir\uninstall.exe" -ArgumentList '/S' -Wait; for ($i = 0; $i -lt 60 -and (Test-Path $exe); $i++) { Start-Sleep 1 } }
      Remove-Item C:\bench\upd, C:\bench\elsewhere -Recurse -Force -ErrorAction SilentlyContinue
      @{ folder = ((Test-Path $exe) -or (Test-Path $upd)); files = (@(Get-ChildItem $upd -Recurse -Force -ErrorAction SilentlyContinue).Name -join ','); svc = Get-Svc }
    }
    Write-Case 'uninstall' (-not $r.folder -and -not $r.svc) "program or update folder left=$($r.folder) $($r.files) service='$($r.svc)'"
  }
  if ($s) { Remove-PSSession $s }
}
"$(if ($script:fail) { "$($script:fail) FAILED" } else { 'ALL PASSED' })"
exit [int][bool]$script:fail
