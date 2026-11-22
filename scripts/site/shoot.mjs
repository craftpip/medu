// usage: node shoot.mjs <url> <outprefix> <width> <height> <scrollY,scrollY,...|"pages"> [theme]
// Drives headless Chrome over CDP: scrolls step by step (so scroll-linked code runs) and screenshots.
import { spawn } from "node:child_process";
import { writeFileSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const [url, out, W, H, stops, theme] = process.argv.slice(2);
const port = 9300 + Math.floor(Math.random() * 500);
const prof = mkdtempSync(join(process.env.SCRATCH || tmpdir(), "chrome-"));
const chrome = spawn("google-chrome", ["--headless=new", `--remote-debugging-port=${port}`, `--user-data-dir=${prof}`,
  "--hide-scrollbars", "--disable-gpu", "about:blank"], { stdio: "ignore" });
const sleep = ms => new Promise(r => setTimeout(r, ms));
let ws, id = 0; const pending = new Map();
for (let i = 0; i < 50; i++) {
  try {
    const list = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
    const page = list.find(t => t.type === "page");
    ws = new WebSocket(page.webSocketDebuggerUrl); break;
  } catch { await sleep(200); }
}
await new Promise(r => ws.addEventListener("open", r));
ws.addEventListener("message", m => { const d = JSON.parse(m.data); if (d.id && pending.has(d.id)) { pending.get(d.id)(d); pending.delete(d.id); } });
const send = (method, params = {}) => new Promise(r => { const i = ++id; pending.set(i, r); ws.send(JSON.stringify({ id: i, method, params })); });
const ev = async expr => (await send("Runtime.evaluate", { expression: expr, awaitPromise: true, returnByValue: true })).result?.result?.value;

await send("Emulation.setDeviceMetricsOverride", { width: +W, height: +H, deviceScaleFactor: 1, mobile: +W < 600 });
await send("Page.enable");
if (theme) { await send("Page.addScriptToEvaluateOnNewDocument", { source: `try{localStorage.setItem("medu-theme","${theme}")}catch{}` }); }
await send("Page.navigate", { url });
await sleep(2500);
const total = await ev("document.body.scrollHeight");
let ys = stops === "pages" ? Array.from({ length: Math.ceil(total / +H) }, (_, i) => i * +H) : stops.split(",").map(Number);
let cur = 0, n = 0;
for (const y of ys) {
  while (cur < y) { cur = Math.min(y, cur + 120); await ev(`window.scrollTo(0, ${cur})`); await sleep(16); }
  if (cur > y) { cur = y; await ev(`window.scrollTo(0, ${cur})`); }
  await sleep(1300);
  const shot = await send("Page.captureScreenshot", { format: "png" });
  const f = `${out}-${String(n++).padStart(2, "0")}.png`;
  writeFileSync(f, Buffer.from(shot.result.data, "base64"));
}
console.log("height", total, "shots", n, "errors:", await ev("JSON.stringify(window.__errs||[])"));
chrome.kill();
process.exit(0);
