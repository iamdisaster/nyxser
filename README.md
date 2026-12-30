# Nyxser

Nyxser is a messenger for desktop and Android. There is no phone number and no account server. People message each other by PeerId over the Nym mixnet and blind relays.

## Showcase

Hal and Satoshi use Nyxser to talk to each other. Neither of them learns the other's IP address. They do not need to trust a third party with an account, a phone number, or a central message server. Each side opens a local identity, shares a PeerId, and the conversation stays end-to-end encrypted.

[<video src="docs/nyxser.webm" controls></video>
](https://github.com/user-attachments/assets/eacfb0f0-2813-4d3c-9738-31e275e87f7b)

## Shared topology

People can message each other only when they load the same topology. Nyxser has no central directory. Two users find each other only if they imported the same file, with the same relays, the same `epoch_id`, and the same `epoch_seed`.

Nyxser accepts a signed M-of-N topology, and it also accepts an unsigned topology snapshot with `epoch_id`, `epoch_seed`, and `relays`. A signed file is checked against its authority signatures. An unsigned file is loaded as written. Both sides still need the same relays and epoch values.

A shared topology is how a common network exists. A conversation uses 4 relays at a time. Extra relays stay spare for path rotation and failover. A topology must list at least 4 relays. 6 or more is recommended.

Nyxser does not publish that file. Someone has to run the relays and share the topology, and users have to import it. If a relay restarts and its address changes, a new topology must be written and imported again by everyone.

A closed group can use its own topology. Those users can talk to each other, and not to people on a different topology.

Full setup and usage notes are in [nyxser.md](nyxser.md).
