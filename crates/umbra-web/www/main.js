// 画面と、辞書の取得、文章の保存を受け持つ。変換と描画は umbra_web.wasm の中。

import { mountKeyboard } from "./keyboard.js";

const SIZE = 320;
/** このあとにパスを付けたものが、1 つのファイルになる。 */
const FILE_PREFIX = "umbra:file:";
/** ファイルが 1 つだけだった版の文章。 */
const OLD_TEXT_KEY = "umbra:text";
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
const settings = ["dict", "place", "method", "margin", "phrases", "pace", "scale"].map($);
const encoder = new TextEncoder();
const decoder = new TextDecoder("utf-8", { ignoreBOM: true });

let wasm;
/** ファイルの置き場所。`localStorage` と同じ使い方をする。 */
let files;
let saveTimer = 0;
let clockTimer = 0;
let searchTimer = 0;
/** まだ処理していない操作。 */
const tasks = [];
/** 実機なら前の操作を処理している間。 */
let busy = false;
/** 選び直しが続いたとき、最後に選んだものだけを使うための番号。 */
let choice = 0;

// ---- wasm とのやりとり

function send(data) {
  const bytes = typeof data === "string" ? encoder.encode(data) : data;
  const at = wasm.umbra_input(bytes.length);
  new Uint8Array(wasm.memory.buffer, at, bytes.length).set(bytes);
}

function receive(at, length) {
  return decoder.decode(new Uint8Array(wasm.memory.buffer, at, length));
}

function text() {
  const length = wasm.umbra_text();
  return receive(wasm.umbra_output(), length);
}

function fileName() {
  const length = wasm.umbra_name();
  return receive(wasm.umbra_output(), length) || "無題.md";
}

/** wasm から呼ばれる、ファイルの読み書き。 */
const imports = {
  umbra_store_get(path, length) {
    const data = files.getItem(FILE_PREFIX + receive(path, length));
    if (data === null) return 0;
    send(data);
    return 1;
  },
  umbra_store_set(path, length, data, dataLength) {
    try {
      files.setItem(FILE_PREFIX + receive(path, length), receive(data, dataLength));
      return 1;
    } catch (error) {
      console.error(error);
      warn("ブラウザに保存できません。閉じる前に文章をコピーしてください。");
      return 0;
    }
  },
  umbra_store_remove(path, length) {
    files.removeItem(FILE_PREFIX + receive(path, length));
  },
  umbra_store_paths() {
    send(filePaths().sort().join("\n"));
  },
};

function filePaths() {
  const keys = Array.from({ length: files.length }, (_, i) => files.key(i));
  return keys.filter((key) => key.startsWith(FILE_PREFIX)).map((key) => key.slice(FILE_PREFIX.length));
}

/** このタブを閉じるまでだけ残る置き場所。 */
class TemporaryFiles {
  #items = new Map();
  get length() {
    return this.#items.size;
  }
  key(index) {
    return [...this.#items.keys()][index] ?? null;
  }
  getItem(key) {
    return this.#items.get(key) ?? null;
  }
  setItem(key, value) {
    this.#items.set(key, value);
  }
  removeItem(key) {
    this.#items.delete(key);
  }
}

function draw() {
  // 呼ぶとメモリが広がって buffer が替わることがあるので、先に呼ぶ
  const at = wasm.umbra_pixels();
  const pixels = new Uint8ClampedArray(wasm.memory.buffer, at, SIZE * SIZE * 4);
  context.putImageData(new ImageData(pixels, SIZE, SIZE), 0, 0);
}

/** 操作を処理して画面に出す。実機での時間を見積もるときは、そのぶん遅らせる。 */
function run(task) {
  tasks.push(task);
  if (!busy) work();
}

/** 実機と同じく、溜まった操作をすべて処理してから 1 回だけ描く。 */
function work() {
  busy = true;
  const start = performance.now();
  for (const task of tasks.splice(0)) task();
  const wait = wasm.umbra_refresh();
  const spent = performance.now() - start;
  const finish = () => {
    busy = false;
    draw();
    showTime(spent);
    if (tasks.length > 0) work();
    else if (wasm.umbra_is_searching()) {
      // 間にキー入力を挟めるよう、少しずつ進める
      clearTimeout(searchTimer);
      searchTimer = setTimeout(run, 0, wasm.umbra_search);
    }
  };
  if (wait > spent) setTimeout(finish, wait - spent);
  else finish();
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

function autosave() {
  saveTimer = 0;
  run(wasm.umbra_autosave);
}

/** ページを離れるときの保存。 */
function suspend() {
  clearTimeout(saveTimer);
  saveTimer = 0;
  // あとから処理する機会がないので、待たずに済ませる
  for (const task of tasks.splice(0)) task();
  wasm.umbra_suspend();
  wasm.umbra_refresh();
  draw();
}

/** ファイルの置き場所を決める。使えないときと別のタブが使っているときは、写しで動かす。 */
async function openFiles() {
  let mine;
  try {
    mine = await claimFiles();
    files = localStorage;
    adoptOldText();
  } catch (error) {
    console.error(error);
    files = new TemporaryFiles();
    warn("ブラウザに保存できません。閉じる前に文章をコピーしてください。");
    return;
  }
  if (mine) return;
  const copy = new TemporaryFiles();
  for (const path of filePaths()) copy.setItem(FILE_PREFIX + path, files.getItem(FILE_PREFIX + path));
  files = copy;
  warn("別のタブで開いているので、このタブの文章は保存しません。");
}

/** ファイルが 1 つだけだった版の文章を memo.md にする。書けたと確かめてから、元を消す。 */
function adoptOldText() {
  const old = files.getItem(OLD_TEXT_KEY);
  if (old === null) return;
  if (old !== "") {
    let name = "memo.md";
    for (let i = 2; files.getItem(FILE_PREFIX + name) !== null; i++) name = `memo ${i}.md`;
    files.setItem(FILE_PREFIX + name, old);
    files.setItem(`${FILE_PREFIX}.umbra/recent`, `0\t${name}\n`);
  }
  files.removeItem(OLD_TEXT_KEY);
}

function warn(message) {
  $("warning").textContent = message;
  $("warning").hidden = false;
}

/** 2 つのタブが互いの文章を上書きしないよう、先に開いたタブだけが保存する。 */
async function claimFiles() {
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
  const place = $("place").value === "card" ? " (語は SD)" : "";
  return `${DICTS[$("dict").value].label} の辞書${place}、${methodName()}`;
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
    run(() => {
      send($("pace").value);
      wasm.umbra_pace();
      send(methodName());
      wasm.umbra_choose(index, $("place").value === "card");
    });
  } catch (error) {
    console.error(error);
    if (mine === choice) $("status").textContent = `${dict.label} の辞書を読み込めませんでした`;
  }
}

/** 実機での見積もりを出す。見積もらないなら、ブラウザでかかった時間を出す。 */
function showTime(spent) {
  const length = wasm.umbra_time();
  const time = receive(wasm.umbra_output(), length) || `${spent.toFixed(1)} ms`;
  $("status").textContent = `${label()}、${time}`;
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

// ---- 最上部の表示

/** 時計を進める。次は、分が変わるときに呼ばれる。 */
function tick() {
  clearTimeout(clockTimer);
  const now = new Date();
  run(() => wasm.umbra_clock(Math.floor(now / 1000), -now.getTimezoneOffset()));
  clockTimer = setTimeout(tick, 60_000 - (now % 60_000) + 50);
}

function showFakes() {
  run(() => {
    send($("battery").value);
    wasm.umbra_battery();
    send($("sync").value);
    wasm.umbra_sync();
  });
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
  run(() => {
    send(key);
    wasm.umbra_key(shift);
  });
  // 見積もるときは、保存で待たされる間隔も実機に合わせる
  saveTimer ||= setTimeout(autosave, $("pace").value === "off" ? 500 : 5000);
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
  for (const path of filePaths()) files.removeItem(FILE_PREFIX + path);
  run(wasm.umbra_resume);
  canvas.focus();
}

function disarmClear() {
  delete $("clear").dataset.armed;
  $("clear").textContent = "全ファイルを消す";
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
  link.download = fileName();
  link.click();
  setTimeout(() => URL.revokeObjectURL(url), 10_000);
}

async function start() {
  restoreSettings();
  setUpKeyboard();
  const module = await fetchBytes("umbra_web.wasm");
  await openFiles();
  wasm = (await WebAssembly.instantiate(module, { env: imports })).instance.exports;
  showFakes();
  tick();
  await applySettings();

  canvas.addEventListener("keydown", onKey);
  mountKeyboard($("keyboard"), press);
  for (const element of settings) element.addEventListener("change", applySettings);
  for (const id of ["battery", "sync"]) $(id).addEventListener("change", showFakes);
  $("copy").addEventListener("click", onCopy);
  $("clear").addEventListener("click", onClear);
  $("clear").addEventListener("blur", disarmClear);
  // 埋め込まれた枠の中ではダウンロードが止められることがある
  if (window.top === window) $("download").addEventListener("click", onDownload);
  else $("download").hidden = true;
  addEventListener("pagehide", suspend);
  document.addEventListener("visibilitychange", () => (document.hidden ? suspend() : tick()));
  canvas.focus();
}

start().catch((error) => {
  console.error(error);
  $("status").textContent = "読み込めませんでした。ページを開き直してください";
});
