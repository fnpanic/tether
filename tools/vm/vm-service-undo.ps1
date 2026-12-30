# Runs INSIDE the test VM (vm-service.ps1 -Action save / restore): the way back without a checkpoint.
#   save  : stops the apps, prints the start state, then copies aside what the test changes
#   undo  : everything back from the copies; may run again after it was interrupted
#   state : the state as JSON: names and short hashes, no values of secrets
#   done  : the copies are deleted
param([ValidateSet('save', 'undo', 'state', 'done')][string]$Do)
$ErrorActionPreference = 'Stop'; $ProgressPreference = 'SilentlyContinue'
$keep = 'C:\service-test-saved'
$app = 'C:\Program Files\Tether'
$audit = '{0CCE922B-69AE-11D9-BED3-505054503030}'
$users = 'C:\Users\Public', 'C:\Users\Default', 'C:\Users\All Users', 'C:\Users\Default User'
$profiles = @(Get-ChildItem C:\Users -Directory -Force | ForEach-Object FullName | Where-Object { $_ -notin $users }) + 'C:\Windows\ServiceProfiles\LocalService', 'C:\Windows\ServiceProfiles\NetworkService', 'C:\Windows\System32\config\systemprofile'
$sub = 'AppData\Roaming', 'AppData\Local', 'AppData\LocalLow', 'AppData\Local\Temp', 'AppData\Roaming\Microsoft\Windows\Start Menu\Programs', 'Desktop', 'Documents', 'Downloads', 'Videos'
$menu = 'C:\ProgramData\Microsoft\Windows\Start Menu\Programs'

# Every file and folder with "tether" in its name in the places Tether uses, and the folders the VM tests write to.
function Get-Places {
  foreach ($d in @($profiles | ForEach-Object { $p = $_; $sub | ForEach-Object { "$p\$_" } }) + 'C:\', 'C:\ProgramData', 'C:\Program Files', 'C:\Program Files (x86)', $menu, "$menu\Startup", 'C:\Users\Public', 'C:\Users\Public\Desktop') {
    if (Test-Path $d) { Get-ChildItem $d -Force | Where-Object { $_.Name -match 'tether' } | ForEach-Object FullName }
  }
  'C:\Users\Public\Downloads', 'C:\bench'
}
$testFiles = 'old-setup.exe', 'new-setup.exe', 'other.exe', 'client.ps1' | ForEach-Object { "C:\Users\Public\$_" }
function Get-Hives { Get-ChildItem Registry::HKEY_USERS | Where-Object PSChildName -match '^(S-1-5-(18|19|20)|S-1-5-21-[\d-]+)$' | ForEach-Object PSChildName }
# Put back as whole keys.
function Get-Keys {
  $u = 'Microsoft\Windows\CurrentVersion\Uninstall\Tether'
  "HKLM\SOFTWARE\tether", "HKLM\SOFTWARE\$u", "HKLM\SOFTWARE\WOW6432Node\$u", "HKLM\SOFTWARE\WOW6432Node\tether",
  'HKLM\SOFTWARE\Classes\.tether', 'HKLM\SOFTWARE\Classes\tether', 'HKLM\SOFTWARE\Classes\AppUserModelId\app.tether.desktop',
  'HKLM\SOFTWARE\Policies\Tether', 'HKLM\SOFTWARE\Policies\Microsoft\Edge', 'HKLM\SOFTWARE\Policies\Microsoft\Windows\OOBE'
  Get-Hives | ForEach-Object { "HKU\$_\SOFTWARE\tether"; "HKU\$_\SOFTWARE\Classes\tether"; "HKU\$_\SOFTWARE\Policies\Tether" }
}
# Single values of Windows that the test changes.
$values = @{ k = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System'; n = 'ConsentPromptBehaviorAdmin' }, @{ k = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System'; n = 'EnableLUA' }, @{ k = 'HKLM:\SYSTEM\CurrentControlSet\Control\Terminal Server'; n = 'fDenyTSConnections' },
  @{ k = 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon'; n = 'AutoAdminLogon' }
function Get-Reg($k) { "Registry::$($k -replace '^HKLM', 'HKEY_LOCAL_MACHINE' -replace '^HKU', 'HKEY_USERS')" }
function Invoke-Tool($exe) { $ErrorActionPreference = 'Continue'; $o = & $exe @args 2>&1 | Out-String; if ($LASTEXITCODE) { throw "$exe ${args}: $LASTEXITCODE $o" }; $o }
function Copy-Tree { $ErrorActionPreference = 'Continue'; $o = & robocopy.exe @args /COPYALL /DCOPY:DAT /IS /IT /B /R:3 /W:2 /NP /NFL /NDL /NJH 2>&1 | Out-String; if ($LASTEXITCODE -ge 8) { throw "robocopy ${args}: $LASTEXITCODE $o" } }
# The VM starts a TetherQS at the sign-in, on a busy PC later than any fixed time.
function Wait-SignIn {
  if ((Get-CimInstance Win32_OperatingSystem).LastBootUpTime -lt (Get-Date).AddMinutes(-10)) { return }
  for ($i = 0; $i -lt 90 -and -not (Get-Process TetherQS -ErrorAction SilentlyContinue); $i++) { Start-Sleep 1 }
}
function Stop-Apps {
  # Quiet for 10 seconds: the TetherQS of the sign-in may still be on its way.
  for ($i = $quiet = 0; $i -lt 40; $i++) {
    $p = @(Get-Process tether, tether.real, TetherQS, other, tether-manage -ErrorAction SilentlyContinue)
    if ($p) { $quiet = 0; $p | Stop-Process -Force -ErrorAction SilentlyContinue } elseif (++$quiet -gt 10) { return }
    Start-Sleep 1
  }
  throw 'Tether does not stop'
}
function Sum($bytes) { -join ([Security.Cryptography.SHA256]::Create().ComputeHash($bytes)[0..7] | ForEach-Object { $_.ToString('x2') }) }

function Get-State {
  $t = [Text.Encoding]::UTF8
  $s = [ordered]@{}
  $s.files = @(foreach ($p in Get-Places) {
      foreach ($f in @(Get-Item $p -Force) + @(if (Test-Path $p -PathType Container) { Get-ChildItem $p -Recurse -Force })) {
        $what = if ($f.PSIsContainer) { 'folder' } else { try { Sum ([IO.File]::ReadAllBytes($f.FullName)) } catch { "unreadable $($f.Length)" } }
        "$($f.FullName) | $what | $(Sum ($t.GetBytes((Get-Acl -LiteralPath $f.FullName).Sddl)))"
      }
    }) + @($testFiles | Where-Object { Test-Path $_ })
  # Per-user services end in a number that changes at every sign-in; Windows switches BITS between automatic and manual itself.
  $s.services = @(Get-CimInstance Win32_Service | Where-Object Name -notmatch '_[0-9a-f]{4,}$|^BITS$' | ForEach-Object { "$($_.Name) | $($_.StartMode) | $($_.StartName) | $($_.PathName)" })
  $s.programs = @('', '\WOW6432Node' | ForEach-Object { Get-ChildItem "HKLM:\SOFTWARE$_\Microsoft\Windows\CurrentVersion\Uninstall" } | ForEach-Object { "$($_.Name) $($_.GetValue('DisplayName')) $($_.GetValue('DisplayVersion'))" })
  $s.registry = @(foreach ($k in Get-Keys) { if (Test-Path (Get-Reg $k)) { @(Get-Item (Get-Reg $k)) + @(Get-ChildItem (Get-Reg $k) -Recurse) | ForEach-Object { $i = $_; "$($i.Name)"; foreach ($n in $i.GetValueNames()) { "$($i.Name) | $n = $($i.GetValue($n))" } } } })
  $s.run = @(foreach ($h in @('HKEY_LOCAL_MACHINE') + @(Get-Hives | ForEach-Object { "HKEY_USERS\$_" })) { foreach ($k in 'Run', 'RunOnce') { $i = Get-Item "Registry::$h\SOFTWARE\Microsoft\Windows\CurrentVersion\$k" -ErrorAction SilentlyContinue; if ($i) { foreach ($n in $i.GetValueNames()) { "$h $k | $n = $($i.GetValue($n))" } } } })
  $s.port_proxies = @((Invoke-Tool netsh interface portproxy show all) -split '\r?\n' | Where-Object { $_ -match '^\S+\s+\d+\s+\S+\s+\d+' } | ForEach-Object { $_ -replace '\s+', ' ' })
  $fw = Get-Item 'HKLM:\SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules'
  $s.firewall = @($fw.GetValueNames() | ForEach-Object { $fw.GetValue($_) } | Where-Object { $_ -match 'tether|Name=(Test|p2p|perf)' })
  $s.users = @(Get-LocalUser | ForEach-Object { "$($_.Name) | $($_.SID) | on=$($_.Enabled) | password of $($_.PasswordLastSet)" }) + @(Get-LocalGroup | ForEach-Object { $g = $_; try { Get-LocalGroupMember $g | ForEach-Object { "$($g.Name): $($_.SID)" } } catch { "$($g.Name): unreadable" } })
  $w = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon'
  $s.windows = @("sign-in by itself: $($w.AutoAdminLogon) $($w.DefaultUserName)") + @($values | ForEach-Object { "$($_.n) = $((Get-ItemProperty $_.k).($_.n))" }) + ((Invoke-Tool auditpol /get "/subcategory:$audit" /r) -split '\r?\n' | Where-Object { $_ -match '0CCE922B' })
  # Windows' own tasks for a removed user stay until the next start.
  $sids = @(Get-LocalUser | ForEach-Object { $_.SID.Value })
  $s.tasks = @(Get-ScheduledTask | Where-Object { $_.TaskPath -notmatch '^\\(Microsoft|SoftLanding)\\' -and ($_.TaskPath -notmatch 'S-1-5-21-[\d-]+' -or $Matches[0] -in $sids) } | ForEach-Object { "$($_.TaskPath)$($_.TaskName) | $($_.State -ne 'Disabled')" })
  $s.credentials = @((cmdkey /list) -match 'Target:' | ForEach-Object { "$env:USERNAME $($_.Trim())" })
  $s | ConvertTo-Json -Compress -Depth 3
}

if ($Do -eq 'state') { Get-State }

if ($Do -eq 'save') {
  if (Test-Path $keep) { throw 'an earlier test did not finish: -Action restore first' }
  if ((Get-Service Tether -ErrorAction SilentlyContinue) -or (Test-Path "$app\tether.exe")) { throw 'Tether is installed in the VM: this test needs a VM without it' }
  if (Get-LocalUser second -ErrorAction SilentlyContinue) { throw 'the user "second" exists' }
  Wait-SignIn
  Stop-Apps
  Get-State
  New-Item -ItemType Directory $keep | Out-Null
  Invoke-Tool icacls $keep /inheritance:r /grant '*S-1-5-32-544:(OI)(CI)F' '*S-1-5-18:(OI)(CI)F' | Out-Null
  $n = 0
  $places = @(foreach ($p in Get-Places) {
      $n++; $dir = Test-Path $p -PathType Container
      if ($dir) { Copy-Tree $p "$keep\$n" /E } else { Copy-Tree (Split-Path $p) "$keep\$n" (Split-Path $p -Leaf) }
      @{ path = $p; n = $n; dir = $dir }
    })
  $keys = @(foreach ($k in Get-Keys) { if (Test-Path (Get-Reg $k)) { $n++; Invoke-Tool reg export $k "$keep\$n.reg" /y | Out-Null; @{ key = $k; n = $n } } })
  Invoke-Tool auditpol /backup "/file:$keep\audit.csv" | Out-Null
  Invoke-Tool netsh advfirewall export "$keep\firewall.wfw" | Out-Null
  # shortcut: only IPv4 proxies are put back, enough for the VM's scripts; the comparison shows any other.
  $proxies = @([regex]::Matches((Invoke-Tool netsh interface portproxy show v4tov4), '(?m)^([\d.]+|\*)\s+(\d+)\s+([\d.]+)\s+(\d+)') | ForEach-Object { $_.Value -replace '\s+', ' ' })
  @{ proxies = $proxies; places = $places; keys = $keys; values = @($values | ForEach-Object { @{ k = $_.k; n = $_.n; v = (Get-ItemProperty $_.k).($_.n) } }) } | ConvertTo-Json -Depth 4 | Set-Content "$keep\list.json" -Encoding UTF8
  New-Item "$keep\complete" -ItemType File | Out-Null
}

if ($Do -eq 'undo') {
  if (-not (Test-Path $keep)) { 'nothing to undo'; return }
  # Without the mark the copy itself was interrupted: nothing had been changed yet.
  if (-not (Test-Path "$keep\complete")) { Remove-Item $keep -Recurse -Force; 'nothing to undo'; return }
  $saved = Get-Content "$keep\list.json" -Raw | ConvertFrom-Json
  Wait-SignIn
  if (Test-Path "$app\tether.real.exe") { Stop-Apps; Move-Item "$app\tether.real.exe" "$app\tether.exe" -Force }
  if (Test-Path "$app\uninstall.exe") { Start-Process "$app\uninstall.exe" '/S' -Wait; for ($i = 0; $i -lt 60 -and (Test-Path "$app\tether.exe"); $i++) { Start-Sleep 1 } }
  if (Get-Service Tether -ErrorAction SilentlyContinue) { Stop-Service Tether -Force -ErrorAction SilentlyContinue; Invoke-Tool sc.exe delete Tether | Out-Null }
  Stop-Apps
  Get-ScheduledTask | Where-Object TaskName -match '^(svc-[0-9a-f]{8}|con[12]|qs2|access-tunnel)$' | ForEach-Object { $_ | Stop-ScheduledTask; $_ | Unregister-ScheduledTask -Confirm:$false }
  if (Get-LocalUser second -ErrorAction SilentlyContinue) {
    query user 2>$null | Select-String '^[\s>]*second\s' | ForEach-Object { if ("$_" -match '\s(\d+)\s+(Active|Disc)') { logoff $Matches[1] } }
    Start-Sleep 5
    Get-CimInstance Win32_UserProfile | Where-Object LocalPath -eq 'C:\Users\second' | Remove-CimInstance
    Remove-LocalUser second
  }
  if (Test-Path C:\Users\second) { Remove-Item C:\Users\second -Recurse -Force }
  foreach ($p in $testFiles) { if (Test-Path $p) { Remove-Item $p -Force } }
  foreach ($p in Get-Places) { if ($p -notin $saved.places.path) { Remove-Item -LiteralPath $p -Recurse -Force } }
  foreach ($p in $saved.places) {
    if ($p.dir) { Copy-Tree "$keep\$($p.n)" $p.path /MIR } else { Copy-Tree "$keep\$($p.n)" (Split-Path $p.path) (Split-Path $p.path -Leaf) }
  }
  foreach ($k in Get-Keys) { if (Test-Path (Get-Reg $k)) { Remove-Item (Get-Reg $k) -Recurse -Force } }
  foreach ($k in $saved.keys) { Invoke-Tool reg import "$keep\$($k.n).reg" | Out-Null }
  [Environment]::SetEnvironmentVariable('TETHER_DEV_API', $null, 'Machine') # vm-relay.mjs
  foreach ($v in $saved.values) { Set-ItemProperty $v.k $v.n $v.v }
  Invoke-Tool auditpol /restore "/file:$keep\audit.csv" | Out-Null
  Invoke-Tool netsh advfirewall import "$keep\firewall.wfw" | Out-Null
  Invoke-Tool netsh interface portproxy reset | Out-Null
  foreach ($l in $saved.proxies) { $x = $l -split ' '; Invoke-Tool netsh interface portproxy add v4tov4 "listenaddress=$($x[0])" "listenport=$($x[1])" "connectaddress=$($x[2])" "connectport=$($x[3])" | Out-Null }
  'undone'
}

if ($Do -eq 'done') {
  # The mark first: half-deleted copies must never be put back.
  if (Test-Path "$keep\complete") { Remove-Item "$keep\complete" -Force }
  if (Test-Path $keep) { Remove-Item $keep -Recurse -Force }
  Test-Path $keep
}
