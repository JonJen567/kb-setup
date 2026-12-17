# Device files

Files that teach KB.Setup a keyboard, mouse or other light it has no driver for. KB.Setup offers the one that fits when such a device is plugged in.

**Made one?** In KB.Setup, go to Setup, Add a keyboard or mouse, and choose Learn it. When it works, open the folder from the same card and send the file in a new issue with "Ask for it". It is checked, then added here.

**Writing one by hand** is possible too. A message is the kind (`feature` or `output`) and its bytes in hex, with these parts filled in when it is sent:

| Part | Is |
|---|---|
| `{rgb:0-9}` | red, green and blue of lights 0 to 9, one light after the other. Any order works, such as `{grb:0}` |
| `{r:0-9}` | only the red of lights 0 to 9. Then `{g:0-9}` and `{b:0-9}` for all reds, then greens, then blues |
| `{dpi:50}`, `{dpi:50:hi}` | the low and high byte of DPI divided by 50 |
| `{sum:1}`, `{neg:1}`, `{xor:1}` | a checksum of the bytes from byte 1 up to here: their sum, 256 minus it, or all xor-ed |
| `00*20` | the same byte 20 times |

The first byte is the report id, 0 for a device without them. `"stored": true` says the device keeps each colour in its own memory, which wears out: then KB.Setup sends only colours that stay the same for a few seconds. `"again": 50` is for a device that goes back to its own effect when nothing comes: the same colours are sent again after so many milliseconds. Without it, that is 3000.

```json
{
  "format": 1, "name": "Example keyboard", "kind": "keyboard", "vid": "1234", "pid": "5678",
  "colour": ["feature: 07 02 00 {rgb:0-9} 00 {sum:1}"],
  "keys": ["Escape", "F1", null],
  "dpi": { "messages": ["output: 05 {dpi:50} {dpi:50:hi}"], "min": 400, "max": 12000, "step": 50 }
}
```

`keys` says which key each light is, by the names browsers use (`KeyA`, `Digit1`, `Escape`). KB.Setup fills it in when you place the keys.
