/* Loom pre-Rust HTML prototype feedback helper (~60 LOC, zero deps, offline). */
(() => {
  const OUTCOMES = ["Keep going", "I can't say why", "Try something different", "Build this"];
  const canvas = document.querySelector("[data-proto-canvas]") || document.body;
  const pins = [];
  let outcome = "", pinMode = false, pending = null;

  const css = `
    [data-copy-slot]{cursor:text;border-radius:4px;outline:1px dashed transparent;outline-offset:2px;transition:outline-color .15s}
    [data-copy-slot]:hover,[data-copy-slot]:focus{outline-color:var(--loom-accent,#2c45dc)}
    [data-copy-slot].loom-fb-edited{background:color-mix(in srgb,var(--loom-accent,#2c45dc) 14%,transparent)}
    .loom-fb-dock{position:fixed;left:50%;bottom:16px;transform:translateX(-50%);z-index:9999;display:flex;flex-wrap:wrap;align-items:center;gap:6px;padding:8px 10px;border-radius:12px;background:var(--loom-bg-card,#fff);color:var(--loom-ink,#232220);border:1px solid var(--loom-border,rgba(0,0,0,.14));box-shadow:var(--loom-shadow-floating,0 10px 28px rgba(0,0,0,.2));font:500 12px/18px var(--loom-font-sans,-apple-system,sans-serif);max-width:calc(100vw - 24px)}
    .loom-fb-dock button{appearance:none;border:1px solid var(--loom-border,rgba(0,0,0,.14));background:var(--loom-bg-page,#f7f5f0);color:inherit;border-radius:8px;padding:4px 10px;font:inherit;cursor:pointer}
    .loom-fb-dock button[aria-pressed="true"]{background:var(--loom-accent,#2c45dc);color:#fff;border-color:transparent}
    .loom-fb-dock .loom-fb-copy{background:var(--loom-contrast,#1e2d8a);color:var(--loom-contrast-ink,#fff);border-color:transparent}
    .loom-fb-note{display:flex;gap:6px;width:100%;padding-top:6px;border-top:1px solid var(--loom-border-weak,rgba(0,0,0,.08))}
    .loom-fb-note input{flex:1;min-width:180px;padding:4px 8px;border-radius:6px;border:1px solid var(--loom-border,rgba(0,0,0,.18));background:var(--loom-bg-page,#f7f5f0);color:inherit;font:inherit}
    .loom-fb-pin{position:absolute;transform:translate(-50%,-50%);width:22px;height:22px;border-radius:999px;border:2px solid var(--loom-bg-card,#fff);background:var(--loom-accent,#2c45dc);color:#fff;font:600 11px/18px var(--loom-font-mono,monospace);text-align:center;cursor:pointer;z-index:9998;box-shadow:0 2px 6px rgba(0,0,0,.28)}
    body.loom-fb-pinning,body.loom-fb-pinning *{cursor:crosshair!important}`;
  document.head.appendChild(Object.assign(document.createElement("style"), { textContent: css }));

  const slots = [...document.querySelectorAll("[data-copy-slot]")].map((el) => {
    const before = el.textContent.trim();
    el.contentEditable = "true";
    el.title = `Click to edit copy (${el.dataset.copySlot})`;
    el.addEventListener("input", () => el.classList.toggle("loom-fb-edited", el.textContent.trim() !== before));
    return { el, slot: el.dataset.copySlot, before };
  });

  const dock = Object.assign(document.createElement("div"), { className: "loom-fb-dock", role: "region", ariaLabel: "Prototype feedback" });
  const pinBtn = Object.assign(document.createElement("button"), { type: "button", textContent: "Pin (0)" });
  pinBtn.setAttribute("aria-pressed", "false");
  const setPinMode = (on) => { pinMode = on; pinBtn.setAttribute("aria-pressed", String(on)); document.body.classList.toggle("loom-fb-pinning", on); };
  pinBtn.onclick = () => setPinMode(!pinMode);
  dock.appendChild(pinBtn);

  const outBtns = OUTCOMES.map((label) => {
    const b = Object.assign(document.createElement("button"), { type: "button", textContent: label });
    b.setAttribute("aria-pressed", "false");
    b.onclick = () => { outcome = outcome === label ? "" : label; outBtns.forEach((x) => x.setAttribute("aria-pressed", String(x.textContent === outcome))); };
    dock.appendChild(b);
    return b;
  });

  const copyBtn = Object.assign(document.createElement("button"), { type: "button", className: "loom-fb-copy", textContent: "Copy feedback for thread" });
  dock.appendChild(copyBtn);
  const noteBar = Object.assign(document.createElement("form"), { className: "loom-fb-note", hidden: true });
  const noteIn = Object.assign(document.createElement("input"), { type: "text", placeholder: "Pin note (Enter to save, Esc to cancel)" });
  noteBar.append(noteIn, Object.assign(document.createElement("button"), { type: "submit", textContent: "Save pin" }));
  dock.appendChild(noteBar);
  document.body.appendChild(dock);

  const targetOf = (el) => el.dataset?.copySlot ? `[data-copy-slot="${el.dataset.copySlot}"]` : el.id ? `#${el.id}` : el.tagName.toLowerCase() + (el.classList[0] ? `.${el.classList[0]}` : "");
  const renderPins = () => {
    canvas.querySelectorAll(".loom-fb-pin").forEach((n) => n.remove());
    if (getComputedStyle(canvas).position === "static") canvas.style.position = "relative";
    pins.forEach((p, i) => {
      const dot = Object.assign(document.createElement("button"), { type: "button", className: "loom-fb-pin", textContent: String(i + 1), title: `${p.target} (${p.x_pct}%, ${p.y_pct}%): ${p.note} — click to remove` });
      dot.style.left = `${p.x_pct}%`; dot.style.top = `${p.y_pct}%`;
      dot.onclick = (ev) => { ev.stopPropagation(); pins.splice(i, 1); renderPins(); };
      canvas.appendChild(dot);
    });
    pinBtn.textContent = `Pin (${pins.length})`;
  };

  document.addEventListener("click", (e) => {
    if ((!pinMode && !e.altKey) || dock.contains(e.target) || e.target.classList.contains("loom-fb-pin")) return;
    e.preventDefault(); e.stopPropagation();
    const r = canvas.getBoundingClientRect();
    const x_pct = +(((e.clientX - r.left) / Math.max(1, r.width)) * 100).toFixed(1);
    const y_pct = +(((e.clientY - r.top) / Math.max(1, r.height)) * 100).toFixed(1);
    pending = { x_pct, y_pct, target: targetOf(e.target) };
    noteBar.hidden = false; noteIn.value = ""; noteIn.focus(); setPinMode(false);
  }, true);

  noteBar.onsubmit = (e) => { e.preventDefault(); if (pending && noteIn.value.trim()) { pins.push({ ...pending, note: noteIn.value.trim() }); renderPins(); } pending = null; noteBar.hidden = true; };
  noteIn.onkeydown = (e) => { if (e.key === "Escape") { pending = null; noteBar.hidden = true; } };

  const getDiffs = () => slots.map(({ el, slot, before }) => ({ slot, before, after: el.textContent.trim() })).filter((d) => d.after !== d.before);
  const formatFeedback = () => {
    const meta = [document.documentElement.dataset.theme && `theme=${document.documentElement.dataset.theme}`, document.documentElement.dataset.variant && `variant=${document.documentElement.dataset.variant}`].filter(Boolean).join(", ");
    const out = ["### Prototype feedback", `- **Outcome:** ${outcome || "(none selected)"}${meta ? ` (${meta})` : ""}`];
    const diffs = getDiffs();
    if (diffs.length) out.push("- **Copy diffs:**", ...diffs.map((d) => `  - \`${d.slot}\`: "${d.before}" -> "${d.after}"`));
    if (pins.length) out.push("- **Pins:**", ...pins.map((p, i) => `  - #${i + 1} (${p.x_pct}%, ${p.y_pct}%) \`${p.target}\`: ${p.note}`));
    return out.join("\n");
  };

  copyBtn.onclick = async () => {
    const txt = formatFeedback();
    try { await navigator.clipboard.writeText(txt); } catch {
      const ta = Object.assign(document.createElement("textarea"), { value: txt, style: "position:fixed;opacity:0" });
      document.body.appendChild(ta); ta.select(); document.execCommand("copy"); ta.remove();
    }
    copyBtn.textContent = "Copied!"; setTimeout(() => { copyBtn.textContent = "Copy feedback for thread"; }, 1400);
  };
  window.LoomFeedback = { getState: () => ({ outcome, pins: [...pins], copyDiffs: getDiffs() }), formatFeedback };
})();
