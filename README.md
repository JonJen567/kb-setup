# KB.Setup

Lights, air, sound and game modes for your desk and room, in one small Windows program. It shows only what you have.

![The Lights page](docs/lights.png)

## What it does

- **Lights**: one look for everything, or a colour, brightness and effect for each light. A map of your room, so that effects move past your lights in the order they really stand. Scenes, groups, a schedule, and effects that follow music, your screen or a film, as calmly or strongly as you like. Each light in the list wears the colour it shows right now.
- **Air**: air conditioners, fans, humidifiers and smart plugs, each with the controls it really has.
- **Storage**: finds games you no longer play, what uninstalled games left behind, old downloads and large files nobody has opened for a long time, and says which can go. Files go to the Recycle Bin, games are uninstalled by their shop or Windows, and nothing happens until you choose it.
- **Sound**: the volume of every program, and which speakers play.
- **Games**: switches lights and volumes when a game starts and puts them back afterwards.
- **Mouse**: DPI, for Logitech mice only so far.
- **Yours**: a picture of your own desk, with a tower, small PC or laptop, 24 themes, accent colours, text size, a menu on any side, and cards you can drag to another place or page, or hide. *My page* is empty until you put cards on it.

![The Air page in the Ocean theme](docs/air.png)

## What it works with

**Your keyboard, mouse, mousepad or headset is another brand?** Its lights are reached through the free program [OpenRGB](https://openrgb.org), if OpenRGB knows the model. KB.Setup can fetch and start it for you, on the Setup page.

| | Works with | Tried on real devices |
|---|---|---|
| Keyboards and mice | Logitech with HID++ (per-key or logo lighting), and DPI for the mice | yes |
| Mousepads | Razer Goliathus Chroma and Extended | yes |
| Controllers | DualSense, DualSense Edge, DualShock 4 | DualSense only |
| Lamps | Philips Hue, WLED, Govee, Nanoleaf, LIFX | Philips Hue only |
| Air conditioners | Daikin, Gree and the brands that use its module | not yet |
| Fans and plugs | Blauberg and Vents fans, Shelly, Tasmota | Blauberg only |
| Nearly anything else | through [Home Assistant](https://www.home-assistant.io) | not yet |
| Keyboards, mice, mousepads, headsets, fans, strips, memory, graphics cards and motherboards of other brands | lights through [OpenRGB](https://openrgb.org): Razer, Corsair, ASUS, MSI, Gigabyte, SteelSeries, HyperX and more | a Logitech keyboard only |

Everything in the last column marked as not tried was written from the makers' or the community's descriptions and tested against stand-ins. Reports are welcome.

## Install

1. Download `KB.Setup.zip` from the [newest release](../../releases/latest), right-click it and choose Extract All.
2. Open `Install.cmd`. Windows may say it does not know the program, as it is not signed by a company. Choose More info, then Run anyway, if you trust it.

It needs 64-bit Windows 11 and no administrator rights. Windows 10 may work, but was not tried. New versions show up at the top of the window, with a button that installs them. Remove it under Settings > Apps.

Fans and strips on the same controller each become a light of their own when OpenRGB knows them apart. A switch on the Setup page makes them one light again. The OpenRGB that KB.Setup starts has no administrator rights and reaches what is connected by USB. Memory, graphics cards and many motherboards show up when you start OpenRGB yourself as administrator.

If iCUE, Synapse, G HUB or Armoury Crate also controls the lights, close it. Two programs at once fight over them.

## Privacy

There is no account and nothing about you is collected. It talks to your own PC and your own network. It reaches the internet only to look for new versions on GitHub, for Spotify if you connect it, and for OpenRGB if you ask for it. Settings and keys stay in `config.json` beside the program. Its page answers only this PC.

## How it is made

The program itself is written in Rust. Its window is a web page, so that part is HTML, CSS and JavaScript, without any framework. The scripts that install, remove and package it are PowerShell.

## Build

```
cargo test
cargo build --release
```

`tools\release.ps1` makes the zip and signs the information about it. Copies only accept updates signed with the key whose public half is `update-key.public`, so for a version of your own, delete that file: a new pair is made the next time. Put the address of your releases in `update-url.txt`.

It runs as a service at `http://127.0.0.1:7817` that uses about 20 MB, and the window is drawn with WebView2 only while it is open. [KB.Home](https://github.com/JonJen567/kb-home) uses the same service when both are installed.

Not connected with or endorsed by any of the companies named here.
