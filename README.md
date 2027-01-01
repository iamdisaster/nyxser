# Nyxser

A messenger for desktop and Android that needs no phone number, no account and no central server. Messages travel over the [Nym](https://nym.com) mixnet and [blind relays](https://github.com/iamdisaster/nym-blind), and neither person learns the other's IP address.

You reach someone by their `PeerId`, which is a public key. You create it on your own device and give it to whoever should be able to write to you.

```text
Nyxser A ──▶ Nym ──▶ blind relay ──▶ Nym ──▶ Nyxser B
```

What you can do with it:

- send text messages, replies and emoji reactions,
- send files and images up to 25 MiB,
- keep your history on disk, encrypted with a master key, or only in memory,
- see which relays a conversation uses, and change them while you chat.

## Showcase

Hal and Satoshi use Nyxser to talk to each other. Each of them opens an identity on their own computer and shares its `PeerId`. Neither learns the other's IP address, and the conversation is encrypted from end to end.

[<video src="docs/nyxser.webm" controls></video>
](https://github.com/user-attachments/assets/eacfb0f0-2813-4d3c-9738-31e275e87f7b)

## Contents

- [Status](#status)
- [Requirements](#requirements)
- [Build](#build)
- [Quick start](#quick-start)
- [The shared topology](#the-shared-topology)
- [Documentation](#documentation)
- [Privacy: what it covers and what it does not](#privacy-what-it-covers-and-what-it-does-not)
- [Development](#development)

## Status

Version 0.1.0. Before you rely on it, you should know:

- **There is no public set of relays.** You run your own, or agree on one with the people you want to talk to.
- **Both people must be online.** Relays do not store your messages. If the other person is offline, Nyxser waits for a while in case they come back. After that, the message becomes **Failed** and you can retry it later.
- The desktop version is made for Linux. It opens file dialogs with `zenity` or `kdialog`.
- On Android, the connection lasts while the app is in the foreground. There are no background notifications.
- Everything crosses a mixnet, so a message takes a few seconds, and the first one in a conversation takes longer.

## Requirements

To use it:

- a topology file with at least 5 running relays. Nyxser also starts with 4, but then you cannot open a new conversation while one of them is down. Nyxser can also find relays by itself, but nobody announces any yet. See [The shared topology](#the-shared-topology)
- internet access with enough upload. In the normal mode, Nyxser sends about 1.1 Mbit/s **all the time** while it is connected, even when nobody is chatting. See [Nym modes](https://github.com/iamdisaster/nym-blind/blob/main/nym-development_vs_nym_default.md#what-it-means-for-the-connection)
- `zenity` or `kdialog` on Linux, for the file dialogs

To build it:

- Rust 1.81 or later
- the development files of WebKitGTK 4.1 and D-Bus. On Debian and Ubuntu: `sudo apt install libwebkit2gtk-4.1-dev libdbus-1-dev`

For Android, see [Building the APK](nyxser.md#building-the-apk).

## Build

```bash
git clone https://github.com/iamdisaster/nyxser.git
cd nyxser/src-tauri
cargo build --release --locked
```

The program is `src-tauri/target/release/nyxser`. Cargo downloads `nym-blind` by itself, and `--locked` uses exactly the version that is recorded in `Cargo.lock`.

## Quick start

You need a topology file from whoever runs the relays. To try everything with relays of your own, follow [Trying Nyxser with your own relays](test_nyxser_local.md) instead.

1. Start `./src-tauri/target/release/nyxser`.
2. Choose whether to encrypt your local data with a master key.
3. Press **Add a file**, pick the topology file, and press **Continue**.
4. Create an identity and press **Connect**.
5. Send your `PeerId` to the other person, as text, as a link or as a QR code. They do the same, with the **same topology file**.
6. Press **New chat**, paste their `PeerId` or link, press **Open conversation**, and write.

A message that shows **Delivered** has arrived.

## The shared topology

The topology is a JSON file that lists the relays. Nyxser has no central directory, so two people can find each other only if both use the same one: the same relays, the same `epoch_id` and the same `epoch_seed`.

There are two ways to get it:

- **A file** from whoever runs the relays. Everybody imports the same one.
- **Automatic**, without a file. Nyxser looks for relays that operators of Nym nodes announce, and everybody gets the same list. [How it works](https://github.com/iamdisaster/nym-blind/blob/main/auto-topology.md). This is experimental: no operator announces a relay yet, so for now Nyxser falls back to the newest file that you imported.

Good to know:

- A conversation uses 4 relays at a time. More relays give it spares for when one fails or when you change the route.
- A **signed** topology is approved by several authorities, and Nyxser checks their signatures. An **unsigned** one is taken as it is. Use unsigned files only for tests.
- Nyxser does not run relays and does not publish topologies. Someone has to do both. See [Setting up a network](nyxser.md#setting-up-a-network).
- A closed group can use its own topology. Its members can talk to each other, and not to people with a different one.

## Documentation

| Document | Content |
| --- | --- |
| [Guide](nyxser.md) | Every screen, settings, local data, Android, setting up a network, troubleshooting, how it works inside |
| [Trying Nyxser with your own relays](test_nyxser_local.md) | Step by step: two windows on one computer, or a computer and a phone with relays that stay the same |
| [nym-blind](https://github.com/iamdisaster/nym-blind) | The relays and the transport that Nyxser uses |

## Privacy: what it covers and what it does not

Covered:

- The two people do not see each other's IP or Nym address. Neither do the relays.
- Messages and files are encrypted from end to end, and each connection confirms the `PeerId` of the other side.
- No single relay sees both directions of a conversation.
- With a master key, your local data is encrypted on disk, and the file names there do not tell who you talk to or what you exchanged.

Not covered:

- **Your Nym entry gateway sees your IP address**, as with any use of Nym.
- **A `PeerId` is a permanent name.** Whoever knows yours can recognise you under it, and a relay that knows it can tell when you are connected. Use a separate identity for each group if that matters.
- **Relays run by the same operator can work together** and compare timing. Use relays from different operators.
- **An unsigned topology is not protected.** Whoever can change the file can choose your relays.
- **Automatic asks public Nym and Nyx servers, not through the mixnet.** They see your IP address, and a wrong answer from them leads to wrong relays. Choose a file to avoid this.
- **Without a master key, your local data is readable** by anyone who can read your files. With one, they can still see how many conversations and files there are, how big they are, and when they changed.

No independent security audit is documented in this repository.

## Development

```bash
cd src-tauri
cargo test --locked      # offline, no window
cargo clippy --all-targets
```

The window in `ui/` is plain HTML, CSS and JavaScript without a build step. It is built into the program, so build again after you change it.

The [guide](nyxser.md#how-it-works-inside) explains how the code is organised.
