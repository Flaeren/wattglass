"use strict";
const T = window.__TAURI__;
const invoke = T.core.invoke;
const listen = T.event.listen;

const $ = (id) => document.getElementById(id);
const nf = (d) => new Intl.NumberFormat("it-IT", { minimumFractionDigits: d, maximumFractionDigits: d });
const f0 = nf(0), f2 = nf(2);
const eur = (v) => f2.format(v) + " €";
const kwh = (v) => (v < 1 ? nf(3) : v < 10 ? nf(2) : v < 100 ? nf(1) : nf(0)).format(v);

const SPARK_MAX = 300;
let spark = [];
let shown = false;

// --- trascinamento: tutto il widget tranne i pulsanti
document.addEventListener("mousedown", (e) => {
  if (e.button !== 0 || e.target.closest("button, #fan")) return;
  if (e.target.closest("[data-drag]")) invoke("start_drag");
});
$("btn-settings").addEventListener("click", () => invoke("open_settings"));

// --- vetro: sfondo del desktop sfocato, allineato alla posizione del widget
let backdrop = null;
let pos = { x: 0, y: 0 };
let onTop = false;
let bdUrl = "";
// Due vetri nella stessa finestra (prestazioni sopra, consumi sotto): ognuno sposta lo
// sfondo della propria distanza dall'angolo della finestra.
function applyBackdrop() {
  const use = !!backdrop && !onTop;
  const dpr = window.devicePixelRatio || 1;
  const newUrl = use && bdUrl !== backdrop.url;
  if (use) bdUrl = backdrop.url;
  for (const card of document.querySelectorAll(".glass")) {
    card.classList.toggle("fake", use);
    card.classList.toggle("solid", !use);
    if (!use) continue;
    const el = card.querySelector(".bd");
    if (newUrl) el.style.backgroundImage = `url("${bdUrl}")`;
    el.style.backgroundSize = `${backdrop.w / dpr}px ${backdrop.h / dpr}px`;
    el.style.backgroundPosition =
      `${(backdrop.x - pos.x) / dpr - card.offsetLeft}px ${(backdrop.y - pos.y) / dpr - card.offsetTop}px`;
  }
  if (use) scheduleTint();
}

// Tinta più scura sugli sfondi chiari, più leggera su quelli scuri: il testo resta leggibile.
let tintTimer = null;
let tintKey = "";
const bdImg = new Image();
function scheduleTint() {
  clearTimeout(tintTimer);
  tintTimer = setTimeout(adaptTint, 250);
}
function adaptTint() {
  if (!backdrop) return;
  const key = `${bdUrl.length}|${bdUrl.slice(-40)}|${pos.x},${pos.y}`;
  if (key === tintKey) return;
  tintKey = key;
  const run = () => {
    const dpr = window.devicePixelRatio || 1;
    const kx = bdImg.naturalWidth / backdrop.w, ky = bdImg.naturalHeight / backdrop.h;
    const sx = (pos.x - backdrop.x) * kx, sy = (pos.y - backdrop.y) * ky;
    const sw = innerWidth * dpr * kx, sh = innerHeight * dpr * ky;
    const c = document.createElement("canvas");
    c.width = 16; c.height = 20;
    const g = c.getContext("2d", { willReadFrequently: true });
    g.drawImage(bdImg, sx, sy, sw, sh, 0, 0, 16, 20);
    const d = g.getImageData(0, 0, 16, 20).data;
    let sum = 0;
    for (let i = 0; i < d.length; i += 4) sum += (0.2126 * d[i] + 0.7152 * d[i + 1] + 0.0722 * d[i + 2]) / 255;
    const lum = sum / (d.length / 4);
    const a = Math.min(0.62, 0.24 + 0.4 * lum);
    document.documentElement.style.setProperty("--tint-a", a.toFixed(3));
  };
  if (bdImg.src === bdUrl && bdImg.complete) run();
  else { bdImg.onload = run; bdImg.src = bdUrl; }
}

function monthName(ts) {
  const m = new Date(ts).toLocaleDateString("it-IT", { month: "long" });
  return m.charAt(0).toUpperCase() + m.slice(1);
}

// Niente animazioni continue: con un aggiornamento al secondo non finirebbero mai e ogni
// fotogramma ridisegna tutta la finestra trasparente. Misurato il 16/11/2026: con il numero
// che scorre e le barre animate il widget usava il 23-26% di un core, senza lo 0,9%.
function setWatts(target) {
  const el = $("watts");
  const txt = f0.format(target);
  if (el.textContent !== txt) el.textContent = txt;
}

function drawSpark() {
  const W = 284, H = 52, pad = 3;
  const pts = spark.slice(-SPARK_MAX);
  if (pts.length < 2) {
    $("spark-line").setAttribute("d", "");
    $("spark-area").setAttribute("d", "");
    return;
  }
  const vals = pts.map((p) => p[1]);
  let lo = Math.min(...vals), hi = Math.max(...vals);
  if (hi - lo < 30) { const mid = (hi + lo) / 2; lo = mid - 15; hi = mid + 15; }
  lo = Math.max(0, lo - (hi - lo) * 0.1);
  const span = hi - lo || 1;
  const dx = W / (SPARK_MAX - 1);
  const x0 = W - (pts.length - 1) * dx;
  const xy = pts.map((p, i) => [x0 + i * dx, pad + (H - 2 * pad) * (1 - (p[1] - lo) / span)]);
  let d = `M${xy[0][0].toFixed(1)},${xy[0][1].toFixed(1)}`;
  for (let i = 1; i < xy.length; i++) d += `L${xy[i][0].toFixed(1)},${xy[i][1].toFixed(1)}`;
  $("spark-line").setAttribute("d", d);
  $("spark-area").setAttribute("d", `${d}L${W},${H}L${xy[0][0].toFixed(1)},${H}Z`);
}

function setText(id, txt) {
  const el = $(id);
  if (el.textContent !== txt) el.textContent = txt;
}

function setMeter(k, pct, sub) {
  const p = Math.max(0, Math.min(100, Math.round(pct)));
  setText(k + "-pct", p + "%");
  $(k + "-bar").style.width = p + "%";
  setText(k + "-sub", sub || " ");
}

// GPU: arancione da 80 °C, rosso da 90 (la RTX 3070 mira a 83 e rallenta a 95).
const GPU_WARM = 80, GPU_DANGER = 90;

// Pannellino prestazioni. Niente transizioni sulle barre: vedi setWatts.
function renderPerf(s) {
  setMeter("cpu", s.cpu_load || 0, s.cpu_ghz ? f2.format(s.cpu_ghz) + " GHz" : "");
  const hasGpu = s.gpu_load != null;
  $("m-gpu").hidden = !hasGpu;
  if (hasGpu) {
    setMeter("gpu", s.gpu_load, s.gpu_temp != null ? f0.format(s.gpu_temp) + " °C" : "");
    const t = s.gpu_temp || 0;
    for (const id of ["gpu-pct", "gpu-sub"]) {
      $(id).classList.toggle("warm", t >= GPU_WARM && t < GPU_DANGER);
      $(id).classList.toggle("danger", t >= GPU_DANGER);
    }
  }
  if (s.mem_total_gb > 0) {
    setMeter("mem", (s.mem_used_gb / s.mem_total_gb) * 100,
      `${nf(1).format(s.mem_used_gb)}/${f0.format(s.mem_total_gb)} GB`);
  }
}

// --- il ventaglio: chi usa la memoria o la CPU. I processi si leggono solo finché è aperto.
const FAN_EVERY_MS = 2000;
const fan = $("fan");
let fanTimer = 0;
let fanKind = "mem"; // "mem" o "cpu"
let fanGen = 0; // cresce a ogni apertura e chiusura: una lettura di prima non riparte

const size = (b) => (b >= 1073741824 ? `${nf(1).format(b / 1073741824)} GB` : `${f0.format(b / 1048576)} MB`);
const share = (p) => (p >= 10 ? `${f0.format(p)}%` : p >= 0.05 ? `${nf(1).format(p)}%` : "<0,1%");

// Le due letture hanno la stessa forma: righe dei programmi, «altri», «sistema», il totale in uso.
// La memoria è in byte, la CPU in percentuale di tutti i core.
const FAN = {
  mem: {
    title: "Chi usa la memoria", command: "memory_breakdown", button: "m-mem",
    value: (a) => a.bytes, text: size,
    total: (m) => `${nf(1).format(m.used / 1073741824)} di ${f0.format(m.total / 1073741824)} GB`,
  },
  cpu: {
    title: "Chi usa la CPU", command: "cpu_breakdown", button: "m-cpu",
    value: (a) => a.pct, text: share,
    total: (m) => `${f0.format(m.used)}% in uso`,
  },
};

function fanRows(m) {
  const k = FAN[fanKind];
  const rows = m.apps.map((a) => ({ name: a.name, count: a.count, value: k.value(a), closable: a.closable }));
  if (m.others_count) rows.push({ name: m.others_count === 1 ? "Un altro programma" : `Altri ${m.others_count} programmi`, value: m.others, dim: true });
  rows.push({ name: "Sistema e driver", value: m.system, dim: true });
  return rows;
}

// Le righe nascono una volta (e si aprono a ventaglio); a ogni lettura cambiano solo testi e barre.
function drawFan(m) {
  const rows = fanRows(m);
  const list = $("fan-list");
  while (list.children.length < rows.length) {
    const li = document.createElement("li");
    li.style.setProperty("--i", list.children.length);
    li.innerHTML = '<span class="f-line"><span class="f-name"></span><span class="f-count"></span><span class="f-size"></span></span><span class="f-bar"><i></i></span><button type="button" class="f-x"></button>';
    // il clic si ferma qui: pressX sostituisce l'icona cliccata e l'elenco, vedendo un bersaglio
    // ormai staccato dal pulsante, lo prenderebbe per un clic fuori dalla X e si chiuderebbe
    li.querySelector(".f-x").addEventListener("click", (e) => { e.stopPropagation(); pressX(li); });
    list.append(li);
  }
  while (list.children.length > rows.length) list.lastChild.remove();
  rows.forEach((r, i) => {
    const li = list.children[i];
    li.classList.toggle("dim", !!r.dim);
    li.dataset.name = r.name;
    li.querySelector(".f-x").hidden = !r.closable;
    paintX(li, "");
    li.querySelector(".f-name").textContent = r.name;
    li.querySelector(".f-count").textContent = r.count > 1 ? `×${r.count}` : "";
    li.querySelector(".f-size").textContent = FAN[fanKind].text(r.value);
    li.querySelector("i").style.width = `${Math.min(100, (r.value / (m.used || 1)) * 100).toFixed(1)}%`;
  });
  $("fan-total").textContent = FAN[fanKind].total(m);
}

// La X: primo clic «Chiudi?», secondo clic richiesta di chiusura; se resta aperto, «Forza chiusura?».
// Mentre una riga è in ballo, o il puntatore è sull'elenco, le righe non si riordinano: la X non
// deve cambiare programma sotto il mouse.
const X_ICON = '<svg viewBox="0 0 12 12" aria-hidden="true"><path d="m3 3 6 6M9 3 3 9"/></svg>';
const X_TEXT = { ask: "Chiudi?", busy: "…", force: "Forza chiusura?", denied: "Non si lascia chiudere" };
const X_WAIT = { ask: 4000, force: 8000, denied: 3000 };
let armed = null; // { li, step }
let armedTimer = 0;

function paintX(li, step) {
  const b = li.querySelector(".f-x");
  li.classList.toggle("armed", !!step);
  b.disabled = step === "busy" || step === "denied";
  b.setAttribute("aria-label", step ? X_TEXT[step] : `Chiudi ${li.dataset.name}`);
  if (step) b.textContent = X_TEXT[step];
  else b.innerHTML = X_ICON;
}

function disarm() {
  clearTimeout(armedTimer);
  if (armed) paintX(armed.li, "");
  armed = null;
}

function arm(li, step) {
  disarm();
  armed = { li, step };
  paintX(li, step);
  if (X_WAIT[step]) armedTimer = setTimeout(disarm, X_WAIT[step]);
}

async function pressX(li) {
  if (armed && armed.step === "busy") return;
  const step = armed && armed.li === li ? armed.step : "";
  if (step !== "ask" && step !== "force") return arm(li, "ask");
  arm(li, "busy");
  const mine = armed;
  let outcome = "denied";
  try {
    outcome = await invoke("close_program", { name: li.dataset.name, force: step === "force" });
  } catch (_) { /* resta «denied» */ }
  if (armed !== mine) return; // elenco chiuso nel frattempo
  if (outcome === "closed") {
    disarm();
    clearTimeout(fanTimer);
    readFan(true);
  } else {
    arm(li, outcome === "running" ? "force" : "denied");
  }
}

async function readFan(redraw) {
  const gen = fanGen;
  try {
    const m = await invoke(FAN[fanKind].command);
    const held = armed || (redraw !== true && $("fan-list").matches(":hover"));
    // la lettura può arrivare dopo che l'elenco è stato chiuso o è passato all'altro
    if (gen !== fanGen) return;
    if (m && !fan.hidden && !($("fan-list").children.length && held)) drawFan(m);
  } catch (_) { /* resta l'ultima lettura */ }
  if (!fan.hidden && gen === fanGen) fanTimer = setTimeout(readFan, FAN_EVERY_MS);
}

// `kind` apre quell'elenco (o passa a quello dall'altro); senza, chiude.
function toggleFan(kind) {
  clearTimeout(fanTimer);
  disarm();
  fanGen++;
  const open = !!kind;
  if (open) fanKind = kind;
  fan.hidden = !open;
  fan.classList.toggle("cpu", fanKind === "cpu");
  for (const [k, f] of Object.entries(FAN)) $(f.button).setAttribute("aria-expanded", String(open && k === fanKind));
  $("fan-title").textContent = FAN[fanKind].title;
  $("fan-list").textContent = "";
  $("fan-total").textContent = "";
  if (open) readFan();
}

for (const k of Object.keys(FAN)) {
  $(FAN[k].button).addEventListener("click", () => toggleFan(!fan.hidden && fanKind === k ? null : k));
}
fan.addEventListener("click", () => toggleFan(null));
addEventListener("keydown", (e) => { if (e.key === "Escape" && !fan.hidden) toggleFan(null); });

function render(s) {
  setWatts(s.total_w);
  renderPerf(s);

  const band = s.band ? `<span class="band">${s.band}</span>` : "";
  const src = s.band ? "" : s.price_from_bill ? " · da bolletta" : "";
  $("rate").innerHTML = `≈ ${eur(s.cost_per_hour)} l'ora · ${f2.format(s.price_now)} €/kWh${src}${band}`;

  $("today-kwh").textContent = kwh(s.today_kwh);
  $("today-eur").textContent = eur(s.today_eur);
  $("month-kwh").textContent = kwh(s.month_kwh);
  $("month-eur").textContent = eur(s.month_eur);
  $("month-label").textContent = monthName(s.ts || Date.now());

  // budget del mese: la percentuale sta accanto agli euro e diventa arancione oltre il 100%
  const me = $("month-eur");
  if (s.budget_pct != null) {
    me.textContent = `${eur(s.month_eur)} · ${f0.format(s.budget_pct)}%`;
    me.title = `${f0.format(s.budget_pct)}% del budget mensile`;
    me.classList.toggle("over", s.budget_pct >= 100);
  } else {
    me.classList.remove("over");
  }
  setText("o-proj", s.month_proj_kwh != null
    ? `≈ ${kwh(s.month_proj_kwh)} kWh · ${eur(s.month_proj_eur)}` : "serve un giorno intero");
  setText("o-peak", s.month_peak_day
    ? `${s.month_peak_day.slice(8)}/${s.month_peak_day.slice(5, 7)} · ${kwh(s.month_peak_kwh)} kWh` : "–");
  setText("o-off", `${f0.format(s.today_unattended_wh || 0)} Wh`);

  const parts = { cpu: s.cpu_w, gpu: s.gpu_w, mon: s.monitors_w, rest: s.rest_w };
  const tot = Object.values(parts).reduce((a, b) => a + b, 0) || 1;
  for (const [k, v] of Object.entries(parts)) {
    $("seg-" + k).style.width = ((v / tot) * 100).toFixed(2) + "%";
    $("w-" + k).textContent = f0.format(v) + " W";
  }
  const n = s.monitors.length;
  $("mon-name").textContent = n === 1 ? "Monitor" : `${n} monitor`;
  $("mon-name").title = s.displays_on ? s.monitors.map((m) => m.name).join(", ") : "Schermi spenti";

  const mode = $("mode");
  mode.classList.toggle("precise", s.mode === "precise");
  mode.classList.toggle("offline", s.mode === "precise_offline");
  mode.classList.toggle("precise", s.mode === "precise" || s.mode === "battery");
  $("mode-label").textContent =
    s.mode === "precise" ? "Presa" : s.mode === "battery" ? "Batteria" : s.mode === "precise_offline" ? "Presa assente" : "Stima";
  mode.title =
    s.mode === "precise" ? "Misura reale dalla presa smart"
    : s.mode === "battery" ? "Misura reale: i watt che la batteria sta erogando a tutto il portatile"
    : s.mode === "precise_offline" ? `Presa non raggiungibile (${s.shelly_error || ""}): intanto conto con la stima`
    : `Stima: CPU dal carico, GPU ${s.gpu_measured ? "misurata" : "stimata"}, monitor dalla diagonale`;

  if (!shown) {
    shown = true;
    invoke("show_window");
  }
}

(async () => {
  try {
    const b = await invoke("get_backdrop");
    backdrop = b.backdrop;
    pos = { x: b.x, y: b.y };
    onTop = b.on_top;
    applyBackdrop();
  } catch (_) { /* resta il vetro scuro pieno */ }
  await listen("backdrop", (e) => { backdrop = e.payload; applyBackdrop(); });
  await listen("widget-pos", (e) => { pos = e.payload; applyBackdrop(); });
  await listen("config", (e) => { onTop = !!e.payload.always_on_top; applyBackdrop(); });
  try {
    spark = (await invoke("get_spark")) || [];
  } catch (_) { spark = []; }
  drawSpark();
  const first = await invoke("get_snapshot");
  if (first && first.ts) render(first);
  await listen("sample", (e) => {
    const s = e.payload;
    spark.push([s.ts, s.total_w]);
    if (spark.length > SPARK_MAX) spark.splice(0, spark.length - SPARK_MAX);
    render(s);
    drawSpark();
  });
  // se il motore non ha ancora dati, mostra comunque la finestra
  setTimeout(() => { if (!shown) { shown = true; invoke("show_window"); } }, 2500);
})();
