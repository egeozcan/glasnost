// One modal per room. The canvas remains responsible for all game and lobby
// controls. Use real form fields here for long clipboard strings and mobile.
const template = `
<style>
  #browser-invite { box-sizing:border-box; width:30rem; max-width:calc(100vw - 24px); max-height:calc(100dvh - 24px);
    padding:clamp(14px,4vw,24px); color:#e4e6ec; background:#23262e; border:1px solid #575c66;
    border-top:3px solid #efab36; font:14px/1.45 system-ui,sans-serif; overscroll-behavior:contain; }
  #browser-invite::backdrop { background:rgb(0 0 0 / .65) }
  #browser-invite [hidden] { display:none }
  #browser-invite h2 { margin:0; color:#efab36; font-size:20px }
  #browser-invite p { margin:8px 0 14px }
  #browser-invite label { display:block; font-weight:600; margin:12px 0 6px }
  #browser-invite textarea { box-sizing:border-box; width:100%; display:block; background:#121418; color:#e4e6ec;
    border:1px solid #737886; padding:8px; resize:vertical; font:16px/1.3 monospace; overflow-wrap:anywhere; }
  #browser-invite textarea[readonly] { color:#bcd3c9 }
  #browser-invite button { font:inherit; font-weight:600; color:inherit; background:#343841; border:1px solid #737886;
    min-height:40px; padding:8px 14px; cursor:pointer }
  #browser-invite button.primary { color:#181a20; background:#efab36; border-color:#efab36 }
  #browser-invite button:hover { border-color:#ffe8b3 }
  #browser-invite :focus-visible { outline:2px solid #efab36; outline-offset:2px }
  #browser-invite .row { display:flex; flex-wrap:wrap; gap:8px; margin-top:12px; align-items:center }
  #browser-invite .small { color:#b8bfcc; font-size:13px; overflow-wrap:anywhere }
  #browser-invite .error { color:#ffb29c }
  #browser-invite input { accent-color:#efab36; vertical-align:middle; width:18px; height:18px; margin:0 6px 0 0 }
  #browser-invite #br-code:not([hidden]) { display:block; color:#efab36; letter-spacing:3px; font:bold 24px/1.6 monospace }
  #browser-invite #br-close { margin-left:auto }
</style>
<h2 id="br-title"></h2>
<p id="br-how"></p>
<div id="br-settings">
  <label id="br-stun-option"><input id="br-stun" type="checkbox">Use Google STUN for internet play</label>
  <p class="small" id="br-privacy"></p>
  <p class="small" id="br-service" hidden></p>
</div>
<div id="br-output" hidden>
  <label id="br-out-label" for="br-out"></label>
  <textarea id="br-out" readonly rows="2" spellcheck="false"></textarea>
  <div class="row"><button id="br-copy"></button></div>
</div>
<output id="br-code" hidden></output>
<div id="br-input" hidden>
  <label id="br-in-label" for="br-in"></label>
  <textarea id="br-in" rows="2" maxlength="34816" spellcheck="false" autocapitalize="off" autocomplete="off"></textarea>
</div>
<p role="status" id="br-status"></p>
<div class="row">
  <button class="primary" id="br-accept" hidden></button>
  <button id="br-short" hidden>Create room code</button>
  <button id="br-reset" hidden>Start over</button>
  <button id="br-close"></button>
</div>`;

export class Invite {
  constructor(room, servers, endpoint) {
    this.room = room;
    const dialog = this.dialog = document.createElement("dialog");
    dialog.id = "browser-invite";
    dialog.setAttribute("aria-labelledby", "br-title");
    dialog.innerHTML = template; // Static markup only. All player input stays in form values.
    const el = this.el = name => dialog.querySelector("#br-" + name);
    const host = room.host;
    this.endpoint = endpoint;
    el("title").textContent = host ? "Invite a player" : "Join a browser room";
    el("how").textContent = host
      ? "Make one invite per guest. Keep this tab open and active for the whole game."
      : "Open an invite from someone you trust. The host needs to stay in the game.";
    el("stun-option").hidden = servers.length > 0;
    el("privacy").textContent = (servers.length
      ? "Using your configured ICE servers."
      : "Leave off for the same network. For different networks, both players can enable STUN.") +
      " Invites and replies can reveal network addresses. Share privately.";
    if (endpoint) {
      el("service").hidden = false;
      el("service").textContent = "Room codes exchange connection details through " + endpoint.host + ".";
    }
    el("in-label").textContent = host ? "Paste the guest’s reply" : endpoint ? "Invite link or room code" : "Invite link";
    el("out-label").textContent = host ? "Send this link to one guest" : "Send this reply back to the host";
    el("copy").textContent = host ? "Copy invite" : "Copy reply";
    el("close").textContent = host ? "Back to room" : "Cancel";
    el("close").onclick = () => this.dismiss();
    el("reset").onclick = () => room.reset();
    el("short").onclick = () => room.start(true);
    el("accept").onclick = () => room.start(false);
    if (!host) el("in").oninput = () => this.guestAction();
    el("out").onclick = () => el("out").select();
    el("copy").onclick = async () => {
      const field = el("out");
      field.select();
      try {
        await navigator.clipboard.writeText(field.value);
        if (!el("output").hidden) this.status(host ? "Invite copied." : "Reply copied. Waiting for the host…");
      } catch {
        this.status("Copy the selected text using your device’s Copy command.");
      }
    };
    dialog.oncancel = event => {
      event.preventDefault();
      this.dismiss();
    };
    document.body.append(dialog);
    if (!host) {
      if (location.hash.startsWith("#invite=")) {
        el("in").value = location.hash.slice("#invite=".length, 34825);
        history.replaceState(history.state, "", location.pathname + location.search);
      }
      this.ready();
      this.show();
    }
  }

  get input() { return this.el("in").value.trim(); }
  get stun() { return this.el("stun").checked; }

  guestAction() {
    const manual = !this.endpoint || this.input.startsWith("GL1.") || this.input.includes("#invite=GL1.");
    this.el("accept").textContent = manual ? "Create reply" : "Join";
  }

  show() {
    if (!this.dialog.open) this.dialog.showModal();
    const el = this.el;
    if (!el("input").hidden && !this.input) el("in").focus();
    else if (!el("accept").hidden) el("accept").focus();
  }

  hide() {
    if (!this.dialog.open) return;
    this.dialog.close();
    document.querySelector("canvas")?.focus();
  }

  dismiss() {
    this.hide();
    if (!this.room.host) this.room.cancel();
  }

  remove() {
    this.hide();
    this.dialog.remove();
  }

  status(text, error = false) {
    this.el("status").classList.toggle("error", error);
    this.el("status").textContent = text;
  }

  ready() {
    const el = this.el;
    const host = this.room.host;
    const full = host && !this.room.seats;
    el("output").hidden = el("reset").hidden = el("code").hidden = true;
    el("out").value = el("code").textContent = "";
    if (host) el("in").value = "";
    el("input").hidden = host;
    el("settings").hidden = el("accept").hidden = full;
    if (host) el("accept").textContent = "Create invite";
    else this.guestAction();
    el("short").hidden = !host || !this.endpoint || full;
    this.status(full ? "No open seats. Set another slot to Open in the room first." : "");
  }

  pending(message) {
    const el = this.el;
    el("settings").hidden = el("accept").hidden = el("short").hidden = el("input").hidden = true;
    el("output").hidden = el("code").hidden = true;
    el("reset").hidden = false;
    this.status(message);
  }

  outgoing(text) {
    const el = this.el;
    el("out").value = text;
    el("output").hidden = false;
    if (this.room.host) {
      el("input").hidden = el("accept").hidden = false;
      el("accept").textContent = "Connect";
      this.status("Your guest will send a reply. Paste it below to connect.");
    } else {
      this.status("Waiting for the host to accept your reply…");
    }
    if (this.dialog.open) el("copy").focus();
  }

  code(value) {
    this.el("code").hidden = false;
    this.el("code").textContent = value;
    this.status("Share this code with one guest. Waiting for them to join…");
  }
}
