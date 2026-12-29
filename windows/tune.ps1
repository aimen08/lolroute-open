<#
  tune.ps1 - the Windows settings on the Options page (works in the PowerShell that comes with Windows).

    powershell -File tune.ps1 -Read                          # what is set now, as JSON
    powershell -File tune.ps1 -Set 'dns=google;mtu=1500'     # change some, then print the same JSON
    powershell -File tune.ps1 -Set all | back                # all of them | everything as it was before the first change

  power=<plan id>  dns=auto|google|cloudflare|<ip,ip>  mtu=<1280-1500>  gamemode|priority|network=on|off|back
  The values from before the first change are kept in ~/.lolroute-open/windows-before.json.
#>
param(
  [switch]$Read,
  [string]$Set,
  [switch]$Elevated,  # the part that needs admin rights, started by this script itself
  [string]$Test       # tests: a folder; the registry is a copy under HKCU and Windows' own tools are only noted down
)
$ErrorActionPreference = 'Stop'
$Dir = if ($Test) { $Test } else { Join-Path $HOME '.lolroute-open' }
$BeforeFile = Join-Path $Dir 'windows-before.json'
$ErrorFile = Join-Path $Dir 'windows-error.txt'
trap {
  if ($Elevated) { $_.Exception.Message | Set-Content $ErrorFile -ErrorAction SilentlyContinue }
  [Console]::Error.WriteLine($_.Exception.Message); exit 1
}

# ---- the network card in use: the one with a way out that is not a tunnel
$net = [Net.NetworkInformation.NetworkInterface]::GetAllNetworkInterfaces() | Where-Object {
  $_.OperationalStatus -eq 'Up' -and "$($_.NetworkInterfaceType)" -match 'Ethernet|Wireless80211' -and
  $_.Description -notmatch 'WireGuard|Wintun|Virtual|Hyper-V|TAP|Tailscale|VPN|Loopback' -and
  ($_.GetIPProperties().GatewayAddresses | Where-Object { "$($_.Address)" -match '^\d+\.' -and "$($_.Address)" -ne '0.0.0.0' })
} | Select-Object -First 1
# (.NET knows a packet size too, but that is the most the card can do, not what is set)
function Get-Mtu([int]$Index) { [int](Get-NetIPInterface -InterfaceIndex $Index -AddressFamily IPv4).NlMtu }
$Card = if ($net) { $n = $net.GetIPProperties().GetIPv4Properties().Index; @{ Id = $net.Id; Name = $net.Name; Index = $n; Mtu = Get-Mtu $n } }

# ---- registry
$Profile_ = 'HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile'
$GameBar = 'HKCU\Software\Microsoft\GameBar'
$Tcp = if ($Card) { "HKLM\SYSTEM\CurrentControlSet\Services\Tcpip\Parameters\Interfaces\$($Card.Id)" }
# On = what the switch sets; Off = what Windows has by itself ($null = the value does not exist)
$Items = @(
  @{ Group = 'gamemode'; Key = $GameBar; Name = 'AutoGameModeEnabled'; On = 1; Off = $null }
  @{ Group = 'gamemode'; Key = $GameBar; Name = 'AllowAutoGameMode'; On = 1; Off = $null }
  @{ Group = 'priority'; Key = "$Profile_\Tasks\Games"; Name = 'Priority'; On = 6; Off = 2 }
  @{ Group = 'priority'; Key = "$Profile_\Tasks\Games"; Name = 'SFIO Priority'; On = 'High'; Off = 'Normal' }
  @{ Group = 'priority'; Key = "$Profile_\Tasks\Games"; Name = 'Scheduling Category'; On = 'High'; Off = 'Medium' }
  @{ Group = 'priority'; Key = $Profile_; Name = 'SystemResponsiveness'; On = 10; Off = 20 }
  @{ Group = 'network'; Key = $Profile_; Name = 'NetworkThrottlingIndex'; On = 4294967295; Off = 10 }
  if ($Tcp) {
    @{ Group = 'network'; Key = $Tcp; Name = 'TCPNoDelay'; On = 1; Off = $null }
    @{ Group = 'network'; Key = $Tcp; Name = 'TcpAckFrequency'; On = 1; Off = $null }
    @{ Group = 'network'; Key = $Tcp; Name = 'TcpDelAckTicks'; On = 0; Off = $null }
  }
)

function Open-Key([string]$Path, [bool]$Write) {
  $hive, $rest = $Path -split '\\', 2
  if ($Test) { $rest = "Software\LoLRouteTest\$hive\$rest"; $hive = 'HKCU' }
  $root = if ($hive -eq 'HKLM') { [Microsoft.Win32.Registry]::LocalMachine } else { [Microsoft.Win32.Registry]::CurrentUser }
  if ($Write) { $root.CreateSubKey($rest) } else { $root.OpenSubKey($rest) }
}
function Get-Value([string]$Key, [string]$Name) {
  $k = Open-Key $Key $false
  if (-not $k) { return $null }
  $v = $k.GetValue($Name); $k.Close()
  if ($v -is [int]) { [long]$v -band 4294967295 } else { $v }
}
function Set-Value([string]$Key, [string]$Name, $Value) {
  $k = Open-Key $Key $true
  if ($null -eq $Value) { $k.DeleteValue($Name, $false) }
  elseif ($Value -is [string]) {
    if ($Value -notin 'Low', 'Normal', 'Medium', 'High', 'Idle', 'Critical') { throw "Unexpected value for $Name." }
    $k.SetValue($Name, $Value, 'String')
  } else {
    $n = [long]$Value
    if ($n -lt 0 -or $n -gt 4294967295) { throw "Unexpected value for $Name." }
    $k.SetValue($Name, [BitConverter]::ToInt32([BitConverter]::GetBytes([uint32]$n), 0), 'DWord')
  }
  $k.Close()
}
function Test-Same($A, $B) { ($null -eq $A) -eq ($null -eq $B) -and "$A" -eq "$B" }

# ---- power plans, DNS
$Schemes = 'HKLM\SYSTEM\CurrentControlSet\Control\Power\User\PowerSchemes'
# in the registry, but not plans to choose: the three overlays, and the pattern Ultimate Performance is copied from
$NoPlans = '3af9b8d9-7c97-431d-ad78-34a8bfea439f', '961cc777-2547-4f9d-8174-7d86181b8a7a', 'ded574b5-45a0-4f42-8737-46345c09c238', 'e9a42b02-d5df-448d-aa00-03f14749eb61'
$HighPlan = '8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c'
$Dns = @{ google = '8.8.8.8,8.8.4.4'; cloudflare = '1.1.1.1,1.0.0.1' }
function Get-Plans {
  $k = Open-Key $Schemes $false
  if (-not $k) { return }
  $active = "$($k.GetValue('ActivePowerScheme'))"
  foreach ($id in $k.GetSubKeyNames()) {
    $s = $k.OpenSubKey($id); $name = "$($s.GetValue('FriendlyName'))" -replace '^@[^,]*,[^,]*,', ''; $s.Close()
    if ($name -and $id -notin $NoPlans) { [ordered]@{ Id = $id; Name = $name; On = $id -eq $active } }
  }
  $k.Close()
}
# 'auto' = whatever the router hands out
function Get-Dns {
  $v = "$(Get-Value $Tcp 'NameServer')" -replace '[\s,]+', ','
  if ($v) { $v } else { 'auto' }
}
function Get-DnsName([string]$List) {
  if ($List -eq 'auto') { return 'auto' }
  $sorted = ($List -split ',' | Sort-Object) -join ','
  foreach ($n in $Dns.Keys) { if ((($Dns[$n] -split ',' | Sort-Object) -join ',') -eq $sorted) { return $n } }
  $List
}

function Get-Now {
  $on = @{}
  foreach ($g in 'priority', 'network') {
    $on[$g] = -not ($Items | Where-Object { $_.Group -eq $g -and -not (Test-Same (Get-Value $_.Key $_.Name) $_.On) })
  }
  # Windows itself has Game Mode on unless it was switched off
  $on.gamemode = (Get-Value $GameBar 'AutoGameModeEnabled') -ne 0
  [ordered]@{
    Card = $(if ($Card) { $Card.Name } else { '' }); Mtu = $(if ($Card) { [int]$Card.Mtu } else { 0 }); Dns = $(if ($Card) { Get-DnsName (Get-Dns) } else { '' }); Plans = @(Get-Plans)
    Gamemode = $on.gamemode; Priority = $on.priority; Network = $on.network; Saved = Test-Path $BeforeFile
  }
}

function Save-Before {
  if (Test-Path $BeforeFile) { return }
  New-Item -ItemType Directory -Force $Dir | Out-Null
  $reg = [ordered]@{}
  foreach ($i in $Items) { $reg[$i.Name] = Get-Value $i.Key $i.Name }
  @{ Card = "$($Card.Id)"; Mtu = $Card.Mtu; Dns = $(if ($Card) { Get-Dns } else { 'auto' }); Power = "$((Get-Plans | Where-Object { $_.On }).Id)"; Reg = $reg } |
    ConvertTo-Json | Set-Content "$BeforeFile.new"
  Move-Item "$BeforeFile.new" $BeforeFile
}

# What a registry value becomes. Off = as it was before, or as Windows has it when it was already "on" before.
function Get-Target($Item, [string]$Mode, $Before) {
  if ($Mode -eq 'on') { return $Item.On }
  if ($Mode -eq 'off' -and $Item.Group -eq 'gamemode') { return 0 }
  $had = $Before -and $Before.Reg.psobject.Properties[$Item.Name] -and ($Item.Key -ne $Tcp -or $Before.Card -eq $Card.Id)
  $old = if ($had) { $Before.Reg.($Item.Name) } else { $Item.Off }
  if ($Mode -eq 'off' -and (Test-Same $old $Item.On)) { $old = $Item.Off }
  $old
}

function Invoke-Tool([string]$Name, [hashtable]$With) {
  if ($Test) { "$Name $(($With.Keys | Sort-Object | ForEach-Object { "$_=$($With[$_] -join ',')" }) -join ' ')" | Add-Content (Join-Path $Test 'tools.txt'); return }
  switch ($Name) {
    'power' { & powercfg.exe /setactive $With.Id; if ($LASTEXITCODE) { throw 'Windows did not take the power plan.' } }
    'dns' {
      if ($With.Servers) { Set-DnsClientServerAddress -InterfaceIndex $Card.Index -ServerAddresses $With.Servers }
      else { Set-DnsClientServerAddress -InterfaceIndex $Card.Index -ResetServerAddresses }
      Clear-DnsClientCache
    }
    'mtu' { Set-NetIPInterface -InterfaceIndex $Card.Index -AddressFamily IPv4 -NlMtuBytes $With.Bytes }
  }
}

if ($Set) {
  $before = if (Test-Path $BeforeFile) { Get-Content $BeforeFile -Raw | ConvertFrom-Json }
  $plans = @(Get-Plans)
  $wanted = switch ($Set) {
    'all' { if ($HighPlan -in $plans.Id) { "power=$HighPlan" }; 'dns=cloudflare', 'mtu=1492', 'gamemode=on', 'priority=on', 'network=on' }
    'back' {
      if (-not $before) { throw 'Nothing was changed yet.' }
      if ($before.Power -in $plans.Id) { "power=$($before.Power)" }
      if ($before.Card -eq $Card.Id) { "dns=$($before.Dns)"; "mtu=$($before.Mtu)" }
      'gamemode=back', 'priority=back', 'network=back'
    }
    default { $Set -split ';' }
  }
  if (-not $Elevated) { Save-Before; Remove-Item $ErrorFile -ErrorAction SilentlyContinue }

  # only what really changes, so there is no Windows prompt for nothing
  $user = @(); $admin = @()
  foreach ($w in $wanted) {
    $what, $to = $w -split '=', 2
    switch ($what) {
      'power' {
        if ($to -notin $plans.Id) { throw 'This power plan is not on this PC.' }
        if (-not ($plans | Where-Object { $_.On -and $_.Id -eq $to })) { $user += $w }
      }
      'dns' {
        if (-not $Card) { throw 'No network card with internet found.' }
        if ($to -notmatch '^(auto|google|cloudflare|\d{1,3}(\.\d{1,3}){3}(,\d{1,3}(\.\d{1,3}){3}){0,3})$') { throw 'Not a DNS address.' }
        if ((Get-DnsName (Get-Dns)) -ne (Get-DnsName $to)) { $admin += $w }
      }
      'mtu' {
        if (-not $Card) { throw 'No network card with internet found.' }
        if ($to -notmatch '^\d{4}$' -or [int]$to -lt 1280 -or [int]$to -gt 1500) { throw 'Not a packet size.' }
        if ([int]$to -ne $Card.Mtu) { $admin += $w }
      }
      { $_ -in 'gamemode', 'priority', 'network' } {
        if ($to -notin 'on', 'off', 'back') { throw "Unknown choice '$to'." }
        $differs = $Items | Where-Object { $_.Group -eq $what -and -not (Test-Same (Get-Value $_.Key $_.Name) (Get-Target $_ $to $before)) }
        if ($differs) { if ($what -eq 'gamemode') { $user += $w } else { $admin += $w } }
      }
      default { throw "Unknown setting '$what'." }
    }
  }

  $here = $user
  if ($Elevated -or $Test) { $here = $admin + $user }
  elseif ($admin) {
    try {
      # the same PowerShell that runs this one
      Start-Process (Get-Process -Id $PID).Path -Verb RunAs -WindowStyle Hidden -Wait -ArgumentList '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$PSCommandPath`"", '-Elevated', '-Set', "`"$($admin -join ';')`""
    } catch { throw 'The Windows prompt was refused. Nothing was changed.' }
    if (Test-Path $ErrorFile) { throw (Get-Content $ErrorFile -TotalCount 1) }
  }
  foreach ($w in $here) {
    $what, $to = $w -split '=', 2
    switch ($what) {
      'power' { Invoke-Tool power @{ Id = $to } }
      'dns' { $list = if ($Dns.ContainsKey($to)) { $Dns[$to] } else { $to }; Invoke-Tool dns @{ Servers = $(if ($list -eq 'auto') { @() } else { @($list -split ',') }) } }
      'mtu' { Invoke-Tool mtu @{ Bytes = [int]$to } }
      default { foreach ($i in $Items) { if ($i.Group -eq $what) { Set-Value $i.Key $i.Name (Get-Target $i $to $before) } } }
    }
  }
  if ($Elevated) { return }
  if ($Card -and -not $Test) {
    $Card.Mtu = Get-Mtu $Card.Index
  }
  if ($Set -eq 'back') { Remove-Item $BeforeFile }
}
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
Get-Now | ConvertTo-Json -Compress -Depth 4
