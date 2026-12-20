# LoL Route

Lag every evening, while the rest of the day is fine? Your provider's link to the game servers may be
jammed. LoL Route sends your game through **your own VPS** on a better route, and repairs packet loss on the way.

It is a Windows app plus a small relay that it installs on your VPS for you. There is no account and no
shared server: you are the only user of your relay.

## What you need

- Windows 10 or 11
- A VPS with **Ubuntu or Debian** and a public IPv4 address. The smallest size is enough.

## Set it up

1. Open LoL Route and press **INSTALL** to get WireGuard.
2. Type the IP address and user of your VPS, then press **SET UP MY VPS**. If SSH asks for a password,
   type it in the window that opens. The app never sees it.
3. If your provider has its own firewall (Oracle, Google Cloud, AWS, Azure), allow **UDP port 51841** there.
4. Press **CONNECT** before you play.

Cannot use SSH? Press **COPY SETUP COMMAND**, paste it in your provider's web console, copy the
`RELAYKEY1:` line it prints and press **PASTE KEY**.

## Choosing a VPS

**The route matters more than the price or the size of the VPS.** From one Algerian provider in the evening,
most servers in Europe took about 250 ms, but servers inside Google Cloud took about 40 ms, because that
provider has a separate link to Google. Yours may differ.

- Pick a location close to the game servers (Amsterdam or Frankfurt for EUW).
- The app shows the ping to your VPS next to your normal route before you connect. **Compare them at the time
  you usually lag.** If the VPS is not clearly faster, try another provider.
- Free offers change often. Check the price, the traffic allowance and the region before you sign up.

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
| `app/` | The Windows app (Rust, GPUI). `src/dup.rs` is the packet copier and port picker. |
| `windows/relay.ps1` | VPS setup, WireGuard install, connect and disconnect. Built into the app. |
| `server/install.sh` | The whole relay in one script. Built into the app. |
| `tests/` | Tests. `rustc --edition 2024 --test app/src/dup.rs` builds the ones for the copier. |

## Licence

[MIT](LICENSE). LoL Route is not made, endorsed or sponsored by Riot Games. League of Legends is a trademark of Riot Games, Inc.
