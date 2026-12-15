pub const TOUCH_UI_HTML: &str = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,user-scalable=no">
<title>Klyro Car</title>
<style>
  :root { --bg:#0b0f17; --card:#141b28; --border:#253047; --text:#eef2ff; --muted:#94a3b8; --accent:#38bdf8; --ok:#22c55e; --warn:#f59e0b; --err:#ef4444; }
  * { box-sizing:border-box; -webkit-tap-highlight-color:transparent; }
  body { margin:0; font-family:system-ui,-apple-system,sans-serif; background:var(--bg); color:var(--text); min-height:100vh; display:flex; flex-direction:column; padding:14px; gap:12px; }
  header { display:flex; justify-content:space-between; align-items:center; gap:10px; flex-wrap:wrap; }
  .brand { font-size:1.3rem; font-weight:700; letter-spacing:0.02em; }
  .pills { display:flex; gap:8px; flex-wrap:wrap; align-items:center; }
  .pill { padding:8px 14px; border-radius:999px; font-size:0.9rem; font-weight:600; background:var(--card); border:1px solid var(--border); }
  .pill.ok { border-color:var(--ok); color:var(--ok); }
  .pill.warn { border-color:var(--warn); color:var(--warn); }
  .pill.err { border-color:var(--err); color:var(--err); }
  .grid { display:grid; grid-template-columns:repeat(auto-fit,minmax(210px,1fr)); gap:12px; flex:1; }
  .card { background:var(--card); border:1px solid var(--border); border-radius:16px; padding:16px; display:flex; flex-direction:column; justify-content:space-between; gap:10px; }
  .card h2 { margin:0; font-size:1.05rem; color:var(--muted); font-weight:600; }
  .big { font-size:1.4rem; font-weight:700; }
  button { font:inherit; font-weight:700; border:none; border-radius:14px; padding:14px 18px; min-height:52px; cursor:pointer; background:var(--accent); color:#04101a; font-size:1rem; }
  button.secondary { background:#1e293b; color:var(--text); border:1px solid var(--border); }
  button.selected { border:2px solid var(--accent); background:#172a46; color:var(--text); }
  input { font:inherit; background:#0f1623; color:var(--text); border:1px solid var(--border); border-radius:12px; padding:12px 14px; min-height:48px; width:100%; }
  .overlay { position:fixed; inset:0; background:rgba(8,11,18,0.97); display:none; flex-direction:column; align-items:center; justify-content:center; padding:16px; gap:14px; z-index:50; overflow-y:auto; }
  .overlay.active { display:flex; }
  .setup-box { width:100%; max-width:640px; display:flex; flex-direction:column; gap:14px; margin:auto; }
  .row { display:flex; gap:8px; align-items:center; flex-wrap:wrap; }
  .chips { display:flex; gap:8px; flex-wrap:wrap; }
  .chip { display:inline-flex; align-items:center; gap:8px; padding:8px 12px; border-radius:999px; background:#1e293b; border:1px solid var(--border); font-weight:600; }
  .chip button { min-height:28px; padding:2px 8px; border-radius:999px; font-size:0.85rem; }
  .pin-display { font-size:2rem; letter-spacing:0.35em; min-height:48px; padding:8px 20px; background:var(--card); border:1px solid var(--border); border-radius:12px; min-width:200px; text-align:center; }
  .keypad { display:grid; grid-template-columns:repeat(3,84px); gap:10px; }
  .keypad button { min-height:62px; font-size:1.3rem; }
</style>
</head>
<body>
  <header>
    <div class="brand">Klyro Car</div>
    <div class="pills">
      <span id="pill-driver" class="pill">Phone: Checking…</span>
      <span id="pill-net" class="pill">Net: Checking…</span>
      <span id="pill-srv" class="pill">Server: —</span>
      <button class="secondary" style="min-height:42px;padding:8px 14px" onclick="openSetup()">Setup</button>
      <button class="secondary" style="min-height:42px;padding:8px 14px" onclick="lockNow()">Lock</button>
    </div>
  </header>

  <main class="grid">
    <section class="card">
      <h2>Connectivity &amp; Sync</h2>
      <div id="sync-status" class="big">—</div>
      <div id="sync-note" style="color:var(--muted);font-size:0.95rem"></div>
    </section>
    <section class="card">
      <h2>Driver Proximity</h2>
      <div id="prox-status" class="big">—</div>
      <div id="prox-rssi" style="color:var(--muted);font-size:0.95rem"></div>
    </section>
  </main>

  <section id="workloads-wrap" class="grid" style="flex:0"></section>

  <div id="setup-overlay" class="overlay">
    <div class="setup-box">
      <div class="row" style="justify-content:space-between">
        <div style="font-size:1.4rem;font-weight:700">Klyro Car Setup</div>
        <button id="btn-setup-close" class="secondary" style="min-height:42px;padding:8px 14px" onclick="closeSetup()">Close</button>
      </div>

      <section class="card">
        <h2>1. Home Wi-Fi Networks (for fast sync)</h2>
        <div id="detected-wifi-row" class="row" style="display:none">
          <span style="color:var(--muted)">Connected Wi-Fi:</span>
          <strong id="detected-ssid"></strong>
          <button style="min-height:42px;padding:8px 14px" onclick="useDetectedWifi()">Use as Home Wi-Fi</button>
        </div>
        <div id="ssid-chips" class="chips"></div>
        <div class="row">
          <input id="ssid-input" placeholder="Add another Home Wi-Fi SSID" style="flex:1">
          <button class="secondary" onclick="addSsidInput()">Add</button>
        </div>
      </section>

      <section class="card">
        <h2>2. Driver Phone (Bluetooth Auto-Lock)</h2>
        <div id="bt-devices" class="row" style="flex-direction:column;align-items:stretch"></div>
      </section>

      <section class="card">
        <h2>3. Fallback PIN (optional)</h2>
        <input id="setup-pin" type="password" inputmode="numeric" placeholder="Leave blank to keep existing or disable">
      </section>

      <section class="card">
        <h2>4. Klyro Server / Car Pass Link</h2>
        <div class="row">
          <input id="setup-server" placeholder="https://nexus.hzel.org" style="flex:1">
          <button class="secondary" onclick="startPairing()">Pair with Server</button>
        </div>
        <div id="pair-status" style="color:var(--accent);font-weight:700;display:none"></div>
      </section>

      <button onclick="saveSetup()">Save Setup</button>
    </div>
  </div>

  <div id="lock-overlay" class="overlay">
    <div style="font-size:1.5rem;font-weight:700">Klyro Car Locked</div>
    <div style="color:var(--muted);text-align:center">Connect paired phone via Bluetooth or enter PIN</div>
    <div id="pin-display" class="pin-display"></div>
    <div id="pin-err" style="color:var(--err);min-height:20px;font-size:0.95rem"></div>
    <div class="keypad">
      <button class="secondary" onclick="tapPin('1')">1</button>
      <button class="secondary" onclick="tapPin('2')">2</button>
      <button class="secondary" onclick="tapPin('3')">3</button>
      <button class="secondary" onclick="tapPin('4')">4</button>
      <button class="secondary" onclick="tapPin('5')">5</button>
      <button class="secondary" onclick="tapPin('6')">6</button>
      <button class="secondary" onclick="tapPin('7')">7</button>
      <button class="secondary" onclick="tapPin('8')">8</button>
      <button class="secondary" onclick="tapPin('9')">9</button>
      <button class="secondary" onclick="clearPin()">CLR</button>
      <button class="secondary" onclick="tapPin('0')">0</button>
      <button onclick="submitPin()">OK</button>
    </div>
  </div>

<script>
let pinBuf = "";
let setupState = { home_ssids: [], phone_mac: null, detected_ssid: null, configured: true };

function renderPin() { document.getElementById("pin-display").textContent = "•".repeat(pinBuf.length); }
function tapPin(d) { if (pinBuf.length < 8) { pinBuf += d; renderPin(); } }
function clearPin() { pinBuf = ""; document.getElementById("pin-err").textContent = ""; renderPin(); }
async function submitPin() {
  const res = await fetch("/api/unlock", {
    method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ pin: pinBuf })
  });
  if (res.ok) { clearPin(); refresh(); }
  else { document.getElementById("pin-err").textContent = "Invalid PIN"; pinBuf = ""; renderPin(); }
}
async function lockNow() { await fetch("/api/lock", { method: "POST" }); refresh(); }

function renderSsidChips() {
  const wrap = document.getElementById("ssid-chips");
  wrap.innerHTML = "";
  setupState.home_ssids.forEach((s, idx) => {
    const el = document.createElement("span");
    el.className = "chip";
    el.textContent = s;
    const rm = document.createElement("button");
    rm.className = "secondary";
    rm.textContent = "×";
    rm.onclick = () => { setupState.home_ssids.splice(idx, 1); renderSsidChips(); };
    el.appendChild(rm);
    wrap.appendChild(el);
  });
}
function addSsid(s) {
  const clean = (s || "").trim();
  if (clean && !setupState.home_ssids.includes(clean)) {
    setupState.home_ssids.push(clean);
    renderSsidChips();
  }
}
function useDetectedWifi() { addSsid(setupState.detected_ssid); }
function addSsidInput() {
  const inp = document.getElementById("ssid-input");
  addSsid(inp.value);
  inp.value = "";
}

function renderBtDevices(devices) {
  const wrap = document.getElementById("bt-devices");
  wrap.innerHTML = "";
  const noneBtn = document.createElement("button");
  noneBtn.className = "secondary" + (setupState.phone_mac === null ? " selected" : "");
  noneBtn.textContent = "No phone auto-lock";
  noneBtn.onclick = () => { setupState.phone_mac = null; renderBtDevices(devices); };
  wrap.appendChild(noneBtn);

  devices.forEach((d) => {
    const btn = document.createElement("button");
    btn.className = "secondary" + (setupState.phone_mac === d.mac ? " selected" : "");
    btn.textContent = `${d.name} (${d.mac})` + (d.connected ? " • Connected" : "");
    btn.onclick = () => { setupState.phone_mac = d.mac; renderBtDevices(devices); };
    wrap.appendChild(btn);
  });
}

async function openSetup() {
  const r = await fetch("/api/setup/discover");
  const d = await r.json();
  setupState.home_ssids = [...(d.config.home_ssids || [])];
  setupState.phone_mac = d.config.phone_mac || null;
  setupState.detected_ssid = d.current_wifi_ssid || null;
  setupState.configured = !!d.config.configured;

  const row = document.getElementById("detected-wifi-row");
  if (setupState.detected_ssid) {
    document.getElementById("detected-ssid").textContent = setupState.detected_ssid;
    row.style.display = "flex";
  } else {
    row.style.display = "none";
  }
  renderSsidChips();
  renderBtDevices(d.paired_devices || []);
  const srvInp = document.getElementById("setup-server");
  if (d.config.server_url && d.config.pass_id && d.config.pass_secret) {
    srvInp.value = `${d.config.server_url}/pass/${d.config.pass_id}?key=${d.config.pass_secret}`;
  } else {
    srvInp.value = d.config.server_url || "";
  }
  document.getElementById("setup-overlay").classList.add("active");
}
function closeSetup() { document.getElementById("setup-overlay").classList.remove("active"); }

let pairTimer = null;
async function startPairing() {
  const raw = document.getElementById("setup-server").value.trim().replace(/\/+$/, "");
  if (!raw) return;
  const st = document.getElementById("pair-status");
  st.style.display = "block";
  st.textContent = "Requesting pairing code…";
  const r = await fetch("/api/pair/start", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ server_url: raw }),
  });
  if (!r.ok) { st.textContent = "Failed to reach server"; return; }
  const d = await r.json();
  st.textContent = `Approve code ${d.code} in Klyro → Guest Passes…`;
  if (pairTimer) clearInterval(pairTimer);
  pairTimer = setInterval(async () => {
    const pr = await fetch(`/api/pair/poll?server_url=${encodeURIComponent(d.server_url)}&request_id=${encodeURIComponent(d.request_id)}`);
    if (!pr.ok) return;
    const pd = await pr.json();
    if (pd.status === "approved") {
      clearInterval(pairTimer); pairTimer = null;
      st.textContent = "Paired! Saving…";
      await saveSetup();
    } else if (pd.status === "denied" || pd.status === "expired") {
      clearInterval(pairTimer); pairTimer = null;
      st.textContent = `Pairing ${pd.status}.`;
    }
  }, 2000);
}

async function saveSetup() {
  const pin = document.getElementById("setup-pin").value.trim();
  const server_input = document.getElementById("setup-server").value.trim();
  await fetch("/api/setup", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      home_ssids: setupState.home_ssids,
      phone_mac: setupState.phone_mac,
      pin: pin || null,
      server_input: server_input || null,
    }),
  });
  document.getElementById("setup-pin").value = "";
  closeSetup();
  refresh();
}

async function wakeWorkload(id) {
  await fetch(`/api/workloads/${encodeURIComponent(id)}/wake`, { method: "POST" });
  refresh();
}

async function refresh() {
  try {
    const r = await fetch("/api/state");
    const s = await r.json();
    if (!s.configured && !document.getElementById("setup-overlay").classList.contains("active")) {
      openSetup();
    }
    const driver = document.getElementById("pill-driver");
    driver.textContent = s.presence.driver_present ? "Phone: Present" : "Phone: Away";
    driver.className = "pill " + (s.presence.driver_present ? "ok" : "err");

    const net = document.getElementById("pill-net");
    net.textContent = s.network_mode === "home_wifi" ? "Home Wi-Fi" : (s.network_mode === "bluetooth" ? "BT Tether" : "Offline");
    net.className = "pill " + (s.network_mode === "home_wifi" ? "ok" : (s.network_mode === "bluetooth" ? "warn" : "err"));

    const srv = document.getElementById("pill-srv");
    srv.textContent = !s.server_configured ? "Server: Not Linked" : (s.server_connected ? "Server: Connected" : "Server: Offline");
    srv.className = "pill " + (!s.server_configured ? "" : (s.server_connected ? "ok" : "warn"));

    const wWrap = document.getElementById("workloads-wrap");
    wWrap.innerHTML = "";
    (s.workloads || []).forEach((w) => {
      const card = document.createElement("section");
      card.className = "card";
      const h = document.createElement("h2");
      h.textContent = w.id;
      const st = document.createElement("div");
      st.className = "big";
      st.textContent = w.sleeping ? "Sleeping" : w.state;
      card.appendChild(h);
      card.appendChild(st);
      if (w.sleeping || w.state !== "running") {
        const btn = document.createElement("button");
        btn.textContent = "Wake";
        btn.onclick = () => wakeWorkload(w.id);
        card.appendChild(btn);
      }
      wWrap.appendChild(card);
    });

    document.getElementById("sync-status").textContent = s.allow_bulk_sync ? "Bulk Sync Ready" : (s.network_mode === "bluetooth" ? "Control Only (Metered)" : "Offline Mode");
    document.getElementById("sync-note").textContent = s.allow_bulk_sync ? "Home Wi-Fi detected — dashcam & media sync allowed." : "Bulk transfers paused over Bluetooth/offline.";

    document.getElementById("prox-status").textContent = s.presence.locked ? "Locked" : (s.presence.manual_pin_unlocked ? "PIN Unlocked" : "Auto-Unlocked");
    document.getElementById("prox-rssi").textContent = s.presence.rssi_dbm !== null ? ("Bluetooth RSSI: " + s.presence.rssi_dbm + " dBm") : "Bluetooth RSSI: —";

    document.getElementById("lock-overlay").classList.toggle("active", !!s.presence.locked && !!s.configured);
  } catch (e) {}
}
refresh();
setInterval(refresh, 2000);
</script>
</body>
</html>
"#;
