# Tests the tunnel part of windows/relay.ps1: connecting, changing the kind of tunnel, and cleaning up afterwards.
#   pwsh tests/test_tunnel.ps1      (no admin rights, about half a minute)
# No tunnel is made: WireGuard's service and Windows' routes are files here, and waiting is ten times faster. The
# script itself runs in the PowerShell that comes with Windows, as it does for the app.
$ErrorActionPreference = 'Stop'
$bad = 0
$T = Join-Path ([IO.Path]::GetTempPath()) "lolroute-tunnel-$PID"; $D = "$T\.lolroute-open"
New-Item -ItemType Directory -Force $D | Out-Null
function Assert-That($name, $ok) {
  if ($ok) { "ok   $name"; return }
  "FAIL $name"; $script:bad++
  if (Test-Path "$D\last-error.log") { "     the script said: $(Get-Content "$D\last-error.log" -Raw)".TrimEnd() }
}

$s = [IO.File]::ReadAllText("$PSScriptRoot\..\windows\relay.ps1") -replace "`r`n", "`n"
function Edit-Once([string]$a, [string]$b) { if ($script:s.Split($a).Count -ne 2) { throw "not found once: $a" }; $script:s = $script:s.Replace($a, $b) }
Edit-Once '-not $me.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)' '$false'
Edit-Once "  if (-not (Test-Path `$Wg)) { throw" "  if (`$false) { throw"
Edit-Once '@([Net.NetworkInformation.IPGlobalProperties]::GetIPGlobalProperties().GetActiveUdpListeners() | ForEach-Object { $_.Port })' '@(Get-Content (Join-Path $Dir "app-open") -ErrorAction SilentlyContinue | ForEach-Object { [int]$_ })'
Edit-Once '  # The VPS has to be reached outside of the tunnel' (@'
  $SvcFile = Join-Path $Dir 'service.txt'
  $Ways = Join-Path $Dir 'ways.txt'
  function Start-Sleep { param([Parameter(Position=0)][double]$Seconds) [Threading.Thread]::Sleep([int]($Seconds * 100)) }
  function Get-Service { param($Name, $ErrorAction) if (Test-Path $SvcFile) { 'running' } }
  function sc.exe { }
  function Get-NetRoute { param($DestinationPrefix, $ErrorAction)
    if ($DestinationPrefix -eq '0.0.0.0/0') {
      foreach ($r in @('lolroute-open', 9, '0.0.0.0', 1), @('Wi-Fi', 7, '192.168.1.1', 60), @('Ethernet', 5, '192.168.8.1', 25)) { New-Object psobject -Property @{ InterfaceAlias = $r[0]; ifIndex = $r[1]; NextHop = $r[2]; RouteMetric = 0; InterfaceMetric = $r[3] } }
    } else { foreach ($l in @(Get-Content $Ways -ErrorAction SilentlyContinue)) { $p, $n, $h = $l -split ' '; if ($p -eq $DestinationPrefix) { New-Object psobject -Property @{ DestinationPrefix = $p; ifIndex = [int]$n; NextHop = $h } } } } }
  function New-NetRoute { param($DestinationPrefix, $InterfaceIndex, $NextHop, $PolicyStore) Add-Content $Ways "$DestinationPrefix $InterfaceIndex $NextHop" }
  function Remove-NetRoute { param([Parameter(ValueFromPipeline = $true)]$Route, [switch]$Confirm) process { if ($Route) { $left = @(Get-Content $Ways -ErrorAction SilentlyContinue | Where-Object { -not $_.StartsWith("$($Route.DestinationPrefix) ") }); Set-Content $Ways $left } } }
  function Use-Wg { param($what, $arg)
    if ($what -eq '/installtunnelservice') {
      $c = Get-Content $arg -Raw
      $kind = if ($c -match 'Endpoint = 127\.0\.0\.1:51907') { 'split' } elseif ($c -match 'AllowedIPs = 104\.160\.') { 'lol' } else { 'all' }
      Set-Content $SvcFile $kind; Add-Content (Join-Path $Dir 'log.txt') $kind
    }
    if ($what -eq '/uninstalltunnelservice') { Remove-Item $SvcFile -ErrorAction SilentlyContinue }
    if ($what -eq 'show') { $k = "$(Get-Content $SvcFile -ErrorAction SilentlyContinue)"; "x`t$(if ($k -and $k -notin @(Get-Content (Join-Path $Dir 'dead.txt') -ErrorAction SilentlyContinue)) { [DateTimeOffset]::UtcNow.ToUnixTimeSeconds() } else { 0 })" }
  }
  $Wg = 'Use-Wg'; $WgShow = 'Use-Wg'

'@ + '  # The VPS has to be reached outside of the tunnel')
[IO.File]::WriteAllText("$T\relay.ps1", $s)

function New-Run([string[]]$More, $Line) {
  $i = [Diagnostics.ProcessStartInfo]::new('powershell.exe'); $i.UseShellExecute = $false; $i.CreateNoWindow = $true
  $i.RedirectStandardError = $true; $i.RedirectStandardOutput = $true; $i.RedirectStandardInput = $true
  foreach ($a in @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "$T\relay.ps1") + $More) { $i.ArgumentList.Add($a) }
  $i.Environment['USERPROFILE'] = $T; [void]$i.Environment.Remove('PSModulePath')
  $p = [Diagnostics.Process]::Start($i); if ($Line) { $p.StandardInput.WriteLine($Line) }; $p.StandardInput.Close(); $p
}
function Use-Script([string[]]$More, $Line) { $p = New-Run $More $Line; $o = $p.StandardOutput.ReadToEnd(); $e = $p.StandardError.ReadToEnd(); $p.WaitForExit(); @{ Code = $p.ExitCode; Text = ($o + $e).Trim() } }
function Wait-For([scriptblock]$ok, [int]$secs = 15) { $w = [Diagnostics.Stopwatch]::StartNew(); while ($w.Elapsed.TotalSeconds -lt $secs) { if (& $ok) { return $true }; Start-Sleep -Milliseconds 60 }; $false }
function Switch-To($to) { Remove-Item "$D\switched" -ErrorAction SilentlyContinue; Set-Content "$D\switch" $to; if (Wait-For { Test-Path "$D\switched" }) { Start-Sleep -Milliseconds 100; "$(Get-Content "$D\switched")" } else { 'no answer' } }
$service = { "$(Get-Content "$D\service.txt" -ErrorAction SilentlyContinue)" }
$ways = { @(Get-Content "$D\ways.txt" -ErrorAction SilentlyContinue | Where-Object { $_ }) -join ';' }
$conf = { Get-Content "$D\lolroute-open.conf" -Raw -ErrorAction SilentlyContinue }

$key = [Convert]::ToBase64String([byte[]](1..32))
$json = @{ Server = '203.0.113.5'; Port = 51841; LocalPort = 51898; Token = '0011223344556677'; ServerPublicKey = $key; Address = '10.79.80.2'; PrivateKey = $key } | ConvertTo-Json -Compress
$vpsOnly = '203.0.113.5/32 5 192.168.8.1'
$up = $null
try {
  $a = Use-Script 'import' ('RELAYKEY1:' + [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($json)))
  Assert-That 'takes the key of a VPS' ($a.Code -eq 0 -and (Get-Content "$D\relay.json" -Raw) -notmatch 'PrivateKey')
  Set-Content "$D\app-open" 51898, 51907

  $up = New-Run 'up', '-Scope', 'lol'
  Assert-That 'connects with Riot only' (Wait-For { (& $service) -eq 'lol' })
  Start-Sleep 1
  Assert-That 'without its keys the tunnel by program is refused' ((Switch-To 'split') -eq 'lol' -and (& $service) -eq 'lol' -and (& $ways) -eq '')
  if (Test-Path "$env:ProgramFiles\WireGuard\wg.exe") {
    $k1 = Use-Script 'keys'; $k2 = Use-Script 'keys'; $j = $k1.Text | ConvertFrom-Json
    Assert-That 'keys for the tunnel inside this PC, made only once' ($k1.Code -eq 0 -and $k1.Text -eq $k2.Text -and $j.Relay -eq [Convert]::ToHexString([byte[]](1..32)) -and @($j.App, $j.Pc, $j.Mine) -match '^[0-9A-F]{64}$')
    Assert-That 'and not readable in the file' ((Get-Content "$D\split.secret" -Raw) -notmatch 'App')
  } else {
    'skip the keys (WireGuard is not installed here)'
    @{ App = $key; AppPublic = $key; Pc = $key; PcPublic = $key } | ConvertTo-Json -Compress | ConvertTo-SecureString -AsPlainText -Force | ConvertFrom-SecureString | Set-Content "$D\split.secret"
  }
  Assert-That 'by program: the tunnel leads to the app' ((Switch-To 'split') -eq 'split' -and (& $service) -eq 'split' -and (& $conf) -match 'AllowedIPs = 0\.0\.0\.0/1, 128\.0\.0\.0/1')
  Assert-That 'the VPS stays on the normal line, over the best adapter' ((& $ways) -eq $vpsOnly)
  Assert-That 'the whole PC: every address but that of the VPS' ((Switch-To 'all') -eq 'all' -and (& $service) -eq 'all' -and (& $conf) -match '203\.0\.113\.4/32' -and (& $conf) -notmatch '203\.0\.113\.5' -and (& $ways) -eq '')
  $log = (Get-Content "$D\log.txt").Count
  Assert-That 'nonsense changes nothing' ((Switch-To '..\x & calc') -eq 'all' -and (Switch-To 'LOL') -eq 'all' -and (Switch-To 'all') -eq 'all' -and (Get-Content "$D\log.txt").Count -eq $log)
  Set-Content "$D\dead.txt" 'split'
  Assert-That 'the new kind does not start: the old one is back' ((Switch-To 'split') -eq 'all' -and (& $service) -eq 'all' -and (& $ways) -eq '')
  Set-Content "$D\dead.txt" 'split', 'lol', 'all'; Set-Content "$D\switch" 'lol'
  Assert-That 'nothing starts: switched off, and it says so' ((Wait-For { $up.HasExited } 40) -and -not (Test-Path "$D\service.txt") -and (Get-Content "$D\last-error.log" -Raw) -match 'did not work' -and -not (& $conf))
  Remove-Item "$D\dead.txt"

  $up = New-Run 'up', '-Scope', 'split'
  Assert-That 'connects straight by program' ((Wait-For { (& $service) -eq 'split' }) -and (& $ways) -eq $vpsOnly)
  Start-Sleep 1; Set-Content "$D\app-open" 51898
  Assert-That 'the app is gone: internet back, nothing left behind' ((Wait-For { $up.HasExited }) -and -not (Test-Path "$D\service.txt") -and (& $ways) -eq '' -and -not (& $conf))
  Set-Content "$D\app-open" 51898, 51907
  $up = New-Run 'up', '-Scope', 'split'; $null = Wait-For { (& $service) -eq 'split' }; Start-Sleep 1
  Set-Content "$D\give-up" ''
  Assert-That 'the relay is silent: switched off' ((Wait-For { $up.HasExited }) -and (& $ways) -eq '' -and (Get-Content "$D\last-error.log" -Raw) -match 'stopped answering')
  $up = New-Run 'up', '-Scope', 'split'; $null = Wait-For { (& $service) -eq 'split' }
  $d = Use-Script 'down'
  Assert-That 'Disconnect takes the route along' ($d.Code -eq 0 -and (Wait-For { $up.HasExited }) -and (& $ways) -eq '' -and -not (& $conf))
} finally {
  if ($up -and -not $up.HasExited) { $up.Kill() }
  Remove-Item $T -Recurse -Force -ErrorAction SilentlyContinue
}
"$bad failed"
exit $bad
