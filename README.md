# Shocky OSC

Links your [Shocky](https://shocky.app) shockers to VRChat. Touches and menu buttons on your avatar trigger them, your avatar menu sets how strong and how long, and your avatar lights up when one goes off.

```
VRChat <──OSC──> Shocky OSC <──WebSocket──> Shocky server <──> ESP32 ──> shockers
                     └──────────── same network: UDP ────────────┘
```

## Download

**[Download shocky-osc.exe](../../releases/latest/download/shocky-osc.exe)** for Windows and run it. Nothing to install.

## Setup

You need VRChat on the same PC, with OSC turned on (action menu > Options > OSC), and an up-to-date Shocky server.

1. **Connect:** the server is `shocky.app` unless you enter your own. Click **Get a key**, and on the website's API tab make a key with the `read` and `control` permissions. Paste it and click **Connect**.
2. **Set your limits.** Nothing the app sends can go over them.
3. **Name your shockers** with the names on your avatar. For the parameter `Shocky/Shock/leftleg`, type `leftleg`. Capitals matter. Shockers with the same name go off together, and one shocker can have several names with commas between them.

While the app is open, it's on. Close it to turn it off.

## Local and cloud

The top bar shows how commands reach your ESP32, and how long it takes there and back:

- **Local:** straight to the ESP32, on the same network. The app uses this whenever it can. The ESP32 needs firmware 10 or newer.
- **Cloud:** through the server.

There's nothing to set up. The app checks every 10 seconds, and switches to cloud as soon as the ESP32 doesn't answer. Guest Wi-Fi often blocks local. Local also needs the server, to log in and to keep the website's Stop button working. With several ESP32s, the bar shows the slowest and **Setup** shows them all.

## Touch

The app starts with one trigger, **Touch**: a contact receiver for each shocker. Touch `Shocky/Shock/leftleg` on your avatar for half a second and the shocker named `leftleg` goes off.

Set its intensity, length, touch time and cooldown on the main page. To use other parameter names, open **What it does** and change `Shocky/Shock/{name}`. `{name}` stands for each shocker name.

Radials in your avatar menu can set the strength and length for every shocker: `Shocky/MinPower` and `Shocky/MaxPower` (full is 100%) and `Shocky/Duration` (full is 10 seconds). They can't go past your limits. Without them, it's 10 to 25% for 1 second.

It also sets `Shocky/Cooldown/<name>` and `Shocky/Active/<name>` on your avatar. Change those under **Feedback to your avatar**.

## Making your own

Click **Add trigger**, then **Detect**. Touch the contact or press the menu button in game, and pick the parameter from the list.

Intensity and length can each be **Fixed**, or **Random** between a min and max. Tick **Set in game** on any number to let an avatar menu dial control it. The app and the menu stay in sync.

For separate dials per shocker, put `{name}` in the dial's parameter too. With `Shocky/MaxPower/{name}`, the shocker named `L` uses `Shocky/MaxPower/L`. This works for min, max, length and **Switch in game**. A trigger for **All shockers** then only reaches the ones with a name.

Tick **Switch in game** to pick between fixed and random with an on/off parameter: on is random, off is fixed. Fixed always uses the max. Meanwhile the min dial in your menu stays at 0, and it gets its old value back when you return to random.

Icons for your avatar menu (settings, time, min, max, left and right) are in [`assets/menu`](assets/menu).

If a trigger doesn't do anything, **Recent** says why.

## Safety

- Closing the app stops anything it started.
- Your limits apply to everything. The game can't change them.
- For a second after an avatar loads, triggers are ignored, so a saved toggle can't shock you.
- A shocker that's running or cooling down can't be triggered again by any trigger.
- **Stop** always works. It goes to the ESP32 and the server at once, and is resent until the server confirms it. A shock is never sent twice: one the ESP32 didn't confirm isn't tried again through the server.
- A hold trigger is one command with a longest length, so it ends by itself if the app or your connection dies.
- It only listens to VRChat on your own PC, so nobody else on your network can set off a trigger.
- Local commands are signed and work once, so nobody else on your network can fake or replay a shock. The ESP32 checks your API key's limits itself.

## Sharing

**Export** saves your triggers and feedback as a `.toml` file, without your API key, limits or shockers. **Import** adds someone else's to yours, switched off until you've looked them over.

You can also write one by hand:

```toml
[[triggers]]
name = "Tail pull"
param = "Tail_IsGrabbed"    # put {name} in it to make one for each shocker name
when = "press"              # press, release or hold
after_ms = 500              # must be on this long first, without a break
action = "shock"            # shock, vibrate, beep or stop
shockers = "leftleg"        # a shocker name or "all". Not needed with {name}
duration_ms = { min = 300, max = 1500 }
cooldown_ms = 5000
intensity.random_param = "MyMenu/Random"  # on: random. Off: always max. Leave it out for always random
intensity.min = 5
# Set by a radial in the avatar menu: full is 100%, and it starts at 20%
intensity.max = { param = "MyMenu/Max", type = "float", scale = 100, default = 20 }

[[outputs]]
param = "Tail_Glow"
type = "bool"               # bool, int or float
source = "active"           # active, cooldown, intensity or online
shockers = "leftleg"
```

## If VRChat doesn't connect

1. Check OSC is on in VRChat's action menu.
2. Under **Setup > VRChat connection**, untick **Automatically** to listen on port 9001, then restart the app. Only one app at a time can use that port.

Settings are in `%APPDATA%\ShockyOSC`. The API key is stored there as plain text, so give it limits and delete it on the website if it leaks.

## Development

Install [Rust](https://rustup.rs), then:

```sh
cargo run
cargo test
```

To release, set `version` in `Cargo.toml`, run `cargo check` to update `Cargo.lock`, commit, then push a matching tag such as `v0.1.0`. GitHub builds the .exe and publishes it under that version.

| File | Job |
|---|---|
| `src/engine.rs` | Every decision: triggers, rolls, limits, cooldowns. No network, so it's easy to test |
| `src/rules.rs` | The format for triggers and feedback |
| `src/osc.rs` | VRChat: OSC, and OSCQuery so VRChat finds the app |
| `src/hub.rs` | The Shocky connection |
| `src/local.rs` | Commands straight to the ESP32 |
| `src/config.rs` | Saving settings and triggers |
| `src/ui/` | The window |
| `presets/touch.toml` | What a new install starts with |
| `assets/make_icons.py` | Makes the avatar menu icons: `uv run --with resvg-py assets/make_icons.py` |

Set `SHOCKY_OSC_DIR` to use a different settings folder while developing. Every push to the main branch runs the tests and replaces the public download.
