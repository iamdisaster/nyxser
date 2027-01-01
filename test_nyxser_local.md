# Trying Nyxser with your own relays

Everything goes over the real Nym network, with four relays that run on your computer. There are two ways:

| You want to | Follow |
| --- | --- |
| Try Nyxser once, with two windows on one computer | Steps 1 to 7. About ten minutes, plus the first build |
| Test again and again, also between a computer and a phone | Step 1, and then [Relays that stay the same](#relays-that-stay-the-same). You hand out the topology only once |

> Both are only for trying things out. You run all the relays yourself, and the topology is not signed.

## Contents

- [What you need](#what-you-need)
- [1. Build both projects](#1-build-both-projects)
- [2. Start the relays](#2-start-the-relays)
- [3. Open Alice](#3-open-alice)
- [4. Open Bob](#4-open-bob)
- [5. Chat](#5-chat)
- [6. More to try](#6-more-to-try)
- [7. Clean up](#7-clean-up)
- [Relays that stay the same](#relays-that-stay-the-same)
- [If something does not work](#if-something-does-not-work)

## What you need

- Rust 1.81 or later, and the [packages to build Nyxser](README.md#requirements)
- `jq`, and `zenity` or `kdialog`
- internet access

## 1. Build both projects

Put the two repositories next to each other:

```bash
git clone https://github.com/iamdisaster/nym-blind.git
git clone https://github.com/iamdisaster/nyxser.git

(cd nym-blind && cargo build --release -p relay -p nym-blind-cli)
(cd nyxser/src-tauri && cargo build --release --locked)
```

## 2. Start the relays

```bash
cd nym-blind
NYM_MODE=nym-development ./scripts/setup_unsigned_topology.sh
```

The script starts 4 relays, waits until they are ready, and writes `unsigned_topology.json`. The relays keep running. Note the `kill` command that it prints at the end.

`nym-development` matters here. In the normal mode, 4 relays send about 4.4 Mbit/s all the time, which fills a slow upload and makes every message wait.

## 3. Open Alice

In the folder that contains both repositories:

```bash
./nyxser/src-tauri/target/release/nyxser --datadir /tmp/nyxser-alice
```

1. Press **Continue without a master key**.
2. Press **Add a file** and pick `nym-blind/unsigned_topology.json`. The entry shows **Unsigned** and **4 relays**.
3. Press **Continue**.
4. Press **New identity**, leave **Persistent** selected, name it `alice`, and create it.
5. Press **Connect** and wait until the chat opens. This can take a minute.
6. Copy Alice's `PeerId` from the top of the chat list.

## 4. Open Bob

Leave Alice open. In another terminal, in the same folder:

```bash
./nyxser/src-tauri/target/release/nyxser --datadir /tmp/nyxser-bob
```

Repeat the steps with the **same** topology file and the name `bob`, and copy his `PeerId`.

## 5. Chat

1. In Alice, press **New chat**, paste Bob's `PeerId`, and press **Open conversation**.
2. Write a message and press Enter.
3. It appears in Bob as a **Request**, because he does not know Alice yet.
4. Answer from Bob.

The first message can take several seconds, the next ones are faster. A message goes from **Sending** to **Sent** to **Delivered**. Only **Delivered** means that the other window has it.

## 6. More to try

- Reply to a message, react to it, and send an image.
- Open **Circuit** and look at the relays. **Hop-Scotch Rotate Relay** does not work here, because it needs 5.
- Close Bob and send him a message. Open him again with the same command and connect: the message arrives by itself. If you leave him closed for longer, it becomes **Failed**, and **Retry** in Alice sends it again.
- Press **Disconnect** and connect again.

## 7. Clean up

1. Close both windows.
2. Stop the relays with the `kill` command from step 2.
3. Delete the test data:

```bash
./nyxser/src-tauri/target/release/nyxser --datadir /tmp/nyxser-alice --destroy
./nyxser/src-tauri/target/release/nyxser --datadir /tmp/nyxser-bob --destroy
rm -r /tmp/nyxser-alice /tmp/nyxser-bob
```

## Relays that stay the same

In step 2, the relays get new names and addresses each time, so everybody has to import a new file each time. Here they keep their keys in a folder. You import the file **once** on each device, and it goes on working after every restart.

This example connects a computer and a phone. For the phone, you need the Nyxser app: see [Building the APK](nyxser.md#building-the-apk).

### The first time

**1. Start the relays** with a folder for their keys:

```bash
cd nym-blind
STORAGE_DIR=~/my-relays NYM_MODE=nym-development ./scripts/setup_unsigned_topology.sh
```

This creates `~/my-relays/topology.json`, the file for all your devices.

**2. Open Nyxser on the computer.** In the folder that contains both repositories:

```bash
./nyxser/src-tauri/target/release/nyxser --datadir ~/nyxser-test
```

Go on as in [step 3](#3-open-alice), but pick `topology.json` from `~/my-relays`. Before you press **Connect**, turn on **Use this identity next time**.

**3. Copy the file to the phone**, over a USB cable, with any app that sends files, or with `adb`:

```bash
adb push ~/my-relays/topology.json /sdcard/Download/
```

**4. Open Nyxser on the phone** and do the same: **Add a file**, pick `topology.json` in the downloads, **Continue**, create an identity, turn on **Use this identity next time**, **Connect**.

**5. Bring the two together.** On the computer, press the QR code button next to your `PeerId` and scan the code with the phone's camera. If the camera does not open Nyxser, press the share button on the phone instead, send yourself the link, and paste it into **New chat** on the computer. Then press **Open conversation** and write.

The phone does not have to be in the same Wi-Fi, and you do not have to open a port. Everything goes through Nym.

### Every other time

**1. Start the same relays** with the same command as before:

```bash
cd nym-blind
STORAGE_DIR=~/my-relays NYM_MODE=nym-development ./scripts/setup_unsigned_topology.sh
```

It must say `The relays are the same as before`.

**2. Connect on both devices.** Open Nyxser, select the entry of your file (**Automatic** is selected at first), and press **Continue**. It connects with the identity from last time, and your chats are still there. If Nyxser was open all the time, press **Disconnect** first.

**To stop the relays**, use the `kill` command that the script printed. If you no longer have it, this stops all relays on the computer:

```bash
pkill -x blind_relay
```

### Good to know

- The computer must stay on, and the relays must be running, while anybody uses them.
- Keep `~/my-relays` secret, and make a backup. Only `topology.json` is meant for others. If a relay loses its keys, the script warns you that everybody needs the new file.
- More people can take part. Give them the same `topology.json`.
- To start from zero, stop the relays, delete `~/my-relays`, and begin again with the first time.

## If something does not work

| What you see | What to do |
| --- | --- |
| The script says `timed out … waiting for READY` | Nym is slow to answer. Run it again, or allow more time: `READY_TIMEOUT=300` in front of the command |
| `failed to connect to the relays` | Check that the relays are still running: `pgrep -x blind_relay` |
| Messages fail in both directions | The two sides have different topologies. This happens when you run the script again without `STORAGE_DIR`: the relays get new addresses. Import the new file on **both** sides, or use [relays that stay the same](#relays-that-stay-the-same) |
| `the relays of … are already running` | Nothing to do. They can be used |
| Everything is slow | Check that you started the relays with `NYM_MODE=nym-development` |

More in the [guide](nyxser.md#troubleshooting).
