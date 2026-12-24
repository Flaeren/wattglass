"use strict";
const T = window.__TAURI__;
const invoke = T.core.invoke;
const listen = T.event.listen;
const $ = (id) => document.getElementById(id);

// Linux: niente Acrylic di Windows, la finestra ha un fondo scuro suo (vedi settings.css)
if (/Linux/.test(navigator.userAgent)) {
  document.documentElement.dataset.os = "linux";
  $("autostart-label").textContent = "Avvia all'accesso";
  $("autostart-label").dataset.en = "Start at login";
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

function flashSaved(text = L("Salvato", "Saved")) {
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
  c.language = $("language").value;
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
      // lingua cambiata: la finestra riparte con quella nuova
      if ((await invoke("get_lang")) !== LANG) return location.reload();
      fillDerived();
      flashSaved();
    } catch (err) {
      flashSaved(L("Errore: ", "Error: ") + err);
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
  $("language").value = cfg.language;
  fillDerived();
}

function fillDerived() {
  $("bands-box").hidden = !$("bands").checked;
  $("price").disabled = $("bands").checked;
  const b = cfg.tariff.bill;
  const when = b
    ? L(`Dalla bolletta caricata il ${b.loaded_at}${b.period ? " (periodo " + b.period + ")" : ""}`,
        `From the bill loaded on ${b.loaded_at}${b.period ? " (period " + b.period + ")" : ""}`)
    : "";
  $("bill-source").textContent = !b
    ? L("Prezzo indicativo: carica una bolletta per avere il tuo.", "Indicative price: load a bill to get yours.")
    : b.energy_price > 0
      ? L(`${when}: quota consumi ${nf(4).format(b.energy_price)} + accise ${nf(4).format(b.excise)} €/kWh, più IVA ${nf(0).format(b.vat_pct)}%.`,
          `${when}: energy ${nf(4).format(b.energy_price)} + excise ${nf(4).format(b.excise)} €/kWh, plus ${nf(0).format(b.vat_pct)}% VAT.`)
      : L(`${when}: ${eur(b.total_eur)} ÷ ${nf(0).format(b.kwh)} kWh, quote fisse comprese.`,
          `${when}: ${eur(b.total_eur)} ÷ ${nf(0).format(b.kwh)} kWh, fixed charges included.`);

  const precise = cfg.precise_enabled;
  $("mode-est").classList.toggle("on", !precise);
  $("mode-precise").classList.toggle("on", precise);
  $("precise-box").hidden = !precise;
  $("mode-hint").textContent = precise
    ? L("I watt arrivano dalla presa. Se la presa non risponde, il widget torna alla stima finché non la ritrova.",
        "The watts come from the plug. If it does not answer, the widget goes back to the estimate until it finds it again.")
    : L("Calcolo approssimato: CPU dal carico, scheda video NVIDIA misurata, monitor dalla misura dello schermo, il resto fisso. Errore tipico ±20–30%.",
        "Approximation: CPU from load, NVIDIA card measured, monitors from screen size, the rest fixed. Typical error ±20–30%.");

  if (hw) {
    $("cpu-name").textContent = hw.cpu_name;
    $("gpu-name").textContent = hw.gpu_measured
      ? `${hw.gpu_name} · ${L("watt letti dal driver", "watts read from the driver")}`
      : `${hw.gpu_name} · ${L("nessuna lettura diretta, uso il valore sotto", "no direct reading, using the value below")}`;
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
    box.innerHTML = `<p class="hint">${L("Nessun monitor rilevato.", "No monitor detected.")}</p>`;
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
    meta.textContent = `${nf(0).format(m.diagonal_in)}″ ${L("circa · stima", "approx. · estimate")} ${nf(0).format(m.estimated_w)} W`;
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
    box.innerHTML = `<p class="empty">${L("Ancora nessun dato: torna domani.", "No data yet: come back tomorrow.")}</p>`;
    return;
  }
  const max = Math.max(...days.map(([, d]) => d.wh), 1);
  const todayKey = new Date().toLocaleDateString("sv-SE");
  for (const [k, d] of days) {
    const col = document.createElement("div");
    col.className = "day" + (k === todayKey ? " today" : "");
    const kwh = d.wh / 1000;
    col.title = `${k.split("-").reverse().join("/")}: ${nf(2).format(kwh)} kWh · ${eur(d.cost)}`;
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
      $("btn-bill").textContent = files.length > 1 ? L(`Lettura ${i + 1} di ${files.length}…`, `Reading ${i + 1} of ${files.length}…`) : L("Lettura in corso…", "Reading…");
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
      ? L("Non trovo la riga «Quota consumi» (€/kWh): scrivila a mano, oppure aggiungi la foto della pagina con lo «Scontrino dell'energia».",
          "I cannot find the “Quota consumi” line (€/kWh): type it by hand, or add a photo of the page with the “Scontrino dell'energia”.")
      : merged.total_eur == null || merged.kwh == null ? L("Non ho trovato tutti i numeri: completa a mano i campi vuoti.", "Some figures are missing: fill in the empty fields by hand.") : "";
    const noTax = merged.energy_price != null && (merged.excise == null || merged.vat_pct == null)
      ? L("Accise o IVA non trovate: di solito stanno nella pagina «Dettaglio fiscale». Aggiungila, o scrivile a mano.",
          "Excise or VAT not found: they are usually on the “Dettaglio fiscale” page. Add it, or type them by hand.")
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
    $("btn-bill").textContent = L("Carica bolletta", "Load bill");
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
  for (const s of [...(r.sources || []).map((x) => L("Letto da ", "Read from ") + x), ...(r.evidence || [])]) {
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
    ? L(`Un kWh in più ti costa ${nf(4).format(marginal)} €`, `One more kWh costs you €${nf(4).format(marginal)}`)
    : avg != null ? L(`${nf(4).format(avg)} €/kWh di media, quote fisse comprese`, `${nf(4).format(avg)} €/kWh on average, fixed charges included`) : "";
  const fixed = billFixed != null ? ` (${eur(billFixed)} ${L("più IVA", "plus VAT")})` : "";
  $("bill-avg").textContent = marginal != null && avg != null
    ? L(`Totale diviso i kWh fa ${nf(4).format(avg)} €/kWh: la differenza sono le quote fisse${fixed}, che non dipendono da quanto consumi.`,
        `Total divided by kWh is ${nf(4).format(avg)} €/kWh: the difference is the fixed charges${fixed}, which do not depend on how much you use.`)
    : marginal == null && avg != null ? L("Senza la quota consumi uso la media: sovrastima il costo del PC.", "Without the energy charge I use the average: it overstates the cost of the PC.") : "";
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
    flashSaved(L("Prezzo aggiornato", "Price updated"));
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
  out.textContent = L("Provo…", "Testing…");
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
    out.textContent = L(`${n} giorni salvati in ${path}`, `${n} days saved to ${path}`);
  } catch (err) {
    out.textContent = L("Non riesco a salvare: ", "Cannot save: ") + err;
  }
});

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
for (const id of ["bands", "shelly-mon", "cpu-auto", "on-top", "autostart", "language"]) {
  $(id).addEventListener("change", () => { fillDerived(); save(true); });
}

// --- aggiornamenti
function renderUpdate(u) {
  if (!u) return;
  $("up-version").textContent = `Wattglass ${u.current}`;
  const when = u.checked_at ? new Date(u.checked_at).toLocaleTimeString(locale(), { hour: "2-digit", minute: "2-digit" }) : "";
  $("up-status").textContent = {
    idle: L("Il primo controllo parte poco dopo l'avvio.", "The first check runs shortly after start."),
    checking: L("Controllo…", "Checking…"),
    latest: L(`È l'ultima versione (controllato alle ${when}).`, `This is the latest version (checked at ${when}).`),
    installing: L(`Scarico e installo la ${u.version}: il widget riparte da solo.`, `Downloading and installing ${u.version}: the widget restarts by itself.`),
    manual: L(`C'è la ${u.version}. Questa copia non si aggiorna da sola: scaricala e sostituiscila.`, `${u.version} is out. This copy does not update itself: download it and replace this one.`),
    failed: L(`Non riuscito alle ${when}: ${u.error}`, `Failed at ${when}: ${u.error}`),
    off: L("Compilazione di sviluppo: nessun controllo.", "Development build: no checks."),
  }[u.state] || "";
  $("btn-download").hidden = !(u.state === "manual" || (u.state === "failed" && u.version));
  $("btn-check").disabled = u.state === "checking" || u.state === "installing";
}
$("btn-check").addEventListener("click", () => invoke("check_updates"));
$("btn-download").addEventListener("click", () => invoke("open_releases"));

(async () => {
  applyLang(await invoke("get_lang"));
  await listen("update-status", (e) => renderUpdate(e.payload));
  renderUpdate(await invoke("get_update_status"));
  [cfg, hw] = await Promise.all([invoke("get_config"), invoke("get_hw")]);
  fill();
  const snap = await invoke("get_snapshot");
  renderMonitors(snap.monitors || []);
  await renderHistory();
  await listen("sample", (e) => renderMonitors(e.payload.monitors || []));
  setInterval(renderHistory, 60000);
  invoke("show_window");
})();
