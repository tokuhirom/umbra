// 画面に出すキーボード。並びと Shift で変わるキーは PicoCalc の実機と同じ。

/** [キー, Shift を押したときのキー, 表示, 補足, 幅 (キー 1 個が 4)]。省いたものはキーから決める。 */
const ROWS = [
  [["ArrowUp", , "↑", , 12], ["F1", , , "あ/A", 5.6], ["F2", , , "方式", 5.6], ["F3", , , "辞書", 5.6], ["F4", , , , 5.6], ["F5", , , , 5.6]],
  [["ArrowLeft", , "←", , 6], ["ArrowRight", , "→", , 6], ["Escape", , "Esc", , 5.6], ["Tab", "Home", , "Home", 5.6], ["CapsLock", , "Caps", , 5.6], ["Delete", "End", "Del", "End", 5.6], ["Backspace", , "⌫", , 5.6]],
  [["ArrowDown", , "↓", , 12], ["`", "~"], ["/", "?"], ["\\", "|"], ["-", "_"], ["=", "+"], ["[", "{"], ["]", "}"]],
  [["1", "!"], ["2", "@"], ["3", "#"], ["4", "$"], ["5", "%"], ["6", "^"], ["7", "&"], ["8", "*"], ["9", "("], ["0", ")"]],
  letters("qwertyuiop"),
  [...letters("asdfghjkl"), ["Enter", , "⏎"]],
  [...letters("zxcvbnm"), [",", "<"], [".", ">"]],
  [["Shift", , , , 6.8], ["Control", , "Ctrl"], ["Alt"], [" ", , "␣", , 10.4], [";", ":"], ["'", '"'], ["Shift", , , , 6.8]],
];
const UNUSED = new Set(["F4", "F5", "Alt"]);
const REPEATS = new Set(["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight", "Backspace", "Delete"]);
const REPEAT_DELAY = 400;
const REPEAT_INTERVAL = 60;
const NAMES = { " ": "Space", ArrowUp: "上", ArrowDown: "下", ArrowLeft: "左", ArrowRight: "右" };

function letters(row) {
  return [...row].map((c) => [c, c.toUpperCase(), c.toUpperCase()]);
}

/**
 * `root` にキーを並べ、押されるたびに `press(キー, Shift, Ctrl)` を呼ぶ。キーの名前は `KeyboardEvent.key` と同じ。
 *
 * Shift と Ctrl は、押したままほかのキーを押しても、先に 1 回押しておいても効く。
 */
export function mountKeyboard(root, press) {
  const modifiers = {
    Shift: { held: 0, used: false, next: false },
    Control: { held: 0, used: false, next: false },
  };
  let caps = false;

  const active = (name) => modifiers[name].held > 0 || modifiers[name].next;

  function showModifiers() {
    for (const button of root.children) {
      const { key } = button.dataset;
      const on = key === "CapsLock" ? caps : key in modifiers && active(key);
      button.classList.toggle("on", on);
    }
  }

  function down(key, shifted) {
    if (key in modifiers) {
      modifiers[key].held += 1;
      modifiers[key].used = false;
    } else if (key === "CapsLock") {
      caps = !caps;
    } else {
      const shift = active("Shift");
      const upper = /^[a-z]$/.test(key) ? shift !== caps : shift;
      press(upper && shifted ? shifted : key, shift, active("Control"));
      for (const modifier of Object.values(modifiers)) {
        modifier.used = true;
        modifier.next = false;
      }
    }
    showModifiers();
  }

  function up(key) {
    if (!(key in modifiers)) return;
    const modifier = modifiers[key];
    modifier.held -= 1;
    // 単独で押して離したら、次の 1 回に効かせる。もう一度押すとやめる
    if (!modifier.used) modifier.next = !modifier.next;
    showModifiers();
  }

  ROWS.forEach((row, y) => {
    for (const [key, shifted, label = key, note, width = 4] of row) {
      const button = document.createElement("button");
      button.type = "button";
      button.tabIndex = -1;
      button.dataset.key = key;
      button.ariaLabel = NAMES[key] ?? key;
      button.disabled = UNUSED.has(key);
      button.style.gridColumn = `span ${Math.round(width * 5)}`;
      // Enter は 2 段ぶんの高さ
      button.style.gridRow = key === "Enter" ? `${y + 1} / span 2` : `${y + 1}`;
      button.classList.toggle("word", label.length > 1);
      button.append(label);
      const small = note ?? (label === key ? shifted : undefined);
      if (small) button.append(Object.assign(document.createElement("small"), { textContent: small }));

      let timer = 0;
      let pointer = null;
      button.addEventListener("pointerdown", (event) => {
        event.preventDefault();
        if (pointer !== null) return;
        pointer = event.pointerId;
        button.setPointerCapture(pointer);
        button.classList.add("down");
        down(key, shifted);
        if (REPEATS.has(key)) {
          const repeat = () => {
            down(key, shifted);
            timer = setTimeout(repeat, REPEAT_INTERVAL);
          };
          timer = setTimeout(repeat, REPEAT_DELAY);
        }
      });
      // 指を離したときも、操作が取り消されたときも届く
      button.addEventListener("lostpointercapture", (event) => {
        if (event.pointerId !== pointer) return;
        pointer = null;
        clearTimeout(timer);
        button.classList.remove("down");
        up(key);
      });
      // 読み上げソフトなど、指やマウスを使わない操作
      button.addEventListener("click", (event) => {
        if (event.detail !== 0 || pointer !== null) return;
        down(key, shifted);
        up(key);
      });
      root.append(button);
    }
  });
  root.addEventListener("contextmenu", (event) => event.preventDefault());
}
