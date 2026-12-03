# Real-Windows end-to-end test, for a disposable machine only (GitHub Actions
# windows-latest). Never run this on a PC someone uses: it installs the service,
# creates a local account and locks the screen.
#
#   pwsh -File e2e/windows-e2e.ps1 -Exe bin\pc-parent-control.exe
param([string]$Exe = "bin\pc-parent-control.exe")
$ErrorActionPreference = 'Continue'
$script:fails = 0
$out = Join-Path $PWD 'e2e-out'
New-Item -ItemType Directory -Force $out | Out-Null
# Each result goes to the console, results.txt (published to the ci-results branch),
# the run summary, and an error annotation when it fails (both public, no sign-in).
function Check([string]$name, [bool]$ok, [string]$info = '') {
  $line = if ($ok) { "ok   $name $info" } else { "FAIL $name $info" }
  Write-Host "  $line"
  Add-Content (Join-Path $out 'results.txt') $line
  if ($env:GITHUB_STEP_SUMMARY) { Add-Content $env:GITHUB_STEP_SUMMARY "- $(if ($ok) { 'OK' } else { '**FAIL**' }) $name $info" }
  if (-not $ok) { Write-Host "::error title=windows-e2e::$name $info"; $script:fails++ }
}
function Api([string]$m, [string]$p, $body = $null) {
  $req = @{ Method = $m; Uri = "http://127.0.0.1:8300/admin/api/$p"; Headers = @{ Authorization = 'Bearer ci-token' }; ContentType = 'application/json' }
  if ($null -ne $body) { $req.Body = ($body | ConvertTo-Json -Depth 8 -Compress) }
  Invoke-RestMethod @req
}
function WaitFor([scriptblock]$cond, [int]$sec = 60) {
  for ($i = 0; $i -lt $sec; $i++) { try { if (& $cond) { return $true } } catch {} ; Start-Sleep 1 }
  return $false
}
$Exe = (Resolve-Path $Exe).Path

# --- server -----------------------------------------------------------------------
$env:ADMIN_TOKEN = 'ci-token'; $env:HOST = '127.0.0.1'; $env:PORT = '8300'; $env:TIMEZONE = 'Europe/Madrid'
$env:DATA_DIR = Join-Path $env:RUNNER_TEMP 'pcpc-data'
$srv = Start-Process node -ArgumentList 'server/src/server.js' -PassThru -RedirectStandardOutput "$out\server.log" -RedirectStandardError "$out\server.err"
Check 'server up' (WaitFor { (Invoke-RestMethod http://127.0.0.1:8300/health).ok })
$child = Api POST children @{ name = 'Kid' }

# --- part 1: new child account, policies, firewall, guardian, uninstall ------------
Write-Host '== part 1: install with a new child account =='
$code = (Api POST pairing @{ child_id = $child.id; device_name = 'CI one' }).code
# Windows Server (the CI image) refuses blank passwords for new accounts.
$env:PCPC_CHILD_PASSWORD = 'Kid-' + [guid]::NewGuid().ToString('N').Substring(0, 12) + '!a1'
& $Exe install --server http://127.0.0.1:8300 --code $code --create-child kidtest *>&1 | Tee-Object "$out\install1.txt"
Check 'install exit 0' ($LASTEXITCODE -eq 0)
& $Exe verify | Tee-Object "$out\verify1.txt"
Check 'verify exit 0 (service, recovery, guardian task, Safe Mode)' ($LASTEXITCODE -eq 0)
$kid = Get-LocalUser kidtest -ErrorAction SilentlyContinue
Check 'child account created' ($null -ne $kid)
$admins = Get-LocalGroupMember -SID S-1-5-32-544 | ForEach-Object { $_.SID.Value }
Check 'child account is not an administrator' (-not ($admins -contains $kid.SID.Value))
Check 'device online' (WaitFor { (Api GET status).children[0].devices[0].online })

reg load HKU\kidcheck "C:\Users\kidtest\NTUSER.DAT" | Out-Null
$tm = (Get-ItemProperty 'Registry::HKEY_USERS\kidcheck\Software\Microsoft\Windows\CurrentVersion\Policies\System' -ErrorAction SilentlyContinue).DisableTaskMgr
[gc]::Collect(); reg unload HKU\kidcheck | Out-Null
Check "Task Manager disabled in the child's hive" ($tm -eq 1)

& $Exe selftest "$env:RUNNER_TEMP\st" --sessions --firewall $kid.SID.Value | Tee-Object "$out\selftest.txt"
Check 'selftest on real Windows (incl. firewall rule for the child)' ($LASTEXITCODE -eq 0)

Set-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Services\PCParentControl' -Name Start -Value 4
schtasks /Run /TN "PC Parent Control Guardian" | Out-Null
Check 'guardian restored the start type' (WaitFor { (Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Services\PCParentControl').Start -eq 2 } 90)
Check 'guardian repair reached the parent' (WaitFor { (Api GET 'events?alerts=1').events | Where-Object { $_.type -eq 'tamper_guardian_repaired' } } 120)

Get-ChildItem "$env:ProgramData\PC Parent Control\*.log" -ErrorAction SilentlyContinue | ForEach-Object { Copy-Item $_.FullName "$out\part1-$($_.Name)" }
& $Exe uninstall | Tee-Object "$out\uninstall1.txt"
Check 'service removed' ($null -eq (Get-Service PCParentControl -ErrorAction SilentlyContinue))
Check 'program files removed' (-not (Test-Path "$env:ProgramFiles\PC Parent Control"))
Check 'planned uninstall logged, no tamper alert' (WaitFor {
  $ev = (Api GET 'events').events
  ($ev | Where-Object type -eq 'agent_uninstalled') -and -not ($ev | Where-Object type -eq 'tamper_service_stopped')
} 20)
reg load HKU\kidcheck "C:\Users\kidtest\NTUSER.DAT" | Out-Null
$tm = (Get-ItemProperty 'Registry::HKEY_USERS\kidcheck\Software\Microsoft\Windows\CurrentVersion\Policies\System' -ErrorAction SilentlyContinue).DisableTaskMgr
[gc]::Collect(); reg unload HKU\kidcheck | Out-Null
Check "child's hive restored on uninstall" ($null -eq $tm)

# --- part 2: the wall in this machine's own session ---------------------------------
Write-Host '== part 2: install for everyone, lock, screenshot the wall =='
$code = (Api POST pairing @{ child_id = $child.id; device_name = 'CI two' }).code
& $Exe install --server http://127.0.0.1:8300 --code $code --no-taskmgr --no-shortcuts *>&1 | Tee-Object "$out\install2.txt"
Check 'install (everyone) exit 0' ($LASTEXITCODE -eq 0)
Check 'lock wall process runs in the user session' (WaitFor { Get-Process pc-parent-control -ErrorAction SilentlyContinue | Where-Object SessionId -ne 0 } 30)
# Keep the lock well under 60 s: after 60 s without a visible wall the service logs
# the session off by design, and here that is the runner's own session.
Api POST "children/$($child.id)/lock" @{ on = $true } | Out-Null
$locked = WaitFor { ((Api GET status).children[0].devices | Where-Object name -eq 'CI two').locked } 30
Check 'PC reports locked' $locked
Start-Sleep 4
Check 'lock wall connected to the service' (-not (Select-String -Path "$env:ProgramData\PC Parent Control\agent.log" -Pattern 'lock wall exited|did not connect' -Quiet))
try {
  Add-Type -AssemblyName System.Windows.Forms, System.Drawing
  $b = [System.Windows.Forms.SystemInformation]::VirtualScreen
  $bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $g.CopyFromScreen($b.Left, $b.Top, 0, 0, $bmp.Size)
  $bmp.Save("$out\wall-real-windows.png")
  Write-Host "  screenshot saved"
} catch { Write-Host "  (no screenshot: $_)" }
Get-Process pc-parent-control -ErrorAction SilentlyContinue | Format-Table Id, SessionId, ProcessName | Out-String | Add-Content "$out\processes.txt"
Api POST "children/$($child.id)/lock" @{ on = $false } | Out-Null
Check 'PC reports unlocked' (WaitFor { -not ((Api GET status).children[0].devices | Where-Object name -eq 'CI two').locked } 30)
Get-ChildItem "$env:ProgramData\PC Parent Control\*.log" -ErrorAction SilentlyContinue | ForEach-Object { Copy-Item $_.FullName "$out\part2-$($_.Name)" }
& $Exe uninstall | Out-Null

Copy-Item "$env:ProgramData\PC Parent Control\*.log" $out -ErrorAction SilentlyContinue
# Tails of every log into results.txt, so a failure can be read without the raw log.
foreach ($f in Get-ChildItem $out -File | Where-Object { $_.Extension -in '.log', '.err', '.txt' -and $_.Name -ne 'results.txt' }) {
  Add-Content (Join-Path $out 'results.txt') "`n===== $($f.Name) (last 40 lines) ====="
  Get-Content $f.FullName -Tail 40 | Add-Content (Join-Path $out 'results.txt')
}
Stop-Process -Id $srv.Id -ErrorAction SilentlyContinue
Write-Host "windows-e2e: $script:fails failure(s)"
exit $script:fails
