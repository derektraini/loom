#!/usr/bin/env node
// Turn a TLC counterexample into a readable step list: for each step, the action and only the
// variables that changed, one line per thread.
//
//   java -cp tla2tools.jar tlc2.TLC -config LoomHubProtocol.cfg LoomHubProtocol.tla | node view.mjs
//   node view.mjs tlc-output.txt
import { readFileSync } from "node:fs";

const text = readFileSync(process.argv[2] ?? 0, "utf8");
const violated = text.match(/Error: (Invariant \w+ is violated|Deadlock reached)\.?/);
if (!violated) {
  console.log(/No error has been found/.test(text) ? "ok: no invariant violated" : "no counterexample in the input");
  process.exit(/No error has been found/.test(text) ? 0 : 2);
}

// "State N: <Action(t1) line …>" followed by "/\ var = value" lines.
const steps = [];
for (const block of text.split(/\n(?=State \d+: )/).slice(1)) {
  const head = block.match(/^State (\d+): <(\w+)(?:\((\w+)\))?/);
  if (!head) continue;
  const vars = {};
  for (const m of block.matchAll(/^\/\\ (\w+) = (.+)$/gm)) vars[m[1]] = m[2].trim();
  steps.push({ n: +head[1], action: head[2], arg: head[3], vars });
}

// "(t1 :> 0 @@ t2 :> 1)" -> {t1: "0", t2: "1"}; anything else stays a scalar.
const perThread = (v) => {
  const m = [...v.matchAll(/(\w+) :> ("[^"]*"|[^@)]+)/g)];
  return m.length ? Object.fromEntries(m.map(([, k, x]) => [k, x.trim().replace(/^"|"$/g, "")])) : null;
};

console.log(violated[1]);
let prev = {};
for (const s of steps) {
  const label = s.arg ? `${s.action}(${s.arg})` : s.action;
  const changes = {};
  const scalars = [];
  for (const [k, v] of Object.entries(s.vars)) {
    if (prev[k] === v) continue;
    const pt = perThread(v);
    if (pt) {
      const old = prev[k] ? perThread(prev[k]) : {};
      for (const [t, x] of Object.entries(pt)) if (old[t] !== x) (changes[t] ??= []).push(`${k}=${x}`);
    } else scalars.push(`${k}=${v}`);
  }
  console.log(`${String(s.n).padStart(3)}. ${label}`);
  if (scalars.length) console.log(`       ${scalars.join(" ")}`);
  for (const [t, c] of Object.entries(changes).sort()) console.log(`       ${t}: ${c.join(" ")}`);
  prev = s.vars;
}
