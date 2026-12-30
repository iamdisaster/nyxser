# Local Nyxser test with an unsigned topology

This note is a local two-messenger test on one computer. It uses the `nym-blind` script `scripts/setup_unsigned_topology.sh` to start 4 blind relays and write an unsigned topology, then loads that file in Nyxser, opens a second Nyxser, imports the same file, and sends a chat.

Nyxser does not start relays. Keep the 4 relay processes running for the whole test.

An unsigned topology is not authenticated. Anyone who can replace the file can change the relay list. Use this path for a local test. A real shared network should use a signed M-of-N topology.

Both messengers must import the same file: the same relays, the same `epoch_id`, and the same `epoch_seed`.

## What you need

- The `nym-blind` repository
- The Nyxser repository
- Rust 1.81 or newer
- Network access to the live Nym mixnet
- `jq`, used by `scripts/setup_unsigned_topology.sh`

Check these repositories out next to each other if you can:

```text
nym-blind/
nyxser/
```

## 1. Build the relay tools and Nyxser

From the `nym-blind` repository:

```bash
cargo build --release -p relay -p nym-blind-cli
```

That produces:

```text
./target/release/blind_relay
./target/release/nym-blind
```

Then build Nyxser from the Nyxser repository:

```bash
cd src-tauri
cargo build
```

If the Linux WebKitGTK development packages are missing and a local sysroot is present, source the helper first:

```bash
source scripts/build-env.sh
cd src-tauri
cargo build
```

The desktop binary is `src-tauri/target/debug/nyxser`.

## 2. Create the unsigned topology with the nym-blind script

Use `scripts/setup_unsigned_topology.sh` from the `nym-blind` repository. Do not write the unsigned JSON by hand, and do not start the 4 relays with separate commands for this test.

The script starts 4 relays, waits until each log contains `READY`, then writes `unsigned_topology.json` from the live `RelayId` and `Address` lines.

From the `nym-blind` repository:

```bash
./scripts/setup_unsigned_topology.sh
```

Wait until the script prints that it wrote `unsigned_topology.json`. The 4 relays stay running.

The file looks like this:

```json
{
  "epoch_id": 1,
  "epoch_seed": "<64-hex>",
  "relays": [
    { "relay_id": "<64-hex>", "address": "<nym-address>" },
    { "relay_id": "<64-hex>", "address": "<nym-address>" },
    { "relay_id": "<64-hex>", "address": "<nym-address>" },
    { "relay_id": "<64-hex>", "address": "<nym-address>" }
  ]
}
```

Do not invent relay ids or addresses. Import the file the script wrote.

The default relay identity is ephemeral, so a restart gets a new address. If a relay restarts, run `scripts/setup_unsigned_topology.sh` again and import the new file in both Nyxser windows.

## 3. Open the first Nyxser and load the unsigned topology

Use a dedicated data directory so this test does not touch another Nyxser profile.

From the Nyxser repository:

```bash
./src-tauri/target/debug/nyxser --datadir /tmp/nyxser-alice
```

On a new data directory:

1. Press **Continue without local encryption**, or set a master key.
2. Press **Import Manifest**, or **Paste Path**, and choose the file written by the script:

```text
../nym-blind/unsigned_topology.json
```

If the repositories are not siblings, paste the real path of that `unsigned_topology.json`.

The imported card should show **Unsigned**, **4 Blind Relays**, and the epoch. Select that card and press **Continue to Identity**.

Create an identity, for example persistent `alice`. Select it and press **Connect to Mixnet**. Wait until the chat window opens. Connect can take a while on the live mixnet.

Copy Alice's PeerId from the chat rail. It is 64 hex characters.

## 4. Open a second Nyxser and import the same unsigned topology

Leave the first window open. In another terminal, from the Nyxser repository:

```bash
./src-tauri/target/debug/nyxser --datadir /tmp/nyxser-bob
```

Repeat the same setup in this second window:

1. Continue without local encryption, or set a master key.
2. Import the same file written by `scripts/setup_unsigned_topology.sh`.
3. Continue, create identity `bob`, and connect.

If the second window imports a different file, or an older copy from a previous relay start, the two messengers will not find each other.

Nyxser copies the imported JSON into its own data directory. If you run the setup script again and rewrite `unsigned_topology.json`, import the new file again in both windows.

## 5. Chat

In Alice:

1. Press **New chat**.
2. Paste Bob's PeerId.
3. Optionally type a name.
4. Press **Start chat**.
5. Send a message.

Bob should receive it. Reply from Bob. Then send a message from Bob to Alice if you want to check the other direction.

The first message can take several seconds. Mixnet delay is normal.

If dial fails, check:

- both windows imported the same unsigned file
- all 4 relays started by the script are still running
- the PeerId is the other messenger's 64-hex id, not your own

## 6. Things to try after the first message

Once the two windows can talk, you can try:

- a reply and an emoji reaction
- a small file or image transfer
- **Contacts**: save the other PeerId, close the chat, and open it again
- **Disconnect**, then connect again with the same identity
- close Bob, reopen `--datadir /tmp/nyxser-bob`, import is already stored, connect, and see whether Alice can still dial
- run `scripts/setup_unsigned_topology.sh` again for a new unsigned topology: the two windows must both import that new file before they can find each other again

Hop-Scotch relay rotation needs at least 5 relays. This 4-relay topology can chat, and it cannot rotate.

## 7. Stop the test

Close both Nyxser windows.

Stop the relays started by the setup script with the `kill` line it printed, or:

```bash
pkill -x blind_relay
```

`pkill -x blind_relay` stops every `blind_relay` on this computer, including relays you started for another test.

To wipe only this local test data, from the Nyxser repository:

```bash
./src-tauri/target/debug/nyxser --datadir /tmp/nyxser-alice --destroy
./src-tauri/target/debug/nyxser --datadir /tmp/nyxser-bob --destroy
```

`--destroy` does not stop relays.
