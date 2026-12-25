(() => {
  const M = window.__LOOM_REVIEW_MANIFEST__;
  delete window.__LOOM_REVIEW_MANIFEST__;
  if (!M || !M.send_token || !M.content_origin) return;

  const SEND_TOKEN = String(M.send_token);
  const CONTENT_ORIGIN = String(M.content_origin);
  const BIDI_ZW_RE = /[\u0000-\u0008\u000B\u000C\u000E-\u001F\u007F-\u009F\u00AD\u034F\u061C\u180E\u200B-\u200F\u202A-\u202E\u2060-\u2064\u2066-\u2069\uFEFF]|\uDB40[\uDC00-\uDC7F]/g;

  function sanitizeBidiAndZw(input) {
    let stripped = 0;
    const clean = String(input || "").replace(BIDI_ZW_RE, () => {
      stripped += 1;
      return "";
    });
    return { clean, stripped };
  }

  function escapeHtml(s) {
    return String(s).replace(/[&<>"']/g, (ch) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[ch]));
  }

  function isEditable(el) {
    if (!el || el.nodeType !== 1) return false;
    const tag = (el.tagName || "").toLowerCase();
    return tag === "input" || tag === "textarea" || tag === "select" || Boolean(el.isContentEditable);
  }

  function isEditableEvent(ev, doc) {
    if (ev && typeof ev.composedPath === "function") {
      for (const node of ev.composedPath()) {
        if (isEditable(node)) return true;
      }
    }
    let el = doc && doc.activeElement;
    while (el) {
      if (isEditable(el)) return true;
      el = el.shadowRoot ? el.shadowRoot.activeElement : null;
    }
    return false;
  }

  function newId(prefix) {
    if (window.crypto && crypto.randomUUID) return `${prefix}-${crypto.randomUUID().slice(0, 12)}`;
    return `${prefix}-${Math.random().toString(36).slice(2, 10)}${Date.now().toString(36)}`;
  }

  const STORAGE_KEY = `loom-review:v1:${M.storage_key || M.artifact_name}`;
  const BATCH_KEY = `${STORAGE_KEY}:pending-batch`;
  const DRAFT_KEY = `${STORAGE_KEY}:open-draft`;

  function loadComments() {
    try {
      const raw = sessionStorage.getItem(STORAGE_KEY);
      const parsed = raw ? JSON.parse(raw) : [];
      return Array.isArray(parsed) ? parsed : [];
    } catch {
      return [];
    }
  }

  function saveComments() {
    try {
      sessionStorage.setItem(STORAGE_KEY, JSON.stringify(comments));
    } catch {}
  }

  function loadOpenDraft() {
    try {
      const raw = sessionStorage.getItem(DRAFT_KEY);
      const parsed = raw ? JSON.parse(raw) : null;
      return parsed && typeof parsed === "object" && parsed.selector ? parsed : null;
    } catch {
      return null;
    }
  }

  function saveOpenDraft(draft, text) {
    try {
      if (!draft) {
        sessionStorage.removeItem(DRAFT_KEY);
      } else {
        sessionStorage.setItem(DRAFT_KEY, JSON.stringify({ ...draft, text: String(text || "") }));
      }
    } catch {}
  }

  function clearOpenDraft() {
    try {
      sessionStorage.removeItem(DRAFT_KEY);
    } catch {}
  }

  function getOrCreateBatchId() {
    try {
      let id = sessionStorage.getItem(BATCH_KEY);
      if (!id) {
        id = newId("batch");
        sessionStorage.setItem(BATCH_KEY, id);
      }
      return id;
    } catch {
      return newId("batch");
    }
  }

  function clearBatchId() {
    try {
      sessionStorage.removeItem(BATCH_KEY);
    } catch {}
  }

  let host = document.getElementById("loom-review-host");
  if (!host) {
    host = document.createElement("loom-review-host");
    host.id = "loom-review-host";
    document.body.appendChild(host);
  }
  const shadow = host.shadowRoot || host.attachShadow({ mode: "open" });

  let mode = "interact";
  let comments = loadComments();
  let drawerOpen = false;
  let versionMenuOpen = false;
  let activeDraft = null;
  let sending = false;
  let sentReceipt = null;
  let errorMsg = null;
  let lastSanitizedCount = 0;
  let detectedTheme = window.matchMedia && window.matchMedia("(prefers-color-scheme: light)").matches ? "light" : "dark";
  const pinCoords = new Map();

  const versions = Array.isArray(M.versions) ? M.versions : [];
  const activeVersion = Number(M.active_version || (versions.length ? versions[versions.length - 1].version : 1));
  const compareMode = Boolean(M.compare_mode);
  const compareLeft = Number(M.compare_left || (versions.length >= 2 ? versions[versions.length - 2].version : activeVersion));
  const compareRight = Number(M.compare_right || (versions.length ? versions[versions.length - 1].version : activeVersion));

  function buildVersionMenuHtml() {
    if (!versions.length) return "";
    const latest = versions[versions.length - 1].version;
    const rows = versions.slice().reverse().map((v) => {
      const tag = v.version === latest ? " (latest)" : "";
      const sub = v.added_label || (v.sha_short ? v.sha_short : "");
      return `<button class="v-opt" data-ver="${v.version}" type="button"><span>v${v.version} \u00b7 Turn ${v.turn}${tag}</span><span class="v-sub">${escapeHtml(sub)}</span></button>`;
    });
    if (versions.length >= 2) {
      const prev = versions[versions.length - 2].version;
      rows.push(`<div class="v-sep"></div>`);
      rows.push(`<button class="v-opt" data-ver="compare" type="button"><span>Compare v${prev} \u2194 v${latest}</span><span class="v-sub">Split</span></button>`);
    }
    return rows.join("");
  }

  shadow.innerHTML = `
    <style>
      :host {
        all: initial;
        position: fixed;
        inset: 0;
        pointer-events: none;
        z-index: 2147483647;
        font-family: -apple-system, BlinkMacSystemFont, "SF Pro Text", "Inter", system-ui, sans-serif;
        --bg: #222126;
        --bg-elev: #292732;
        --bg-hover: #312f3b;
        --ink: #eceae6;
        --muted: #a8a5a0;
        --faint: #8c8984;
        --border: rgba(236, 234, 230, 0.14);
        --border-soft: rgba(236, 234, 230, 0.08);
        --indigo: #849eff;
        --indigo-tint: rgba(132, 158, 255, 0.18);
        --contrast-bg: #bed0ff;
        --contrast-ink: #181a4a;
        --amber: #f0bd52;
        --amber-tint: rgba(240, 189, 82, 0.16);
        --green: #6ad496;
        --green-tint: rgba(106, 212, 150, 0.16);
        --red: #ff8e92;
        --red-tint: rgba(255, 142, 146, 0.16);
        --shadow: 0 10px 30px rgba(0, 0, 0, 0.42), 0 0 0 1px var(--border);
        --mono: ui-monospace, "SF Mono", Menlo, monospace;
      }
      :host([data-theme="light"]) {
        --bg: #ffffff;
        --bg-elev: #f7f5f0;
        --bg-hover: #ece9e2;
        --ink: #232220;
        --muted: #5c5953;
        --faint: #726f68;
        --border: rgba(35, 34, 32, 0.14);
        --border-soft: rgba(35, 34, 32, 0.08);
        --indigo: #2c45dc;
        --indigo-tint: rgba(44, 69, 220, 0.11);
        --contrast-bg: #1e2d8a;
        --contrast-ink: #ffffff;
        --amber: #8d5200;
        --amber-tint: rgba(141, 82, 0, 0.12);
        --green: #126a3d;
        --green-tint: rgba(18, 106, 61, 0.12);
        --red: #a62b33;
        --red-tint: rgba(166, 43, 51, 0.12);
        --shadow: 0 8px 26px rgba(35, 34, 32, 0.14), 0 0 0 1px var(--border);
      }
      * { box-sizing: border-box; }
      .hover-box {
        position: fixed;
        pointer-events: none;
        border: 1.5px solid var(--indigo);
        background: var(--indigo-tint);
        border-radius: 6px;
        transition: opacity 90ms ease-out;
        opacity: 0;
      }
      .hover-tag {
        position: absolute;
        top: -20px;
        left: -1px;
        background: var(--indigo);
        color: #ffffff;
        font-family: var(--mono);
        font-size: 10.5px;
        padding: 1px 6px;
        border-radius: 4px;
        white-space: nowrap;
      }
      .pins-layer { position: fixed; inset: 0; pointer-events: none; }
      .pin {
        position: fixed;
        width: 24px;
        height: 24px;
        border-radius: 999px;
        background: var(--contrast-bg);
        color: var(--contrast-ink);
        font-family: var(--mono);
        font-size: 11px;
        font-weight: 700;
        display: grid;
        place-items: center;
        box-shadow: 0 3px 10px rgba(0, 0, 0, 0.3);
        transform: translate(-50%, -50%);
        pointer-events: auto;
        cursor: pointer;
        border: 2px solid var(--bg);
        font-variant-numeric: tabular-nums;
      }
      .pin.sent { background: var(--green); color: #0e1e15; }
      .popover {
        position: fixed;
        width: 310px;
        background: var(--bg);
        color: var(--ink);
        border-radius: 12px;
        box-shadow: var(--shadow);
        padding: 12px;
        pointer-events: auto;
        display: none;
        transform-origin: top left;
        animation: popIn 140ms cubic-bezier(0.23, 1, 0.32, 1);
      }
      .popover.open { display: block; }
      @keyframes popIn {
        from { opacity: 0; transform: scale(0.95); }
        to { opacity: 1; transform: scale(1); }
      }
      .pop-head { display: flex; align-items: center; justify-content: space-between; gap: 6px; margin-bottom: 8px; }
      .pop-target { font-family: var(--mono); font-size: 11px; color: var(--indigo); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
      .pop-theme-chip {
        font-family: var(--mono);
        font-size: 10.5px;
        padding: 1px 6px;
        border-radius: 999px;
        background: var(--bg-elev);
        color: var(--muted);
        border: 1px solid var(--border-soft);
        flex-shrink: 0;
      }
      .pop-quote {
        font-size: 11.5px;
        color: var(--muted);
        background: var(--bg-elev);
        border-radius: 6px;
        padding: 5px 8px;
        margin-bottom: 8px;
        border-left: 2px solid var(--indigo);
        display: none;
      }
      .pop-quote.has { display: block; }
      .pop-textarea {
        width: 100%;
        min-height: 68px;
        resize: vertical;
        background: var(--bg-elev);
        color: var(--ink);
        border: 1px solid var(--border);
        border-radius: 8px;
        padding: 8px 9px;
        font-family: inherit;
        font-size: 12.5px;
        line-height: 1.45;
        outline: none;
      }
      .pop-textarea:focus { border-color: var(--indigo); }
      .pop-foot { display: flex; align-items: center; justify-content: space-between; margin-top: 8px; gap: 8px; }
      .pop-hint { font-size: 11px; color: var(--faint); }
      .drawer {
        position: fixed;
        bottom: 66px;
        left: 50%;
        transform: translateX(-50%);
        width: min(460px, calc(100vw - 24px));
        max-height: 300px;
        overflow-y: auto;
        background: var(--bg);
        color: var(--ink);
        border-radius: 12px;
        box-shadow: var(--shadow);
        padding: 12px;
        pointer-events: auto;
        display: none;
      }
      .drawer.open { display: block; }
      .drawer-head { display: flex; align-items: center; justify-content: space-between; font-size: 12px; font-weight: 600; margin-bottom: 8px; color: var(--muted); gap: 8px; }
      .c-item { background: var(--bg-elev); border: 1px solid var(--border-soft); border-radius: 8px; padding: 8px 10px; margin-bottom: 6px; font-size: 12.5px; }
      .c-item-top { display: flex; align-items: center; justify-content: space-between; gap: 8px; margin-bottom: 4px; }
      .c-meta { font-family: var(--mono); font-size: 10.5px; color: var(--muted); }
      .c-del { appearance: none; background: transparent; border: none; color: var(--faint); cursor: pointer; font-size: 12px; padding: 2px 5px; border-radius: 4px; }
      .c-del:hover { color: var(--red); background: var(--bg-hover); }
      .v-menu {
        position: fixed;
        bottom: 66px;
        left: 50%;
        transform: translateX(-50%);
        width: 260px;
        max-height: 320px;
        overflow-y: auto;
        background: var(--bg);
        color: var(--ink);
        border-radius: 10px;
        box-shadow: var(--shadow);
        padding: 6px;
        pointer-events: auto;
        display: none;
      }
      .v-menu.open { display: block; }
      .v-sep { height: 1px; background: var(--border-soft); margin: 4px 0; }
      .v-opt {
        width: 100%;
        appearance: none;
        background: transparent;
        border: none;
        color: var(--ink);
        text-align: left;
        padding: 7px 9px;
        border-radius: 7px;
        font-size: 12.5px;
        cursor: pointer;
        display: flex;
        align-items: center;
        justify-content: space-between;
        font-family: inherit;
        gap: 8px;
      }
      .v-opt:hover { background: var(--bg-hover); }
      .v-opt.active { background: var(--indigo-tint); color: var(--indigo); font-weight: 600; }
      .v-sub { font-family: var(--mono); font-size: 10.5px; color: var(--faint); }
      .bar {
        position: fixed;
        bottom: 16px;
        left: 50%;
        transform: translateX(-50%);
        height: 42px;
        padding: 0 6px;
        background: var(--bg);
        color: var(--ink);
        border-radius: 999px;
        box-shadow: var(--shadow);
        display: flex;
        align-items: center;
        gap: 4px;
        pointer-events: auto;
        max-width: calc(100vw - 20px);
        white-space: nowrap;
      }
      .sep { width: 1px; height: 18px; background: var(--border); margin: 0 2px; }
      .seg { display: flex; align-items: center; background: var(--bg-elev); border-radius: 999px; padding: 2px; gap: 2px; }
      .btn {
        appearance: none;
        border: 1px solid transparent;
        background: transparent;
        color: var(--muted);
        height: 30px;
        padding: 0 10px;
        border-radius: 999px;
        font-family: inherit;
        font-size: 12.5px;
        font-weight: 500;
        cursor: pointer;
        display: inline-flex;
        align-items: center;
        gap: 6px;
        transition: background 110ms ease-out, color 110ms ease-out, transform 110ms ease-out;
        font-variant-numeric: tabular-nums;
      }
      .btn:hover { background: var(--bg-hover); color: var(--ink); }
      .btn:active { transform: scale(0.97); }
      .btn.seg-active { background: var(--bg); color: var(--ink); border-color: var(--border); }
      .btn.seg-annotate { background: var(--indigo-tint); color: var(--indigo); border-color: var(--indigo); }
      .btn.outline { border-color: var(--border); color: var(--ink); }
      .btn.contrast { background: var(--contrast-bg); color: var(--contrast-ink); font-weight: 600; }
      .btn.contrast:hover { opacity: 0.92; background: var(--contrast-bg); color: var(--contrast-ink); }
      .btn:disabled { opacity: 0.48; cursor: not-allowed; transform: none; }
      .pill-amber { font-family: var(--mono); font-size: 11px; padding: 2px 7px; border-radius: 999px; background: var(--amber-tint); color: var(--amber); }
      .pill-green { font-size: 12px; font-weight: 500; padding: 3px 10px; border-radius: 999px; background: var(--green-tint); color: var(--green); }
      .pill-red { font-size: 12px; font-weight: 500; padding: 3px 10px; border-radius: 999px; background: var(--red-tint); color: var(--red); }
      .kbd-inline { font-family: var(--mono); font-size: 10px; opacity: 0.75; padding: 0 4px; border-radius: 3px; border: 1px solid currentColor; }
      @media (prefers-reduced-motion: reduce) {
        .popover, .btn, .hover-box { animation: none; transition: none; }
      }
    </style>

    <div class="hover-box" id="hover-box"><span class="hover-tag" id="hover-tag"></span></div>
    <div class="pins-layer" id="pins-layer"></div>

    <div class="popover" id="popover" role="dialog" aria-label="Add review comment">
      <div class="pop-head">
        <span class="pop-target" id="pop-target"></span>
        <span class="pop-theme-chip" id="pop-theme"></span>
      </div>
      <div class="pop-quote" id="pop-quote"></div>
      <textarea class="pop-textarea" id="pop-input" placeholder="What should change here? (\u2318Enter to pin)"></textarea>
      <div class="pop-foot">
        <span class="pop-hint">Esc cancels \u00b7 Bidi sanitized</span>
        <div style="display:flex;gap:6px;">
          <button class="btn outline" id="pop-cancel" type="button">Cancel</button>
          <button class="btn contrast" id="pop-save" type="button">Pin</button>
        </div>
      </div>
    </div>

    <div class="drawer" id="drawer" role="region" aria-label="Pinned comments">
      <div class="drawer-head">
        <span id="drawer-title">Pinned comments</span>
        <button class="btn" id="drawer-close" type="button" style="height:22px;padding:0 7px;">Close</button>
      </div>
      <div id="drawer-body"></div>
    </div>

    <div class="v-menu" id="v-menu" role="menu" aria-label="Artifact versions">${buildVersionMenuHtml()}</div>

    <div class="bar" id="bar" role="toolbar" aria-label="Loom HTML review bar">
      <div class="seg" role="group" aria-label="Review mode">
        <button class="btn seg-active" id="mode-interact" type="button">Interact</button>
        <button class="btn" id="mode-annotate" type="button">Annotate <span class="kbd-inline">Esc</span></button>
      </div>
      <span class="sep"></span>
      <button class="btn" id="btn-version" type="button" title="Switch turn-versioned HTML snapshots">v${activeVersion} \u25be</button>
      <button class="btn" id="btn-comments" type="button" title="Review pinned comments">0 pins</button>
      <span class="pill-amber" id="sanitized-badge" style="display:none;"></span>
      <span class="sep"></span>
      <button class="btn outline" id="btn-send" type="button" disabled>Send to thread</button>
      <span class="pill-green" id="sent-pill" style="display:none;"></span>
      <span class="pill-red" id="err-pill" style="display:none;"></span>
    </div>
  `;

  const $ = (id) => shadow.getElementById(id);
  const hoverBox = $("hover-box");
  const hoverTag = $("hover-tag");
  const pinsLayer = $("pins-layer");
  const popover = $("popover");
  const popTarget = $("pop-target");
  const popTheme = $("pop-theme");
  const popQuote = $("pop-quote");
  const popInput = $("pop-input");
  const drawer = $("drawer");
  const drawerBody = $("drawer-body");
  const drawerTitle = $("drawer-title");
  const vMenu = $("v-menu");
  const btnInteract = $("mode-interact");
  const btnAnnotate = $("mode-annotate");
  const btnVersion = $("btn-version");
  const btnComments = $("btn-comments");
  const btnSend = $("btn-send");
  const sanitizedBadge = $("sanitized-badge");
  const sentPill = $("sent-pill");
  const errPill = $("err-pill");

  function frames() {
    return Array.from(document.querySelectorAll("iframe[data-artifact-version]"));
  }

  function frameForSource(win) {
    return frames().find((f) => f.contentWindow === win) || null;
  }

  function syncFrames() {
    for (const f of frames()) {
      const ver = Number(f.getAttribute("data-artifact-version") || activeVersion);
      const pins = comments.filter((c) => c.version === ver).map((c) => ({ id: c.id, selector: c.selector, relX: c.relX, relY: c.relY }));
      try {
        if (f.contentWindow) {
          f.contentWindow.postMessage({ type: "loom:mode", mode }, CONTENT_ORIGIN);
          f.contentWindow.postMessage({ type: "loom:query_pins", pins }, CONTENT_ORIGIN);
        }
      } catch {}
    }
  }

  function syncTheme() {
    host.setAttribute("data-theme", detectedTheme);
  }

  function unsentComments() {
    return comments.filter((c) => !c.sent);
  }

  function shortTitle() {
    const t = String(M.thread_title || "thread");
    return t.length > 26 ? t.slice(0, 26) + "\u2026" : t;
  }

  function renderBarState() {
    syncTheme();
    btnInteract.className = mode === "interact" ? "btn seg-active" : "btn";
    btnAnnotate.className = mode === "annotate" ? "btn seg-annotate" : "btn";

    if (versions.length <= 1) {
      btnVersion.textContent = `v${activeVersion}`;
      btnVersion.disabled = true;
    } else {
      btnVersion.disabled = false;
      btnVersion.textContent = compareMode ? `v${compareLeft} \u2194 v${compareRight} \u25be` : `v${activeVersion} \u25be`;
    }
    shadow.querySelectorAll(".v-opt").forEach((opt) => {
      const val = opt.getAttribute("data-ver");
      const isActive = compareMode ? val === "compare" : Number(val) === activeVersion;
      opt.classList.toggle("active", isActive);
    });

    const unsent = unsentComments();
    const total = comments.length;
    btnComments.textContent = `${total} ${total === 1 ? "pin" : "pins"}`;

    if (lastSanitizedCount > 0) {
      sanitizedBadge.style.display = "inline-block";
      sanitizedBadge.textContent = `Sanitized ${lastSanitizedCount} invisible`;
    } else {
      sanitizedBadge.style.display = "none";
    }

    if (errorMsg) {
      errPill.style.display = "inline-block";
      errPill.textContent = errorMsg;
    } else {
      errPill.style.display = "none";
    }

    if (sending) {
      btnSend.disabled = true;
      btnSend.className = "btn contrast";
      btnSend.textContent = "Sending\u2026";
      sentPill.style.display = "none";
    } else if (unsent.length > 0) {
      btnSend.disabled = false;
      btnSend.className = "btn contrast";
      btnSend.textContent = `Send ${unsent.length} ${unsent.length === 1 ? "comment" : "comments"} to thread`;
      sentPill.style.display = "none";
    } else {
      btnSend.disabled = true;
      btnSend.className = "btn outline";
      btnSend.textContent = "Send to thread";
      if (sentReceipt) {
        sentPill.style.display = "inline-block";
        sentPill.textContent = sentReceipt;
      } else {
        sentPill.style.display = "none";
      }
    }

    drawer.classList.toggle("open", drawerOpen);
    vMenu.classList.toggle("open", versionMenuOpen);
    renderDrawer();
    syncFrames();
    renderPins();
  }

  function renderDrawer() {
    drawerTitle.textContent = `Pinned comments (${comments.length}) \u00b7 ${M.thread_title}`;
    if (!comments.length) {
      drawerBody.innerHTML = `<div style="font-size:12px;color:var(--faint);padding:6px 2px;">No pins yet. Switch to Annotate and click any element or highlight text.</div>`;
      return;
    }
    drawerBody.innerHTML = comments.map((c, idx) => `
      <div class="c-item">
        <div class="c-item-top">
          <span class="c-meta">#${idx + 1} \u00b7 v${c.version} \u00b7 ${escapeHtml(c.theme)} \u00b7 ${escapeHtml(c.selector)}${c.sent ? " \u00b7 Sent" : ""}</span>
          <button class="c-del" data-del="${escapeHtml(c.id)}" type="button" title="Remove comment">\u2715</button>
        </div>
        ${c.quote ? `<div style="font-size:11.5px;color:var(--muted);margin-bottom:4px;">\u201c${escapeHtml(c.quote)}\u201d</div>` : ""}
        <div>${escapeHtml(c.note)}</div>
      </div>
    `).join("");

    drawerBody.querySelectorAll("[data-del]").forEach((b) => {
      b.addEventListener("click", () => {
        const id = b.getAttribute("data-del");
        comments = comments.filter((c) => c.id !== id);
        pinCoords.delete(id);
        clearBatchId();
        saveComments();
        renderBarState();
      });
    });
  }

  function renderPins() {
    pinsLayer.innerHTML = "";
    comments.forEach((c, idx) => {
      if (!compareMode && c.version !== activeVersion) return;
      const pos = pinCoords.get(c.id) || { left: c.x, top: c.y };
      if (!pos || typeof pos.left !== "number" || typeof pos.top !== "number") return;
      const pin = document.createElement("button");
      pin.type = "button";
      pin.className = "pin" + (c.sent ? " sent" : "");
      pin.textContent = String(idx + 1);
      pin.style.left = `${pos.left}px`;
      pin.style.top = `${pos.top}px`;
      pin.title = `#${idx + 1} (${c.theme}, v${c.version}): ${c.note}`;
      pin.addEventListener("click", (ev) => {
        ev.stopPropagation();
        drawerOpen = true;
        versionMenuOpen = false;
        renderBarState();
      });
      pinsLayer.appendChild(pin);
    });
  }

  function setMode(next) {
    mode = next;
    if (mode === "interact") {
      hoverBox.style.opacity = "0";
      closePopover();
    }
    renderBarState();
  }

  function openPopover(draft, initialText) {
    activeDraft = draft;
    hoverBox.style.opacity = "0";
    popTarget.textContent = `${draft.selector} \u00b7 v${draft.version}`;
    popTheme.textContent = `theme: ${draft.theme}`;
    if (draft.quote) {
      popQuote.textContent = `\u201c${draft.quote}\u201d`;
      popQuote.classList.add("has");
    } else {
      popQuote.classList.remove("has");
    }
    popInput.value = typeof initialText === "string" ? initialText : "";
    saveOpenDraft(activeDraft, popInput.value);
    const left = Math.min(window.innerWidth - 326, Math.max(12, draft.x + 10));
    const top = Math.min(window.innerHeight - 230, Math.max(12, draft.y + 10));
    popover.style.left = `${left}px`;
    popover.style.top = `${top}px`;
    popover.classList.add("open");
    setTimeout(() => popInput.focus(), 10);
  }

  function closePopover() {
    activeDraft = null;
    clearOpenDraft();
    popover.classList.remove("open");
  }

  function unwindOneLayer() {
    if (activeDraft) {
      closePopover();
    } else if (drawerOpen || versionMenuOpen) {
      drawerOpen = false;
      versionMenuOpen = false;
      renderBarState();
    } else if (mode === "annotate") {
      setMode("interact");
    }
  }

  function saveDraftComment() {
    if (!activeDraft) return;
    const rawNote = popInput.value.trim();
    if (!rawNote) return;
    const noteSan = sanitizeBidiAndZw(rawNote);
    const quoteSan = sanitizeBidiAndZw(activeDraft.quote || "");
    const labelSan = sanitizeBidiAndZw(activeDraft.label || "");
    const totalStripped = noteSan.stripped + quoteSan.stripped + labelSan.stripped;
    if (totalStripped > 0) lastSanitizedCount += totalStripped;

    comments.push({
      id: newId("c"),
      selector: activeDraft.selector,
      label: labelSan.clean,
      quote: quoteSan.clean,
      note: noteSan.clean,
      theme: activeDraft.theme,
      version: activeDraft.version,
      viewport: `${window.innerWidth}x${window.innerHeight}`,
      x: activeDraft.x,
      y: activeDraft.y,
      relX: activeDraft.relX,
      relY: activeDraft.relY,
      sent: false,
    });
    clearBatchId();
    errorMsg = null;
    saveComments();
    closePopover();
    renderBarState();
  }

  async function sendCommentsToThread() {
    const unsent = unsentComments();
    if (!unsent.length || sending) return;
    sending = true;
    errorMsg = null;
    renderBarState();

    const batchId = getOrCreateBatchId();
    const payload = {
      batch_id: batchId,
      comments: unsent.map((c) => ({
        selector: c.selector,
        label: c.label || "",
        quote: c.quote || "",
        note: c.note,
        theme: c.theme || detectedTheme,
        version: Number(c.version || activeVersion),
        viewport: c.viewport || `${window.innerWidth}x${window.innerHeight}`,
      })),
    };

    try {
      const resp = await fetch(`/r/${encodeURIComponent(SEND_TOKEN)}/send`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          "X-Loom-Token": SEND_TOKEN,
        },
        body: JSON.stringify(payload),
      });
      const data = await resp.json().catch(() => ({}));
      if (!resp.ok || !data.ok) {
        errorMsg = data.error || `Send failed (${resp.status})`;
      } else {
        if (typeof data.sanitized === "number" && data.sanitized > 0) {
          lastSanitizedCount += data.sanitized;
        }
        unsent.forEach((c) => { c.sent = true; });
        clearBatchId();
        saveComments();
        sentReceipt = `Queued ${unsent.length} for "${shortTitle()}"`;
        drawerOpen = false;
      }
    } catch {
      errorMsg = "Loom review server unreachable";
    } finally {
      sending = false;
      renderBarState();
    }
  }

  window.addEventListener("message", (ev) => {
    if (ev.origin !== CONTENT_ORIGIN) return;
    const frame = frameForSource(ev.source);
    if (!frame) return;
    const d = ev.data;
    if (!d || typeof d !== "object") return;
    const fr = frame.getBoundingClientRect();
    const paneVer = Number(frame.getAttribute("data-artifact-version") || activeVersion);

    if (d.type === "loom:theme" && (d.theme === "light" || d.theme === "dark")) {
      detectedTheme = d.theme;
      syncTheme();
    } else if (d.type === "loom:hover") {
      if (mode !== "annotate" || activeDraft || !d.rect) {
        hoverBox.style.opacity = "0";
        return;
      }
      hoverBox.style.left = `${fr.left + Number(d.rect.left || 0)}px`;
      hoverBox.style.top = `${fr.top + Number(d.rect.top || 0)}px`;
      hoverBox.style.width = `${Number(d.rect.width || 0)}px`;
      hoverBox.style.height = `${Number(d.rect.height || 0)}px`;
      hoverTag.textContent = sanitizeBidiAndZw(d.selector || "").clean;
      hoverBox.style.opacity = "1";
    } else if (d.type === "loom:click") {
      if (mode !== "annotate") return;
      openPopover({
        selector: sanitizeBidiAndZw(d.selector || "body").clean,
        label: sanitizeBidiAndZw(d.label || "").clean,
        quote: sanitizeBidiAndZw(d.quote || "").clean.slice(0, 180),
        theme: d.theme === "light" || d.theme === "dark" ? d.theme : detectedTheme,
        version: paneVer,
        x: fr.left + Number(d.clientX || 0),
        y: fr.top + Number(d.clientY || 0),
        relX: Number(d.relX ?? 0.5),
        relY: Number(d.relY ?? 0.5),
      });
    } else if (d.type === "loom:pin_positions" && Array.isArray(d.positions)) {
      for (const p of d.positions) {
        pinCoords.set(p.id, { left: fr.left + Number(p.left || 0), top: fr.top + Number(p.top || 0) });
      }
      renderPins();
    } else if (d.type === "loom:key") {
      if (d.key === "Escape") {
        unwindOneLayer();
      } else if (d.key === "a" && !activeDraft) {
        setMode(mode === "annotate" ? "interact" : "annotate");
      }
    }
  });

  btnInteract.addEventListener("click", () => setMode("interact"));
  btnAnnotate.addEventListener("click", () => setMode(mode === "annotate" ? "interact" : "annotate"));
  btnComments.addEventListener("click", () => {
    drawerOpen = !drawerOpen;
    versionMenuOpen = false;
    renderBarState();
  });
  $("drawer-close").addEventListener("click", () => {
    drawerOpen = false;
    renderBarState();
  });
  btnVersion.addEventListener("click", () => {
    if (versions.length <= 1) return;
    versionMenuOpen = !versionMenuOpen;
    drawerOpen = false;
    renderBarState();
  });
  shadow.querySelectorAll(".v-opt").forEach((opt) => {
    opt.addEventListener("click", () => {
      const val = opt.getAttribute("data-ver");
      versionMenuOpen = false;
      saveComments();
      if (activeDraft) saveOpenDraft(activeDraft, popInput.value);
      if (val === "compare") {
        const latest = versions[versions.length - 1].version;
        const prev = versions[versions.length - 2].version;
        window.location.href = `/r/${encodeURIComponent(M.view_token)}/compare?left=${prev}&right=${latest}`;
      } else {
        const target = versions.find((v) => String(v.version) === String(val));
        if (target && target.url) {
          window.location.href = target.url;
        }
      }
    });
  });
  btnSend.addEventListener("click", sendCommentsToThread);
  $("pop-cancel").addEventListener("click", closePopover);
  $("pop-save").addEventListener("click", saveDraftComment);
  popInput.addEventListener("input", () => {
    if (activeDraft) saveOpenDraft(activeDraft, popInput.value);
  });
  popInput.addEventListener("keydown", (ev) => {
    if ((ev.metaKey || ev.ctrlKey) && ev.key === "Enter") {
      ev.preventDefault();
      ev.stopPropagation();
      saveDraftComment();
    } else if (ev.key === "Escape") {
      ev.preventDefault();
      ev.stopPropagation();
      closePopover();
    }
  });

  document.addEventListener("keydown", (ev) => {
    if (ev.defaultPrevented) return;
    if (ev.key === "Escape") {
      ev.preventDefault();
      unwindOneLayer();
      return;
    }
    if (ev.metaKey || ev.ctrlKey || ev.altKey) return;
    if (isEditableEvent(ev, document)) return;
    if (ev.key && ev.key.toLowerCase() === "a") {
      setMode(mode === "annotate" ? "interact" : "annotate");
    }
  });

  window.addEventListener("resize", syncFrames, { passive: true });
  for (const f of frames()) {
    f.addEventListener("load", syncFrames);
  }
  const restoredDraft = loadOpenDraft();
  if (restoredDraft) {
    const { text, ...draftMeta } = restoredDraft;
    openPopover(draftMeta, text);
  }
  renderBarState();
})();
