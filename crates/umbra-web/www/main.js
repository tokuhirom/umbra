// 画面と、辞書の取得、文章の保存を受け持つ。変換と描画は umbra_web.wasm の中。

import { mountKeyboard } from "./keyboard.js";

const SIZE = 320;
const TEXT_KEY = "umbra:text";
const SETTINGS_KEY = "umbra:settings";
const KEYBOARD_KEY = "umbra:keyboard";
const DICTS = [
  { file: "2000000-512.umd", label: "2MB" },
  { file: "6500000-512.umd", label: "6.5MB" },
  { file: "10000000-1024.umd", label: "10MB" },
];
const KEYS = new Set([
  "Enter", "Escape", "Tab", "Backspace", "Delete", "Home", "End", "F1", "F2", "F3", "F4",
  "ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight",
]);

const $ = (id) => document.getElementById(id);
const canvas = $("screen");
const context = canvas.getContext("2d");
const settings = ["dict", "method", "margin", "phrases", "scale"].map($);
const encoder = new TextEncoder();
const decoder = new TextDecoder();

let wasm;
/** 文章をこのタブが保存してよいか。 */
let ownsText = false;
let saveTimer = 0;
/** 選び直しが続いたとき、最後に選んだものだけを使うための番号。 */
let choice = 0;

// ---- wasm とのやりとり

function send(data) {
  const bytes = typeof data === "string" ? encoder.encode(data) : data;
  const at = wasm.umbra_input(bytes.length);
  new Uint8Array(wasm.memory.buffer, at, bytes.length).set(bytes);
}

function text() {
  const length = wasm.umbra_text();
  return decoder.decode(new Uint8Array(wasm.memory.buffer, wasm.umbra_output(), length));
}

function draw() {
  const pixels = new Uint8ClampedArray(wasm.memory.buffer, wasm.umbra_pixels(), SIZE * SIZE * 4);
  context.putImageData(new ImageData(pixels, SIZE, SIZE), 0, 0);
}

// ---- 文章と設定の保存

function load(key) {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

function store(key, value) {
  try {
    localStorage.setItem(key, value);
    return true;
  } catch {
    return false;
  }
}

function saveText() {
  clearTimeout(saveTimer);
  saveTimer = 0;
  if (!ownsText) return false;
  const ok = store(TEXT_KEY, text());
  if (!ok) warn("ブラウザに保存できません。閉じる前に文章をコピーしてください。");
  return ok;
}

function warn(message) {
  $("warning").textContent = message;
  $("warning").hidden = false;
}

/** 2 つのタブが互いの文章を上書きしないよう、先に開いたタブだけが保存する。 */
async function claimText() {
  if (!navigator.locks) return true;
  return new Promise((resolve) => {
    navigator.locks
      .request("umbra:text", { ifAvailable: true }, (lock) => {
        resolve(lock !== null);
        // タブを閉じるまで手放さない
        return lock && new Promise(() => {});
      })
      .catch(() => resolve(true));
  });
}

// ---- 辞書と方式

async function fetchBytes(url, onProgress) {
  const response = await fetch(url);
  if (!response.ok) throw new Error(`${url}: ${response.status}`);
  const chunks = [];
  let length = 0;
  for (const reader = response.body.getReader(); ; ) {
    const { done, value } = await reader.read();
    if (done) break;
    chunks.push(value);
    length += value.length;
    onProgress?.(length);
  }
  const bytes = new Uint8Array(length);
  let at = 0;
  for (const chunk of chunks) {
    bytes.set(chunk, at);
    at += chunk.length;
  }
  return bytes;
}

/** 辞書を wasm に渡し、番号を返す。一度読んだものは使い回す。 */
function loadDictionary(dict, onProgress) {
  dict.loading ??= fetchBytes(`dict/${dict.file}`, onProgress)
    .then((bytes) => {
      send(bytes);
      const index = wasm.umbra_add_dictionary();
      if (index < 0) throw new Error(`${dict.file}: 辞書の形式が違います`);
      return index;
    })
    .catch((error) => {
      dict.loading = undefined;
      throw error;
    });
  return dict.loading;
}

function methodName() {
  switch ($("method").value) {
    case "open":
      return `open${$("margin").value}`;
    case "longest":
      return `longest${$("phrases").value}`;
    default:
      return "lattice";
  }
}

function label() {
  return `${DICTS[$("dict").value].label} の辞書、${methodName()}`;
}

async function applySettings() {
  const mine = ++choice;
  $("margin-field").hidden = $("method").value !== "open";
  $("phrases-field").hidden = $("method").value !== "longest";
  canvas.style.setProperty("--width", `${SIZE * $("scale").value}px`);
  store(SETTINGS_KEY, JSON.stringify(Object.fromEntries(settings.map((e) => [e.id, e.value]))));

  if (!settings.every((e) => e.checkValidity() && e.value !== "")) {
    $("status").textContent = "開く強さか N の値が範囲の外です";
    return;
  }
  const dict = DICTS[$("dict").value];
  try {
    const index = await loadDictionary(dict, (length) => {
      if (mine === choice) {
        $("status").textContent = `${dict.label} の辞書を読み込んでいます (${(length / 1e6).toFixed(1)}MB)`;
      }
    });
    if (mine !== choice) return;
    const start = performance.now();
    send(methodName());
    wasm.umbra_choose(index);
    draw();
    showTime(start);
  } catch (error) {
    console.error(error);
    if (mine === choice) $("status").textContent = `${dict.label} の辞書を読み込めませんでした`;
  }
}

function showTime(start) {
  $("status").textContent = `${label()}、${(performance.now() - start).toFixed(1)} ms`;
}

function restoreSettings() {
  $("dict").append(...DICTS.map((dict, i) => new Option(dict.label, i)));
  let saved = {};
  try {
    saved = JSON.parse(load(SETTINGS_KEY)) ?? {};
  } catch {
    // 壊れていたら初期値のまま使う
  }
  for (const element of settings) {
    const initial = element.value;
    if (typeof saved[element.id] === "string") element.value = saved[element.id];
    if (element.value === "" || !element.checkValidity()) element.value = initial;
  }
}

// ---- 入力

function onKey(event) {
  // PC の日本語入力が処理中のキー
  if (event.isComposing || event.key === "Process") {
    $("status").textContent = "PC の日本語入力をオフにしてください";
    return;
  }
  if (event.metaKey || event.altKey) return;
  const key = event.code === "Space" ? " " : event.key;
  if (press(key, event.shiftKey, event.ctrlKey)) event.preventDefault();
}

/** キーを 1 つ処理する。使わないキーなら偽を返す。 */
function press(key, shift, ctrl) {
  if (ctrl) {
    if (key !== " ") return false;
    key = "F1";
  }
  if (!KEYS.has(key) && !/^[ -~]$/.test(key)) return false;

  if (key === "F2" || key === "F3") {
    const select = $(key === "F2" ? "method" : "dict");
    select.selectedIndex = (select.selectedIndex + 1) % select.length;
    applySettings();
    return true;
  }
  const start = performance.now();
  send(key);
  if (wasm.umbra_key(shift)) wasm.umbra_saved(saveText());
  else saveTimer ||= setTimeout(saveText, 500);
  draw();
  showTime(start);
  return true;
}

/** 画面のキーボードは、指で操作する端末では初めから出す。 */
function setUpKeyboard() {
  const shown = $("keyboard-shown");
  const saved = load(KEYBOARD_KEY);
  shown.checked = saved === null ? matchMedia("(hover: none) and (pointer: coarse)").matches : saved === "1";
  const apply = () => document.body.classList.toggle("with-keyboard", shown.checked);
  shown.addEventListener("change", () => {
    store(KEYBOARD_KEY, shown.checked ? "1" : "0");
    apply();
  });
  apply();
}

/** 1 回目で確かめ、続けて押したときだけ消す。 */
function onClear() {
  const button = $("clear");
  if (!button.dataset.armed) {
    button.dataset.armed = "1";
    button.textContent = "もう一度押すと消えます";
    return;
  }
  disarmClear();
  send("");
  wasm.umbra_open();
  saveText();
  draw();
  canvas.focus();
}

function disarmClear() {
  delete $("clear").dataset.armed;
  $("clear").textContent = "すべて消す";
}

async function onCopy() {
  try {
    await navigator.clipboard.writeText(text());
    $("status").textContent = "確定した文章をコピーしました";
  } catch {
    $("status").textContent = "コピーできませんでした";
  }
}

function onDownload() {
  const url = URL.createObjectURL(new Blob([text()], { type: "text/plain" }));
  const link = document.createElement("a");
  link.href = url;
  link.download = "memo.md";
  link.click();
  setTimeout(() => URL.revokeObjectURL(url), 10_000);
}

async function start() {
  restoreSettings();
  setUpKeyboard();
  const module = await fetchBytes("umbra_web.wasm");
  wasm = (await WebAssembly.instantiate(module)).instance.exports;
  ownsText = await claimText();
  if (!ownsText) warn("別のタブで開いているので、このタブの文章は保存しません。");
  send(load(TEXT_KEY) ?? "");
  wasm.umbra_open();
  draw();
  await applySettings();

  canvas.addEventListener("keydown", onKey);
  mountKeyboard($("keyboard"), press);
  for (const element of settings) element.addEventListener("change", applySettings);
  $("copy").addEventListener("click", onCopy);
  $("clear").addEventListener("click", onClear);
  $("clear").addEventListener("blur", disarmClear);
  // 埋め込まれた枠の中ではダウンロードが止められることがある
  if (window.top === window) $("download").addEventListener("click", onDownload);
  else $("download").hidden = true;
  addEventListener("pagehide", saveText);
  document.addEventListener("visibilitychange", () => document.hidden && saveText());
  canvas.focus();
}

start().catch((error) => {
  console.error(error);
  $("status").textContent = "読み込めませんでした。ページを開き直してください";
});
