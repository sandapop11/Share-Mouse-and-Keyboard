# ShareMouse on a Mac

Works on macOS 11 or later, on Apple Silicon and Intel.

## Get the app

1. On GitHub open **Actions**, then the newest green **Mac app** run.
2. Under **Artifacts** download **ShareMouse-mac** (you must be signed in to GitHub) and unzip it. If there is another zip inside, unzip that too.
3. Move **ShareMouse** to **Applications**.

To build it on a Mac instead: install Rust from rustup.rs, then run `mac/bundle.sh`. The app ends up in `dist`.

## First start

1. Open ShareMouse. macOS blocks it, because it isn't signed with an Apple developer account.
2. Open **System Settings > Privacy & Security**, scroll down and choose **Open Anyway**.
3. Allow access to the **local network** when asked.
4. Turn on ShareMouse under **Privacy & Security > Accessibility**. The yellow bar in the window disappears when this worked.
5. If the Mac asks about the **Keychain**, choose **Always Allow**. ShareMouse keeps the key that protects your security key there.

After installing a newer version, remove ShareMouse from the Accessibility list with the minus button and add it again. macOS treats every build as a new app.

## Link it to Windows

1. Use the same security key on both computers.
2. Type the other computer's name into a tile on each, then press **Apply**.
3. If they don't find each other, add a line `NAME IP-ADDRESS` under **IP Mappings** on both.

## What to test

- [ ] Windows to Mac: move the pointer across the edge, click, double-click, right-click, drag, scroll
- [ ] Windows to Mac: type, hold a key down, Shift and symbols, arrow keys, Ctrl+C and Ctrl+V
- [ ] Mac to Windows: the same, and the Mac pointer disappears meanwhile
- [ ] Back again across the edge, and with Ctrl+Alt+F1 or Control+Option+F1 (add Fn on Mac laptops)
- [ ] Copy text, a picture, a file and a folder in both directions
- [ ] A copy over 100 MB to the Mac: press **Get files** in the window, then paste

If something fails, send the text from **Mini Log** on both computers.

## Differences from Windows

- **Swap Ctrl and Command** (Other Options) is on, so Ctrl+C on a Windows keyboard copies on the Mac. The hotkeys are still Control+Option.
- Files are fetched to the Mac before you paste: up to 100 MB by themselves, more after pressing **Get files**.
- Keys are matched for US-style keyboard layouts.
- While a password field is active on the Mac, macOS hides typing from other apps, so it isn't sent to Windows.
