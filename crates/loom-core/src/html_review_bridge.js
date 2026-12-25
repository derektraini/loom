(() => {
  const CFG = window.__LOOM_BRIDGE_CFG__;
  delete window.__LOOM_BRIDGE_CFG__;
  if (!CFG || !CFG.bar_origin || window.parent === window) return;

  const BAR_ORIGIN = String(CFG.bar_origin);
  const VERSION = Number(CFG.version || 1);
  let mode = "interact";
  let trackedPins = [];

  function post(msg) {
    try { window.parent.postMessage(msg, BAR_ORIGIN); } catch {}
  }

  function detectTheme() {
    const root = document.documentElement;
    if (root) {
      const dt = (root.getAttribute("data-theme") || "").toLowerCase();
      if (dt === "light" || dt === "dark") return dt;
      if (root.classList.contains("light")) return "light";
      if (root.classList.contains("dark")) return "dark";
    }
    return window.matchMedia && window.matchMedia("(prefers-color-scheme: light)").matches ? "light" : "dark";
  }

  function cssIdent(s) {
    if (window.CSS && typeof window.CSS.escape === "function") return window.CSS.escape(s);
    return String(s).replace(/([^a-zA-Z0-9_-])/g, "\\$1");
  }

  function computeSelector(el) {
    if (!el || el.nodeType !== 1) return "body";
    const tag = el.tagName.toLowerCase();
    if (el.id) return `${tag}#${cssIdent(el.id)}`;
    const parts = [];
    let cur = el;
    while (cur && cur.nodeType === 1 && cur !== document.body && cur !== document.documentElement) {
      const t = cur.tagName.toLowerCase();
      if (cur.id) {
        parts.unshift(`${t}#${cssIdent(cur.id)}`);
        break;
      }
      const cls = Array.from(cur.classList || []).slice(0, 2).map(cssIdent).join(".");
      let seg = cls ? `${t}.${cls}` : t;
      const parent = cur.parentElement;
      if (parent) {
        const sameTag = Array.from(parent.children || []).filter((c) => c.tagName === cur.tagName);
        if (sameTag.length > 1) {
          seg += `:nth-of-type(${sameTag.indexOf(cur) + 1})`;
        }
      }
      parts.unshift(seg);
      const candidate = parts.join(" > ");
      try {
        if (document.querySelectorAll && document.querySelectorAll(candidate).length === 1) {
          return candidate;
        }
      } catch {}
      cur = parent;
    }
    return parts.length ? parts.join(" > ") : tag;
  }

  function shortLabel(el) {
    if (!el) return "element";
    const text = (el.innerText || el.textContent || "").trim().replace(/\s+/g, " ");
    return text.length > 48 ? text.slice(0, 48) + "\u2026" : text || computeSelector(el);
  }

  function isEditable(el) {
    if (!el || el.nodeType !== 1) return false;
    const tag = (el.tagName || "").toLowerCase();
    return tag === "input" || tag === "textarea" || tag === "select" || Boolean(el.isContentEditable);
  }

  function isEditableEvent(ev) {
    if (ev && typeof ev.composedPath === "function") {
      for (const node of ev.composedPath()) {
        if (isEditable(node)) return true;
      }
    }
    let el = document.activeElement;
    while (el) {
      if (isEditable(el)) return true;
      el = el.shadowRoot ? el.shadowRoot.activeElement : null;
    }
    return false;
  }

  function reportPins() {
    if (!trackedPins.length) return;
    const positions = [];
    for (const p of trackedPins) {
      let target = null;
      try { target = document.querySelector(p.selector); } catch {}
      if (!target) continue;
      const r = target.getBoundingClientRect();
      positions.push({
        id: p.id,
        left: r.left + Math.min(r.width - 14, Math.max(14, (p.relX || 0.5) * r.width)),
        top: r.top + Math.min(r.height - 14, Math.max(14, (p.relY || 0.5) * r.height)),
      });
    }
    post({ type: "loom:pin_positions", version: VERSION, positions });
  }

  window.addEventListener("message", (ev) => {
    if (ev.origin !== BAR_ORIGIN || ev.source !== window.parent) return;
    const d = ev.data;
    if (!d || typeof d !== "object") return;
    if (d.type === "loom:mode") {
      mode = d.mode === "annotate" ? "annotate" : "interact";
      if (document.body) document.body.style.cursor = mode === "annotate" ? "crosshair" : "";
    } else if (d.type === "loom:query_pins" && Array.isArray(d.pins)) {
      trackedPins = d.pins;
      reportPins();
    }
  });

  document.addEventListener("mousemove", (ev) => {
    if (mode !== "annotate") return;
    const target = ev.target;
    if (!target || target === document.body || target === document.documentElement) {
      post({ type: "loom:hover", version: VERSION, rect: null });
      return;
    }
    const r = target.getBoundingClientRect();
    post({
      type: "loom:hover",
      version: VERSION,
      selector: computeSelector(target),
      rect: { left: r.left, top: r.top, width: r.width, height: r.height },
    });
  }, true);

  document.addEventListener("click", (ev) => {
    if (mode !== "annotate") return;
    const target = ev.target;
    if (!target || target === document.body || target === document.documentElement) return;
    ev.preventDefault();
    ev.stopPropagation();
    const rect = target.getBoundingClientRect();
    const sel = window.getSelection ? window.getSelection().toString().trim() : "";
    post({
      type: "loom:click",
      version: VERSION,
      selector: computeSelector(target),
      label: shortLabel(target),
      quote: sel.slice(0, 180),
      theme: detectTheme(),
      clientX: ev.clientX,
      clientY: ev.clientY,
      relX: rect.width > 0 ? (ev.clientX - rect.left) / rect.width : 0.5,
      relY: rect.height > 0 ? (ev.clientY - rect.top) / rect.height : 0.5,
    });
  }, true);

  document.addEventListener("keydown", (ev) => {
    if (ev.defaultPrevented) return;
    if (ev.key === "Escape") {
      post({ type: "loom:key", key: "Escape" });
      return;
    }
    if (ev.metaKey || ev.ctrlKey || ev.altKey) return;
    if (isEditableEvent(ev)) return;
    if (ev.key && ev.key.toLowerCase() === "a") {
      post({ type: "loom:key", key: "a" });
    }
  });

  window.addEventListener("scroll", reportPins, { passive: true });
  window.addEventListener("resize", reportPins, { passive: true });

  const emitTheme = () => post({ type: "loom:theme", version: VERSION, theme: detectTheme() });
  if (window.MutationObserver && document.documentElement) {
    new MutationObserver(emitTheme).observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["data-theme", "class"],
    });
  }
  if (window.matchMedia) {
    const mq = window.matchMedia("(prefers-color-scheme: light)");
    if (mq.addEventListener) mq.addEventListener("change", emitTheme);
  }
  emitTheme();
})();
