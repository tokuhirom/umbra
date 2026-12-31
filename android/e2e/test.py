"""使う人と同じように画面を操作し、PicoCalc の役のシミュレータから原稿を送る。run.sh から呼ぶ。"""

import pathlib
import re
import subprocess
import sys
import threading
import time
import xml.etree.ElementTree as ElementTree

APK, SIM, WORK = sys.argv[1], sys.argv[2], pathlib.Path(sys.argv[3])
LINK = pathlib.Path(__file__).resolve().parents[2] / "tools/ble-link.py"
APP = "io.github.tokuhirom.umbra"
VAULT = "/sdcard/Documents"
CARD = WORK / "card"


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


def tap(pattern, timeout=30):
    """文字が `pattern` に合う部品が出るのを待って押す。"""
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        nodes = screen()
        if node := find(pattern, nodes):
            left, top, right, bottom = map(int, re.findall(r"\d+", node.get("bounds")))
            print(f"tap {node.get('text')!r}")
            shell(f"input tap {(left + right) // 2} {(top + bottom) // 2}")
            return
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
    link = f"{sys.executable} {LINK} android-netsim --state {WORK / 'state'} {link_options}"
    started = time.monotonic()
    result = subprocess.run(
        [SIM, "--link", link, "--script", f"{keys}<esc>y", str(CARD)], capture_output=True, timeout=180
    )
    output = result.stdout.decode()
    messages = result.stderr.decode()
    print(f"sync {time.monotonic() - started:.1f}s", messages.strip().replace("\n", " / "))
    if (result.returncode == 0) != ok:
        print("\n".join(output.splitlines()[-23:]))
        raise AssertionError(f"umbra-sim exited with {result.returncode}")
    return output, messages


def vault():
    names = shell(f"cd {VAULT} && find . -type f").split("\n")
    return {name[2:]: adb("exec-out", f"cat '{VAULT}/{name[2:]}'").decode() for name in names if name}


def expect(files):
    actual = vault()
    assert actual == files, f"\nexpected {summary(files)}\nactual   {summary(actual)}"


def summary(files):
    return {name: (len(text), text[:40]) for name, text in files.items()}


def step(name):
    print(f"\n== {name}")


def main():
    step("画面から設定する")
    shell("logcat -c")
    shell(f"am start -W -n {APP}/.MainActivity")
    tap("受け取る")
    tap("Allow")
    tap("Allow")  # 通知
    tap("Use this folder")
    tap("Allow")
    wait_for("advertising", is_waiting)

    step("ペアリングして、書いたものを送る")
    failure = []

    def accept():
        try:
            wait_for("a pairing request", lambda: "pair" in shell("dumpsys notification --noredact").lower() or find("Pair.*", screen()))
            if not find("Pair", screen()):
                shell("cmd statusbar expand-notifications")
                tap("Pair.*")
            tap("Pair")
        except Exception as e:
            failure.append(e)

    accepting = threading.Thread(target=accept)
    accepting.start()
    try:
        output, _ = sync("watashinonamae<space><enter>")
    finally:
        accepting.join()
        if failure:
            print("pairing:", failure[0])
    assert "送済" in output and "--:--" not in output, output
    expect({"無題.md": "私の名前"})
    shell("cmd statusbar collapse")

    step("書き足すと、同じファイルが新しくなる")
    sync("<end>- - ")
    expect({"無題.md": "私の名前- - "})

    step("スマホで書き換えたものは残す")
    adb("exec-in", f"cat > {VAULT}/無題.md", data="スマホで書いた".encode())
    sync("<end>- ")
    conflict = {"無題.md": "スマホで書いた", "無題 (PicoCalc).md": "私の名前- - - "}
    expect(conflict)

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

    step("アプリを更新しても受け取り続ける")
    shell("logcat -c")
    adb("install", "-r", APK)
    wait_for("advertising", is_waiting)
    sync("- ")
    assert vault()["日記/長い.md"].startswith("わがはい- 輩は猫"), summary(vault())

    step("受け取りを止める")
    shell(f"am start -W -n {APP}/.MainActivity")
    nodes = screen()
    assert any("日記/長い.md" in n.get("text", "") for n in nodes), [n.get("text") for n in nodes]
    tap("受け取る")
    wait_for("the service to stop", lambda: "state: 止まっています" in log())
    sync("", "--scan 5", ok=False)
    print("\nOK")


if __name__ == "__main__":
    main()
