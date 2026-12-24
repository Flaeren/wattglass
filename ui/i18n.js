"use strict";
// Lingua delle finestre. L'italiano è nell'HTML; l'inglese sta accanto, negli attributi data-en*.
// Nel codice: L("testo italiano", "English text"). La lingua la decide il programma (get_lang).
let LANG = "it";
const L = (it, en) => (LANG === "en" ? en : it);
const locale = () => (LANG === "en" ? "en-GB" : "it-IT");

const formats = new Map();
function nf(digits) {
  const key = locale() + digits;
  if (!formats.has(key)) {
    formats.set(key, new Intl.NumberFormat(locale(), { minimumFractionDigits: digits, maximumFractionDigits: digits }));
  }
  return formats.get(key);
}
const eur = (v) => (LANG === "en" ? "€" + nf(2).format(v) : nf(2).format(v) + " €");

function applyLang(lang) {
  LANG = lang === "en" ? "en" : "it";
  document.documentElement.lang = LANG;
  if (LANG !== "en") return;
  for (const el of document.querySelectorAll("[data-en]")) el.textContent = el.dataset.en;
  for (const [data, attr] of [["enTitle", "title"], ["enLabel", "aria-label"], ["enPlaceholder", "placeholder"]]) {
    const sel = "[data-" + data.replace(/[A-Z]/g, (c) => "-" + c.toLowerCase()) + "]";
    for (const el of document.querySelectorAll(sel)) el.setAttribute(attr, el.dataset[data]);
  }
}
