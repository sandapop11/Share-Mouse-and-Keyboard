# ShareMouse

Control up to four computers with one mouse and keyboard. Move the pointer past the edge of one screen and it continues on the next computer. Copy on one computer and paste on another.

ShareMouse runs on Windows and macOS and works over your local network, with no account or cloud service. It is a rebuild in Rust of Microsoft's *Mouse without Borders*.

![The ShareMouse window with three computers side by side](docs/screenshot.png)

## Features

- **One mouse and keyboard** for up to four computers, Windows and Mac mixed
- **Three layouts**: side by side, stacked, or two rows of two
- **Shared clipboard** for text and pictures up to 1 MB
- **Files and folders**: copy on one computer, paste on another
- **Hotkeys** to jump straight to a computer or lock all of them
- **Encrypted** with a security key that you set on each computer

The Mac version is new and hasn't been tried on a physical Mac yet. On Linux the code has no mouse or keyboard sharing.

## Install and run

Install ShareMouse on every computer you want to link.

### Windows

1. Download **ShareMouse-windows.exe** from the [latest release](https://github.com/sandapop11/Share-Mouse-and-Keyboard/releases/latest).
2. Open it. If Windows shows "Windows protected your PC", choose **More info > Run anyway**. The app isn't signed, so Windows doesn't know it.
3. If Windows Firewall asks, allow access on **private networks**.

The app is that single file, so keep it wherever you like.

To build it yourself instead:

1. Install [Git](https://git-scm.com/downloads) and [Rust](https://rustup.rs) (1.95 or later). If the Rust installer offers to install the Visual Studio C++ Build Tools, accept.
2. In a new terminal, run:

   ```
   git clone https://github.com/sandapop11/Share-Mouse-and-Keyboard.git
   cd Share-Mouse-and-Keyboard/app
   cargo build --release
   ```

3. Open `target\release\sharemouse.exe`.

If the build runs out of memory, use `cargo build --release -j 2`.

### Mac

Needs macOS 11 or later, on Apple Silicon or Intel.

1. Download **ShareMouse-mac.zip** from the [latest release](https://github.com/sandapop11/Share-Mouse-and-Keyboard/releases/latest).
2. Unzip it.
3. Move **ShareMouse** to **Applications** and open it. macOS blocks it, because it isn't signed with an Apple developer account.
4. Open **System Settings > Privacy & Security**, scroll down and choose **Open Anyway**.
5. Allow access to the **local network** when asked.
6. Under **Privacy & Security > Accessibility**, turn on **ShareMouse**. Without this it can't share the mouse and keyboard.

To build it on a Mac instead, install Rust and Apple's command line tools (`xcode-select --install`), then:

```
git clone https://github.com/sandapop11/Share-Mouse-and-Keyboard.git
cd Share-Mouse-and-Keyboard/app
mac/bundle.sh
open dist/ShareMouse.app
```

[app/MAC.md](app/MAC.md) has more about the Mac version, including updates and a test checklist.

## Link your computers

1. Start ShareMouse on both computers.
2. On the first one, tick **Show text** next to **Security Key**. Type the same key on the second computer.
3. On each computer, tick the box on an empty tile and type the other computer's name. Each computer shows its own name on the tile marked **local machine**.
4. Choose a **Layout** and drag the tiles until they match how your screens are placed.
5. Press **Apply** on both. The tiles turn green when the computers are connected.

Later layout changes reach the other computers by themselves.

Keep ShareMouse running to stay linked. **Close** only minimizes it. It doesn't start with the computer by itself.

## Use it

**Switch computers** by moving the pointer past the screen edge that faces the other computer.

**Copy and paste** as usual. Large copies to a Mac (over 100 MB) wait until you press **Get files** in the ShareMouse window.

### Hotkeys

On a Mac, use Control+Option for Ctrl+Alt.

| Keys | Action |
|---|---|
| Ctrl+Alt+F1 to F4 | Switch to computer 1 to 4 |
| Ctrl+Alt+L, twice quickly | Lock all computers |
| Ctrl+Alt+R | Reconnect |
| Ctrl+Alt+M | Show the ShareMouse window |
| Ctrl+Alt+Shift+Q | Exit |

You can change these under **Other Options**. There you can also:

- require Ctrl or Shift for switching at the screen edge, or turn that off (**Easy Mouse**)
- continue from the last computer to the first (**Wrap Mouse**)
- control all computers at once (**Switch to ALL PC mode**, off by default)
- swap Ctrl and Command on a Mac, so that shortcuts feel the same on both (on by default)

## If something doesn't work

**Mini Log**, at the bottom of the window, shows what ShareMouse is doing.

| Problem | What to try |
|---|---|
| The computers stay "not connected" | Check that the key is the same and the names are spelled exactly as shown. Then add a line such as `LAPTOP 192.168.1.20` under **IP Mappings** on both. |
| Still not connected | Allow ShareMouse through the firewall: TCP ports 15100 and 15101. A network marked "Public" in Windows often blocks them. |
| The log says it can't listen on a port | Close the original Mouse without Borders or a second copy of ShareMouse. They use the same ports. |
| The mouse stops working over some Windows programs | Programs running as administrator don't accept input from normal programs. Run ShareMouse as administrator too. |
| Files don't paste | Both computers need ShareMouse, with **Share Clipboard** and **Transfer files** on. |
| The Mac doesn't react after an update | Remove ShareMouse from the **Accessibility** list and add it again. |

## Current limits

- Text and pictures over 1 MB are not sent.
- It can't control the Windows sign-in screen or administrator prompts.
- Keys between Windows and Mac are matched for US-style keyboards.
- These options are shown but don't do anything yet: Hide logo from Logon Screen, Disable CAD, Hide mouse at screen edge, Draw mouse cursor, Validate remote machine IP Address, Use Key Mappings, Same subnet only, and Custom screen capture.

## Security

Anyone with your security key can control your linked computers, so keep it private. Use ShareMouse on networks you trust and don't open its ports to the internet.

Mouse, keyboard and clipboard data is encrypted with AES-256, in the same way as the original program so that the two can talk to each other. Files use ChaCha20-Poly1305. The saved key is protected by Windows or by the Mac's Keychain.

## Development

Run these in `app`:

```
cargo run      # start a debug build
cargo test     # run the tests
```

| Path | Contents |
|---|---|
| `app/src/app.rs` | The window |
| `app/src/net.rs`, `protocol.rs`, `crypto.rs` | Connections, packets and encryption |
| `app/src/input.rs`, `input/` | Mouse and keyboard: shared rules, then one file per system |
| `app/src/switching.rs` | Screen edges and layouts |
| `app/src/transfer.rs`, `virtual_files.rs`, `download.rs` | Copying files |
| `app/src/settings.rs` | Settings and key storage |
| `app/mac/` | Packaging for the Mac |
| `app/MECHANICS.md` | How the original works, and the rules this version follows |
| `.github/workflows/build.yml` | Tests and builds both apps on every push, and publishes releases |

### Publish a release

1. Raise `version` in `app/Cargo.toml`.
2. Run `cargo build` once, so that `Cargo.lock` gets the new version too.
3. Commit both files and push to `main`.

GitHub then tests and builds both apps. If everything passes, they appear under **Releases**. Nothing is published when that version already has a release.

Settings are stored in `%APPDATA%\ShareMouse` on Windows and `~/Library/Application Support/ShareMouse` on a Mac.

`app/.cargo/config.toml` contains paths from one developer's PC. They only matter if you build with the `x86_64-pc-windows-gnu` version of Rust: change the paths to your own MinGW-w64 there. The standard Rust for Windows (MSVC) ignores those paths.

## About

ShareMouse is an independent project. It is not made, supported or endorsed by Microsoft.
