"use strict";
const T = window.__TAURI__;
const invoke = T.core.invoke;
const listen = T.event.listen;
const $ = (id) => document.getElementById(id);
const nf = (d) => new Intl.NumberFormat("it-IT", { minimumFractionDigits: d, maximumFractionDigits: d });

// Linux: niente Acrylic di Windows, la finestra ha un fondo scuro suo (vedi settings.css)
if (/Linux/.test(navigator.userAgent)) {
  document.documentElement.dataset.os = "linux";
  $("autostart-label").textContent = "Avvia all'accesso";
}

let cfg = null;
let hw = null;
let saveTimer = null;

// --- finestra
document.addEventListener("mousedown", (e) => {
  if (e.button !== 0 || e.target.closest("button,input,label,summary,a")) return;
  if (e.target.closest("[data-drag]")) invoke("start_drag");
});
$("btn-close").addEventListener("click", () => invoke("close_window"));
$("btn-quit").addEventListener("click", () => invoke("quit"));

function flashSaved(text = "Salvato") {
  const el = $("saved");
  el.textContent = text;
  el.classList.add("on");
  clearTimeout(el._t);
  el._t = setTimeout(() => el.classList.remove("on"), 1400);
}

function num(id, fallback) {
  const v = parseFloat($(id).value);
  return Number.isFinite(v) ? v : fallback;
}

// --- dal modulo alla configurazione
function collect() {
  const c = structuredClone(cfg);
  c.tariff.price = num("price", c.tariff.price);
  c.tariff.bands = $("bands").checked;
  c.tariff.f1 = num("f1", c.tariff.f1);
  c.tariff.f2 = num("f2", c.tariff.f2);
  c.tariff.f3 = num("f3", c.tariff.f3);
  c.shelly_host = $("shelly-host").value.trim();
  c.shelly_includes_monitors = $("shelly-mon").checked;
  c.cpu_auto = $("cpu-auto").checked;
  if (!c.cpu_auto) {
    c.cpu_idle_w = num("cpu-idle", c.cpu_idle_w);
    c.cpu_max_w = num("cpu-max", c.cpu_max_w);
  }
  c.gpu_fallback_w = num("gpu-fallback", c.gpu_fallback_w);
  c.base_w = num("base-w", c.base_w);
  c.psu_efficiency = num("psu", c.psu_efficiency * 100) / 100;
  const bud = parseFloat($("budget").value);
  c.month_budget_eur = Number.isFinite(bud) && bud > 0 ? bud : null;
  c.always_on_top = $("on-top").checked;
  c.autostart = $("autostart").checked;
  const ov = {};
  document.querySelectorAll("[data-mon]").forEach((inp) => {
    const v = parseFloat(inp.value);
    if (Number.isFinite(v) && v > 0) ov[inp.dataset.mon] = v;
  });
  // conserva le correzioni di monitor scollegati in questo momento
  for (const [k, v] of Object.entries(cfg.monitor_overrides || {})) {
    if (!document.querySelector(`[data-mon="${CSS.escape(k)}"]`)) ov[k] = v;
  }
  c.monitor_overrides = ov;
  return c;
}

async function save(now = false) {
  clearTimeout(saveTimer);
  const run = async () => {
    try {
      cfg = await invoke("save_config", { cfg: collect() });
      fillDerived();
      flashSaved();
    } catch (err) {
      flashSaved("Errore: " + err);
    }
  };
  if (now) await run();
  else saveTimer = setTimeout(run, 500);
}

// --- dalla configurazione al modulo
function fill() {
  $("price").value = cfg.tariff.price;
  $("bands").checked = cfg.tariff.bands;
  $("f1").value = cfg.tariff.f1;
  $("f2").value = cfg.tariff.f2;
  $("f3").value = cfg.tariff.f3;
  $("shelly-host").value = cfg.shelly_host;
  $("shelly-mon").checked = cfg.shelly_includes_monitors;
  $("cpu-auto").checked = cfg.cpu_auto;
  $("gpu-fallback").value = cfg.gpu_fallback_w;
  $("base-w").value = cfg.base_w;
  $("psu").value = Math.round(cfg.psu_efficiency * 100);
  $("on-top").checked = cfg.always_on_top;
  $("budget").value = cfg.month_budget_eur ?? "";
  $("autostart").checked = cfg.autostart;
  fillDerived();
}

function fillDerived() {
  $("bands-box").hidden = !$("bands").checked;
  $("price").disabled = $("bands").checked;
  const b = cfg.tariff.bill;
  const when = b ? `Dalla bolletta caricata il ${b.loaded_at}${b.period ? " (periodo " + b.period + ")" : ""}` : "";
  $("bill-source").textContent = !b
    ? "Prezzo indicativo: carica una bolletta per avere il tuo."
    : b.energy_price > 0
      ? `${when}: quota consumi ${nf(4).format(b.energy_price)} + accise ${nf(4).format(b.excise)} €/kWh, più IVA ${nf(0).format(b.vat_pct)}%.`
      : `${when}: ${nf(2).format(b.total_eur)} € ÷ ${nf(0).format(b.kwh)} kWh, quote fisse comprese.`;

  const precise = cfg.precise_enabled;
  $("mode-est").classList.toggle("on", !precise);
  $("mode-precise").classList.toggle("on", precise);
  $("precise-box").hidden = !precise;
  $("mode-hint").textContent = precise
    ? "I watt arrivano dalla presa. Se la presa non risponde, il widget torna alla stima finché non la ritrova."
    : "Calcolo approssimato: CPU dal carico, scheda video NVIDIA misurata, monitor dalla misura dello schermo, il resto fisso. Errore tipico ±20–30%.";

  if (hw) {
    $("cpu-name").textContent = hw.cpu_name;
    $("gpu-name").textContent = hw.gpu_measured ? `${hw.gpu_name} · watt letti dal driver` : `${hw.gpu_name} · nessuna lettura diretta, uso il valore sotto`;
    $("gpu-fallback-row").hidden = hw.gpu_measured;
    const auto = $("cpu-auto").checked;
    $("cpu-idle").disabled = $("cpu-max").disabled = auto;
    $("cpu-idle").value = auto ? hw.cpu_auto_idle : cfg.cpu_idle_w;
    $("cpu-max").value = auto ? hw.cpu_auto_max : cfg.cpu_max_w;
  }
}

function renderMonitors(list) {
  const box = $("monitors");
  const focused = document.activeElement && document.activeElement.dataset && document.activeElement.dataset.mon;
  if (focused) return; // non riscrivere mentre si sta digitando
  const key = JSON.stringify(list.map((m) => m.id));
  if (box.dataset.key === key) return;
  box.dataset.key = key;
  box.innerHTML = "";
  if (!list.length) {
    box.innerHTML = `<p class="hint">Nessun monitor rilevato.</p>`;
    return;
  }
  for (const m of list) {
    const row = document.createElement("div");
    row.className = "mon";
    const ov = (cfg.monitor_overrides || {})[m.id];
    const left = document.createElement("div");
    const name = document.createElement("div");
    name.className = "mon-name";
    name.textContent = m.name;
    const meta = document.createElement("div");
    meta.className = "mon-meta";
    meta.textContent = `${nf(0).format(m.diagonal_in)}″ circa · stima ${nf(0).format(m.estimated_w)} W`;
    left.append(name, meta);
    const field = document.createElement("div");
    field.className = "field";
    const inp = document.createElement("input");
    inp.type = "number";
    inp.min = "0";
    inp.step = "1";
    inp.className = "num";
    inp.placeholder = String(Math.round(m.estimated_w));
    inp.dataset.mon = m.id;
    if (ov) inp.value = ov;
    inp.addEventListener("input", () => save());
    const unit = document.createElement("span");
    unit.textContent = "W";
    field.append(inp, unit);
    row.append(left, field);
    box.append(row);
  }
}

async function renderHistory() {
  const days = await invoke("get_days", { n: 14 });
  const box = $("history");
  box.innerHTML = "";
  if (!days.length) {
    box.innerHTML = `<p class="empty">Ancora nessun dato: torna domani.</p>`;
    return;
  }
  const max = Math.max(...days.map(([, d]) => d.wh), 1);
  const todayKey = new Date().toLocaleDateString("sv-SE");
  for (const [k, d] of days) {
    const col = document.createElement("div");
    col.className = "day" + (k === todayKey ? " today" : "");
    const kwh = d.wh / 1000;
    col.title = `${k.split("-").reverse().join("/")}: ${nf(2).format(kwh)} kWh · ${nf(2).format(d.cost)} €`;
    const bar = document.createElement("div");
    bar.className = "col";
    bar.style.height = Math.max(2, (d.wh / max) * 82) + "px";
    const lbl = document.createElement("div");
    lbl.className = "d num";
    lbl.textContent = k.slice(8);
    col.append(bar, lbl);
    box.append(col);
  }
}

// --- bolletta
$("btn-bill").addEventListener("click", () => $("bill-file").click());
// Più file insieme (es. le foto di pagine diverse): per ogni numero vale il primo file che lo ha.
const BILL_FIELDS = ["total_eur", "kwh", "energy_price", "consumption_eur", "excise", "vat_pct", "fixed_eur", "period"];
$("bill-file").addEventListener("change", async (e) => {
  const files = [...e.target.files];
  e.target.value = "";
  if (!files.length) return;
  $("bill-error").hidden = true;
  $("btn-bill").disabled = true;
  const merged = { evidence: [], sources: [] };
  const errors = [];
  try {
    for (const [i, file] of files.entries()) {
      $("btn-bill").textContent = files.length > 1 ? `Lettura ${i + 1} di ${files.length}…` : "Lettura in corso…";
      try {
        const r = await invoke("parse_bill", new Uint8Array(await file.arrayBuffer()));
        for (const k of BILL_FIELDS) if (merged[k] == null && r[k] != null) merged[k] = r[k];
        merged.evidence.push(...(r.evidence || []));
        merged.sources.push(`${file.name}: ${r.source}`);
      } catch (err) {
        errors.push(files.length > 1 ? `${file.name}: ${err}` : String(err));
      }
    }
    if (!merged.sources.length) throw errors.join("\n");
    // prezzo per kWh dall'importo della quota consumi, se i kWh erano su un'altra pagina
    if (merged.energy_price == null && merged.consumption_eur != null && merged.kwh > 0) {
      merged.energy_price = merged.consumption_eur / merged.kwh;
    }
    showBill(merged);
    const missing = merged.energy_price == null
      ? "Non trovo la riga «Quota consumi» (€/kWh): scrivila a mano, oppure aggiungi la foto della pagina con lo «Scontrino dell'energia»."
      : merged.total_eur == null || merged.kwh == null ? "Non ho trovato tutti i numeri: completa a mano i campi vuoti." : "";
    const noTax = merged.energy_price != null && (merged.excise == null || merged.vat_pct == null)
      ? "Accise o IVA non trovate: di solito stanno nella pagina «Dettaglio fiscale». Aggiungila, o scrivile a mano."
      : "";
    const msg = [missing, noTax, ...errors].filter(Boolean).join("\n");
    $("bill-error").textContent = msg;
    $("bill-error").hidden = !msg;
  } catch (err) {
    showBill({ evidence: [], sources: [] });
    $("bill-error").textContent = String(err);
    $("bill-error").hidden = false;
  } finally {
    $("btn-bill").disabled = false;
    $("btn-bill").textContent = "Carica bolletta";
  }
});

let billPeriod = null;
let billFixed = null;
const setNum = (id, v, d) => { $(id).value = v == null ? "" : String(+v.toFixed(d)); };
function showBill(r) {
  billPeriod = r.period || null;
  billFixed = r.fixed_eur ?? null;
  $("bill-result").hidden = false;
  setNum("bill-energy", r.energy_price, 6);
  setNum("bill-excise", r.excise ?? (r.energy_price != null ? 0 : null), 6);
  setNum("bill-vat", r.vat_pct ?? (r.energy_price != null ? 10 : null), 0);
  setNum("bill-total", r.total_eur, 2);
  setNum("bill-kwh", r.kwh, 0);
  const ev = $("bill-evidence");
  ev.innerHTML = "";
  for (const s of [...(r.sources || []).map((x) => "Letto da " + x), ...(r.evidence || [])]) {
    const li = document.createElement("li");
    li.textContent = s;
    ev.append(li);
  }
  $("bill-evidence-wrap").hidden = !ev.children.length;
  updateBillPrice();
}
function billNumbers() {
  const n = (id) => { const v = parseFloat($(id).value); return Number.isFinite(v) ? v : null; };
  return { energy: n("bill-energy"), excise: n("bill-excise") ?? 0, vat: n("bill-vat") ?? 10, total: n("bill-total"), kwh: n("bill-kwh") };
}
function updateBillPrice() {
  const b = billNumbers();
  const avg = b.total > 0 && b.kwh > 0 ? b.total / b.kwh : null;
  const marginal = b.energy > 0 ? (b.energy + b.excise) * (1 + b.vat / 100) : null;
  $("bill-price").textContent = marginal != null
    ? `Un kWh in più ti costa ${nf(4).format(marginal)} €`
    : avg != null ? `${nf(4).format(avg)} €/kWh di media, quote fisse comprese` : "";
  const fixed = billFixed != null ? ` (${nf(2).format(billFixed)} € più IVA)` : "";
  $("bill-avg").textContent = marginal != null && avg != null
    ? `Totale diviso i kWh fa ${nf(4).format(avg)} €/kWh: la differenza sono le quote fisse${fixed}, che non dipendono da quanto consumi.`
    : marginal == null && avg != null ? "Senza la quota consumi uso la media: sovrastima il costo del PC." : "";
  $("btn-bill-apply").disabled = !(b.total > 0 && b.kwh > 0);
}
for (const id of ["bill-energy", "bill-excise", "bill-vat", "bill-total", "bill-kwh"]) $(id).addEventListener("input", updateBillPrice);
$("btn-bill-apply").addEventListener("click", async () => {
  const b = billNumbers();
  try {
    cfg = await invoke("apply_bill", {
      totalEur: b.total,
      kwh: b.kwh,
      energyPrice: b.energy,
      excise: b.excise,
      vatPct: b.vat,
      period: billPeriod,
    });
    fill();
    $("bill-result").hidden = true;
    $("bill-error").hidden = true;
    flashSaved("Prezzo aggiornato");
  } catch (err) {
    $("bill-error").textContent = String(err);
    $("bill-error").hidden = false;
  }
});

// --- modalità
$("mode-est").addEventListener("click", () => { cfg.precise_enabled = false; fillDerived(); save(true); });
$("mode-precise").addEventListener("click", () => { cfg.precise_enabled = true; fillDerived(); save(true); });
$("btn-test").addEventListener("click", async () => {
  const out = $("test-result");
  out.textContent = "Provo…";
  try {
    out.textContent = await invoke("test_shelly", { host: $("shelly-host").value });
    out.style.color = "var(--gpu)";
  } catch (err) {
    out.textContent = String(err);
    out.style.color = "#ff6961";
  }
});

$("btn-export").addEventListener("click", async () => {
  const out = $("export-result");
  try {
    const [path, n] = await invoke("export_history", { path: "" });
    out.textContent = `${n} giorni salvati in ${path}`;
  } catch (err) {
    out.textContent = "Non riesco a salvare: " + err;
  }
});

// --- aggiornamenti
function when(ms) {
  const d = new Date(ms);
  const day = (x) => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime();
  const ago = Math.round((day(new Date()) - day(d)) / 86400000);
  const date = ago === 0 ? "oggi" : ago === 1 ? "ieri" : "il " + d.toLocaleDateString("it-IT", { day: "2-digit", month: "2-digit" });
  return `${date} alle ${d.toLocaleTimeString("it-IT", { hour: "2-digit", minute: "2-digit" })}`;
}

const UPDATE_TEXT = {
  never: () => "",
  checking: () => "Controllo in corso…",
  up_to_date: (s) => `Hai l'ultima versione. Controllato ${when(s.at)}.`,
  downloading: (s) => `Scarico la ${s.outcome.version}, poi Wattglass si riavvia.`,
  check_failed: (s) => `Controllo non riuscito ${when(s.at)}: GitHub non risponde.`,
  bad_signature: (s) => `La ${s.outcome.version} scaricata non ha la firma giusta: non è stata installata.`,
  install_failed: (s) => `Installazione della ${s.outcome.version} non riuscita. La trovi su wattglass.voidflare.app.`,
};

function renderUpdate(s) {
  const kind = s.outcome.kind;
  $("version").textContent = `Wattglass ${s.current}`;
  $("update-result").textContent = UPDATE_TEXT[kind](s);
  $("update-result").style.color = /failed|bad_/.test(kind) ? "#ff6961" : "";
  $("btn-update").disabled = kind === "checking" || kind === "downloading";
}

$("btn-update").addEventListener("click", () => invoke("check_updates"));

// --- salvataggio automatico
for (const id of ["budget", "price", "f1", "f2", "f3", "shelly-host", "cpu-idle", "cpu-max", "gpu-fallback", "base-w", "psu"]) {
  $(id).addEventListener("input", () => save());
}
// passando a valori manuali si parte da quelli automatici, non da numeri a caso
$("cpu-auto").addEventListener("change", () => {
  if (!$("cpu-auto").checked && hw) {
    cfg.cpu_idle_w = hw.cpu_auto_idle;
    cfg.cpu_max_w = hw.cpu_auto_max;
  }
});
for (const id of ["bands", "shelly-mon", "cpu-auto", "on-top", "autostart"]) {
  $(id).addEventListener("change", () => { fillDerived(); save(true); });
}

(async () => {
  [cfg, hw] = await Promise.all([invoke("get_config"), invoke("get_hw")]);
  fill();
  const snap = await invoke("get_snapshot");
  renderMonitors(snap.monitors || []);
  await renderHistory();
  await listen("sample", (e) => renderMonitors(e.payload.monitors || []));
  await listen("update-status", (e) => renderUpdate(e.payload));
  renderUpdate(await invoke("update_status"));
  setInterval(renderHistory, 60000);
  invoke("show_window");
})();
