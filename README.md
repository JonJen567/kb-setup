# KB.Setup

One small Windows program instead of five: lights, sound, game modes, storage and the air in your room.

**It fits itself to your desk.** It looks for what you have and shows only that. No lights? Then it is a volume mixer, game modes and a storage cleaner. One lamp or thirty, any mix of brands, and every page can be hidden, moved or dressed in your own colours.

![The Lights page](docs/lights.png)

## What it does

- **Lights**: one look for everything, or a colour, brightness and effect for each light. A map of your room with you in the middle, so that effects move past your lights in the order they really stand, and screen colours come from the right side. Scenes that you can give to a friend as a file, groups, a schedule that can follow sunrise and sunset, and effects that follow music, a film or any of your screens, as calmly or strongly as you like. Hue lamps can keep up with the screen and the music over the bridge's fast connection, up to ten at once. Each light in the list wears the colour it shows right now.
- **Air**: air conditioners, fans, humidifiers and smart plugs, each with the controls it really has. A ventilation fan can run faster in damp air, or while the room is warmer than you choose. For that it needs a thermometer in the room. A plug that measures shows how many watts it uses.
- **Storage**: finds games you no longer play, from Steam, Epic, EA, Ubisoft, Battle.net, GOG, Riot, Rockstar, Xbox and more. Also folders that removed programs and games left behind, folders that fill up again, old downloads, and large files nobody has opened for a long time. It says why each one can go. Files go to the Recycle Bin, games are uninstalled by their shop or Windows, and nothing happens until you choose it.
- **Sound**: the volume of every program, and which speakers play. Choose a key that mutes the microphone in every game and call, and the lights turn red while it is muted.
- **Games**: switches lights, volumes and the speed of the mouse when a game starts and puts them back afterwards. The keys you play with can stay lit while the others are dimmed.
- **Mouse**: DPI, for Logitech mice and for any mouse with a device file.
- **Yours**: a picture of your own desk, with a tower, small PC or laptop, 30 themes, accent colours, text size, a menu on any side, calm, soft or lively movement, and cards you can drag to another place or page, or hide. *My page* is empty until you put cards on it. The search in the menu, or Ctrl+F, finds any setting by its name. What you delete can be brought back for a few seconds. Save a copy of your scenes and choices as a file, without keys or sign-ins in it.

![The Air page in the Ocean theme](docs/air.png)

## What it works with

**Your keyboard, mouse, mousepad or headset is another brand?** Its lights are reached through the free program [OpenRGB](https://openrgb.org), if OpenRGB knows the model. KB.Setup can fetch and start it for you, on the Setup page.

| | Works with |
|---|---|
| Keyboards and mice | Logitech (HID++), HyperX keyboards (Alloy Origins, Origins Core, 60 and 65, Origins 2 65, Alloy Elite RGB and Elite 2, Alloy FPS RGB, Eve 1800), and many other brands through [OpenRGB](https://openrgb.org) |
| Mousepads, headsets, fans, strips, memory, graphics cards, motherboards | Razer Goliathus, and Corsair, Razer, ASUS, MSI, Gigabyte, SteelSeries, HyperX and more through OpenRGB |
| Lamps | Philips Hue, WLED, Govee, Nanoleaf, LIFX |
| Controllers | DualSense, DualSense Edge, DualShock 4 |
| Air | Daikin, Gree and the brands that use its module, Blauberg and Vents |
| Plugs | Shelly, Tasmota |
| Nearly anything else | through [Home Assistant](https://www.home-assistant.io) |
| Sound, games and storage | any PC, with no extra devices |
| Anything else with lights or DPI | through a [device file](devices): download one, or let KB.Setup learn your device from its maker's program |

**Your device is not on the list?** Connect a keyboard or mouse, and Setup shows it under Add a keyboard or mouse. If someone made a file for it, one click downloads it. If not, the helper learns it: you set a few colours (or DPI values) in the maker's own program, and KB.Setup watches what is sent, with the free program [USBPcap](https://desowin.org/usbpcap/). Then you press each key that lights up, so that effects know where the keys are. Devices that lock or scramble their messages cannot be learned this way.

**How well is it tried?** It is new. So far it has run on real Logitech, Razer Goliathus, DualSense, Philips Hue and Blauberg devices, and OpenRGB with a Logitech keyboard. Everything else was written from the makers' or the community's descriptions and tested against stand-ins. If you have one of those, [tell how it went](../../issues): that helps the next person most.

## Install

1. Download `KB.Setup-Setup.exe` from the [newest release](../../releases/latest) and open it.
2. Windows may say it does not know the program, as it is not signed by a company. Choose More info, then Run anyway, if you trust it. Then follow the steps: choose what you want to use, and press Install.

It needs 64-bit Windows 11 and no administrator rights. Windows 10 may work, but was not tried. New versions show up at the top of the window, with a button that installs them. Remove it under Settings > Apps.

Fans and strips on the same controller each become a light of their own when OpenRGB knows them apart. A switch on the Setup page makes them one light again. The OpenRGB that KB.Setup starts has no administrator rights and reaches what is connected by USB. Memory, graphics cards and many motherboards show up when you start OpenRGB yourself as administrator.

If iCUE, Synapse, G HUB, Armoury Crate or NGENUITY also controls the lights, close it. Two programs at once fight over them. The same goes for a HyperX keyboard and an OpenRGB that you started yourself: OpenRGB then keeps the keyboard. Close it, or switch the keyboard off under its supported devices, and KB.Setup lights it by itself. If it stays dark after that, choose Learn it under Setup, Add a keyboard or mouse: KB.Setup then copies what NGENUITY sends.

## Privacy

There is no account and nothing about you is collected. It talks to your own PC and your own network. It reaches the internet only to look for new versions and the list of supported keyboards and mice on GitHub, for Spotify if you connect it, to open-meteo.com with the name of your town if your schedule follows the sun, and for OpenRGB if you ask for it. Settings and keys stay in `config.json` beside the program. Its page answers only this PC.

## Build

```
cargo test
cargo build --release
```

`tools\release.ps1` makes the zip and signs the information about it. Copies only accept updates signed with the key whose public half is `update-key.public`, so for a version of your own, delete that file: a new pair is made the next time. Put the address of your releases in `update-url.txt`.

It runs as a service at `http://127.0.0.1:7817` that uses about 10 MB, and the window is drawn with WebView2 only while it is open. [KB.Home](https://github.com/JonJen567/kb-home) uses the same service when both are installed.

KB.Setup is free under the MIT licence. The licences of the libraries in it are in `THIRD-PARTY.txt`.

Not connected with or endorsed by any of the companies named here.
