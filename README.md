# LoL Route

[![Download for Windows](https://img.shields.io/badge/Download_for_Windows-1fe074?style=for-the-badge&logoColor=black)](https://github.com/aimen08/lolroute-open/releases/latest/download/LoL-Route.exe)

One file, no installer. Windows may warn about an unknown publisher because the app is not signed: press
**More info**, then **Run anyway**. This is an early version, so please [report problems](https://github.com/aimen08/lolroute-open/issues).

Lag every evening, while the rest of the day is fine? Your provider's link to the game servers may be
jammed. LoL Route sends your game through **your own VPS** on a better route, and repairs packet loss on the way.

It is a Windows app plus a small relay that it installs on your VPS for you. There is no account and no
shared server: you are the only user of your relay.

## What you need

- Windows 10 or 11
- A VPS with **Ubuntu or Debian** and a public IPv4 address. The smallest size is enough. Read [where it should be](#where-your-vps-should-be) before you get one.

## Set it up

1. Open LoL Route and press **INSTALL** to get WireGuard.
2. Type the IP address and user of your VPS, then press **SET UP MY VPS**. If SSH asks for a password,
   type it in the window that opens. The app never sees it.
3. If your provider has its own firewall (Oracle, Google Cloud, AWS, Azure), allow **UDP port 51841** there.
4. Press **CONNECT** before you play.

Cannot use SSH? Press **COPY SETUP COMMAND**, paste it in your provider's web console, copy the
`RELAYKEY1:` line it prints and press **PASTE KEY**.

## Where your VPS should be

**The route from you to the VPS matters most, then the distance from the VPS to the game servers.** Price and
size hardly matter.

Let the app find it: on the VPS screen, press **FIND THE BEST PLACE TO GET ONE**. It times 32 data centres of
Google Cloud, Oracle Cloud, AWS, Hetzner, OVH, Vultr and DigitalOcean from your PC and puts the best on top.

> **Run the test at the time you usually lag.** Off-peak, every place can look good and the result means little.

For EUW, whose servers are in Amsterdam, look in this order when several places are about equally fast for you:

| | Location | Extra ping to the game (rough) |
|---|---|---|
| Best | Amsterdam, Netherlands, Belgium | 1-5 ms |
| Good | Frankfurt, London, northern France | 6-8 ms |
| Fine | Paris, Nuremberg, Falkenstein | 11-13 ms |
| Only if your ping to it is much lower | Milan, Marseille, Madrid | 18-28 ms |

**Algeria (Algérie Télécom):** in our evening tests in December 2026, Google Cloud in Belgium took about 40-55 ms,
while the servers we tried at other companies in Europe took 230-260 ms. Not every provider was tested in the
evening, so run the test yourself before you pay.

- Compare again after the setup: the app shows the ping to your VPS next to your normal route before you connect.
- Pay by the hour or month at first, so you can switch if it does not help.
- Free offers change often. Check the price, the traffic allowance and the allowed regions before you sign up.
  Google's always-free server, for example, is only offered in the US, which is too far for EUW.

## How it works

| Part | What it does |
|---|---|
| **The route** | WireGuard carries the game to your VPS, so it avoids the jammed link. This is the main fix. |
| **Port picking** | Providers spread traffic over several links by port number. The app times 24 ports all the time and uses the 3 fastest. |
| **Three copies** | Each small packet is sent three times, 5 ms apart. A packet is only lost when all three are. |

- **League of Legends** mode sends only Riot's network through the VPS.
- **All games** mode sends everything, for games without a known list of servers. Downloads then use your VPS traffic too.
- The tunnel is removed by itself when the relay stops answering or the app closes, so your game is not cut off.

The ping in the app is the one to your VPS. Your in-game ping is that plus the way from the VPS to the game server.

## Good to know

- Your key is like a password. It is stored encrypted for your Windows user.
- The setup is safe to run again and prints the same key. To take the relay off your VPS: `sudo bash install.sh remove`.
- IPv6 is not routed through the VPS.
- Using a VPN or relay may be against the rules of some games. That is your own decision.

## Build it yourself

Install [Rust](https://rustup.rs), then:

```powershell
cd app
cargo build --release
```

The result is one file, `app/target/release/lolroute.exe`.

| Folder | Contents |
|---|---|
| `app/` | The Windows app (Rust, GPUI). `src/dup.rs` is the packet copier and port picker, `src/places.rs` the location test. |
| `windows/relay.ps1` | VPS setup, WireGuard install, connect and disconnect. Built into the app. |
| `server/install.sh` | The whole relay in one script. Built into the app. |
| `tests/` | Tests. The ones for the app are inside `app/src/dup.rs` and `app/src/places.rs`. |

## Licence

[MIT](LICENSE). LoL Route is not made, endorsed or sponsored by Riot Games. League of Legends is a trademark of Riot Games, Inc.
