# LoL Route, Windows side. The app runs this; it works with the PowerShell that comes with Windows.
#   vps      set up a VPS over SSH and save the key it returns (runs in a window, SSH may ask for a password)
#   command  print a command that does the same when pasted in the VPS's own console
#   import   read a key from standard input and save it (encrypted for this Windows user)
#   install  install WireGuard, the only other program needed (Windows asks for admin)
#   up/down  switch the tunnel on or off (Windows asks for admin)
param(
  [Parameter(Mandatory = $true, Position = 0)][ValidateSet('vps', 'command', 'import', 'install', 'up', 'down')][string]$Command,
  [string]$Server, [string]$User = 'root', [string]$KeyPath,
  [ValidateSet('lol', 'all')][string]$Scope = 'lol'   # lol = only Riot's servers, all = every game and program
)
$ErrorActionPreference = 'Stop'
$Tunnel  = 'lolroute-open'
$Dir     = Join-Path $env:USERPROFILE '.lolroute-open'
$CfgFile = Join-Path $Dir 'relay.json'
$KeyFile = Join-Path $Dir 'relay.key'
$Conf    = Join-Path $Dir "$Tunnel.conf"
$Wg      = Join-Path $env:ProgramFiles 'WireGuard\wireguard.exe'
$WgShow  = Join-Path $env:ProgramFiles 'WireGuard\wg.exe'
$Ssh     = Join-Path $env:SystemRoot 'System32\OpenSSH\ssh.exe'
# Riot Games network (AS6507)
$RiotRanges = '104.160.128.0/19, 162.249.72.0/21, 185.40.64.0/22, 192.64.168.0/21, 192.207.0.0/24, ' +
  '151.106.246.0/23, 151.106.248.0/22, 151.106.252.0/23, 151.106.254.0/24, ' +
  '103.219.128.0/22, 103.240.224.0/22, 43.229.64.0/22, 45.250.208.0/22, 45.7.36.0/22, 138.0.12.0/22'
$Poll  = 3   # seconds between checks while connected
$KeyRe = '^[A-Za-z0-9+/]{43}=$'
$IpRe  = '^((25[0-5]|2[0-4]\d|1?\d?\d)(\.(?!$)|$)){4}$'
$Damaged = 'This key is damaged. Copy the whole key again.'

function Assert-Config($c) {
  if ("$($c.Server)" -notmatch $IpRe -or "$($c.Port)" -notmatch '^\d{2,5}$' -or
      "$($c.LocalPort)" -notmatch '^\d{4,5}$' -or "$($c.Token)" -notmatch '^[0-9a-f]{16}$' -or
      "$($c.ServerPublicKey)" -notmatch $KeyRe -or "$($c.Address)" -notmatch '^10\.79\.80\.\d{1,3}$') { throw $Damaged }
}

function Save-Key([string]$Text) {
  if ($Text -notmatch '^RELAYKEY1:([A-Za-z0-9+/=]+)$') { throw 'That is not a relay key. It starts with RELAYKEY1:' }
  try { $c = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($Matches[1])) | ConvertFrom-Json } catch { throw $Damaged }
  Assert-Config $c
  if ("$($c.PrivateKey)" -notmatch $KeyRe) { throw $Damaged }
  New-Item -ItemType Directory -Force $Dir | Out-Null
  ConvertTo-SecureString $c.PrivateKey -AsPlainText -Force | ConvertFrom-SecureString | Set-Content $KeyFile -Encoding ascii
  Set-Content $CfgFile ($c | Select-Object Server, Port, LocalPort, Token, ServerPublicKey, Address | ConvertTo-Json) -Encoding ascii
}

# The server script travels inside the command, so the VPS has nothing to download from us.
# No double quotes in it: Windows PowerShell loses them on the way to ssh.exe.
function Get-ServerCommand([string]$Ip) {
  $text = [IO.File]::ReadAllText((Join-Path $PSScriptRoot 'install.sh')) -replace "`r"
  $b64 = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($text))
  'if [ $(id -u) = 0 ]; then S=; else S=''sudo -n''; fi; echo ' + $b64 + ' | base64 -d | $S bash -s -- ' + $Ip
}

# Every address except one, as a list of ranges. With this list the app's own packets to the relay
# stay on the normal connection, and WireGuard does not block the local network.
function Get-AllExcept([string]$Ip) {
  $b = [Net.IPAddress]::Parse($Ip).GetAddressBytes()
  $n = ([long]$b[0] * 16777216) + ([long]$b[1] * 65536) + ([long]$b[2] * 256) + $b[3]
  $list = foreach ($len in 1..32) {
    $size = [long][Math]::Pow(2, 32 - $len)
    $block = [long][Math]::Floor($n / $size)
    $start = ($block -bxor 1) * $size
    '{0}.{1}.{2}.{3}/{4}' -f (($start -shr 24) -band 255), (($start -shr 16) -band 255), (($start -shr 8) -band 255), ($start -band 255), $len
  }
  $list -join ', '
}

try {
  if ($Command -eq 'command') { Get-ServerCommand ''; exit 0 }

  if ($Command -eq 'import') { Save-Key "$([Console]::In.ReadLine())".Trim(); 'saved'; exit 0 }

  if ($Command -eq 'vps') {
    $Host.UI.RawUI.WindowTitle = 'LoL Route - setting up your VPS'
    if ($Server -notmatch $IpRe) { throw 'The address has to look like 203.0.113.5' }
    if ($User -notmatch '^[A-Za-z_][A-Za-z0-9_.-]{0,31}$') { throw 'That user name is not valid.' }
    if (-not (Test-Path $Ssh)) { throw 'This PC has no SSH program. Use Copy setup command instead.' }
    $a = @('-o', 'StrictHostKeyChecking=accept-new', '-o', 'ConnectTimeout=20', '-o', 'ServerAliveInterval=15')
    if ($KeyPath) {
      if (-not (Test-Path -LiteralPath $KeyPath)) { throw 'The SSH key file was not found.' }
      $a += @('-o', 'IdentitiesOnly=yes', '-i', $KeyPath)
    }
    Write-Host "Connecting to $User@$Server."
    Write-Host 'If it asks for a password, type the one of your VPS and press Enter. Nothing shows while you type.'
    Write-Host ''
    $ErrorActionPreference = 'Continue'   # ssh and the server script report progress on stderr
    $out = & $Ssh @a '-l' $User $Server (Get-ServerCommand $Server)
    $code = $LASTEXITCODE
    $ErrorActionPreference = 'Stop'
    $key = @($out) -match '^RELAYKEY1:' | Select-Object -Last 1
    if (-not $key) {
      if ($code -eq 255) { throw 'Could not log in to the VPS. Check the address, user name and password or key file.' }
      throw 'The VPS could not be set up. The black window says why.'
    }
    Save-Key "$key".Trim()
    Remove-Item (Join-Path $Dir 'last-error.log') -ErrorAction SilentlyContinue
    exit 0
  }

  if ($Command -eq 'install') {
    if (Test-Path $Wg) { 'installed'; exit 0 }
    # winget (part of Windows 10/11) fetches the official installer and checks it before running it.
    if (Get-Command winget -ErrorAction SilentlyContinue) {
      $ErrorActionPreference = 'Continue'
      & winget install --id WireGuard.WireGuard --exact --source winget --accept-source-agreements --accept-package-agreements --disable-interactivity 2>&1 | Out-Null
      $ErrorActionPreference = 'Stop'
    }
    if (Test-Path $Wg) { 'installed'; exit 0 }
    Start-Process 'https://www.wireguard.com/install/'
    throw 'Automatic install did not work. Use the Windows Installer button on the page that just opened.'
  }

  if (-not (Test-Path $Wg)) { throw 'WireGuard is not installed. Get it from wireguard.com/install, then try again.' }
  if ($Command -eq 'up' -and -not ((Test-Path $CfgFile) -and (Test-Path $KeyFile))) { throw 'Set up your VPS first.' }

  $me = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
  if (-not $me.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    Start-Process powershell.exe -Verb RunAs -WindowStyle Hidden -ArgumentList '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$PSCommandPath`"", $Command, '-Scope', $Scope
    exit 0
  }

  if ($Command -eq 'down') {
    & $Wg /uninstalltunnelservice $Tunnel | Out-Null
    Remove-Item $Conf -ErrorAction SilentlyContinue
    exit 0
  }

  Remove-Item (Join-Path $Dir 'last-error.log') -ErrorAction SilentlyContinue
  $cfg = Get-Content $CfgFile -Raw | ConvertFrom-Json
  Assert-Config $cfg
  $key = (New-Object System.Management.Automation.PSCredential('x', (Get-Content $KeyFile | ConvertTo-SecureString))).GetNetworkCredential().Password
  $allowed = if ($Scope -eq 'all') { Get-AllExcept $cfg.Server } else { $RiotRanges }
  # WireGuard talks to the app on this PC (127.0.0.1), which sends each packet 3 times to the relay.
  @"
[Interface]
PrivateKey = $key
Address = $($cfg.Address)/32
MTU = 1400

[Peer]
PublicKey = $($cfg.ServerPublicKey)
Endpoint = 127.0.0.1:$($cfg.LocalPort)
AllowedIPs = $allowed
PersistentKeepalive = 25
"@ | Set-Content $Conf -Encoding ascii
  $Svc = "WireGuardTunnel`$$Tunnel"
  function Remove-Tunnel {
    if (Get-Service $Svc -ErrorAction SilentlyContinue) {
      & $Wg /uninstalltunnelservice $Tunnel | Out-Null
      for ($i = 0; $i -lt 10 -and (Get-Service $Svc -ErrorAction SilentlyContinue); $i++) { Start-Sleep 1 }
    }
  }
  # Start the tunnel and see if the relay answers through it. The second try starts clean, with smaller packets.
  function Start-Tunnel {
    foreach ($mtu in 1400, 1280) {
      Remove-Tunnel
      (Get-Content $Conf) -replace '^MTU = .*', "MTU = $mtu" | Set-Content $Conf -Encoding ascii
      & $Wg /installtunnelservice $Conf | Out-Null
      # Do not bring it back by itself after a restart: without the app running it would cut the game off.
      & sc.exe config $Svc start= demand | Out-Null
      for ($i = 0; $i -lt 15; $i++) {
        Start-Sleep 1
        if ((Get-HandshakeAge) -ge 0) { return $true }
      }
    }
    return $false
  }
  function Get-HandshakeAge {   # in seconds, -1 = never
    if ("$(& $WgShow show $Tunnel latest-handshakes)" -match '\s([1-9]\d*)\s*$') {
      [math]::Max(0, [DateTimeOffset]::UtcNow.ToUnixTimeSeconds() - [long]$Matches[1])
    } else { -1 }
  }
  function Test-App { [bool](Get-NetUDPEndpoint -LocalAddress 127.0.0.1 -LocalPort $cfg.LocalPort -ErrorAction SilentlyContinue) }
  function Stop-WithReason($why) {
    try { & $Wg /dumplog | Select-Object -Last 40 | Set-Content (Join-Path $Dir 'problem.txt') -Encoding utf8 } catch { }
    Remove-Tunnel
    Remove-Item $Conf -ErrorAction SilentlyContinue
    throw $why
  }

  # A tunnel that does not work would leave the game without a connection, so keep it only while it works.
  if (-not (Start-Tunnel)) { Stop-WithReason 'no connection through the tunnel, so it was switched off. Your game works as before.' }
  $GiveUp = Join-Path $Dir 'give-up'
  $noApp = 0
  while (Get-Service $Svc -ErrorAction SilentlyContinue) {
    Start-Sleep $Poll
    if (Test-App) { $noApp = 0 } else { $noApp++ }
    if ($noApp -ge 4) { Stop-WithReason 'The app was closed, so it was disconnected.' }
    if (Test-Path $GiveUp) {
      Remove-Item $GiveUp -ErrorAction SilentlyContinue
      Stop-WithReason 'The relay stopped answering. You are back on your normal route. Press Connect to try again.'
    }
    # WireGuard renews its connection every 2-3 minutes; much older means it is stuck
    if ((Get-HandshakeAge) -gt 240 -and (Get-Service $Svc -ErrorAction SilentlyContinue)) {
      if (-not (Start-Tunnel)) { Stop-WithReason 'The connection got stuck and was switched off. Press Connect to try again.' }
    }
  }
  exit 0
} catch {
  $msg = $_.Exception.Message
  if ($Command -ne 'command') {
    New-Item -ItemType Directory -Force $Dir | Out-Null
    "$(Get-Date -Format s) $Command : $msg" | Set-Content (Join-Path $Dir 'last-error.log') -ErrorAction SilentlyContinue
  }
  [Console]::Error.WriteLine($msg)
  if ($Command -eq 'vps') { Write-Host ''; Write-Host $msg -ForegroundColor Yellow; Write-Host 'Press Enter to close this window.'; [void][Console]::In.ReadLine() }
  exit 1
}
