const invoke = window.__TAURI__.core.invoke;
const listen = window.__TAURI__.event.listen;
const utf8Encoder = new TextEncoder();

const MAX_BYTES = 4000;
const SVG_NS = "http://www.w3.org/2000/svg";
const REACTION_EMOJIS = ["👍", "❤️", "🔥", "😂", "👀", "🎉"];

const state = {
  bootstrap: null,
  selectedTopologyId: null,
  selectedIdentity: null,
  ephemeral: null,
  createMode: "persistent",
  creatorOpen: false,
  session: null,
  conversations: [],
  contacts: [],
  tab: "chats",
  activePeer: null,
  messages: [],
  replyTo: null,
  pendingFilePath: null,
  fileProgress: {},
  previewCache: new Map(),
  openReactionPickerId: null,
  lightboxMsg: null,
  qrPeer: null,
  openedPeer: null,
  circuitTimer: null,
  dialog: null,
  connectTimer: null,
  connectStartedAt: 0,
};

const screens = {
  vaultSetup: document.getElementById("screen-vault-setup"),
  vaultUnlock: document.getElementById("screen-vault-unlock"),
  topology: document.getElementById("screen-topology"),
  identity: document.getElementById("screen-identity"),
  connect: document.getElementById("screen-connect"),
  chat: document.getElementById("screen-chat"),
};

const avatarGradients = [
  "linear-gradient(145deg, #4d8bff, #255be0)",
  "linear-gradient(145deg, #8364ff, #5438dc)",
  "linear-gradient(145deg, #17b899, #0c7c69)",
  "linear-gradient(145deg, #eb9024, #bd5f0a)",
  "linear-gradient(145deg, #e65788, #b52d5c)",
  "linear-gradient(145deg, #43a868, #247443)",
  "linear-gradient(145deg, #3298ce, #1c6594)",
  "linear-gradient(145deg, #9d63d8, #6936a3)",
];

function svgIcon(name) {
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("aria-hidden", "true");
  const use = document.createElementNS(SVG_NS, "use");
  use.setAttribute("href", `#${name}`);
  svg.appendChild(use);
  return svg;
}

function show(name) {
  for (const [key, node] of Object.entries(screens)) {
    node.classList.toggle("hidden", key !== name);
  }
  syncPhoneLayout();
}

function isPhoneLayout() {
  return window.matchMedia("(max-width: 820px)").matches;
}

function syncPhoneLayout() {
  const app = document.getElementById("screen-chat");
  if (!app) return;
  app.classList.toggle("phone-chat-open", Boolean(state.activePeer) && isPhoneLayout());
}

function closePhoneChat() {
  state.activePeer = null;
  state.messages = [];
  state.openReactionPickerId = null;
  setReplyTarget(null);
  setPendingFile(null);
  document.getElementById("details").classList.add("hidden");
  renderChatHeader();
  renderMessages(true);
  refreshLists();
  syncPhoneLayout();
}

function errorText(err) {
  if (!err) return "unknown error";
  if (typeof err === "string") return err;
  return err.message || String(err);
}

function toast(message, kind = "info", durationMs) {
  if (!message) return;
  const root = document.getElementById("toast-root");
  const item = document.createElement("div");
  item.className = `toast ${kind}`;

  const iconWrap = document.createElement("span");
  iconWrap.className = "toast-icon";
  const iconId = kind === "error" ? "i-alert" : kind === "success" ? "i-check" : "i-shield";
  iconWrap.appendChild(svgIcon(iconId));

  const body = document.createElement("div");
  body.className = "toast-body";
  body.textContent = message;

  const closeBtn = document.createElement("button");
  closeBtn.type = "button";
  closeBtn.className = "toast-close";
  closeBtn.setAttribute("aria-label", "Dismiss");
  closeBtn.appendChild(svgIcon("i-close"));

  const remove = () => {
    if (item.parentNode) item.parentNode.removeChild(item);
  };
  closeBtn.addEventListener("click", remove);

  item.append(iconWrap, body, closeBtn);
  root.appendChild(item);

  const ttl = durationMs ?? (kind === "error" ? 6500 : 2400);
  if (ttl > 0) setTimeout(remove, ttl);
}

async function call(command, args) {
  try {
    return await invoke(command, args);
  } catch (err) {
    toast(errorText(err), "error");
    throw err;
  }
}

function shortPeer(peerId) {
  if (!peerId) return "";
  return `${peerId.slice(0, 8)}…${peerId.slice(-6)}`;
}

function groupedHexPreview(hex, headGroups = 3, tailGroups = 2) {
  if (!hex || hex.length < 24) return hex || "";
  const chunks = [];
  for (let i = 0; i < headGroups * 4; i += 4) {
    chunks.push(hex.slice(i, i + 4));
  }
  const tail = [];
  for (let i = hex.length - tailGroups * 4; i < hex.length; i += 4) {
    tail.push(hex.slice(i, i + 4));
  }
  return `${chunks.join(" ")}  ····  ${tail.join(" ")}`;
}

function displayName(name, peerId) {
  if (!name || name === peerId) return shortPeer(peerId);
  return name;
}

function initials(name) {
  const text = (name || "?").trim();
  if (!text) return "?";
  if (/^[0-9a-f]{64}$/i.test(text) || text.includes("…")) {
    return text.slice(0, 2).toUpperCase();
  }
  const parts = text.split(/\s+/).filter(Boolean);
  if (parts.length === 1) return parts[0].slice(0, 2).toUpperCase();
  return `${parts[0][0]}${parts[1][0]}`.toUpperCase();
}

function gradientFor(key) {
  const text = key || "";
  let hash = 0;
  for (let i = 0; i < text.length; i += 1) {
    hash = (hash * 31 + text.charCodeAt(i)) >>> 0;
  }
  return avatarGradients[hash % avatarGradients.length];
}

function paintAvatar(node, name, key) {
  node.textContent = initials(name);
  node.style.background = gradientFor(key || name);
}

function formatClock(ms) {
  if (!ms) return "";
  return new Date(ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
}

function formatListTime(ms) {
  if (!ms) return "";
  const date = new Date(ms);
  const now = new Date();
  if (date.toDateString() === now.toDateString()) return formatClock(ms);
  const yesterday = new Date(now);
  yesterday.setDate(now.getDate() - 1);
  if (date.toDateString() === yesterday.toDateString()) return "Yesterday";
  return date.toLocaleDateString([], { month: "short", day: "numeric" });
}

function formatDay(ms) {
  const date = new Date(ms);
  const now = new Date();
  if (date.toDateString() === now.toDateString()) return "Today";
  const yesterday = new Date(now);
  yesterday.setDate(now.getDate() - 1);
  if (date.toDateString() === yesterday.toDateString()) return "Yesterday";
  return date.toLocaleDateString([], { weekday: "short", month: "short", day: "numeric" });
}

function sortedMessages(messages) {
  return [...messages].sort((a, b) => {
    if (a.sent_at_ms !== b.sent_at_ms) return a.sent_at_ms - b.sent_at_ms;
    return String(a.id).localeCompare(String(b.id));
  });
}

async function copyText(value, doneMsg, button) {
  if (!value) return;
  const copied = await toClipboard(value);
  if (button) {
    flashLabel(button, copied ? "Copied" : "Not copied", copied);
  } else if (copied) {
    toast(doneMsg || "Copied to clipboard.", "success");
  } else {
    toast(value, "info", 5000);
  }
}

async function toClipboard(text) {
  if (window.NyxserAndroid) {
    window.NyxserAndroid.copy(text);
    return true;
  }
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch (_err) {
    // WebKitGTK sometimes refuses, also right after a click. Then Nyxser itself copies.
    return call("copy_text", { text }).catch(() => false);
  }
}

/* Show `text` on a button for a moment. A button with only an icon changes its color. */
function flashLabel(button, text, good) {
  const label = button.querySelector("span");
  if (label) {
    button.dataset.label ||= label.textContent;
    label.textContent = text;
  }
  button.classList.toggle("copied", good);
  clearTimeout(button.flashTimer);
  button.flashTimer = setTimeout(() => {
    button.classList.remove("copied");
    if (label) label.textContent = button.dataset.label;
  }, 1400);
}

/* Shows as much of a PeerId as the element has room for. CSS cuts the first
   part, so the last characters always stay visible. */
function fitPeer(element, peerId) {
  const head = document.createElement("span");
  head.className = "peer-fit-head";
  head.textContent = peerId.slice(0, -6);
  const tail = document.createElement("span");
  tail.textContent = peerId.slice(-6);
  element.replaceChildren(head, tail);
}

/* SHARING A PEERID: LINK & QR CODE */
function peerLink(peerId) {
  return `nyxser://chat/${peerId}`;
}

/* Accepts a bare PeerId, a link, or a message that contains a link. */
function peerIdFrom(text) {
  const link = /nyxser:\/\/chat\/([0-9a-f]{64})(?![0-9a-f])/i.exec(text);
  return link ? link[1].toLowerCase() : text.trim();
}

/* Android has a share sheet. Elsewhere the link goes to the clipboard. */
function sharePeer(peerId) {
  const link = peerLink(peerId);
  if (window.NyxserAndroid) {
    window.NyxserAndroid.share(link);
  } else {
    copyText(link, "Link copied. Paste it wherever you want to send it.");
  }
}

async function showPeerQr(peerId, label) {
  const link = peerLink(peerId);
  const code = await call("qr_code", { text: link });
  const quiet = 4; // Scanners need an empty border of 4 units.
  const svg = document.createElementNS(SVG_NS, "svg");
  const side = code.size + 2 * quiet;
  svg.setAttribute("viewBox", `${-quiet} ${-quiet} ${side} ${side}`);
  svg.setAttribute("shape-rendering", "crispEdges");
  svg.setAttribute("role", "img");
  svg.setAttribute("aria-label", "QR code");
  const path = document.createElementNS(SVG_NS, "path");
  path.setAttribute("d", code.path);
  svg.appendChild(path);
  document.getElementById("qr-box").replaceChildren(svg);
  document.getElementById("qr-title").textContent = label || "QR code";
  document.getElementById("qr-link").textContent = link;
  state.qrPeer = peerId;
  document.getElementById("qr").classList.remove("hidden");
}

/* A link that was opened from another app. It only fills in the form: nothing
   is sent, and no contact is added, until the person presses the button. */
function useOpenedLink() {
  const opened = window.NyxserAndroid?.takeLink();
  if (opened) {
    state.openedPeer = peerIdFrom(opened);
    if (screens.chat.classList.contains("hidden")) {
      toast("Connect first. The new chat opens after that.", "info", 5000);
    }
  }
  if (!state.openedPeer || screens.chat.classList.contains("hidden")) return;
  if (isPhoneLayout()) closePhoneChat();
  setTab("chats");
  document.getElementById("new-chat").classList.remove("hidden");
  document.getElementById("contact-peer").value = state.openedPeer;
  state.openedPeer = null;
  updatePeerHint();
  document.getElementById("contact-name").focus();
}

function activeConversation() {
  const fromChats = state.conversations.find((item) => item.peer_id === state.activePeer);
  if (fromChats) return fromChats;
  const contact = state.contacts.find((item) => item.peer_id === state.activePeer);
  if (!contact && !state.activePeer) return null;
  return {
    peer_id: state.activePeer,
    name: contact?.name || state.activePeer,
    saved: Boolean(contact?.saved),
    preview: "",
    outbound: false,
    status: "delivered",
    active_tunnel: false,
    unread: 0,
    sent_at_ms: 0,
  };
}

const AUTO_TOPOLOGY = "auto";

function topologyMeta(topology) {
  if (!topology) return "";
  if (topology.id === AUTO_TOPOLOGY && !topology.relays) return "finds the relays";
  const parts = [`${topology.relays} relays`];
  if (topology.epoch_id) parts.push(`Epoch ${topology.epoch_id}`);
  parts.push(topology.signed === false ? "unsigned" : "signed");
  return parts.join(" · ");
}

/* ========================================================================= */
/* STEP 01: CHOOSE TOPOLOGY DECK                                             */
/* ========================================================================= */
async function importTopologyFromPath(rawPath) {
  const path = (rawPath || "").trim();
  if (!path) return;
  const record = await call("import_topology_file", { path });
  document.getElementById("topology-path").value = "";
  document.getElementById("form-import-topology").classList.add("hidden");
  state.bootstrap = await call("bootstrap");
  state.selectedTopologyId = record.id;
  renderTopologies();
  toast(
    record.signed === false
      ? `Imported unsigned ${record.name} (${record.relays} blind relays).`
      : `Verified & imported ${record.name} (${record.relays} blind relays).`,
    "success"
  );
}

async function pickAndImportTopology() {
  const path = await call("pick_topology_file");
  if (path) {
    await importTopologyFromPath(path);
  }
}

function openPathDrawer() {
  const drawer = document.getElementById("form-import-topology");
  drawer.classList.remove("hidden");
  document.getElementById("topology-path").focus();
}

function renderTopologies() {
  const list = document.getElementById("topology-list");
  const summary = document.getElementById("topology-dock-summary");
  const topologies = state.bootstrap?.topologies || [];

  list.replaceChildren();

  if (!topologies.some((item) => item.id === state.selectedTopologyId)) {
    state.selectedTopologyId = state.bootstrap?.suggested_topology || null;
  }

  for (const topology of topologies) {
    const automatic = topology.id === AUTO_TOPOLOGY;
    const disabled = automatic && !state.bootstrap.auto_enabled;
    const selected = topology.id === state.selectedTopologyId;
    const card = document.createElement("div");
    card.className = `topo-card${selected ? " selected" : ""}${disabled ? " disabled" : ""}`;
    if (disabled) card.setAttribute("aria-disabled", "true");

    // Top row: mesh glyph + name/badges + selection check ring
    const top = document.createElement("div");
    top.className = "topo-card-top";

    const glyph = document.createElement("div");
    glyph.className = "topo-glyph";
    glyph.appendChild(svgIcon("i-mesh"));

    const headInfo = document.createElement("div");
    headInfo.className = "topo-head-info";

    const name = document.createElement("span");
    name.className = "topo-name";
    name.textContent = topology.name;

    const badges = document.createElement("div");
    badges.className = "topo-badges";

    const verifiedBadge = document.createElement("span");
    if (disabled) {
      verifiedBadge.className = "t-badge";
      verifiedBadge.textContent = "Coming later";
    } else if (automatic) {
      verifiedBadge.className = "t-badge emerald";
      verifiedBadge.textContent = "No file needed";
    } else if (topology.signed === false) {
      verifiedBadge.className = "t-badge";
      verifiedBadge.textContent = "Unsigned";
    } else {
      verifiedBadge.className = "t-badge emerald";
      verifiedBadge.textContent = "✓ Signed";
    }
    badges.appendChild(verifiedBadge);

    const relaysBadge = document.createElement("span");
    relaysBadge.className = "t-badge blue";
    relaysBadge.textContent = `${topology.relays} relays`;
    if (topology.relays) badges.appendChild(relaysBadge);

    if (topology.epoch_id) {
      const epochBadge = document.createElement("span");
      epochBadge.className = "t-badge";
      epochBadge.textContent = `Epoch ${topology.epoch_id}`;
      badges.appendChild(epochBadge);
    }

    headInfo.append(name, badges);

    const ring = document.createElement("div");
    ring.className = "select-ring";
    ring.appendChild(svgIcon("i-check"));

    top.append(glyph, headInfo);
    if (!disabled) top.append(ring);
    card.appendChild(top);

    // Middle row: BLAKE3 canonical fingerprint bar
    if (topology.fingerprint) {
      const fpBar = document.createElement("div");
      fpBar.className = "topo-fp-bar";

      const fpText = document.createElement("div");
      fpText.className = "topo-fp-text";
      const fpLabel = document.createElement("span");
      fpLabel.textContent = "Fingerprint  ";
      const fpHex = document.createElement("strong");
      fpHex.textContent = groupedHexPreview(topology.fingerprint, 3, 2);
      fpText.append(fpLabel, fpHex);

      const copyFpBtn = document.createElement("button");
      copyFpBtn.type = "button";
      copyFpBtn.className = "copy-pill-btn";
      copyFpBtn.title =
        topology.signed === false
          ? "Copy unsigned topology fingerprint"
          : "Copy full canonical BLAKE3 fingerprint";
      const copyFpSpan = document.createElement("span");
      copyFpSpan.textContent = "Copy";
      copyFpBtn.append(svgIcon("i-copy"), copyFpSpan);
      copyFpBtn.addEventListener("click", (e) => {
        e.stopPropagation();
        copyText(topology.fingerprint, "Topology fingerprint copied.", copyFpBtn);
      });

      fpBar.append(fpText, copyFpBtn);
      card.appendChild(fpBar);
    }

    if (automatic) {
      const about = document.createElement("p");
      about.className = "topo-about";
      about.textContent = disabled
        ? "Will find the relays by itself, without a file. It needs Nym nodes that run them, and there are not enough yet."
        : "Nyxser finds the relays on the Nym network. If there are not enough, it uses the newest file you added.";
      card.appendChild(about);
    }

    // Bottom row: routing note + timestamp + delete action
    const foot = document.createElement("div");
    foot.className = "topo-card-foot";
    const footNote = document.createElement("span");
    const importedWhen = topology.imported_at_ms
      ? `${automatic ? "Last checked" : "Added"} ${formatListTime(topology.imported_at_ms)}`
      : "";
    footNote.textContent = importedWhen;

    const inlineActions = document.createElement("div");
    inlineActions.className = "card-inline-actions";
    const delBtn = document.createElement("button");
    delBtn.type = "button";
    delBtn.className = "mini-icon-btn danger";
    delBtn.title = "Remove topology from Nyxser";
    delBtn.appendChild(svgIcon("i-trash"));
    delBtn.addEventListener("click", async (e) => {
      e.stopPropagation();
      state.bootstrap = await call("delete_topology_file", { id: topology.id });
      if (state.selectedTopologyId === topology.id) {
        state.selectedTopologyId = state.bootstrap.suggested_topology || null;
      }
      renderTopologies();
      toast("Removed imported topology.", "info");
    });
    inlineActions.appendChild(delBtn);
    if (automatic) {
      foot.append(footNote);
    } else {
      foot.append(footNote, inlineActions);
    }
    if (!automatic || (importedWhen && !disabled)) card.appendChild(foot);

    list.appendChild(card);
    if (disabled) continue;
    card.addEventListener("click", () => {
      state.selectedTopologyId = topology.id;
      renderTopologies();
    });
    card.addEventListener("dblclick", async () => {
      state.selectedTopologyId = topology.id;
      state.bootstrap = await call("choose_topology_file", { id: topology.id });
      await afterTopologyChosen();
    });
  }

  const chosen = topologies.find((t) => t.id === state.selectedTopologyId);
  if (chosen) {
    summary.textContent = chosen.relays
      ? `${chosen.name} · ${chosen.relays} relays`
      : `${chosen.name} · finds the relays when you connect`;
  } else {
    summary.textContent = topologies.some((t) => t.id !== AUTO_TOPOLOGY)
      ? "Choose a topology to continue."
      : "Add a file to continue.";
  }
  document.getElementById("topology-next").disabled = !chosen;
}

/* ========================================================================= */
/* STEP 02: CHOOSE IDENTITY PERSONA STUDIO                                   */
/* ========================================================================= */
function identitiesForScreen() {
  const persistent = state.bootstrap?.identities || [];
  return state.ephemeral ? [...persistent, state.ephemeral] : persistent;
}

function setCreatorMode(mode) {
  state.createMode = mode;
  document
    .getElementById("seg-persistent")
    .classList.toggle("active", mode === "persistent");
  document
    .getElementById("seg-ephemeral")
    .classList.toggle("active", mode === "ephemeral");
  const input = document.getElementById("identity-label");
  const btnText = document.getElementById("create-identity-btn-text");
  if (mode === "persistent") {
    input.placeholder = "Name, for example satoshi";
    btnText.textContent = "Create identity";
  } else {
    input.placeholder = "Name (optional)";
    btnText.textContent = "Create identity";
  }
}

function setCreatorOpen(open) {
  state.creatorOpen = open;
  document.getElementById("form-create-identity").classList.toggle("hidden", !open);
  if (open) {
    setCreatorMode(state.createMode);
    setTimeout(() => document.getElementById("identity-label").focus(), 10);
  }
}

function renderIdentities() {
  const list = document.getElementById("identity-list");
  const empty = document.getElementById("identity-empty");
  const identities = identitiesForScreen();
  list.replaceChildren();

  const topology = state.bootstrap?.selected_topology;
  document.getElementById("identity-topology").textContent = topology
    ? `${topology.name} · ${topologyMeta(topology)}`
    : "Topology";

  if (identities.length === 0 && !state.creatorOpen) {
    setCreatorOpen(true);
  }
  empty.classList.toggle("hidden", identities.length > 0);

  if (
    state.selectedIdentity &&
    !identities.some((item) => item.peer_id === state.selectedIdentity.peer_id)
  ) {
    state.selectedIdentity = identities[0] || null;
  } else if (!state.selectedIdentity && identities.length >= 1) {
    state.selectedIdentity = identities[0];
  }

  for (const identity of identities) {
    const selected = state.selectedIdentity?.peer_id === identity.peer_id;
    const card = document.createElement("div");
    card.className = `persona-card${selected ? " selected" : ""}`;

    const top = document.createElement("div");
    top.className = "persona-top";

    const avatar = document.createElement("div");
    avatar.className = "persona-avatar";
    paintAvatar(avatar, identity.label, identity.peer_id);

    const title = document.createElement("div");
    title.className = "persona-title";

    const nameRow = document.createElement("div");
    nameRow.className = "persona-name-row";
    const strong = document.createElement("strong");
    strong.textContent = identity.label;
    const pill = document.createElement("span");
    pill.className = `mini-pill ${identity.persistent ? "persistent" : "ephemeral"}`;
    pill.textContent = identity.persistent ? "Persistent" : "Ephemeral";
    nameRow.append(strong, pill);

    const role = document.createElement("div");
    role.className = "persona-role";
    role.textContent = identity.persistent
      ? "Stays on this device, with its chats"
      : "Gone when you close Nyxser";

    title.append(nameRow, role);

    const ring = document.createElement("div");
    ring.className = "select-ring";
    ring.appendChild(svgIcon("i-check"));

    top.append(avatar, title, ring);

    // PeerId chip bar
    const idBar = document.createElement("div");
    idBar.className = "persona-id-bar";

    const hexEl = document.createElement("span");
    hexEl.className = "persona-id-hex";
    hexEl.classList.add("peer-fit");
    fitPeer(hexEl, identity.peer_id);
    hexEl.title = identity.peer_id;

    const copyBtn = document.createElement("button");
    copyBtn.type = "button";
    copyBtn.className = "copy-pill-btn";
    copyBtn.title = "Copy full 64-hex PeerId";
    const copySpan = document.createElement("span");
    copySpan.textContent = "Copy ID";
    copyBtn.append(svgIcon("i-copy"), copySpan);
    copyBtn.addEventListener("click", (e) => {
      e.stopPropagation();
      copyText(identity.peer_id, "PeerId copied.", copyBtn);
    });

    const shareBtn = document.createElement("button");
    shareBtn.type = "button";
    shareBtn.className = "copy-pill-btn";
    shareBtn.title = "Share a link to this PeerId";
    shareBtn.setAttribute("aria-label", shareBtn.title);
    shareBtn.append(svgIcon("i-share"));
    shareBtn.addEventListener("click", (e) => {
      e.stopPropagation();
      sharePeer(identity.peer_id);
    });

    const qrBtn = document.createElement("button");
    qrBtn.type = "button";
    qrBtn.className = "copy-pill-btn";
    qrBtn.title = "Show this PeerId as a QR code";
    qrBtn.setAttribute("aria-label", qrBtn.title);
    qrBtn.append(svgIcon("i-qr"));
    qrBtn.addEventListener("click", (e) => {
      e.stopPropagation();
      showPeerQr(identity.peer_id, identity.label);
    });

    const idActions = document.createElement("div");
    idActions.className = "persona-id-actions";
    idActions.append(copyBtn, shareBtn, qrBtn);
    idBar.append(hexEl, idActions);
    card.append(top, idBar);

    card.addEventListener("click", () => {
      state.selectedIdentity = identity;
      renderIdentities();
    });
    card.addEventListener("dblclick", async () => {
      state.selectedIdentity = identity;
      const remember = identity.persistent && document.getElementById("remember-me").checked;
      await connectSelected(remember);
    });

    list.appendChild(card);
  }

  const remember = document.getElementById("remember-me");
  const rememberWrap = document.getElementById("remember-wrap");
  const canRemember = Boolean(state.selectedIdentity?.persistent);
  remember.disabled = !canRemember;
  rememberWrap.classList.toggle("disabled", !canRemember);
  if (!canRemember) remember.checked = false;

  const nextBtn = document.getElementById("identity-next");
  const nextLabel = document.getElementById("identity-next-label");
  nextBtn.disabled = !state.selectedIdentity;
  nextLabel.textContent = state.selectedIdentity
    ? `Connect as ${state.selectedIdentity.label}`
    : "Connect";
}

/* ========================================================================= */
/* MAIN MESSENGER SIDEBAR & CONVERSATIONS                                    */
/* ========================================================================= */
function setTab(tab) {
  state.tab = tab;
  document.getElementById("tab-chats").classList.toggle("active", tab === "chats");
  document.getElementById("tab-contacts").classList.toggle("active", tab === "contacts");
  document.getElementById("sidebar-title").textContent = tab === "chats" ? "Chats" : "Contacts";
  document.getElementById("contact-list").classList.toggle("hidden", tab !== "chats");
  document.getElementById("people-list").classList.toggle("hidden", tab !== "contacts");
  document.getElementById("search").placeholder =
    tab === "chats" ? "Search messages…" : "Filter saved contacts…";
  renderContacts();
  renderPeople();
}

function updateRailUnread() {
  const total = state.conversations.reduce((sum, item) => sum + (item.unread || 0), 0);
  const badge = document.getElementById("rail-unread");
  badge.textContent = total > 99 ? "99+" : String(total);
  badge.classList.toggle("hidden", total === 0);
}

function statusPrefix(conversation) {
  if (!conversation.outbound) return "";
  switch (conversation.status) {
    case "sending":
    case "receiving":
      return "⟳ ";
    case "sent":
      return "✓ ";
    case "failed":
      return "⚠ ";
    default:
      return "✓✓ ";
  }
}

function formatBytes(bytes) {
  const n = Number(bytes || 0);
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KiB`;
  return `${(n / (1024 * 1024)).toFixed(2)} MiB`;
}

function renderContacts() {
  const list = document.getElementById("contact-list");
  list.replaceChildren();
  updateRailUnread();

  if (!state.conversations.length) {
    const empty = document.createElement("div");
    empty.className = "empty-box";
    empty.style.margin = "10px 6px";
    empty.appendChild(svgIcon("i-chat"));
    const copy = document.createElement("div");
    const strong = document.createElement("strong");
    strong.textContent = "No conversations yet";
    const p = document.createElement("p");
    p.textContent = "Click + to message a PeerId or share yours.";
    copy.append(strong, p);
    empty.appendChild(copy);
    list.appendChild(empty);
    return;
  }

  for (const conversation of state.conversations) {
    const button = document.createElement("button");
    button.type = "button";
    button.className = "contact";
    if (conversation.peer_id === state.activePeer) button.classList.add("selected");
    if (conversation.unread) button.classList.add("unread");

    const avatarWrap = document.createElement("div");
    avatarWrap.className = "avatar-wrap";
    const avatar = document.createElement("div");
    avatar.className = "avatar";
    const label = displayName(conversation.name, conversation.peer_id);
    paintAvatar(avatar, label, conversation.peer_id);
    avatarWrap.appendChild(avatar);
    if (conversation.active_tunnel) {
      const dot = document.createElement("span");
      dot.className = "live-dot";
      dot.title = "Active E2EE BlindStream";
      avatarWrap.appendChild(dot);
    }

    const copy = document.createElement("div");
    copy.style.minWidth = "0";
    const nameRow = document.createElement("div");
    nameRow.className = "contact-name-row";
    const nameEl = document.createElement("span");
    nameEl.className = "name";
    nameEl.textContent = label;
    nameRow.appendChild(nameEl);
    if (!conversation.saved) {
      const req = document.createElement("span");
      req.className = "req-pill";
      req.textContent = "Request";
      nameRow.appendChild(req);
    }

    const previewEl = document.createElement("div");
    previewEl.className = "preview";
    previewEl.classList.toggle("failed", conversation.outbound && conversation.status === "failed");
    previewEl.textContent = conversation.preview
      ? `${statusPrefix(conversation)}${conversation.preview}`
      : "No messages yet";
    copy.append(nameRow, previewEl);

    const meta = document.createElement("div");
    meta.className = "meta";
    const when = document.createElement("div");
    when.className = "when";
    when.textContent = formatListTime(conversation.sent_at_ms);
    meta.appendChild(when);
    if (conversation.unread) {
      const badge = document.createElement("div");
      badge.className = "badge";
      badge.textContent = String(conversation.unread);
      meta.appendChild(badge);
    }

    button.append(avatarWrap, copy, meta);
    button.addEventListener("click", () => openConversation(conversation.peer_id));
    list.appendChild(button);
  }
}

function renderPeople() {
  const list = document.getElementById("people-list");
  const query = document.getElementById("search").value.trim().toLowerCase();
  list.replaceChildren();

  const people = state.contacts.filter((contact) => {
    if (!query) return true;
    return contact.name.toLowerCase().includes(query) || contact.peer_id.includes(query);
  });

  if (!people.length) {
    const empty = document.createElement("div");
    empty.className = "empty-box";
    empty.style.margin = "10px 6px";
    empty.appendChild(svgIcon("i-users"));
    const copy = document.createElement("div");
    const strong = document.createElement("strong");
    strong.textContent = state.contacts.length ? "No matching contacts" : "No saved contacts";
    const p = document.createElement("p");
    p.textContent = state.contacts.length
      ? "Try a different name or hex prefix."
      : "Save any chat participant to reach them quickly.";
    copy.append(strong, p);
    empty.appendChild(copy);
    list.appendChild(empty);
    return;
  }

  for (const contact of people) {
    const button = document.createElement("button");
    button.type = "button";
    button.className = "person";
    const avatar = document.createElement("div");
    avatar.className = "avatar";
    paintAvatar(avatar, contact.name, contact.peer_id);
    const copy = document.createElement("div");
    copy.style.minWidth = "0";
    const nameEl = document.createElement("div");
    nameEl.className = "name";
    nameEl.textContent = contact.name;
    const small = document.createElement("small");
    small.textContent = shortPeer(contact.peer_id);
    copy.append(nameEl, small);
    button.append(avatar, copy);
    button.addEventListener("click", () => {
      setTab("chats");
      openConversation(contact.peer_id);
    });
    list.appendChild(button);
  }
}

/* MESSAGES RENDERER (REPLIES, REACTIONS, CODE BLOCKS & MULTIPLEXED FILES) */
function statusBadgeNode(status) {
  const span = document.createElement("span");
  span.className = `msg-status status-${status}`;
  if (status === "sending" || status === "receiving") {
    span.appendChild(svgIcon("i-clock"));
    span.title = status === "receiving" ? "Receiving" : "Sending";
  } else if (status === "sent") {
    span.appendChild(svgIcon("i-check"));
    span.title = "Sent";
  } else if (status === "failed") {
    span.appendChild(svgIcon("i-alert"));
    const label = document.createElement("span");
    label.className = "status-label";
    label.textContent = "Not delivered";
    span.appendChild(label);
    span.title = "Delivery failed";
  } else {
    span.appendChild(svgIcon("i-checks"));
    span.title = "Delivered";
  }
  return span;
}

function appendInlineCode(parent, segment) {
  const parts = segment.split(/(`[^`\n]+`)/g);
  for (const part of parts) {
    if (part.length >= 2 && part.startsWith("`") && part.endsWith("`")) {
      const code = document.createElement("code");
      code.className = "inline-code";
      code.textContent = part.slice(1, -1);
      parent.appendChild(code);
    } else if (part) {
      parent.appendChild(document.createTextNode(part));
    }
  }
}

function renderFormattedText(container, rawText) {
  if (!rawText) return;
  const fenceRegex = /```(?:([a-zA-Z0-9_+-]*)\n)?([\s\S]*?)```/g;
  let lastIndex = 0;
  let match = fenceRegex.exec(rawText);

  while (match !== null) {
    if (match.index > lastIndex) {
      appendInlineCode(container, rawText.slice(lastIndex, match.index));
    }
    const lang = (match[1] || "code").trim() || "code";
    const codeBody = match[2].replace(/\n$/, "");

    const card = document.createElement("div");
    card.className = "code-card";

    const head = document.createElement("div");
    head.className = "code-head";
    const langEl = document.createElement("span");
    langEl.textContent = lang;
    const copyCodeBtn = document.createElement("button");
    copyCodeBtn.type = "button";
    copyCodeBtn.textContent = "Copy code";
    copyCodeBtn.addEventListener("click", (e) => {
      e.stopPropagation();
      copyText(codeBody, "Code snippet copied.");
    });
    head.append(langEl, copyCodeBtn);

    const pre = document.createElement("pre");
    const code = document.createElement("code");
    code.textContent = codeBody;
    pre.appendChild(code);

    card.append(head, pre);
    container.appendChild(card);

    lastIndex = fenceRegex.lastIndex;
    match = fenceRegex.exec(rawText);
  }

  if (lastIndex < rawText.length) {
    appendInlineCode(container, rawText.slice(lastIndex));
  }
}

function setReplyTarget(message) {
  if (!message) {
    state.replyTo = null;
    document.getElementById("reply-bar").classList.add("hidden");
    return;
  }
  const conv = activeConversation();
  const peerLabel = conv ? displayName(conv.name, conv.peer_id) : "Peer";
  const author = message.outbound ? "You" : peerLabel;
  const snippet =
    message.kind === "file" && message.attachment
      ? `📎 ${message.attachment.file_name}${message.text ? ` — ${message.text}` : ""}`
      : message.text;
  state.replyTo = {
    id: message.id,
    author,
    text: snippet.slice(0, 140),
  };
  document.getElementById("reply-bar-author").textContent = `Replying to ${author}`;
  document.getElementById("reply-bar-text").textContent = state.replyTo.text;
  document.getElementById("reply-bar").classList.remove("hidden");
  document.getElementById("draft").focus();
}

function setPendingFile(filePath) {
  state.pendingFilePath = filePath || null;
  const bar = document.getElementById("pending-file-bar");
  if (!state.pendingFilePath) {
    bar.classList.add("hidden");
    updateComposerCounter();
    return;
  }
  const parts = state.pendingFilePath.split(/[/\\]/);
  const baseName = parts[parts.length - 1] || state.pendingFilePath;
  document.getElementById("pending-file-name").textContent = `📎 ${baseName}`;
  bar.classList.remove("hidden");
  updateComposerCounter();
  document.getElementById("draft").focus();
}

function openLightbox(message, dataUri) {
  if (!dataUri) return;
  const fileName = message.attachment?.file_name || "image.png";
  state.lightboxMsg = {
    peerId: message.peer_id,
    messageId: message.id,
    fileName,
  };
  document.getElementById("lightbox-title").textContent = fileName;
  document.getElementById("lightbox-img").src = dataUri;
  document.getElementById("lightbox").classList.remove("hidden");
}

function closeLightbox() {
  state.lightboxMsg = null;
  document.getElementById("lightbox").classList.add("hidden");
  document.getElementById("lightbox-img").removeAttribute("src");
}

function renderFileCard(message, parent) {
  const att = message.attachment;
  if (!att) return;

  const card = document.createElement("div");
  card.className = "file-card";

  const isImg = /^image\/(png|jpeg|webp|gif)$/.test(att.mime_type);
  const settled = message.status !== "sending" && message.status !== "receiving";
  if (isImg && att.stored_rel_path) {
    const img = document.createElement("img");
    img.className = "file-img-preview hidden";
    img.alt = att.file_name;

    const cached = state.previewCache.get(message.id);
    const showPreview = (uri) => {
      img.src = uri;
      img.classList.remove("hidden");
      // The picture speaks for itself: only the Save button stays, on top of it.
      if (settled) card.classList.add("picture-shown");
      img.addEventListener("click", () => openLightbox(message, uri));
      img.addEventListener("load", () => {
        const box = document.getElementById("messages");
        if (atLatestMessage || isNearBottom(box)) {
          scrollToBottom();
        } else {
          syncJumpLatest();
        }
      });
    };
    if (cached) {
      showPreview(cached);
    } else if (cached === undefined) {
      state.previewCache.set(message.id, null);
      invoke("attachment_preview", {
        peerId: message.peer_id,
        messageId: message.id,
      })
        .then((uri) => {
          state.previewCache.set(message.id, uri || null);
          if (uri) showPreview(uri);
        })
        .catch(() => {});
    }
    card.appendChild(img);
  }

  const infoRow = document.createElement("div");
  infoRow.className = "file-info-row";

  const iconBox = document.createElement("div");
  iconBox.className = "file-icon-box";
  iconBox.appendChild(svgIcon("i-file"));

  const metaCol = document.createElement("div");
  metaCol.className = "file-meta-col";
  const strong = document.createElement("strong");
  strong.textContent = att.file_name;
  const small = document.createElement("small");
  const extension = att.file_name.includes(".") ? att.file_name.split(".").pop() : "";
  small.textContent = extension && extension.length <= 5
    ? `${formatBytes(att.size_bytes)} · ${extension.toUpperCase()}`
    : formatBytes(att.size_bytes);
  if (att.blake3_hex) card.title = `${att.file_name}\nBLAKE3 ${att.blake3_hex}`;
  metaCol.append(strong, small);

  infoRow.append(iconBox, metaCol);

  if (att.stored_rel_path) {
    const saveBtn = document.createElement("button");
    saveBtn.type = "button";
    saveBtn.className = "file-save-btn";
    saveBtn.title = "Decrypt and save file to disk";
    saveBtn.append(svgIcon("i-download"), "Save");
    saveBtn.addEventListener("click", async (e) => {
      e.stopPropagation();
      const savedPath = await call("save_attachment_as", {
        peerId: message.peer_id,
        messageId: message.id,
        suggestedName: att.file_name,
      });
      if (savedPath) {
        toast(`Saved verified file to ${savedPath}`, "success");
      }
    });
    infoRow.appendChild(saveBtn);
  }

  card.appendChild(infoRow);

  if (message.status === "sending" || message.status === "receiving") {
    const prog = state.fileProgress[message.id];
    const done = prog ? prog.transferred_bytes : 0;
    const total = att.size_bytes || 1;
    const pct = Math.min(100, Math.round((done / total) * 100));

    const progBox = document.createElement("div");
    progBox.className = "transfer-progress";
    progBox.dataset.progressFor = message.id;

    const track = document.createElement("div");
    track.className = "progress-track";
    const fill = document.createElement("div");
    fill.className = "progress-fill";
    fill.style.width = `${pct}%`;
    track.appendChild(fill);

    const label = document.createElement("div");
    label.className = "progress-label";
    label.textContent = `${pct}% · ${formatBytes(done)} / ${formatBytes(total)}`;

    progBox.append(track, label);
    card.appendChild(progBox);
  }

  parent.appendChild(card);
}

function scrollToMessageId(targetId) {
  const el = document.getElementById(`msg-${targetId}`);
  if (!el) return;
  el.scrollIntoView({ behavior: "smooth", block: "center" });
  el.classList.remove("flash-highlight");
  void el.offsetWidth;
  el.classList.add("flash-highlight");
}

function isNearBottom(box) {
  return box.scrollHeight - box.scrollTop - box.clientHeight < 90;
}

function scrollToBottom() {
  const box = document.getElementById("messages");
  const apply = () => {
    box.scrollTop = box.scrollHeight;
  };
  apply();
  requestAnimationFrame(() => {
    apply();
    requestAnimationFrame(apply);
  });
  document.getElementById("jump-latest").classList.add("hidden");
}

function syncJumpLatest() {
  const box = document.getElementById("messages");
  const jump = document.getElementById("jump-latest");
  const canScroll = box.scrollHeight - box.clientHeight > 24;
  jump.classList.toggle("hidden", !canScroll || isNearBottom(box));
}

function renderEmptyStage(box, hasPeer) {
  const wrap = document.createElement("div");
  wrap.className = "empty-chat";

  const mark = document.createElement("div");
  mark.className = "empty-chat-mark";
  mark.appendChild(svgIcon(hasPeer ? "i-shield" : "i-nyxser"));

  const h3 = document.createElement("h3");
  h3.textContent = hasPeer ? "No messages yet" : "Your messages";

  const p = document.createElement("p");
  p.textContent = hasPeer
    ? "Write the first message. The connection through the mixnet opens when you send it, so it can take a few seconds."
    : "Choose a chat, or start a new one with somebody's PeerId.";

  wrap.append(mark, h3, p);

  if (!hasPeer) {
    const actions = document.createElement("div");
    actions.className = "empty-chat-actions";

    const copyMe = document.createElement("button");
    copyMe.type = "button";
    copyMe.className = "ghost sm";
    copyMe.append(svgIcon("i-copy"), "Copy my PeerId");
    copyMe.addEventListener("click", () => {
      if (state.session?.peer_id) copyText(state.session.peer_id, "Your PeerId was copied.");
    });

    const startBtn = document.createElement("button");
    startBtn.type = "button";
    startBtn.className = "primary sm";
    startBtn.append(svgIcon("i-plus"), "New chat");
    startBtn.addEventListener("click", toggleNewChat);

    actions.append(copyMe, startBtn);
    wrap.appendChild(actions);
  }
  box.appendChild(wrap);
}

function renderMessages(forceScroll = false) {
  const box = document.getElementById("messages");
  const stickToBottom = forceScroll || isNearBottom(box);
  const previousTop = box.scrollTop;
  box.replaceChildren();

  const inner = document.createElement("div");
  inner.className = "messages-inner";
  box.appendChild(inner);

  const messages = sortedMessages(state.messages);
  if (!state.activePeer) {
    renderEmptyStage(inner, false);
    syncJumpLatest();
    return;
  }

  const notice = document.createElement("div");
  notice.className = "e2ee-notice";
  notice.append(svgIcon("i-shield"), "Only you and this contact can read these messages");
  inner.appendChild(notice);

  if (!messages.length) {
    renderEmptyStage(inner, true);
    syncJumpLatest();
    return;
  }

  const conv = activeConversation();
  const peerDisplay = conv ? displayName(conv.name, conv.peer_id) : "Peer";
  const myPeer = state.session?.peer_id || "";

  let lastDay = "";
  for (let index = 0; index < messages.length; index += 1) {
    const message = messages[index];
    const day = formatDay(message.sent_at_ms);
    if (day !== lastDay) {
      const chip = document.createElement("div");
      chip.className = "day";
      chip.textContent = day;
      inner.appendChild(chip);
      lastDay = day;
    }

    const previous = messages[index - 1];
    const next = messages[index + 1];
    const mine = Boolean(message.outbound);
    const status = message.status || "delivered";
    const hasReactions = message.reactions && Object.keys(message.reactions).length > 0;
    const follow =
      previous &&
      previous.outbound === message.outbound &&
      formatDay(previous.sent_at_ms) === day;
    const continues =
      !hasReactions &&
      next &&
      next.outbound === message.outbound &&
      formatDay(next.sent_at_ms) === day &&
      (next.status || "delivered") === status &&
      status !== "failed";

    const bubble = document.createElement("div");
    bubble.id = `msg-${message.id}`;
    bubble.className = [
      "bubble",
      mine ? "mine" : "theirs",
      status === "failed" ? "failed" : "",
      state.openReactionPickerId === message.id ? "picker-open" : "",
      follow ? "follow" : "start",
      continues ? "" : "end",
      message.text && !hasReactions && !message.text.includes("```") ? "inline-meta" : "",
      message.kind === "file" && /^image\/(png|jpeg|webp|gif)$/.test(message.attachment?.mime_type || "")
        ? "picture"
        : "",
    ]
      .filter(Boolean)
      .join(" ");

    // Quoted Reply Header
    if (message.reply_to && message.reply_to.id) {
      const quote = document.createElement("button");
      quote.type = "button";
      quote.className = "quoted-reply";
      const qAuthor = document.createElement("strong");
      qAuthor.textContent =
        message.reply_to.sender_peer_id === myPeer ? "You" : peerDisplay;
      const qText = document.createElement("span");
      qText.textContent = message.reply_to.text || "Message";
      quote.append(qAuthor, qText);
      quote.addEventListener("click", () => scrollToMessageId(message.reply_to.id));
      bubble.appendChild(quote);
    }

    // File / Image Attachment Card
    if (message.kind === "file" && message.attachment) {
      renderFileCard(message, bubble);
    }

    // Formatted Text & Code Blocks
    if (message.text) {
      const text = document.createElement("div");
      text.className = "text";
      renderFormattedText(text, message.text);
      bubble.appendChild(text);
    }

    // Hover Toolbar (Reply, React, Copy)
    const toolbar = document.createElement("div");
    toolbar.className = "bubble-toolbar";

    const replyBtn = document.createElement("button");
    replyBtn.type = "button";
    replyBtn.className = "tool-btn";
    replyBtn.title = "Reply to message";
    replyBtn.appendChild(svgIcon("i-reply"));
    replyBtn.addEventListener("click", (e) => {
      e.stopPropagation();
      setReplyTarget(message);
    });

    const reactBtn = document.createElement("button");
    reactBtn.type = "button";
    reactBtn.className = "tool-btn";
    reactBtn.title = "Add reaction";
    reactBtn.appendChild(svgIcon("i-smile"));
    reactBtn.addEventListener("click", (e) => {
      e.stopPropagation();
      state.openReactionPickerId =
        state.openReactionPickerId === message.id ? null : message.id;
      renderMessages(false);
    });

    toolbar.append(replyBtn, reactBtn);

    if (message.text) {
      const copyBtn = document.createElement("button");
      copyBtn.type = "button";
      copyBtn.className = "tool-btn";
      copyBtn.title = "Copy message text";
      copyBtn.appendChild(svgIcon("i-copy"));
      copyBtn.addEventListener("click", (e) => {
        e.stopPropagation();
        copyText(message.text, "Message copied.");
      });
      toolbar.appendChild(copyBtn);
    }
    bubble.appendChild(toolbar);

    // Floating Emoji Reaction Picker
    if (state.openReactionPickerId === message.id) {
      const picker = document.createElement("div");
      picker.className = "reaction-picker";
      for (const emoji of REACTION_EMOJIS) {
        const eb = document.createElement("button");
        eb.type = "button";
        eb.className = "emoji-choice";
        eb.textContent = emoji;
        eb.addEventListener("click", async (e) => {
          e.stopPropagation();
          state.openReactionPickerId = null;
          await call("toggle_message_reaction", {
            peerId: message.peer_id,
            messageId: message.id,
            emoji,
          });
          state.messages = sortedMessages(
            await call("conversation_messages", { peerId: state.activePeer })
          );
          renderMessages(false);
        });
        picker.appendChild(eb);
      }
      bubble.appendChild(picker);
    }

    // Existing Emoji Reaction Chips
    if (hasReactions) {
      const rRow = document.createElement("div");
      rRow.className = "reactions-row";
      for (const [emoji, actors] of Object.entries(message.reactions)) {
        if (!Array.isArray(actors) || actors.length === 0) continue;
        const chip = document.createElement("button");
        chip.type = "button";
        const iReacted = actors.includes(myPeer);
        chip.className = `reaction-chip${iReacted ? " mine-reacted" : ""}`;
        chip.textContent = `${emoji} ${actors.length}`;
        chip.title = iReacted ? "Click to remove your reaction" : "Click to react";
        chip.addEventListener("click", async () => {
          await call("toggle_message_reaction", {
            peerId: message.peer_id,
            messageId: message.id,
            emoji,
          });
          state.messages = sortedMessages(
            await call("conversation_messages", { peerId: state.activePeer })
          );
          renderMessages(false);
        });
        rRow.appendChild(chip);
      }
      bubble.appendChild(rRow);
    }

    // Timestamp & Delivery Metadata
    if (!continues || (mine && status !== "delivered") || status === "receiving") {
      const metaRow = document.createElement("div");
      metaRow.className = "bubble-meta";
      const time = document.createElement("time");
      time.textContent = formatClock(message.sent_at_ms);
      metaRow.appendChild(time);

      if (mine || status === "receiving") {
        metaRow.appendChild(statusBadgeNode(status));
        if (mine && status === "failed") {
          const retry = document.createElement("button");
          retry.type = "button";
          retry.className = "retry-btn";
          retry.textContent = "Retry";
          retry.addEventListener("click", async () => {
            await call("retry_message", {
              peerId: message.peer_id,
              messageId: message.id,
            });
            state.messages = sortedMessages(
              await call("conversation_messages", { peerId: state.activePeer })
            );
            renderMessages(false);
          });
          metaRow.appendChild(retry);
        }
      }
      bubble.appendChild(metaRow);
    }

    inner.appendChild(bubble);
  }

  if (stickToBottom) {
    scrollToBottom();
  } else {
    box.scrollTop = previousTop;
    syncJumpLatest();
  }
}

function renderChatHeader() {
  const conversation = activeConversation();
  const avatar = document.getElementById("chat-avatar");
  const tunnelPill = document.getElementById("chat-tunnel-pill");
  const peerBtn = document.getElementById("chat-peer-btn");
  const saved = Boolean(conversation?.saved);
  const ready = Boolean(state.activePeer);

  document.getElementById("chat-title").textContent = conversation
    ? displayName(conversation.name, conversation.peer_id)
    : "Nyxser";
  document.getElementById("chat-peer").textContent = conversation ? conversation.peer_id : "";
  peerBtn.classList.toggle("hidden", !conversation);

  tunnelPill.classList.toggle("hidden", !conversation);
  if (conversation) {
    const live = Boolean(conversation.active_tunnel);
    tunnelPill.classList.toggle("live", live);
    tunnelPill.textContent = live ? "Connected" : "Connects when you send";
  }

  avatar.classList.toggle("hidden", !conversation);
  if (conversation) {
    paintAvatar(avatar, displayName(conversation.name, conversation.peer_id), conversation.peer_id);
  }

  const draft = document.getElementById("draft");
  draft.disabled = !ready;
  draft.placeholder = conversation
    ? `Message ${displayName(conversation.name, conversation.peer_id)}`
    : "Message";
  document.getElementById("attach-file").disabled = !ready;
  updateComposerCounter();
  document.getElementById("toggle-details").classList.toggle("hidden", !ready);
  document.getElementById("toggle-circuit").classList.toggle("hidden", !ready);
  document.getElementById("add-from-chat").classList.toggle("hidden", !ready || saved);
  document.getElementById("request-bar").classList.toggle("hidden", !ready || saved);
  renderDetails();
}

function renderCircuitLane(titleText, laneKind, hops) {
  const lane = document.createElement("div");
  lane.className = "circuit-lane";

  const title = document.createElement("div");
  title.className = `lane-title ${laneKind}`;
  const left = document.createElement("span");
  left.textContent = titleText;
  const right = document.createElement("span");
  right.textContent = `${hops.length} path${hops.length === 1 ? "" : "s"}`;
  title.append(left, right);

  const hopsRow = document.createElement("div");
  hopsRow.className = "lane-hops";
  for (const hop of hops) {
    const chip = document.createElement("span");
    chip.className = `hop-chip ${laneKind === "rx" ? "rx" : ""}${hop.draining ? " draining" : ""}`.trim();
    chip.title = `RelayId: ${hop.relay_id}${hop.draining ? " (draining)" : ""}`;
    const idNode = document.createElement("strong");
    idNode.textContent = hop.short_id;
    const countNode = document.createElement("span");
    countNode.className = "hop-frames";
    countNode.textContent = `${hop.frames}f${hop.draining ? " · drain" : ""}`;
    chip.append(idNode, countNode);
    hopsRow.appendChild(chip);
  }

  lane.append(title, hopsRow);
  return lane;
}

async function refreshCircuitTelemetry() {
  const panel = document.getElementById("details");
  if (!state.activePeer || panel.classList.contains("hidden")) return;

  let circuit;
  try {
    circuit = await invoke("circuit_telemetry", { peerId: state.activePeer });
  } catch (_err) {
    return;
  }

  const badge = document.getElementById("circuit-disjoint-badge");
  const lanes = document.getElementById("circuit-lanes");
  lanes.replaceChildren();

  document
    .getElementById("mode-interactive")
    .classList.toggle("active", circuit.traffic_mode !== "constant-rate");
  document
    .getElementById("mode-constant")
    .classList.toggle("active", circuit.traffic_mode === "constant-rate");

  const rotateBtn = document.getElementById("rotate-circuit-btn");
  rotateBtn.disabled = !circuit.connected;

  if (!circuit.connected) {
    badge.textContent = "Standby";
    badge.className = "mini-pill";
    const sb = document.createElement("div");
    sb.className = "circuit-standby";
    sb.textContent = "No active stream yet — send a message or file to open disjoint Tx / Rx relay channels.";
    lanes.appendChild(sb);
    document.getElementById("tel-rtt").textContent = "—";
    document.getElementById("tel-frames").textContent = "0 / 0";
    document.getElementById("tel-retrans").textContent = "0 / 0";
    document.getElementById("tel-surb").textContent = "0 / 0";
    return;
  }

  badge.textContent = circuit.disjoint ? "✓ Tx ∩ Rx = ∅" : "Transitioning";
  badge.className = `mini-pill ${circuit.disjoint ? "persistent" : "ephemeral"}`;

  lanes.appendChild(renderCircuitLane("You ──▸ Tx Relays ──▸ Peer", "tx", circuit.tx_relays));
  lanes.appendChild(renderCircuitLane("You ◂── Rx SURBs ◂── Peer", "rx", circuit.rx_relays));

  const srtt =
    circuit.srtt_ms != null ? `${(circuit.srtt_ms / 1000).toFixed(2)}s` : "calibrating";
  const rto = circuit.rto_ms ? `${(circuit.rto_ms / 1000).toFixed(1)}s` : "—";
  document.getElementById("tel-rtt").textContent = `${srtt} / ${rto}`;
  document.getElementById("tel-frames").textContent = `${circuit.frames_sent} / ${circuit.frames_received}`;
  document.getElementById("tel-retrans").textContent = `${circuit.frames_retransmitted} / ${circuit.rotations} rot`;
  const extra =
    circuit.fec_recovered > 0
      ? ` · ${circuit.fec_recovered} fec`
      : circuit.hedged_sent > 0
        ? ` · ${circuit.hedged_sent} hdg`
        : "";
  document.getElementById("tel-surb").textContent = `${circuit.surb_replenishments} / ${circuit.mux_streams} mux${extra}`;
}

function syncCircuitPolling() {
  if (state.circuitTimer) {
    clearInterval(state.circuitTimer);
    state.circuitTimer = null;
  }
  const open = state.activePeer && !document.getElementById("details").classList.contains("hidden");
  if (open) {
    refreshCircuitTelemetry();
    state.circuitTimer = setInterval(refreshCircuitTelemetry, 1500);
  }
}

function renderDetails() {
  const conversation = activeConversation();
  const panel = document.getElementById("details");
  if (!conversation || panel.classList.contains("hidden")) {
    syncCircuitPolling();
    return;
  }

  const label = displayName(conversation.name, conversation.peer_id);
  paintAvatar(document.getElementById("details-avatar"), label, conversation.peer_id);
  document.getElementById("details-name").textContent = label;
  const savedBadge = document.getElementById("details-saved-badge");
  savedBadge.textContent = conversation.saved ? "Saved contact" : "Unsaved request";
  savedBadge.className = `mini-pill ${conversation.saved ? "persistent" : "ephemeral"}`;

  document.getElementById("details-peer").textContent = conversation.peer_id;
  document.getElementById("details-tunnel").textContent = conversation.active_tunnel
    ? "Live MuxSession"
    : "Standby (auto-dials)";
  document.getElementById("details-mode").textContent = state.session
    ? `${state.session.nym_mode} · ${state.session.relays} relays`
    : "nym-default";

  document.getElementById("details-save").classList.toggle("hidden", conversation.saved);
  document.getElementById("details-rename").classList.toggle("hidden", !conversation.saved);
  document.getElementById("details-remove").classList.toggle("hidden", !conversation.saved);
  syncCircuitPolling();
}

async function refreshLists() {
  state.conversations = await call("conversations");
  state.contacts = await call("contacts");
  renderContacts();
  renderPeople();
  renderChatHeader();
}

async function openConversation(peerId) {
  if (state.activePeer !== peerId) {
    setReplyTarget(null);
    setPendingFile(null);
    state.openReactionPickerId = null;
  }
  state.activePeer = peerId;
  state.messages = sortedMessages(await call("conversation_messages", { peerId }));
  await call("mark_messenger_read", { peerId });
  await refreshLists();
  syncPhoneLayout();
  renderMessages(true);
  updateComposerCounter();
  if (!isPhoneLayout()) {
    document.getElementById("draft").focus();
  }
}

async function enterMessenger(session) {
  state.session = session;
  document.getElementById("me-label").textContent = session.label || "Identity";
  const kindEl = document.getElementById("me-kind");
  kindEl.textContent = session.persistent ? "persistent" : "ephemeral";
  kindEl.className = `mini-pill ${session.persistent ? "persistent" : "ephemeral"}`;
  document.getElementById("me-net").textContent = `${session.nym_mode} · ${session.relays} relays · ${session.gateways} gw`;
  fitPeer(document.getElementById("copy-peer-text"), session.peer_id || "");

  paintAvatar(document.getElementById("me-avatar"), session.label || "N", session.peer_id);
  document.getElementById("me-avatar").title = `${session.label || "Identity"} — Click to copy PeerId`;

  show("chat");
  setTab("chats");
  renderMessages(true);
  await refreshLists();
  useOpenedLink();
}

/* CONNECT PROGRESS TIMER */
function startConnectProgress(identity) {
  stopConnectProgress();
  state.connectStartedAt = Date.now();
  const elapsedEl = document.getElementById("connect-elapsed");
  const detailEl = document.getElementById("connect-detail");
  const chipsEl = document.getElementById("connect-chips");
  elapsedEl.textContent = "00:00";

  chipsEl.replaceChildren();
  const settings = state.bootstrap?.settings;
  const topo = state.bootstrap?.selected_topology;
  for (const label of [
    identity.label,
    settings?.nym_mode || "nym-default",
    topo?.relays ? `${topo.relays} relays` : "relays",
    `${settings?.gateways || 1} ${(settings?.gateways || 1) === 1 ? "gateway" : "gateways"}`,
  ]) {
    const chip = document.createElement("span");
    chip.className = "chip";
    chip.textContent = label;
    chipsEl.appendChild(chip);
  }

  detailEl.textContent =
    topo?.id === AUTO_TOPOLOGY
      ? "Looking for relays on the Nym network…"
      : topo?.signed === false
      ? "Opening your connection to the mixnet…"
      : "Checking the topology and opening your connection to the mixnet…";
  state.connectTimer = setInterval(() => {
    const secs = Math.floor((Date.now() - state.connectStartedAt) / 1000);
    const mm = String(Math.floor(secs / 60)).padStart(2, "0");
    const ss = String(secs % 60).padStart(2, "0");
    elapsedEl.textContent = `${mm}:${ss}`;
    if (secs >= 10) {
      detailEl.textContent =
        "Still connecting. Some gateways need a little longer…";
    }
  }, 500);
}

function stopConnectProgress() {
  if (state.connectTimer) {
    clearInterval(state.connectTimer);
    state.connectTimer = null;
  }
}

async function connectSelected(remember) {
  const identity = state.selectedIdentity;
  if (!identity) return;
  show("connect");
  startConnectProgress(identity);
  try {
    const session = await call("open_identity", {
      peerId: identity.peer_id,
      persistent: identity.persistent,
      remember,
    });
    stopConnectProgress();
    await enterMessenger(session);
    if (session.notice) toast(session.notice, "info");
  } catch (_err) {
    stopConnectProgress();
    state.bootstrap = await call("bootstrap");
    if (state.bootstrap.selected_topology?.id === AUTO_TOPOLOGY && state.bootstrap.topologies.length === 1) {
      // There is no file to fall back to, so this is the step where the user can help.
      backToTopology();
      return;
    }
    show("identity");
    renderIdentities();
  }
}

async function afterTopologyChosen() {
  state.bootstrap = await call("bootstrap");
  const rememberPeer = state.bootstrap.remember_peer_id;
  const remembered = (state.bootstrap.identities || []).find(
    (identity) => identity.peer_id === rememberPeer
  );
  if (remembered) {
    state.selectedIdentity = remembered;
    await connectSelected(true);
    return;
  }
  const available = identitiesForScreen();
  state.selectedIdentity = available[0] || null;
  setCreatorOpen(available.length === 0);
  document.getElementById("remember-me").checked = Boolean(rememberPeer);
  show("identity");
  renderIdentities();
}

function backToTopology() {
  show("topology");
  renderTopologies();
}

/* SETTINGS & DIALOGS */
function fillSettings(settings) {
  document.getElementById("setting-mode").value = settings.nym_mode;
  document.getElementById("setting-traffic-mode").value = settings.traffic_mode || "interactive";
  document.getElementById("setting-gateways").value = settings.gateways;
  document.getElementById("setting-authorities").value = (settings.trust_authorities || []).join(
    "\n"
  );
  document.getElementById("setting-min-threshold").value = settings.min_threshold || 0;
}

function openSettings() {
  if (state.bootstrap?.settings) fillSettings(state.bootstrap.settings);
  document.getElementById("settings-session").classList.toggle("hidden", !state.session);
  document.getElementById("settings-session-name").textContent = state.session?.label || "";
  document.getElementById("settings").classList.remove("hidden");
}

function closeSettings() {
  document.getElementById("settings").classList.add("hidden");
}

function openDialog(options) {
  state.dialog = options;
  document.getElementById("dialog-title").textContent = options.title;
  document.getElementById("dialog-lead").textContent = options.lead || "";
  const input = document.getElementById("dialog-input");
  input.classList.toggle("hidden", !options.input);
  input.value = options.value || "";
  input.placeholder = options.placeholder || "";
  const ok = document.getElementById("dialog-ok");
  ok.textContent = options.ok || "Save";
  ok.classList.toggle("danger", Boolean(options.danger));
  document.getElementById("dialog").classList.remove("hidden");
  setTimeout(() => (options.input ? input : ok).focus(), 10);
}

function closeDialog() {
  state.dialog = null;
  document.getElementById("dialog").classList.add("hidden");
}

function toggleNewChat() {
  const form = document.getElementById("new-chat");
  const opening = form.classList.contains("hidden");
  form.classList.toggle("hidden", !opening);
  if (opening) {
    updatePeerHint();
    document.getElementById("contact-peer").focus();
  }
}

function updatePeerHint() {
  const input = document.getElementById("contact-peer");
  const raw = peerIdFrom(input.value);
  if (raw !== input.value.trim()) input.value = raw;
  const hint = document.getElementById("peer-valid-hint");
  if (!raw) {
    hint.textContent = "0 / 64 characters";
    hint.className = "peer-valid-hint";
    return;
  }
  if (/^[0-9a-f]{64}$/i.test(raw)) {
    if (state.session?.peer_id && raw.toLowerCase() === state.session.peer_id.toLowerCase()) {
      hint.textContent = "This is your own PeerId";
      hint.className = "peer-valid-hint err";
    } else {
      hint.textContent = "✓ Valid PeerId";
      hint.className = "peer-valid-hint ok";
    }
  } else if (!/^[0-9a-f]*$/i.test(raw)) {
    hint.textContent = "A PeerId has only the characters 0-9 and a-f";
    hint.className = "peer-valid-hint err";
  } else {
    hint.textContent = `${raw.length} / 64 characters`;
    hint.className = "peer-valid-hint";
  }
}

/* COMPOSER AUTO-RESIZE & UTF-8 BYTE COUNTER */
function updateComposerCounter() {
  const draft = document.getElementById("draft");
  const sendBtn = document.getElementById("send");
  const counter = document.getElementById("draft-counter");

  draft.style.height = "auto";
  draft.style.height = `${Math.min(draft.scrollHeight, 140)}px`;

  const trimmed = draft.value.trim();
  const bytes = utf8Encoder.encode(trimmed).length;
  const showCounter = bytes >= 2800;
  counter.classList.toggle("hidden", !showCounter);
  if (showCounter) {
    counter.textContent = `${bytes} / ${MAX_BYTES} B`;
    counter.classList.toggle("warn", bytes >= 3400 && bytes <= MAX_BYTES);
    counter.classList.toggle("over", bytes > MAX_BYTES);
  }
  const hasFile = Boolean(state.pendingFilePath);
  sendBtn.disabled = !state.activePeer || (!hasFile && bytes === 0) || bytes > MAX_BYTES;
}

async function submitComposerMessage() {
  if (!state.activePeer) return;
  const draft = document.getElementById("draft");
  const text = draft.value;
  const replyToId = state.replyTo?.id || null;

  if (state.pendingFilePath) {
    const filePath = state.pendingFilePath;
    await call("send_attachment", {
      peerId: state.activePeer,
      filePath,
      caption: text,
      replyToId,
    });
    draft.value = "";
    setPendingFile(null);
    setReplyTarget(null);
  } else {
    if (!text.trim()) return;
    await call("send_message", {
      peerId: state.activePeer,
      text,
      replyToId,
    });
    draft.value = "";
    setReplyTarget(null);
  }
  updateComposerCounter();
  state.messages = sortedMessages(
    await call("conversation_messages", { peerId: state.activePeer })
  );
  await call("mark_messenger_read", { peerId: state.activePeer });
  await refreshLists();
  renderMessages(true);
}

/* BOOT */
async function openMessenger() {
  state.bootstrap = await call("bootstrap");
  fillSettings(state.bootstrap.settings);
  show("topology");
  renderTopologies();
}

async function boot() {
  const vault = await call("vault_status");
  if (vault.state === "setup") {
    show("vaultSetup");
    document.getElementById("vault-setup-key").focus();
    return;
  }
  if (vault.state === "locked") {
    show("vaultUnlock");
    document.getElementById("vault-unlock-key").focus();
    return;
  }
  await openMessenger();
}

/* PASSWORD EYE TOGGLES & VAULT HINT */
for (const btn of document.querySelectorAll("[data-toggle-input]")) {
  btn.addEventListener("click", () => {
    const input = document.getElementById(btn.dataset.toggleInput);
    if (!input) return;
    input.type = input.type === "password" ? "text" : "password";
    input.focus();
  });
}

function updateVaultSetupHint() {
  const key = document.getElementById("vault-setup-key").value.trim();
  const confirm = document.getElementById("vault-setup-confirm").value.trim();
  const hint = document.getElementById("vault-setup-hint");
  if (!key) {
    hint.textContent = "Nyxser never saves your master key.";
    hint.className = "field-hint";
  } else if (key.length < 8) {
    hint.textContent = `${key.length} / 8 characters minimum`;
    hint.className = "field-hint warn";
  } else if (confirm && key !== confirm) {
    hint.textContent = "Confirmation does not match yet.";
    hint.className = "field-hint warn";
  } else if (confirm && key === confirm) {
    hint.textContent = "✓ Master key ready.";
    hint.className = "field-hint ok";
  } else {
    hint.textContent = "Confirm your master key below.";
    hint.className = "field-hint";
  }
}

document.getElementById("vault-setup-key").addEventListener("input", updateVaultSetupHint);
document.getElementById("vault-setup-confirm").addEventListener("input", updateVaultSetupHint);

/* VAULT LISTENERS */
document.getElementById("form-vault-setup").addEventListener("submit", async (e) => {
  e.preventDefault();
  await call("vault_enable", {
    masterKey: document.getElementById("vault-setup-key").value,
    confirm: document.getElementById("vault-setup-confirm").value,
  });
  document.getElementById("vault-setup-key").value = "";
  document.getElementById("vault-setup-confirm").value = "";
  toast("Master key enabled and local storage sealed.", "success");
  await openMessenger();
});

document.getElementById("vault-skip").addEventListener("click", async () => {
  await call("vault_skip");
  await openMessenger();
});

document.getElementById("form-vault-unlock").addEventListener("submit", async (e) => {
  e.preventDefault();
  await call("vault_unlock", {
    masterKey: document.getElementById("vault-unlock-key").value,
  });
  document.getElementById("vault-unlock-key").value = "";
  await openMessenger();
});

/* TOPOLOGY SCREEN LISTENERS */
document.getElementById("browse-topology").addEventListener("click", pickAndImportTopology);
document.getElementById("toggle-topo-path").addEventListener("click", () => {
  const drawer = document.getElementById("form-import-topology");
  if (drawer.classList.contains("hidden")) {
    openPathDrawer();
  } else {
    drawer.classList.add("hidden");
  }
});
document.getElementById("close-topo-path").addEventListener("click", () => {
  document.getElementById("form-import-topology").classList.add("hidden");
});

document.getElementById("form-import-topology").addEventListener("submit", async (e) => {
  e.preventDefault();
  const pathInput = document.getElementById("topology-path");
  if (!pathInput.value.trim()) {
    toast("Paste a path to your topology JSON file.", "error");
    pathInput.focus();
    return;
  }
  await importTopologyFromPath(pathInput.value);
});

document.getElementById("topology-next").addEventListener("click", async () => {
  if (!state.selectedTopologyId) return;
  state.bootstrap = await call("choose_topology_file", { id: state.selectedTopologyId });
  await afterTopologyChosen();
});

/* IDENTITY SCREEN LISTENERS */
document.getElementById("identity-back").addEventListener("click", backToTopology);
document.getElementById("dock-back-btn").addEventListener("click", backToTopology);
document.getElementById("step-back-topology").addEventListener("click", backToTopology);

document.getElementById("toggle-create-identity").addEventListener("click", () => {
  setCreatorOpen(!state.creatorOpen);
});
document.getElementById("close-creator").addEventListener("click", () => {
  setCreatorOpen(false);
});
document.getElementById("seg-persistent").addEventListener("click", () => {
  setCreatorMode("persistent");
  document.getElementById("identity-label").focus();
});
document.getElementById("seg-ephemeral").addEventListener("click", () => {
  setCreatorMode("ephemeral");
  document.getElementById("identity-label").focus();
});

document.getElementById("form-create-identity").addEventListener("submit", async (e) => {
  e.preventDefault();
  const labelInput = document.getElementById("identity-label");
  const persistent = state.createMode === "persistent";
  const label = labelInput.value.trim();
  if (persistent && !label) {
    toast("Enter a handle for your persistent identity.", "error");
    labelInput.focus();
    return;
  }
  const identity = await call("create_messenger_identity", {
    label: labelInput.value,
    persistent,
  });
  if (persistent) {
    state.bootstrap = await call("bootstrap");
  } else {
    state.ephemeral = identity;
    document.getElementById("remember-me").checked = false;
  }
  state.selectedIdentity = identity;
  labelInput.value = "";
  setCreatorOpen(false);
  renderIdentities();
  toast(
    persistent
      ? `Created persistent identity "${identity.label}".`
      : `Created RAM-only ephemeral identity "${identity.label}".`,
    persistent ? "success" : "info"
  );
});

document.getElementById("identity-next").addEventListener("click", async () => {
  await connectSelected(document.getElementById("remember-me").checked);
});

/* CHAT SCREEN LISTENERS */
document.getElementById("copy-peer").addEventListener("click", () => {
  if (state.session?.peer_id) copyText(state.session.peer_id, "Your PeerId was copied.");
});

document.getElementById("share-peer").addEventListener("click", () => {
  if (state.session?.peer_id) sharePeer(state.session.peer_id);
});

document.getElementById("qr-peer").addEventListener("click", () => {
  if (state.session?.peer_id) showPeerQr(state.session.peer_id, state.session.label);
});

document.getElementById("qr-close").addEventListener("click", () => {
  document.getElementById("qr").classList.add("hidden");
});
document.getElementById("qr-copy").addEventListener("click", () => {
  // The message in the corner is easy to miss, so the button itself says it.
  copyText(peerLink(state.qrPeer), "", document.getElementById("qr-copy"));
});
document.getElementById("qr-share").addEventListener("click", () => sharePeer(state.qrPeer));
// Only Android has a share sheet. Elsewhere, Share would do the same as Copy.
if (!window.NyxserAndroid) {
  document.getElementById("qr-share").classList.add("hidden");
  document.getElementById("qr-copy").classList.replace("ghost", "primary");
}

document.getElementById("me-avatar").addEventListener("click", () => {
  if (state.session?.peer_id) copyText(state.session.peer_id, "Your PeerId was copied.");
});

document.getElementById("chat-peer-btn").addEventListener("click", () => {
  if (state.activePeer) copyText(state.activePeer, "Contact PeerId copied.");
});

document.getElementById("settings-disconnect").addEventListener("click", () => {
  closeSettings();
  document.getElementById("disconnect").click();
});

document.getElementById("disconnect").addEventListener("click", async () => {
  await call("close_session");
  state.session = null;
  state.activePeer = null;
  state.messages = [];
  state.conversations = [];
  state.contacts = [];
  state.previewCache.clear();
  setReplyTarget(null);
  setPendingFile(null);
  document.getElementById("details").classList.add("hidden");
  syncPhoneLayout();
  syncCircuitPolling();
  state.bootstrap = await call("bootstrap");
  show("identity");
  renderIdentities();
  toast("Disconnected from mixnet relays.", "info");
});

document.getElementById("chat-back").addEventListener("click", () => {
  closePhoneChat();
});
window.addEventListener("resize", syncPhoneLayout);

document.getElementById("tab-chats").addEventListener("click", () => setTab("chats"));
document.getElementById("tab-contacts").addEventListener("click", () => setTab("contacts"));
document.getElementById("toggle-new-chat").addEventListener("click", toggleNewChat);
document.getElementById("rail-new-chat").addEventListener("click", () => {
  setTab("chats");
  const form = document.getElementById("new-chat");
  form.classList.remove("hidden");
  updatePeerHint();
  document.getElementById("contact-peer").focus();
});
document.getElementById("close-new-chat").addEventListener("click", () => {
  document.getElementById("new-chat").classList.add("hidden");
});

document.getElementById("contact-peer").addEventListener("input", updatePeerHint);

document.getElementById("new-chat").addEventListener("submit", async (e) => {
  e.preventDefault();
  const peerId = peerIdFrom(document.getElementById("contact-peer").value);
  const name = document.getElementById("contact-name").value.trim();
  if (!peerId) {
    toast("Paste a PeerId or a nyxser:// link.", "error");
    document.getElementById("contact-peer").focus();
    return;
  }
  const contact = name
    ? await call("save_messenger_contact", { peerId, name })
    : await call("add_messenger_contact", { peerId, name: "" });
  document.getElementById("contact-peer").value = "";
  document.getElementById("contact-name").value = "";
  document.getElementById("new-chat").classList.add("hidden");
  await refreshLists();
  await openConversation(contact.peer_id);
});

document.getElementById("draft").addEventListener("input", updateComposerCounter);
document.getElementById("draft").addEventListener("keydown", async (event) => {
  if (event.key === "Enter" && !event.shiftKey) {
    event.preventDefault();
    if (!document.getElementById("send").disabled) {
      await submitComposerMessage();
    }
  }
});

document.getElementById("composer").addEventListener("submit", async (event) => {
  event.preventDefault();
  await submitComposerMessage();
});

document.getElementById("attach-file").addEventListener("click", async () => {
  if (!state.activePeer) return;
  const filePath = await call("pick_attachment_file");
  if (filePath) {
    setPendingFile(filePath);
  }
});

document.getElementById("cancel-reply").addEventListener("click", () => setReplyTarget(null));
document.getElementById("cancel-pending-file").addEventListener("click", () => setPendingFile(null));

document.getElementById("lightbox-close").addEventListener("click", closeLightbox);
document.getElementById("lightbox-save").addEventListener("click", async () => {
  if (!state.lightboxMsg) return;
  const saved = await call("save_attachment_as", {
    peerId: state.lightboxMsg.peerId,
    messageId: state.lightboxMsg.messageId,
    suggestedName: state.lightboxMsg.fileName,
  });
  if (saved) toast(`Saved verified image to ${saved}`, "success");
});

let atLatestMessage = true;
document.getElementById("messages").addEventListener("scroll", (e) => {
  atLatestMessage = isNearBottom(e.currentTarget);
  syncJumpLatest();
});
/* The list gets shorter when the keyboard opens or the draft grows. */
new ResizeObserver(([entry]) => {
  if (atLatestMessage) entry.target.scrollTop = entry.target.scrollHeight;
}).observe(document.getElementById("messages"));
document.getElementById("jump-latest").addEventListener("click", scrollToBottom);
window.addEventListener("resize", () => {
  if (document.getElementById("screen-chat").classList.contains("hidden")) return;
  syncJumpLatest();
});

/* SEARCH */
async function runSearch() {
  const input = document.getElementById("search");
  const query = input.value.trim();
  document.getElementById("search-clear").classList.toggle("hidden", !input.value);
  const hitsBox = document.getElementById("search-hits");

  if (state.tab === "contacts") {
    hitsBox.classList.add("hidden");
    renderPeople();
    return;
  }
  if (!query) {
    hitsBox.classList.add("hidden");
    hitsBox.replaceChildren();
    return;
  }
  const hits = await call("search_conversation_messages", { query });
  hitsBox.replaceChildren();
  hitsBox.classList.remove("hidden");
  if (!hits.length) {
    const empty = document.createElement("div");
    empty.className = "field-hint";
    empty.style.padding = "6px 4px";
    empty.textContent = "No matching messages.";
    hitsBox.appendChild(empty);
    return;
  }
  for (const hit of hits) {
    const button = document.createElement("button");
    button.type = "button";
    button.className = "hit";
    const top = document.createElement("div");
    top.className = "hit-top";
    const strong = document.createElement("strong");
    strong.textContent = displayName(hit.name, hit.peer_id);
    const when = document.createElement("span");
    when.textContent = formatListTime(hit.sent_at_ms);
    top.append(strong, when);

    const small = document.createElement("small");
    small.textContent = `${hit.outbound ? "You: " : ""}${hit.text}`;
    button.append(top, small);
    button.addEventListener("click", async () => {
      input.value = "";
      document.getElementById("search-clear").classList.add("hidden");
      hitsBox.classList.add("hidden");
      await openConversation(hit.peer_id);
    });
    hitsBox.appendChild(button);
  }
}

document.getElementById("search").addEventListener("input", runSearch);
document.getElementById("search-clear").addEventListener("click", () => {
  document.getElementById("search").value = "";
  runSearch();
});

/* DETAILS, CIRCUIT INSPECTOR & CONTACT ACTIONS */
document.getElementById("toggle-details").addEventListener("click", () => {
  document.getElementById("details").classList.toggle("hidden");
  renderDetails();
});
document.getElementById("toggle-circuit").addEventListener("click", () => {
  document.getElementById("details").classList.remove("hidden");
  renderDetails();
});
document.getElementById("close-details").addEventListener("click", () => {
  document.getElementById("details").classList.add("hidden");
  syncCircuitPolling();
});

document.getElementById("rotate-circuit-btn").addEventListener("click", async () => {
  if (!state.activePeer) return;
  await call("rotate_circuit", { peerId: state.activePeer });
  toast("Triggered Make-Before-Break Hop-Scotch relay rotation.", "success");
  await refreshCircuitTelemetry();
});

async function switchPeerMode(mode) {
  if (!state.activePeer) return;
  const applied = await call("switch_traffic_mode", { peerId: state.activePeer, mode });
  if (state.bootstrap?.settings) {
    state.bootstrap.settings.traffic_mode = applied;
  }
  toast(
    applied === "constant-rate"
      ? "Switched to Constant-Rate Cover Traffic (250 ms cadence)."
      : "Switched to Interactive ElasticBulk profile.",
    "info"
  );
  await refreshCircuitTelemetry();
}

document.getElementById("mode-interactive").addEventListener("click", () =>
  switchPeerMode("interactive")
);
document.getElementById("mode-constant").addEventListener("click", () =>
  switchPeerMode("constant-rate")
);

document.addEventListener("click", () => {
  if (state.openReactionPickerId) {
    state.openReactionPickerId = null;
    renderMessages(false);
  }
});

function askSaveContact() {
  const conversation = activeConversation();
  if (!conversation) return;
  openDialog({
    title: conversation.saved ? "Rename contact" : "Save contact",
    lead: shortPeer(conversation.peer_id),
    input: true,
    value: conversation.saved ? conversation.name : "",
    placeholder: "Contact display name",
    ok: "Save",
    action: "save",
  });
}

document.getElementById("add-from-chat").addEventListener("click", askSaveContact);
document.getElementById("request-add").addEventListener("click", askSaveContact);
document.getElementById("details-save").addEventListener("click", askSaveContact);
document.getElementById("details-rename").addEventListener("click", askSaveContact);

document.getElementById("details-copy").addEventListener("click", () => {
  if (state.activePeer) copyText(state.activePeer, "Full PeerId copied.");
});
document.getElementById("details-share").addEventListener("click", () => {
  if (state.activePeer) sharePeer(state.activePeer);
});
document.getElementById("details-qr").addEventListener("click", () => {
  if (state.activePeer) showPeerQr(state.activePeer, document.getElementById("details-name").textContent);
});

function askDeleteConversation() {
  if (!state.activePeer) return;
  openDialog({
    title: "Delete conversation",
    lead: "All stored messages in this conversation will be deleted from this computer.",
    ok: "Delete messages",
    danger: true,
    action: "delete",
  });
}

function askRemoveContact() {
  if (!state.activePeer) return;
  openDialog({
    title: "Remove contact",
    lead: "Both the saved contact and its conversation history will be deleted from this computer.",
    ok: "Remove contact",
    danger: true,
    action: "remove",
  });
}

document.getElementById("details-delete").addEventListener("click", askDeleteConversation);
document.getElementById("request-delete").addEventListener("click", askDeleteConversation);
document.getElementById("details-remove").addEventListener("click", askRemoveContact);

document.getElementById("dialog-cancel").addEventListener("click", closeDialog);
document.getElementById("dialog-close-x").addEventListener("click", closeDialog);

document.getElementById("form-dialog").addEventListener("submit", async (e) => {
  e.preventDefault();
  const dialog = state.dialog;
  if (!dialog || !state.activePeer) return;
  if (dialog.action === "save") {
    const name = document.getElementById("dialog-input").value.trim();
    if (!name) {
      toast("Enter a contact name.", "error");
      document.getElementById("dialog-input").focus();
      return;
    }
    await call("save_messenger_contact", { peerId: state.activePeer, name });
    toast(`Saved contact "${name}".`, "success");
  } else if (dialog.action === "delete") {
    await call("delete_messenger_conversation", { peerId: state.activePeer });
    state.activePeer = null;
    state.messages = [];
    document.getElementById("details").classList.add("hidden");
    syncPhoneLayout();
    toast("Conversation deleted.", "info");
  } else if (dialog.action === "remove") {
    await call("remove_messenger_contact", { peerId: state.activePeer });
    state.activePeer = null;
    state.messages = [];
    document.getElementById("details").classList.add("hidden");
    syncPhoneLayout();
    toast("Contact removed.", "info");
  }
  closeDialog();
  await refreshLists();
  renderMessages(true);
});

/* SETTINGS MODAL */
for (const id of ["open-settings-topology", "open-settings-identity", "open-settings-chat"]) {
  document.getElementById(id).addEventListener("click", openSettings);
}
document.getElementById("close-settings").addEventListener("click", closeSettings);
document.getElementById("close-settings-x").addEventListener("click", closeSettings);

document.getElementById("form-settings").addEventListener("submit", async (e) => {
  e.preventDefault();
  const settings = {
    nym_mode: document.getElementById("setting-mode").value,
    traffic_mode: document.getElementById("setting-traffic-mode").value,
    gateways: Number(document.getElementById("setting-gateways").value || 1),
    trust_authorities: document
      .getElementById("setting-authorities")
      .value.split(/\s+/)
      .map((value) => value.trim())
      .filter(Boolean),
    min_threshold: Math.max(
      0,
      Math.floor(Number(document.getElementById("setting-min-threshold").value || 0))
    ),
  };
  state.bootstrap.settings = await call("update_settings", { settings });
  closeSettings();
  toast("Settings saved.", "success");
});

document.getElementById("forget-identity").addEventListener("click", async () => {
  await call("clear_remember");
  state.bootstrap = await call("bootstrap");
  document.getElementById("remember-me").checked = false;
  closeSettings();
  toast("Cleared remembered identity.", "info");
});

/* GLOBAL KEYBOARD & BACKDROP SHORTCUTS */
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") {
    if (!document.getElementById("lightbox").classList.contains("hidden")) {
      closeLightbox();
    } else if (!document.getElementById("qr").classList.contains("hidden")) {
      document.getElementById("qr").classList.add("hidden");
    } else if (!document.getElementById("dialog").classList.contains("hidden")) {
      closeDialog();
    } else if (!document.getElementById("settings").classList.contains("hidden")) {
      closeSettings();
    } else if (state.openReactionPickerId) {
      state.openReactionPickerId = null;
      renderMessages(false);
    } else if (state.replyTo) {
      setReplyTarget(null);
    } else if (state.pendingFilePath) {
      setPendingFile(null);
    } else if (!document.getElementById("form-import-topology").classList.contains("hidden")) {
      document.getElementById("form-import-topology").classList.add("hidden");
    } else if (
      !screens.identity.classList.contains("hidden") &&
      state.creatorOpen &&
      identitiesForScreen().length > 0
    ) {
      setCreatorOpen(false);
    } else if (!document.getElementById("new-chat").classList.contains("hidden")) {
      document.getElementById("new-chat").classList.add("hidden");
    } else if (document.getElementById("search").value) {
      document.getElementById("search").value = "";
      runSearch();
    }
  }
});

for (const modalId of ["settings", "dialog", "lightbox", "qr"]) {
  const modal = document.getElementById(modalId);
  modal.addEventListener("click", (e) => {
    if (e.target === modal) {
      if (modalId === "lightbox") {
        closeLightbox();
      } else {
        modal.classList.add("hidden");
        if (modalId === "dialog") state.dialog = null;
      }
    }
  });
}

/* LIVE TAURI EVENTS */
listen("file-progress", (event) => {
  const p = event.payload;
  state.fileProgress[p.id] = p;
  if (state.activePeer === p.peer_id) {
    const box = document.querySelector(`[data-progress-for="${p.id}"]`);
    if (box) {
      const pct = Math.min(100, Math.round((p.transferred_bytes / (p.total_bytes || 1)) * 100));
      const fill = box.querySelector(".progress-fill");
      const label = box.querySelector(".progress-label");
      if (fill) fill.style.width = `${pct}%`;
      if (label) {
        label.textContent = `${pct}% · ${formatBytes(p.transferred_bytes)} / ${formatBytes(p.total_bytes)}`;
      }
    }
  }
});
listen("chat-message", async (event) => {
  const message = event.payload;
  if (state.activePeer === message.peer_id) {
    state.messages = sortedMessages(
      await invoke("conversation_messages", { peerId: state.activePeer })
    );
    await invoke("mark_messenger_read", { peerId: state.activePeer });
    renderMessages(false);
  }
  if (state.session?.connected) await refreshLists();
});

listen("contacts-changed", async () => {
  if (state.session?.connected) await refreshLists();
});

listen("session", (event) => {
  const session = event.payload;
  if (!state.session?.connected || !session?.connected) return;
  if (session.notice && session.notice !== state.session.notice) toast(session.notice, "info");
  state.session = session;
});

listen("tunnel-changed", async () => {
  if (state.session?.connected) await refreshLists();
});

listen("chat-error", (event) => {
  toast(errorText(event.payload), "error");
});

/* LINKS OPENED FROM OTHER APPS (ANDROID) */
window.addEventListener("nyxser-link", useOpenedLink);

boot().then(useOpenedLink).catch((err) => toast(errorText(err), "error"));
