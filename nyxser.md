# Nyxser

This note describes Nyxser: what it is, and how to use it.

Nyxser is a messenger for desktop and Android. The desktop binary is `nyxser`. The Android package is `net.nyxser.messenger`. It talks over `nym-blind-transport` and the live Nym mixnet. It does not start blind relays.

## What Nyxser is

Nyxser is a chat client for people who already share a relay topology. There is no phone number, no account server, and no relay picker.

A conversation goes:

```text
Nyxser A  →  Nym mixnet  →  blind relay  →  Nym mixnet / SURB  →  Nyxser B
```

Each side loads the same topology, opens a local identity, and connects to every relay listed in that topology. After that, people message each other by PeerId.

A PeerId is the 64-hex Ed25519 identity of one messenger user. Share your PeerId so someone can start a chat with you.

Nyxser keeps these jobs separate:

- Relays are started outside Nyxser. See the relay guide in the `nym-blind-transport` repository, `crates/relay/relay.md`.
- The topology is a JSON file that lists those relays. It can be a signed M-of-N manifest or an unsigned snapshot. Both messengers must import the same file.
- The messenger only loads that topology and connects. It does not publish a new topology.

The topology must list at least 4 relays. Nyxser rejects a topology with fewer relays, both at import and at connect.

## What this project contains

| Path | Role |
|---|---|
| `src-tauri/src/main.rs` | CLI entry: `--help`, `--datadir`, `--destroy`. |
| `src-tauri/src/lib.rs` | Tauri app, data-directory selection, and `--destroy`. |
| `src-tauri/src/chat.rs` | Topology choice, identity, relay connection, and chat. |
| `src-tauri/src/store.rs` | Local files for topologies, identities, contacts, messages, and settings. |
| `src-tauri/src/vault.rs` | Optional master key for local data. |
| `src-tauri/src/android_files.rs` | Android file picker. Selected files are copied into the app cache before import or send. |
| `src-tauri/gen/android/` | Generated Android project. |
| `ui/` | Messenger window. The UI is embedded at compile time. On a phone, the chat list and the open conversation are separate screens. |

Nyxser depends on `nym-blind-sdk` from the `nym-blind-transport` repository.

## Before you start

Chat needs three things already in place:

1. At least 4 running blind relays.
2. A signed or unsigned topology that lists those relays.
3. The Nyxser binary.

Build Nyxser from the Nyxser repository. Tauri needs the platform WebView development libraries.

Nyxser depends on `nym-blind-sdk` from the nym-blind-transport repository. Check that repository out next to Nyxser, with this layout:

```text
aa/crates/nym-blind-sdk
nyxser/src-tauri
```

The dependency path in `src-tauri/Cargo.toml` is relative to that layout.

On Linux, install the WebKitGTK development packages for the distribution. Then build:

```bash
cd src-tauri
cargo build
```

If those packages are missing and a local WebKit sysroot is present, source the helper first:

```bash
source scripts/build-env.sh
cd src-tauri
cargo build
```

`scripts/build-env.sh` does nothing when the system pkg-config files for `webkit2gtk-4.1` are already available.

A debug build produces:

```text
src-tauri/target/debug/nyxser
```

A release build uses `cargo build --release` and produces `src-tauri/target/release/nyxser`.

HTML, CSS, and JavaScript changes need a rebuild before the binary shows them.

## How to start Nyxser

Launch the window from the Nyxser repository:

```bash
./src-tauri/target/debug/nyxser
```

The window title is `Nyxser`.

CLI usage:

```text
nyxser [--datadir <path>] [--destroy]
```

```bash
./src-tauri/target/debug/nyxser --help
```

### `--datadir`

By default, Nyxser stores local data in the platform app data directory for `net.nyxser.messenger`. On Linux that directory is usually:

```text
~/.local/share/net.nyxser.messenger
```

If `XDG_DATA_HOME` is set, the default root is `$XDG_DATA_HOME/net.nyxser.messenger`.

`--datadir <path>` or `--datadir=<path>` stores topologies, identities, contacts, messages, reads, remember state, settings, and the master-key vault in that directory instead.

```bash
./src-tauri/target/debug/nyxser --datadir /path/to/nyxser-data
```

If the path is missing or empty, Nyxser creates the directory and initializes `topologies`, `identities`, `contacts`, `messages`, and `reads`. An existing non-empty directory is reused. The path is resolved to an absolute path before the store opens.

`--datadir` can be given only once. A missing path, an empty path, or a path that is a file is rejected.

### `--destroy`

Close Nyxser first. `--destroy` refuses to run if another `nyxser` process is already running.

```bash
./src-tauri/target/debug/nyxser --destroy
./src-tauri/target/debug/nyxser --datadir /path/to/nyxser-data --destroy
```

`--destroy` removes imported topologies, persistent identities, contacts, stored messages, reads, `remember.json`, `vault.json`, and a leftover root `identity.key.json` from the data directory. It then recreates the empty store directories.

`--destroy` leaves `settings.json` in place. It does not stop `blind_relay` processes. Nyxser does not run relays, so wiping relays means removing the imported topology copies.

Pass the same `--datadir` that was used to start Nyxser. Without `--datadir`, `--destroy` uses the default app data directory.

## First launch

On a new data directory, Nyxser asks for an optional master key.

- **Enable master key** encrypts local contacts, messages, imported topologies, persistent identities, reads, and remember-me.
- **Continue without a master key** leaves those files unencrypted.

The master key must be at least 8 characters after trim. There is no maximum length. The confirmation must match. Nyxser does not store the master key. `vault.json` stores the salt and a verifier.

If a master key is enabled, the next launch stays locked until the same key is entered. A wrong key does not open the data.

Settings stay unencrypted.

The master key is chosen once for that data directory. After setup, the first-run screen does not appear again unless `--destroy` removes `vault.json`.

## Choose a topology

After the vault is open, Nyxser shows **Choose a topology**.

1. Import a signed or unsigned topology file, or select one that was already imported.
2. Press **Continue**.

Import copies the selected JSON into the data directory as `topologies/<uuid>.json` and lists it in `topologies/index.json`. Later connects read that copy, not the original file. Rewriting the original topology file does not change an already imported copy. Import the new file again.

Nyxser does not auto-import a topology from the relay repository. Import the file yourself.

A signed manifest has `threshold_m`, `authority_pubkeys`, and `signatures`. Import verifies those signatures, records the epoch and canonical BLAKE3 fingerprint, and requires at least 4 relays. With empty pinned authorities, verification uses the authority set written inside the manifest. For a real deployment, pin the authority PeerIds (and an optional minimum threshold) in Settings.

An unsigned snapshot has `epoch_id`, `epoch_seed`, and `relays`, and no authority fields. Import loads that snapshot without signature checks, records the epoch and a BLAKE3 fingerprint of the canonical snapshot, and still requires at least 4 relays. Optional unsigned PoW fields default to `pow_bucket_secs = 60`, `initial_time_secs = 0`, and `default_pow_bits = 8`. Pinned authorities in Settings apply only to signed files.

Both messengers must import the same topology. After ephemeral relays restart, their Nym addresses change, so the topology must be written again and imported again.

## Choose an identity

After the topology is chosen, Nyxser shows **Choose an identity**.

- Select a persistent identity that is already on this computer.
- **Create persistent** saves a new identity under `identities/<peer_id>.key.json`. The name is required.
- **Create ephemeral** makes an identity for this run only. If the name is empty, the label is `ephemeral`.

A persistent identity survives restart. An ephemeral identity, and its conversations, disappear when the process ends.

Copy the PeerId from the messenger and share it. The other person needs that PeerId, and the same topology, to message you.

### Remember me

**Remember me on this computer** is available only for a persistent identity. On the next launch, after the topology is chosen, Nyxser skips the identity screen and connects with that identity.

Remember me does not skip topology selection.

**Forget remembered identity** in Settings clears that choice.

## Connect

Press **Continue** on the identity screen. Nyxser connects to every relay in the selected topology. There is no relay picker.

The messenger uses the stored topology copy, verifies it again, and opens a listener so other people can dial this PeerId.

If connect fails, Nyxser returns to the identity screen. A common cause is a topology that still lists relay addresses from a previous relay start.

## Chat

After connect, the window has **Chats**, **Contacts**, search, and Settings.

### Start a chat

Open **New chat**, paste the other person's PeerId, and optionally type a name. **Start chat** opens the conversation. Sending the first message dials that PeerId.

You cannot add or message this messenger's own PeerId.

A PeerId must be 64 hex characters.

### Incoming chat requests

An incoming session from an unknown PeerId creates an unsaved contact. The conversation shows **This person is not in your contacts.**

- **Add contact** asks for a name and saves the person.
- **Delete chat** removes the conversation. Because the contact was not saved, the request disappears.

A contact name is required when saving. An empty name is rejected.

### Contacts

**Contacts** lists saved people. Open a contact to continue that conversation.

From conversation details you can:

- Copy the PeerId
- Add or rename the contact
- **Delete conversation**, which removes stored messages and keeps a saved contact
- **Remove contact**, which deletes the contact and the conversation on this computer

### Messages, Replies, Reactions & Multiplexed Files

A text message can be up to 4000 bytes (` ```code``` ` blocks and `` `inline code` `` are formatted automatically). You can quote-reply to any message (`↩`) or add end-to-end encrypted emoji reactions (`👍 ❤️ 🔥 😂 👀 🎉`).

Each peer session runs a credit-flow-controlled `MuxSession` over a single `BlindStream`, allowing encrypted file and image transfers (up to 25 MiB per file, BLAKE3-verified end-to-end, stored sealed under `files/` when a master key is active, with inline image previews) to stream concurrently without blocking chat messages.

From the **Circuit** drawer on any chat you can inspect live disjoint `Tx` and `Rx` relay paths (`Tx ∩ Rx = ∅`), `SRTT`/`RTO`, frame counters, trigger Make-Before-Break **Hop-Scotch** relay rotation (on topologies with ≥ 5 relays), or switch between `Interactive` and `Constant-Rate Cover Traffic` shaping.

Messages are shown in send-time order, using `sent_at_ms` (clamped against future clock skew) and then message id, while unread counts track monotonic local arrival time. A message that arrives late stays under the earlier message it followed, even if a reply arrived first.

Persistent conversations are stored on disk and can be reopened, continued, and searched. Search matches message text or the contact name, and returns at most 100 hits.

Ephemeral conversations stay in memory for the current run only.

**Disconnect** closes the relay connection and returns to identity selection.

## Settings

Open Settings from the topology screen, the identity screen, or the chat rail.

Defaults:

- Nym mode: `nym-default`
- Gateways: `2`
- Pinned authorities: empty
- Minimum authority threshold: `0` (uses the manifest's `threshold_m`)

`nym-default` is the mode for real chat. `nym-development` is only for a local multi-process test. Messenger clients that need the stock mixnet stay on `nym-default`.

Gateways must be at least 1. Pinned authorities are one authority PeerId per line. Leave the field empty to trust the authorities written inside a signed topology. Unsigned snapshots ignore pinned authorities.

Settings are saved locally and used the next time you connect.

## Local data

Under the data directory, Nyxser keeps:

| Path | Contents |
|---|---|
| `topologies/index.json` | Imported topology list. |
| `topologies/<uuid>.json` | Copied signed or unsigned topology. |
| `identities/<peer_id>.key.json` | Persistent identity. Mode `0600`. |
| `contacts/<local_peer_id>.json` | Contacts for that identity. |
| `messages/<local_peer_id>/<peer_id>.jsonl` | Stored conversation. |
| `reads/<local_peer_id>.json` | Read markers. |
| `remember.json` | Remember-me state. |
| `settings.json` | Nym mode, gateways, and pinned authorities. |
| `vault.json` | Master-key salt and verifier, if setup has finished. |

If a master key is enabled, the protected files are sealed. Sealed files start with `NYX1`. `settings.json` stays plaintext.

A leftover `identity.key.json` at the data-directory root is from an older layout. Current Nyxser does not read it as the active identity.

## Start relays, sign a topology, then open Nyxser

Nyxser does not start relays.

If you already have a topology file, you do not need to start relays. The relays listed in that topology must already be running. Launch Nyxser and import the topology file.

If you do not have a topology, download and compile `nym-blind`, start at least 4 relays, then write a signed or unsigned topology from their live log lines.

`nym-blind` needs Rust 1.81 or newer, and network access to the live Nym mixnet. Clone the repository and build the relay and signing tools:

```bash
git clone https://github.com/iamdisaster/nym-blind.git
cd nym-blind
cargo build --release -p relay -p nym-blind-cli
```

That produces:

```text
./target/release/nym-blind
./target/release/blind_relay
./target/release/keygen
./target/release/sign_topology
./target/release/merge_topology
./target/release/verify_topology
```

Relay commands are in `crates/relay/relay.md`. Topology signing is in `crates/nym-blind-cli/cli.md`.

A local start looks like this. Run the relay commands from the `nym-blind-transport` repository. Use the Topology lines printed by the relays that are actually running. Do not paste placeholder relay ids.

```bash
mkdir -p logs keys

# Create authority keys once, if keys/auth1.key.json and keys/auth2.key.json are missing.
./target/release/keygen --label auth1 --out keys/auth1.key.json
./target/release/keygen --label auth2 --out keys/auth2.key.json

EPOCH_SEED="$(od -An -tx1 -N32 /dev/urandom | tr -d ' \n')"

./target/release/blind_relay --nym-mode nym-default --epoch-id 1 --epoch-seed "$EPOCH_SEED" > logs/relay1.log 2>&1 &
./target/release/blind_relay --nym-mode nym-default --epoch-id 1 --epoch-seed "$EPOCH_SEED" > logs/relay2.log 2>&1 &
./target/release/blind_relay --nym-mode nym-default --epoch-id 1 --epoch-seed "$EPOCH_SEED" > logs/relay3.log 2>&1 &
./target/release/blind_relay --nym-mode nym-default --epoch-id 1 --epoch-seed "$EPOCH_SEED" > logs/relay4.log 2>&1 &
```

Wait until each log contains `READY`. Then sign the topology from those logs:

```bash
./target/release/sign_topology \
  --epoch-id 1 \
  --epoch-seed "$EPOCH_SEED" \
  --threshold-m 2 \
  --signer-key keys/auth1.key.json \
  --signer-key keys/auth2.key.json \
  --out live_topology.json \
  $(grep -h -- '--relay ' logs/relay1.log logs/relay2.log logs/relay3.log logs/relay4.log | awk '{print "--relay", $NF}')
```

Then launch Nyxser and import `live_topology.json`.

```bash
./src-tauri/target/debug/nyxser --datadir satoshi
```

Start a second Nyxser with its own data directory if both messengers run on the same computer:

```bash
./src-tauri/target/debug/nyxser --datadir hal
```

Stop relays with `pkill -x blind_relay`. Find Nyxser with `pgrep -x nyxser`.

## Android

The Android app uses the same topology, identity, and PeerId flow as the desktop messenger. It does not start relays. Import the same topology that the other messenger uses.

Android needs JDK 17, the Android SDK, the Android NDK, and the Rust Android targets:

```bash
rustup target add aarch64-linux-android armv7-linux-androideabi i686-linux-android x86_64-linux-android
```

Set `JAVA_HOME`, `ANDROID_HOME`, and `NDK_HOME` before building. `NDK_HOME` must point at one installed NDK version directory. The helper script fills those variables from the current environment or from the usual install locations:

```bash
source scripts/android-env.sh
```

Build an APK from the Nyxser repository:

```bash
npx tauri android build --apk --target aarch64
```

The unsigned release APK is written under:

```text
src-tauri/gen/android/app/build/outputs/apk/universal/release/app-universal-release-unsigned.apk
```

Sign that APK before installing it. Android refuses an unsigned APK and reports that the package is invalid. Install only the signed file, not the `-unsigned` file. Then install the signed file on a phone or emulator that already has USB debugging enabled:

```bash
adb install -r path/to/the-signed.apk
```

On Android, Import Manifest and file attachments open the system file picker. Copy the topology onto the phone first, then import it from that picker. Nyxser stores its own copy in the app data directory.

A phone screen shows the chat list first. Open a conversation to read and send. Use the back arrow to return to the list.

The Android app keeps the mixnet session while it stays in the foreground. It does not run as a background relay, and it does not replace the desktop `--datadir` and `--destroy` commands.

On Android, Nyxser initializes the platform TLS verifier before it connects to the relays. Rebuild and reinstall the APK after that startup change. An older APK can fail on Continue with `Expect rustls-platform-verifier to be initialized`.

## Common failures

| What you see | What it means |
|---|---|
| `topology must list at least 4 relays` | The imported file has fewer than 4 relays. |
| `topology verification failed` | The signed file is invalid, the signatures are incomplete, or pinned authorities do not match. |
| `topology: ...` | The JSON is not a valid signed manifest or unsigned snapshot. |
| `failed to connect to the relays` | The relays in the imported copy are not reachable. Re-sign and import after a relay restart. On Android, install an APK built after the platform TLS verifier is initialized. |
| `master key required` | The data directory is locked. Enter the master key. |
| `wrong master key` | The entered key does not open this vault. |
| `close Nyxser before --destroy` | A `nyxser` process is still running. |
| `--datadir needs a path` | `--datadir` was given without a directory. |
| Dial or send fails | The other messenger is offline, uses a different topology, or the PeerId is wrong. |

After ephemeral relays restart, an old imported topology still points at the old Nym addresses. Write a new topology from the new relay logs and import that new file.
