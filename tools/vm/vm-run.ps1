# Runs one VM helper script (vm-*.ps1): the copy in this folder if there is one, else the one in C:\vms.
#   powershell -NoProfile -ExecutionPolicy Bypass -File tools\vm\vm-run.ps1 vm-uac-qs.ps1 -Action state
# Through the elevated broker while that runs, else directly: PowerShell Direct and the Hyper-V WMI
# classes work for a member of Hyper-V Administrators. All arguments after the name go to the script.
if ($args.Count -lt 1 -or $args[0] -notmatch '^vm-[\w-]+\.ps1$') { Write-Output 'usage: vm-run.ps1 <vm-script.ps1> [args...]'; exit 2 }
$rest = @($args | Select-Object -Skip 1)
if (Test-Path 'C:\vms\broker\running') {
  & powershell -NoProfile -ExecutionPolicy Bypass -File 'C:\vms\broker\run-elevated.ps1' @args
  exit $LASTEXITCODE
}
$file = Join-Path $PSScriptRoot $args[0]
if (-not (Test-Path $file)) { $file = Join-Path 'C:\vms' $args[0] }
# The helpers keep a transcript in C:\vms, where only an administrator may write: left out here.
$words = $rest | ForEach-Object { if ($_ -match '^-[A-Za-z]+$') { $_ } else { "'" + ([string]$_ -replace "'", "''") + "'" } }
& powershell -NoProfile -ExecutionPolicy Bypass -Command "function Start-Transcript {}; function Stop-Transcript {}; & '$($file -replace "'", "''")' $($words -join ' ')"
exit $LASTEXITCODE
