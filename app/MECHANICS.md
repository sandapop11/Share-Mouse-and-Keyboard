# Mechanics sheet

## How this was decompiled
The original is a .NET program. Ghidra (native_function_pseudocode) sees only its 6-byte
native start stub, `entry` at 0x4add7e, which jumps into the .NET runtime (`_CorExeMain`);
every real function is .NET bytecode (IL), which Ghidra's pseudocode can't read, and ILSpy is
not installed here. So each function below was read as decompiled IL from the built-in .NET
reader (managed_members_list with IL, evidence ev_20d7932c…, ev_2f105a2d…).
Addresses are method RVAs in MouseWithoutBorders.exe (namespace `MouseWithoutBorders`).
"estimated" = looked for in the code, not found; value chosen by us.

## Settings defaults (Properties.Setting getters)
| Setting | Default | Source |
|---|---|---|
| TCP port (base) | 15100 (`ldstr "TcpPort"; ldc.i4 15100`) | Setting::get_TcpPort @0x1fdfc |
| One-row matrix | true | Setting::get_MatrixOneRow @0x1f37e |
| Easy Mouse | 1 = Enable (0 Disable, 2 Ctrl, 3 Shift) | Setting::get_EasyMouse @0x1f410, Class.EasyMouseOption |
| Hotkey switch machine | 112 (F1..F4); 49 = 1..4; 0 off | Setting::get_HotKeySwitchMachine @0x1fc02 |
| Wrap mouse (MatrixCircle) | false | Setting::get_MatrixCircle |
| Block mouse at corners | false | Setting::get_BlockMouseAtConrners |
| Move mouse relatively | false | Setting::get_MoveMouseRelatively |
| Hide mouse at edge | true | Setting::get_HideMouse |
| Block screen saver | true | Setting::get_BlockScreenSaver |
| Share clipboard / Transfer file | true / true | Setting::get_ShareClipboard, get_TransferFile |
| Draw mouse | true (Win8+) | Setting::get_DrawMouse |
| Validate remote IP / Same subnet | false / false | Setting::get_ReverseLookup, get_SameSubNetOnly |
| Disable CAD / Hide logon logo | true / true | Setting::get_DisableCAD, get_HideLogonLogo |
| Hotkeys settings / lock / reconnect / exit / capture | M / L / R / Q / S | Setting::get_HotKey* |
| Hotkey toggle Easy Mouse / switch-to-all | 0 / 0 (1 = Ctrl x3) | Setting::get_HotKeyToggleEasyMouse, get_HotKeySwitch2AllPC |
| Name2IP | two sample lines | Setting::get_Name2IP |
| MachineId | random, saved on first read | Setting::get_MachineId |

## Security key
- Valid: not empty and length >= 16; message "Key must have at least 16 characters in length (spaces are discarded). Key must be auto generated in one of the machines." — Common::IsKeyValid @0x607c.
- Typed key is cleaned with Regex.Replace(text, whitespace, "") before use — SetupPage2a (call to Common::set_MyKey); frmMatrix compares then sets.
- New key: 16 chars; RNGCryptoServiceProvider gives 1 byte per char; char = set[byte % set.Length], sets cycled in order: `abcdefghjkmnpqrstuvxyz`, `ABCDEFGHJKMNPQRSTUVXYZ`, `123456789`, `~!@#$%^*()_-+=:;<,>.?/\|[]` — Common::CreateRandomKey @0x5f90.
- Display: Substring(i, min(4, len-i)) + "  " for i = 0,4,8,…; then Trim — Common::KeyDisplayedText @0x5c58. Box max length 22.

## Encryption
- AesCryptoServiceProvider, KeySize 256, BlockSize 128, Padding 3 (Zeros), Mode 1 (CBC) — Common::InitEncryption @0x5cc4.
- Key = new Rfc2898DeriveBytes(MyKey, GetBytesU(initialIV), 50000).GetBytes(32) — Common::GenLegalKey @0x5d3c. 3-argument overload = PBKDF2-HMAC-SHA1, password as UTF-8. GetBytesU = Encoding.Unicode (UTF-16LE) — Common::GetBytesU @0x3d6e.
- initialIV = ulong.MaxValue.ToString() = "18446744073709551615" (Common::.cctor).
- IV = initialIV cut to IV length (16) then GetBytes = Encoding.ASCII → "1844674407370955" — Common::GenLegalIV @0x5dc0, Common::GetBytes @0x3d54.
- One continuous CBC stream per direction; writer first sends 16 RNG bytes, reader first reads and drops 16 — Common::SendOrReceiveARandomDataBlockPerInitialIV @0x54dc.

## Packet
- Big (64 bytes) when type is 3, 20, 21, 51, 69, 76, 78, 79, 124..127, or (type & 128) == 128; else 32 — DATA::get_IsBigPackage @0xbbe8.
- Layout: [0] type, [1] checksum, [2..3] magic, [4..8] id, [8..12] src, [12..16] des, [16..32] payload (mouse x, y, wDelta, dwFlags / key wVk, dwFlags at 24/28 / Machine1..4), [32..64] ASCII name padded with spaces.
- Send: b[3] = magic>>24 & 255, b[2] = magic>>16 & 255, b[1] = 0, then b[1] += b[i] for i = 2..31 (byte wrap) — SocketStuff::TcpSendData @0x1ccbc.
- magic: buf[32] = (byte)key[i]; h = SHA256(buf); 50000 more h = SHA256(h); magic = (h[0]<<23) + (h[1]<<16) + (h[31]<<8) + h[2] — Common::Get24BitHash @0x5e68.
- Receive: bad magic/checksum → type 255. Duplicate id among last 50 dropped except 124..127 — Common::PreProcess @0x8c78.
- Types: hi 2, hello 3, byebye 4, heartbeat 20, awake 21, hidemouse 50, heartbeatex 51/52/53, clipboard 69, clipboarddataend 76, machineswitched 77, clipboardask 78, nextMachine 121, keybd 122, mouse 123, clipboardtxt 124, clipboardimg 125, handshake 126, handshakeack 127, matrix 128 (|2 wrap, |4 two rows). ID ALL = 255.

## Connections
- Listen on port+1 (15101) for input/messages, port (15100) for bulk clipboard — SocketStuff::CreateSocket @0x1cc34.
- Connect retry 1 s, give up after 30000 ms — SocketStuff::StartNewTcpClientThread @0x1d6d4. Pause before the next round: 10 s (estimated).
- NoDelay, send timeout 500 ms; handshake: 10 x type 126 with random Machine1..4 + name; reply 127 = bitwise NOT; match = trusted, id = src; 10 bad packets before trust = close — SocketStuff::MainTCPRoutine @0x1d770.
- helperTimer ticks every 100 ms — frmScreen::InitializeComponent @0x17368. Every 600 ticks (60 s) with Block Screen Saver on, otherwise every 3000 ticks (300 s): SendAwakeBeat — frmScreen::helperTimer_Tick @0x16368.
- SendAwakeBeat sends awake (21) to ALL only when Block Screen Saver is on and there was real (not injected) input since last time; otherwise SendHeartBeat: heartbeat 20 (51 after generating a key) to ALL — Common::SendAwakeBeat @0x3fc0, Common::SendHeartBeat @0x3eee.
- Matrix: one packet per slot, type 128|flags, src = slot 1..4, des 255, name = slot name — Common::SendMachineMatrix @0xa84c.

## Switching
- MoveToMyNeighbourIfNeeded(x, y, desId) @0x98ac:
  - no switch if now − lastJump < 100 ms, or desId == 255;
  - Block-at-corners: no switch if |corner.x − x| < 100 and |corner.y − y| < 100 for any monitor corner; corners = (L,T), (R,T), (R,B), (L,B) of every monitor — Common::MonitorEnumProc @0xacb0;
  - on this computer test against the whole desktop, else against the primary screen: x < Left+1 → left, x >= Right−1 → right, y < Top+1 → up, y >= Bottom−1 → down (in that order).
- Neighbour — Common::MoveRight @0x9a60 (Left/Up/Down mirror it): one row = next slot whose name isn't empty and is a known machine, wrap only with Wrap Mouse, no up/down; two rows [0 1 / 2 3] fixed pairs, wrap only with Wrap Mouse. Names compared ignoring case.
- Vertical layout (ShareMouse addition, not in the original): the one-row rule with up/down in place of left/right; top and bottom edges are tested before left and right. Layout packets carry it in payload word 0 (0x534D4C00, low bit = vertical) and the edit time in word 1; the newest layout wins. The original ignores both words (UpdateMachineMatrix reads only type, src and name).
- Landing (MoveRight): x = Left+2 (Right−2, Bottom−2, Top+2 for the others), other coordinate unchanged. Bounds used: target is this computer → primary screen; leaving this computer → whole desktop; remote → remote → primary screen; relative mode → whole desktop. Converted with ConvertToUniversalValue.
- Universal = (p − Left) * 65535 / (Right − Left) — Common::ConvertToUniversalValue @0x9840; mouse packets — Common::MouseEvent @0x62c4. Relative moves sent as d ± 100000.
- Easy Mouse: Enable always, Ctrl while VK 162/163 held, Shift while 160/161 held.
- Mouse dwFlags = WM_ codes 512 move, 513/514, 516/517, 519/520, 522 wheel (wDelta), 523/524 X. Key dwFlags & 128 = up — Common::ProcessPackage @0x8da8.

## Hotkeys — InputHook::ProcessKeyEx @0x13ff0, ProcessHotKeys @0x142c0
- Ctrl+Alt+F1..F4 (or 1..4) switch to slot; Ctrl+Alt+M settings; Ctrl+Alt+R "Reconnecting..."; Ctrl+Alt+Shift+Q exit.
- Ctrl+Alt+L twice within 500 ms locks all.
- Ctrl x3: 4 Ctrl timestamps within 400 ms and > 1000 ms since another key.
- Toggle Easy Mouse message: "Easy Mouse has been toggled to [{0}] by a hotkey…".

## Clipboard — Common::CheckClipboardEx @0x2380, SendClipboardDataUsingTCP @0x26b4
- Text: UTF-16LE, raw deflate; parts split by `{4CFF57F7-BEDD-43d5-AE8F-27A61E886F2F}`, tags RTF/HTM/TXT.
- Up to 1048576 bytes in-band: 64-byte packets 124 (text) / 125 (image), 48 data bytes at offset 16, des 255, then 76.
- Pictures: the helper program (MouseWithoutBordersHelper.exe, FormHelper::WndProc @0x2c1c) saves Clipboard.GetImage() as PNG into a MemoryStream and sends GetBuffer(); the receiver reads with Image.FromStream. We send PNG and accept PNG/BMP.
- Text and pictures over 1 MB: the original uses the bulk channel on port 15100 (not built in this version).
- Files (ShareMouse protocol, not the original's; see src/transfer.rs): copying files sends a small packet, type 100, with an offer number, only to computers known to run ShareMouse. The receiver puts a COM data object (FileGroupDescriptorW + FileContents) on its clipboard. On paste it connects to port 15100 of the sender, gets the file list and reads the contents in pieces of up to 1 MB. ChaCha20-Poly1305 with fresh keys per connection, derived from the security key. Links to folders and paths over 259 characters are left out and logged.
