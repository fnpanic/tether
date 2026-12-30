# Elevated: TetherQS started twice at once in the customer's session, -Runs times: one stays, and it is the one that
# holds the reservations of instance.rs, without which another Windows user could keep the same ID.
# Copy the build there first (vm-p2p.ps1 -Qs). Last line: RESULT ok, or RESULT failed.
param([int]$Runs = 25)
$cfg = Get-Content 'C:\vms\payload\bench.json' | ConvertFrom-Json
$cred = New-Object PSCredential('bench', (ConvertTo-SecureString $cfg.password -AsPlainText -Force))
Invoke-Command -VMName 'tether-bench' -Credential $cred -ArgumentList $Runs { param($Runs)
  $exe = 'C:\Users\Public\Downloads\TetherQS.exe'; $sid = (Get-LocalUser customer).SID.Value
  Set-Content C:\Users\Public\double.cmd "start `"`" `"$exe`"`r`nif not `"%1`"==`"0`" ping -n 1 -w %1 192.0.2.1 >nul`r`nstart `"`" `"$exe`"" -Encoding ASCII
  "exe $((Get-Item $exe).VersionInfo.ProductVersion) $((Get-FileHash $exe).Hash.Substring(0,8).ToLower())"
  $held = 0; $bad = 0; $two = 0; $none = 0
  for ($i = 1; $i -le $Runs; $i++) {
    Get-Process TetherQS -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep -Milliseconds 700
    $gap = @(0, 0, 40, 120, 300)[$i % 5]
    Register-ScheduledTask -TaskName 'dbl' -Action (New-ScheduledTaskAction -Execute 'C:\Users\Public\double.cmd' -Argument "$gap") -Principal (New-ScheduledTaskPrincipal -UserId customer -LogonType Interactive) -Force | Out-Null
    Start-ScheduledTask 'dbl'; Start-Sleep 5; Unregister-ScheduledTask 'dbl' -Confirm:$false
    $n = @(Get-Process TetherQS -ErrorAction SilentlyContinue).Count
    $m = $null; try { $has = [Threading.Mutex]::TryOpenExisting("Global\Tether-QS-user-$sid", [ref]$m) } catch { $has = $true }
    if ($m) { $m.Dispose() }
    if ($n -eq 0) { $none++ } elseif ($n -gt 1) { $two++; "run $i gap ${gap}: $n processes" } elseif ($has) { $held++ } else { $bad++; "run $i gap ${gap}: no reservation" }
  }
  Get-Process TetherQS -ErrorAction SilentlyContinue | Stop-Process -Force; Remove-Item C:\Users\Public\double.cmd
  "of ${Runs}: reserved $held, NOT reserved $bad, two running $two, none running $none"
  "RESULT $(if ($held -eq $Runs) { 'ok' } else { 'failed' })"
}
