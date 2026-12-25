# The installed technician app as an unattended host in the test VM (e2e/vm-host-e2e.mjs).
#   vm-run.ps1 vm-host.ps1 -Action install -Installer C:\...\Tether_x.y.z_x64-setup.exe   silent setup, over an older one too
#   vm-run.ps1 vm-host.ps1 -Action service                  install the Windows service
#   vm-run.ps1 vm-host.ps1 -Action password -Value <pw>     set the unattended password
#   vm-run.ps1 vm-host.ps1 -Action uninstall                silent uninstall
# Every action ends with one line: STATE {"version":…,"service":…,"id":…}
param([ValidateSet('state', 'install', 'service', 'password', 'uninstall')][string]$Action = 'state', [string]$Installer = '', [string]$Value = '')
try {
  $cfg = Get-Content 'C:\vms\payload\bench.json' | ConvertFrom-Json
  $cred = New-Object PSCredential('bench', (ConvertTo-SecureString $cfg.password -AsPlainText -Force))
  $s = New-PSSession -VMName 'tether-bench' -Credential $cred
  if ($Action -eq 'install') {
    Invoke-Command -Session $s { New-Item -ItemType Directory -Force C:\bench\host | Out-Null }
    Copy-Item $Installer -Destination 'C:\bench\host\setup.exe' -ToSession $s -Force
  }
  Invoke-Command -Session $s -ArgumentList $Action, $Value -ScriptBlock {
    param($action, $value)
    $dir = 'C:\Program Files\Tether'; $exe = "$dir\tether.exe"
    function Wait-For($what) { for ($i = 0; $i -lt 60 -and -not (& $what); $i++) { Start-Sleep 1 } }
    $running = { (Get-Service Tether -ErrorAction SilentlyContinue).Status -eq 'Running' }
    if ($action -eq 'install') {
      $had = [bool](Get-Service Tether -ErrorAction SilentlyContinue)
      $p = Start-Process C:\bench\host\setup.exe -ArgumentList '/S' -Wait -PassThru
      "setup exit code $($p.ExitCode)"
      if ($had) { Wait-For $running }
    }
    if ($action -eq 'service') { Start-Process $exe -ArgumentList '--install-service'; Wait-For $running; Start-Sleep 5 }
    if ($action -eq 'password') { 
      # --password until 0.6.x, --set-password (standard input) since 0.7.0.
      if ([version](& $exe --version | Out-String).Trim() -ge [version]'0.7.0') { $value | & $exe --set-password | Out-Null; "password: exit code $LASTEXITCODE" }
      else { "password: $((& $exe --password $value | Out-String).Trim())" }
    }
    if ($action -eq 'uninstall' -and (Test-Path "$dir\uninstall.exe")) {
      Start-Process "$dir\uninstall.exe" -ArgumentList '/S' -Wait
      Wait-For { -not (Get-Service Tether -ErrorAction SilentlyContinue) -and -not (Test-Path $exe) }
    }
    $there = Test-Path $exe
    'STATE ' + (@{
      version = if ($there) { (Get-Item $exe).VersionInfo.ProductVersion } else { '' }
      service = [string](Get-Service Tether -ErrorAction SilentlyContinue).Status
      id = if ($there) { (& $exe --get-id | Out-String).Trim() } else { '' }
    } | ConvertTo-Json -Compress)
  }
  Remove-PSSession $s
} catch { "FAILED: $($_.Exception.Message)" }
