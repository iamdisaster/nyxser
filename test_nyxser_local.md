# Trying Nyxser on one computer

Four relays and two Nyxser windows on the same computer, over the real Nym network. It takes about ten minutes, plus the first build.

> This setup is only for trying things out. You run all the relays yourself, and the topology is not signed.

## Contents

- [What you need](#what-you-need)
- [1. Build both projects](#1-build-both-projects)
- [2. Start the relays](#2-start-the-relays)
- [3. Open Alice](#3-open-alice)
- [4. Open Bob](#4-open-bob)
- [5. Chat](#5-chat)
- [6. More to try](#6-more-to-try)
- [7. Clean up](#7-clean-up)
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

1. Press **Continue without local encryption**.
2. Press **Import Manifest** and pick `nym-blind/unsigned_topology.json`. The entry shows **Unsigned** and **4 Blind Relays**.
3. Press **Continue to Identity**.
4. Press **New Identity**, leave **Persistent** selected, name it `alice`, and create it.
5. Press **Connect to Mixnet** and wait until the chat opens. This can take a minute.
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

## If something does not work

| What you see | What to do |
| --- | --- |
| The script says `timed out … waiting for READY` | Nym is slow to answer. Run it again, or allow more time: `READY_TIMEOUT=300` in front of the command |
| `failed to connect to the relays` | Check that the relays are still running: `pgrep -x blind_relay` |
| Messages fail in both directions | The two windows have different topologies. This happens when you run the script again: the relays get new addresses. Import the new file in **both** windows |
| Everything is slow | Check that you started the relays with `NYM_MODE=nym-development` |

More in the [guide](nyxser.md#troubleshooting).
