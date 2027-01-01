# Nyxser guide

Everything about using Nyxser, from the first start to what is stored on your disk. For a short introduction, see the [README](README.md). To try it alone first, see [Trying Nyxser on one computer](test_nyxser_local.md).

## Contents

- [First start](#first-start)
- [Chatting](#chatting)
- [Files and images](#files-and-images)
- [Contacts and conversations](#contacts-and-conversations)
- [The circuit panel](#the-circuit-panel)
- [Settings](#settings)
- [Command line](#command-line)
- [Local data](#local-data)
- [Android](#android)
- [Setting up a network](#setting-up-a-network)
- [Troubleshooting](#troubleshooting)
- [How it works inside](#how-it-works-inside)

## First start

Nyxser asks three things, in this order: how to protect your data, which relays to use, and who you are.

### 1. Local data

| Choice | Result |
| --- | --- |
| **Enable Master Key** | Your local data is encrypted. You enter the key every time Nyxser starts |
| **Continue without local encryption** | Your local data is readable by anyone who can read your files |

- The key needs at least 8 characters.
- Nyxser does not store it. **If you forget it, your data cannot be recovered.**
- You are asked only once. To change your mind later, you have to [delete everything](#deleting-everything) and start again.

[Local data](#local-data) explains what is encrypted and what is not.

### 2. Relay topology

The topology is the list of relays. Everyone who wants to talk together needs the **same one**, either from a file or with **Automatic**.

#### From a file

Get the file from whoever runs the relays.

1. Press **Import Manifest** and pick the file, or press **Paste Path** and type its path.
2. Select it in the list.
3. Press **Continue to Identity**.

Each entry shows the number of relays, the epoch, a fingerprint, and one of these marks:

| Mark | Meaning |
| --- | --- |
| **✓ Quorum Verified** | The file is signed, and enough signatures are valid |
| **Unsigned** | Nobody vouches for the file. Use it only for tests |

Compare the fingerprint with the other person if you want to be sure that you have the same file.

Two things to know:

- Nyxser keeps its own copy. If the original file changes, import it again.
- A signature proves something only if you know whose it is. Without [pinned authorities](#settings), Nyxser accepts the authorities that the file names itself.

#### Automatic

> **Experimental.** No operator of a Nym node announces a relay yet, so for now this always uses your file.

**Automatic** is the first entry, and it is selected until you choose or import a file. It needs no file: when you connect, Nyxser looks for the relays that operators of Nym nodes announce. [How it works](https://github.com/iamdisaster/nym-blind/blob/main/crates/nym-blind-sdk/sdk.md#discovery).

- With fewer than 4 relays, or without an answer, it uses the **newest file** that you imported, and says so. Without a file you come back to this screen.
- The list stays the same for one epoch, about six and a half days. Nyxser downloads it once, about 3.5 MB, and keeps it. If there were too few relays, it looks again after a day.
- If Nyxser stays connected into the next epoch, it gets the new list and moves over by itself. Chats stay open. The previous list remains valid for about a day, so people do not have to change at the same moment.
- If your group uses a file, **choose that file**. Automatic can find other relays, and then you do not reach each other.
- The search does not go through the mixnet. Public Nym and Nyx servers see your IP address.

### 3. Identity

An identity is a key pair. Its public half is your `PeerId`: 64 hexadecimal characters that other people use to reach you. Press **New Identity** to create one:

| Kind | Where it lives | Messages and files |
| --- | --- | --- |
| **Persistent** | On disk. Needs a name | Kept on disk |
| **Ephemeral** | In memory. The name is optional | Gone when you disconnect or close Nyxser |

You can have several persistent identities. Each has its own contacts and conversations.

**Remember identity on this computer** skips this screen from the next start on. You still choose the topology. It works only for persistent identities, and **Forget remembered identity** in the settings undoes it.

### 4. Connecting

Press **Connect to Mixnet**. Nyxser checks the topology again, connects to Nym and to all relays of the topology, and starts to listen for other people. This can take a minute.

### Sharing your PeerId

Your `PeerId` is at the top of the chat list and on each identity card. Give it to the people who should be able to write to you, in one of three ways:

| Button | What it does |
| --- | --- |
| Copy | Copies the 64 characters |
| Share | On Android, opens the system's share menu with a link. On a computer, copies the link |
| QR code | Shows the link as a code for a phone to scan |

The link looks like this, and contains nothing but the `PeerId`:

```text
nyxser://chat/<PeerId>
```

- **On Android**, the link opens Nyxser. So does the code, if the camera app supports links of this kind. If it only shows text, copy that into **New chat**.
- **On a computer**, paste the link into **New chat**. You can also paste a whole message that contains it.

A link only fills in the form. Nothing is sent, and nobody is added, until you press **Open conversation**. It does not contain the topology, which the other person needs as well.

Send it over a channel you trust. Whoever can change the link on the way can put their own `PeerId` in it.

## Chatting

Press **New chat**, paste the other person's `PeerId` or link, add a name if you like, and press **Open conversation**. The connection opens with your first message, so that one takes longer than the rest.

- **Enter** sends, **Shift+Enter** starts a new line. A message can have up to 4,000 bytes.
- Text between single or triple backticks is shown as code.
- The buttons on a message let you reply to it, react to it or copy it. The reactions are 👍 ❤️ 🔥 😂 👀 🎉.

### Message states

| State | Meaning |
| --- | --- |
| **Sending** | Waiting for a connection to the other person |
| **Sent** | Handed to the connection. The other Nyxser has **not confirmed** it yet |
| **Delivered** | The other Nyxser has it |
| **Failed** | Not confirmed. Press **Retry** to send it again |

Both of you must be online at the same time, because relays do not store your messages. Nyxser only waits for a while in case the other person comes back.

What happens when something goes wrong:

- **The connection is lost before a message is confirmed.** Nyxser sends it again by itself, up to 3 times.
- **The other person is gone.** Nyxser notices when nobody answers, and tries to reach them again. If they come back while it tries, the message is delivered by itself. If not, it becomes **Failed**. This can take several minutes, and until then you see **Sent** or **Sending**.
- **Nyxser is closed or crashes before the confirmation.** The message is **Failed** the next time you connect with that identity.

Retrying is safe. If the message had arrived after all, the other person does not see it twice.

Messages are ordered by the time they were sent. One that arrives late appears in its place, not at the end.

### Messages from unknown people

Anyone who knows your `PeerId` and uses the same topology can write to you. A conversation with somebody who is not in your contacts is marked **Request**:

- **Save contact** asks for a name and keeps them.
- **Delete chat** removes the conversation. It does not block them: they can write again.

## Files and images

Press the paper clip, pick a file, add a caption if you like, and send.

- A file can have up to 25 MiB. Empty files are refused.
- Files travel next to the messages, so you can keep writing during a transfer.
- Nyxser compares a checksum (BLAKE3) at the end and rejects a file that did not arrive unchanged.
- PNG, JPEG, WebP and GIF images up to 8 MiB are shown in the conversation. For other files you see the name and the size.
- **Save As…** writes a copy to a place you choose. That copy is **not encrypted**.

A file that fails is not sent again by itself. Press **Retry**.

With an ephemeral identity, files stay in memory, up to 64 MiB in total. When there is no more room, the oldest ones are dropped.

## Contacts and conversations

**Chats** lists your conversations and **Contacts** the people you have saved. The search finds text in messages and contact names, and shows at most 100 results.

The details of a conversation let you:

| Action | Effect |
| --- | --- |
| **Copy full PeerId**, **Share**, **QR code** | Gives the `PeerId` of this person to somebody else, as in [Sharing your PeerId](#sharing-your-peerid) |
| **Save to contacts**, **Rename contact** | Only on your side. The other person does not see the name |
| **Delete conversation** | Deletes messages and files. A saved contact stays |
| **Remove contact** | Deletes the contact, the messages and the files |

Deleting works only on your own computer. The other person keeps their copy.

**Disconnect** closes all connections and returns to the identities.

## The circuit panel

Press **Circuit** in a conversation to see how it travels. The panel is filled once a connection is open.

| Value | Meaning |
| --- | --- |
| Tx and Rx relays | The relays you send through and the ones you receive through. They are never the same |
| SRTT / RTO | Measured round trip, and how long Nyxser waits before it sends a frame again |
| Frames Tx / Rx | Frames sent and received |
| Retrans / Rot | Frames sent again, and completed relay changes |
| SURB / Mux | Requests for reply blocks, and streams open inside the connection |

**Hop-Scotch Rotate Relay** replaces a relay without interrupting the conversation. It needs at least 5 relays in the topology, because 4 are already in use.

**Traffic shaping** decides what someone who watches the traffic can learn:

| Mode | Behaviour |
| --- | --- |
| **Interactive** | Sends when there is something to send. Faster |
| **Constant-Rate Cover** | Sends at a fixed rate of one frame every 250 ms, whether you write or not. Hides when you are writing, and makes files slow |

The choice also becomes the default for new conversations.

## Settings

| Setting | Default | Meaning |
| --- | --- | --- |
| Nym mixnet mode | `nym-default` | `nym-default` sends cover traffic all the time and is the one for real use. `nym-development` sends much less and protects less. Use it only for tests |
| Default traffic shaping | Interactive | See [The circuit panel](#the-circuit-panel) |
| Ephemeral gateways | 1 | How many Nym clients Nyxser uses |
| Minimum authority quorum | 0 | How many valid signatures a topology needs. 0 means the number written in the file |
| Pinned authority PeerIds | Empty | The only authorities whose signatures count, one per line |

Changes apply the next time you connect.

**Gateways.** In `nym-default`, each one sends about 1.1 Mbit/s all the time. With 2, no single gateway sees all your traffic, but you need about 2.2 Mbit/s of upload. If your line cannot keep up, every message waits.

**Pinned authorities.** For real use, ask the people who sign the topology for their `PeerId`s and enter them here. Otherwise anyone can sign a file with keys of their own. The settings do not affect unsigned files.

## Command line

```text
nyxser [--datadir <path>] [--destroy]
```

| Option | Meaning |
| --- | --- |
| `--datadir <path>` | Keep all data in this folder. It is created if it does not exist |
| `--destroy` | [Delete everything](#deleting-everything) and exit |
| `--help` | Show the options |

With different folders you can run several independent copies at the same time:

```bash
nyxser --datadir ~/nyxser-work
nyxser --datadir ~/nyxser-private
```

For more log output, set `RUST_LOG`, for example `RUST_LOG=info nyxser`. Only warnings are shown otherwise.

## Local data

Without `--datadir`, the folder on Linux is `~/.local/share/net.nyxser.messenger`, or `$XDG_DATA_HOME/net.nyxser.messenger` if that variable is set.

| Path | Content | Protected by a master key |
| --- | --- | --- |
| `topologies/` | Imported topologies, their list, and the relays that Automatic found | Yes |
| `identities/<peer id>.key.json` | Your persistent identities | Yes |
| `contacts/<your peer id>.json` | Contacts | Yes |
| `messages/<your peer id>/<peer id>.jsonl` | One file per conversation | Yes |
| `files/<your peer id>/` | Files you sent and received | Yes |
| `reads/<your peer id>.json` | How far you have read | Yes |
| `remember.json` | The remembered identity | Yes |
| `settings.json` | Settings | **No** |
| `vault.json` | Salt and check value of the master key. Never the key itself | No |

The table shows the names without a master key. With one:

- The content of each file is encrypted with ChaCha20-Poly1305. The key for it is derived from your master key with scrypt.
- The `PeerId`s and file names in the paths are replaced by 32 characters that mean nothing without the key, for example `messages/5c0e…/91ab….jsonl`.
- Someone who can read your disk still sees **how many** identities, conversations and files there are, **how big** they are, and **when** they changed.

Older versions left the names readable. Nyxser replaces them the first time you unlock the data with a newer version. After that, an older version can no longer use this folder.

On Linux and Android, all files are readable only by your user.

Back up the whole folder while Nyxser is closed. If you lose an identity file, that `PeerId` is gone for good.

### Deleting everything

```bash
nyxser --destroy
```

This deletes topologies, identities, contacts, messages, files and the master key. `settings.json` stays. It cannot be undone.

- Close Nyxser first. The command refuses to run while another copy is open.
- If you use `--datadir`, give the same folder here: `nyxser --datadir <path> --destroy`.

## Android

The app works like the desktop version, with the same topology and the same kind of identity. Differences:

- The chat list and the conversation are separate screens.
- Copy the topology file to the phone first, then import it. Nyxser opens the system file picker.
- Android gives Nyxser a copy of each file that you pick. Nyxser deletes it once the file is imported or sent, and deletes forgotten ones at the next start.
- A `nyxser://` link opens the app. If you are not connected yet, **New chat** appears once you are.
- The connection lasts while the app is in the foreground.
- `--datadir` and `--destroy` do not exist. Delete the app's data in the system settings instead.

It needs Android 8.0 or later. In `nym-default`, it sends about 1.1 Mbit/s all the time while it is connected, about 0.5 GB per hour. Keep that in mind on mobile data.

### Building the APK

You need [Rust](https://rustup.rs), [Node.js](https://nodejs.org), JDK 17, and the Android SDK with an NDK and the build tools. Then, in the folder of this repository:

```bash
./scripts/build_and_sign_android.sh
```

The script builds the app, signs it, and leaves it in the same folder, for example as `nyxser-0.1.0-aarch64.apk`. It downloads the Rust target and the npm packages if they are missing. Install the result on a connected phone with:

```bash
adb install -r nyxser-0.1.0-aarch64.apk
```

`aarch64` fits almost every phone. For other devices, name the architecture: `armv7`, `i686`, `x86_64`, or `universal` for one large file that works on all of them.

```bash
./scripts/build_and_sign_android.sh armv7
```

**The signing key.** Android installs only signed apps, and updates an app only with the same key. The first time, the script offers to create a key for you and asks for a password. Keep a copy of both. Without them, you have to remove Nyxser from the phone before you install a new version, and that deletes its data.

| Variable | Default | Meaning |
| --- | --- | --- |
| `NYXSER_KEYSTORE` | `~/.local/nyxser-android.keystore` | The file with your key |
| `NYXSER_KEYSTORE_PASS_FILE` | None, the script asks | A file with the password, for builds without a terminal |
| `JAVA_HOME`, `ANDROID_HOME`, `NDK_HOME` | Found in the usual places | The JDK, the SDK and the NDK |

For development, make a debug build instead. It is signed with a test key:

```bash
npm install
source scripts/android-env.sh
npx tauri android build --debug --apk --target aarch64
```

## Setting up a network

Nyxser only reads a topology. The relays and the tools that create the file are in [nym-blind](https://github.com/iamdisaster/nym-blind).

**For a test**, one script starts four relays and writes the file. See [Trying Nyxser on one computer](test_nyxser_local.md).

**For real use**, in short:

1. Find at least 4 relays, better 6 or more, run by **different people on different servers**. A relay sends at least 1.1 Mbit/s all the time.
2. Agree on one epoch id and one random seed.
3. Start each relay with `--identity persistent`, so that it keeps its address after a restart. See [Running a real relay](https://github.com/iamdisaster/nym-blind/blob/main/crates/relay/relay.md#running-a-real-relay) and [Joining a topology](https://github.com/iamdisaster/nym-blind/blob/main/crates/relay/relay.md#joining-a-topology).
4. Collect the `Topology` line that each relay prints, and have the authorities sign the topology. See [Signed topology](https://github.com/iamdisaster/nym-blind/blob/main/crates/nym-blind-cli/cli.md#signed-topology).
5. Give every user the file **and** the `PeerId`s of the authorities. They import the file and enter the `PeerId`s under [Pinned authority PeerIds](#settings).

When a relay gets a new address, the old file no longer matches. Sign a new one, and let everybody import it.

## Troubleshooting

| What you see | What to do |
| --- | --- |
| `topology must list at least 4 relays` | The file has too few relays. Ask for a complete one |
| `The Nym network has no relays for Nyxser yet`, or `has only … of the 4 relays needed` | Automatic found too few. Import a topology file |
| `This connection may stop working soon` | You are connected, but the next epoch has too few relays. Agree on a topology file with your contacts, and connect with it |
| `The Nym network did not say which relays there are` | The public servers did not answer. Try again later, or import a topology file |
| `topology verification failed` | A signature is missing or wrong, or the pinned authorities in the settings are not the ones who signed |
| `topology: …` | The file is not a topology, or it is damaged |
| `failed to connect to the relays` | Check your internet connection and that the relays are running. If they were restarted with a new address, import the new topology |
| `dial failed` | The other person is offline, uses a different topology, or the `PeerId` is wrong |
| A message stays on **Sent** | The other side has not confirmed it. If the connection turns out to be dead, Nyxser sends it again by itself |
| Everything is slow | Your upload is probably full. Use 1 gateway, and do not run relays on the same line |
| `master key required`, `wrong master key` | The data is locked. Enter the key that you chose at the first start |
| `cannot open the file picker` | Install `zenity` or `kdialog`. For a topology, **Paste Path** works without them |
| `close Nyxser before --destroy` | Another copy is still running. Find it with `pgrep -x nyxser` |
| `Hop-Scotch live rotation requires ≥ 5 relays` | The topology has only 4, and all are in use |
| `ephemeral attachment is no longer in RAM` | The file was dropped to make room. Ask for it again |
| `Expect rustls-platform-verifier to be initialized` (Android) | The APK is old. Build and install a new one |

## How it works inside

Nyxser is a [Tauri 2](https://v2.tauri.app) program: the window is a web page in the system's WebView, and everything else is Rust.

| Path | Content |
| --- | --- |
| `src-tauri/src/main.rs` | Command line |
| `src-tauri/src/lib.rs` | Starts the window, and lists the commands that the page can call |
| `src-tauri/src/chat.rs` | Connection, sessions, messages, files |
| `src-tauri/src/auto.rs` | Finds the relays for **Automatic** |
| `src-tauri/src/store.rs` | Local data, topology checks |
| `src-tauri/src/vault.rs` | Master key and encryption |
| `src-tauri/src/qr.rs` | QR codes |
| `src-tauri/src/android_files.rs`, `android_tls.rs` | File dialogs and TLS on Android |
| `src-tauri/gen/android/` | The Android project |
| `ui/` | The page: HTML, CSS and JavaScript without a framework |
| `scripts/` | Build environment for Linux and Android, and the script that builds and signs the APK |

The network part comes from the `nym-blind-sdk` crate. Cargo downloads it from the `main` branch of the nym-blind repository, and `src-tauri/Cargo.lock` records the exact version. To move to the newest one:

```bash
cd src-tauri
cargo update -p nym-blind-sdk
```

### Sessions

With each person you have one encrypted connection, which carries several independent streams:

```text
connection to one PeerId
├── control stream   messages, reactions, confirmations
├── file stream      one per file
└── file stream      …
```

- The connection opens with the first message, or when the other person writes first. If both start at the same moment, both connections work.
- A frame on the control stream is JSON with a length of 4 bytes in front, up to 16 KiB. There are three kinds: `chat`, `react` and `ack`.
- A file stream starts with the name, size and checksum, then carries the content, and ends with a confirmation from the receiver.

### Delivery

Every message has a random id. The receiver stores it and only then answers with an `ack` for that id. If it already has the id, it answers again and shows nothing new.

The sender keeps what it has written until the `ack` arrives. When a connection ends, everything without an `ack` returns to the queue, up to 3 times for each message, and then it becomes **Failed**. Of several changes to the same reaction, only the last one is sent again.

A lost peer is noticed by `nym-blind`. See [When the peer cannot be reached](https://github.com/iamdisaster/nym-blind/blob/main/crates/transport/transport.md#when-the-peer-cannot-be-reached).

### Building without system packages

If the WebKitGTK development files are not installed, `scripts/build-env.sh` can use a copy of them in a folder of your own. The default is `~/.local/tauri-sysroot`, and `NYXSER_SYSROOT` changes it. Load the script in the same shell that runs `cargo`:

```bash
source scripts/build-env.sh
cd src-tauri
cargo build --locked
```

If the system has the files, the script does nothing.
