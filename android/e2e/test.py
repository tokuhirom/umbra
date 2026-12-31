"""使う人と同じように画面を操作し、PicoCalc の役のシミュレータと同期する。run.sh から呼ぶ。"""

import pathlib
import re
import subprocess
import sys
import threading
import time
import xml.etree.ElementTree as ElementTree

APK, SIM, LINK, WORK = *sys.argv[1:4], pathlib.Path(sys.argv[4])
RADIO = pathlib.Path(__file__).with_name("radio.py")
PORT = 7410
APP = "io.github.tokuhirom.umbra"
VAULT = "/sdcard/Documents"
CARD = WORK / "card"
# run.sh が、エミュレータを作り直してやり直す
RADIO_STALLED = 75


def adb(*args, check=True, data=None):
    result = subprocess.run(["adb", *args], input=data, capture_output=True, timeout=60)
    if check and result.returncode:
        raise RuntimeError(f"adb {args}: {result.stderr.decode()}{result.stdout.decode()}")
    return result.stdout


def shell(command, **options):
    return adb("exec-out", command, **options).decode()


def screen():
    """画面にある部品の属性。"""
    shell("uiautomator dump /sdcard/ui.xml", check=False)
    text = shell("cat /sdcard/ui.xml; rm /sdcard/ui.xml", check=False)
    try:
        return [node.attrib for node in ElementTree.fromstring(text).iter("node")]
    except ElementTree.ParseError:
        return []


def find(pattern, nodes):
    for node in nodes:
        if re.fullmatch(pattern, node.get("text", ""), re.IGNORECASE) and node.get("enabled") == "true":
            return node
    return None


def has(text, nodes):
    return any(text in node.get("text", "") for node in nodes)


def tap(pattern, timeout=30, beside="", then=""):
    """文字が `pattern` に合う部品が出るのを待って押す。`beside` を含む文も出ているときに限れる。

    `then` があれば、それを含む文が出るまで押し直す。起動した直後は、画面だけが変わって、押したことが届かないことがある。
    """
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        nodes = screen()
        if then and has(then, nodes):
            return
        if has(beside, nodes) and (node := find(pattern, nodes)):
            left, top, right, bottom = map(int, re.findall(r"\d+", node.get("bounds")))
            print(f"tap {node.get('text')!r}")
            shell(f"input tap {(left + right) // 2} {(top + bottom) // 2}")
            # 画面が出た直後は、押しても届かないことがある
            for _ in range(5):
                time.sleep(0.5)
                after = screen()
                if has(then, after) if then else after != nodes:
                    return
            continue
        time.sleep(0.5)
    raise AssertionError(f"{pattern} is not on the screen: {[n.get('text') for n in nodes if n.get('text')]}")


def wait_for(what, check, timeout=30):
    deadline = time.monotonic() + timeout
    while not check():
        if time.monotonic() > deadline:
            raise AssertionError(f"{what} did not happen")
        time.sleep(0.5)


def log():
    return shell("logcat -d -s umbra:V")


def is_waiting():
    states = re.findall(r"state: (.*)", log())
    return bool(states) and states[-1].strip() == "PicoCalc を待っています"


def sync(keys, link_options="", ok=True):
    """シミュレータでキーを打ち、同期が終わるまで待つ。"""
    CARD.mkdir(exist_ok=True)
    link = f"{LINK} 127.0.0.1:{PORT} --state {WORK / 'state'} {link_options}"
    started = time.monotonic()
    result = subprocess.run(
        [SIM, "--link", link, "--script", f"{keys}<esc>y", str(CARD)], capture_output=True, timeout=180
    )
    output = result.stdout.decode()
    messages = result.stderr.decode()
    print(f"sync {time.monotonic() - started:.1f}s", messages.strip().replace("\n", " / "))
    # 途中で諦めて次の同期に回したときも、umbra-sim は失敗にしない
    finished = result.returncode == 0 and "送済" in output
    if finished != ok:
        print("\n".join(output.splitlines()[-23:]))
        check_radio()
        raise AssertionError(f"umbra-sim exited with {result.returncode}")
    return output, messages


def check_radio():
    """仮想の BLE が止まっていたら、同期アプリの失敗と区別して終わる。

    エミュレータの Bluetooth に何も届かなくなることがある。そのときは、相手が切った後も Android は切れたことを知らない。
    """
    time.sleep(10)
    states = re.findall(r"connection state (\d)", log())
    if states and states[-1] == "2":
        print("仮想の BLE が止まりました: 切断が Android に届いていません")
        sys.exit(RADIO_STALLED)


def vault():
    names = read("find . -type f").split("\n")
    return {name[2:]: read(f"cat '{name}'") for name in names if name}


def write(name, text):
    adb("exec-in", f"cat > '{VAULT}/{name}'", data=text.encode())


def expect_card(files):
    paths = (path for path in CARD.rglob("*") if path.is_file())
    actual = {str(path.relative_to(CARD)): path.read_text() for path in paths}
    actual = {name: text for name, text in actual.items() if not name.startswith(".umbra/")}
    assert actual == files, f"\nexpected {summary(files)}\nactual   {summary(actual)}"


def read(command):
    """`adb` は、途中で切れても成功として終わることがあるので、最後まで届いたかを確かめる。"""
    text = shell(f"cd {VAULT} && {command} && echo -n '<end>'")
    assert text.endswith("<end>"), f"adb lost the output of {command}: {text[-100:]!r}"
    return text.removesuffix("<end>")


def expect(files):
    actual = vault()
    assert actual == files, f"\nexpected {summary(files)}\nactual   {summary(actual)}"


def summary(files):
    return {name: (len(text), text[:40]) for name, text in files.items()}


def step(name):
    print(f"\n== {name}")


def pair(keys="watashinonamae<space><enter>"):
    """数字を見比べて許可する人の役をしながら、同期する。"""
    failure, shown = [], []

    def accept():
        try:
            wait_for("a pairing request", lambda: "pair" in shell("dumpsys notification --noredact").lower() or find("Pair.*", screen()))
            if not find("Pair", screen()):
                shell("cmd statusbar expand-notifications")
                tap("Pair.*")
            wait_for("the pairing dialog", lambda: find("Pair", screen()))
            shown.extend(re.findall(r"\b\d{6}\b", " ".join(node.get("text", "") for node in screen())))
            tap("Pair")
        except Exception as e:
            failure.append(e)

    accepting = threading.Thread(target=accept)
    accepting.start()
    try:
        output, messages = sync(keys)
    finally:
        accepting.join()
        if failure:
            print("pairing:", failure[0])
    assert "--:--" not in output, output
    number = re.search(r"数字は (\d{6})", messages)[1]
    assert number in shown, f"PicoCalc shows {number}, Android shows {shown}"
    shell("cmd statusbar collapse")


def main():
    radio = subprocess.Popen([sys.executable, RADIO, str(PORT)], stdout=subprocess.PIPE)
    try:
        radio.stdout.readline()
        run()
    finally:
        radio.terminate()


def run():
    step("画面から設定する")
    shell("logcat -c")
    shell(f"am start -W -n {APP}/.MainActivity")
    # 前の確認が消えないうちに、次のつもりで押さないようにする
    tap("同期する", then="nearby devices")
    tap("Allow", beside="nearby devices")
    tap("Allow", beside="notifications")
    tap("Use this folder")
    tap("Allow")
    wait_for("advertising", is_waiting)

    step("ペアリングして、書いたものを送る")
    pair()
    expect({"無題.md": "私の名前"})

    step("書き足すと、同じファイルが新しくなる")
    sync("<end>- - ")
    expect({"無題.md": "私の名前- - "})

    step("スマホで足したものと消したものが、カードに届く")
    write("メモ.txt", "新しいメモ")
    sync("")
    expect_card({"無題.md": "私の名前- - ", "メモ.txt": "新しいメモ"})
    shell(f"rm '{VAULT}/メモ.txt'")
    sync("")
    expect({"無題.md": "私の名前- - "})
    expect_card({"無題.md": "私の名前- - ", ".trash/メモ.txt": "新しいメモ"})

    step("両方で書き換えたら、どちらにも両方が残る")
    write("無題.md", "スマホで書いた")
    sync("<end>- ")
    conflict = {"無題.md": "スマホで書いた", "無題 (PicoCalc).md": "私の名前- - - "}
    expect(conflict)
    expect_card(conflict | {".trash/メモ.txt": "新しいメモ"})

    step("スマホで書き換えたものが、カードに届く")
    write("無題.md", "スマホで書き足した")
    sync("")
    conflict |= {"無題.md": "スマホで書き足した"}
    expect(conflict)
    expect_card(conflict | {".trash/メモ.txt": "新しいメモ"})

    step("名前を変えると新しい名前で届き、前の名前のものは .trash に移る")
    sync("<esc>nb<enter><enter>- ")
    expect(conflict | {"b.md": "- "})
    sync("<esc>or<bs>c<enter><enter><esc>")
    conflict |= {"c.md": "- ", ".trash/b.md": "- "}
    expect(conflict)

    step("長い原稿が途中で切れても、続きから届く")
    long = "吾輩は猫である。名前はまだ無い。\n" * 2600
    (CARD / "日記").mkdir()
    (CARD / "日記/長い.md").write_text(long[1:])
    (CARD / ".umbra/recent").write_text("0\t日記/長い.md\n")
    keys = "wagahai<enter>"
    sync(keys, "--cut-after 60000", ok=False)
    expect(conflict)
    _, messages = sync("")
    sent = int(re.search(r"(\d+) バイト送りました", messages)[1])
    assert sent < len(long.encode()) - 30000, f"started over: {sent} bytes"
    expect(conflict | {"日記/長い.md": "わがはい" + long[1:]})

    step("PicoCalc が鍵をなくしたら、ペアリングし直す")
    (WORK / "state/pairing").unlink()
    pair("- ")
    assert vault()["日記/長い.md"].startswith("わがはい- 輩は猫"), summary(vault())

    step("アプリを更新しても同期できる")
    shell("logcat -c")
    adb("install", "-r", APK)
    wait_for("advertising", is_waiting)
    sync("- ")
    assert vault()["日記/長い.md"].startswith("わがはい- - 輩は猫"), summary(vault())

    step("同期を止める")
    shell(f"am start -W -n {APP}/.MainActivity")
    nodes = screen()
    assert any("日記/長い.md" in n.get("text", "") for n in nodes), [n.get("text") for n in nodes]
    tap("同期する")
    wait_for("the service to stop", lambda: "state: 止まっています" in log())
    sync("", ok=False)
    print("\nOK")


if __name__ == "__main__":
    main()
