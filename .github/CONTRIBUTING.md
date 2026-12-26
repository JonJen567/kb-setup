# Help with KB.Setup

You do not have to write code to help.

- **Tell how it went with your device.** Most drivers were written from descriptions and tried against stand-ins. "It works on my Nanoleaf Lines" is worth an issue.
- **Teach it a keyboard or mouse.** Choose Learn it in KB.Setup, under Setup, Add a keyboard or mouse, and send the file it makes. How such a file is built stands in [devices](../devices).
- **Report what is wrong**, or tell what you miss: [open an issue](https://github.com/JonJen567/kb-setup/issues/new/choose). Holes in security go [another way](SECURITY.md).

Everyone follows the [code of conduct](CODE_OF_CONDUCT.md).

## Change the code

Small repairs can come straight as a pull request. Open an issue first for anything larger, so that you do not build something that does not fit.

You need 64-bit Windows 11 and [Rust](https://rustup.rs). Its installer also offers the C++ build tools from Microsoft, which Rust uses to put a program together. The releases are made with the toolchain `stable-x86_64-pc-windows-gnu`, so tell us if another one gives you trouble.

```
cargo test
cargo build
```

To see the page without touching the KB.Setup you use, or any of your devices, start a test copy in PowerShell and open <http://127.0.0.1:7831>:

```
$env:KBSETUP_TEST = 7831
target\debug\KB_Setup.exe --serve
```

| Where | What |
|---|---|
| `src` | the service: one file for each kind of device or feature, and `server.rs` for what the page can ask |
| `public` | the page, in plain HTML, CSS and JavaScript without a build step |
| `devices` | device files |
| `install`, `tools` | the setup, and what makes a release |

## What fits

- **It fits anyone.** Nothing is taken for granted about which devices, games or language someone has. What is not there is not shown, or says what is missing.
- **It is quiet.** The network is asked only when someone uses the feature, and nothing about anyone is collected or sent.
- **It can be undone.** What changes something in Windows or on a device puts it back.
- **It is light.** A new library needs a good reason, and nothing may cost frames in a game.
- **Tests never touch real devices.** They use stand-ins on `127.0.0.x`, as in `src/tests_net.rs`.
- **How a device talks may be learned from anywhere, but code is not copied** from projects with another licence, such as OpenRGB (GPL).
- **Words are plain.** Say what a button does, in short sentences.

Pictures and examples use invented names, and addresses such as `192.0.2.1`.

What you send is given under the [MIT licence](../LICENSE), like the rest.
