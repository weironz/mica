"""Exercise the installed release APK through Android's native accessibility tree and touchscreen."""
import json
import re
import subprocess
import sys
import time
import uuid
import xml.etree.ElementTree as ET
from pathlib import Path

PACKAGE = "io.github.weironz.mica"
ACTIVITY = "com.longbridge.nsh.AppActivity"


def adb(*args, check=True):
    result = subprocess.run(["adb", *map(str, args)], capture_output=True, timeout=120)
    if check and result.returncode:
        detail = (result.stdout + result.stderr).decode(errors="replace").strip()
        raise RuntimeError(f"{' '.join(result.args)} failed: {detail}")
    return result


def shell(*args):
    return adb("shell", *args).stdout.decode().strip()


def resources(xml):
    # Restrict hits to Mica; an IME suggestion/notification must not prove an edit.
    return [n for n in ET.fromstring(xml).iter("node") if n.get("package") == PACKAGE]


def by_id(nodes, target):
    return next((n for n in nodes if n.get("resource-id", "").split(":id/")[-1] == target), None)


def by_label(nodes, label):
    return next((n for n in nodes if n.get("content-desc") == label), None)


def by_text(nodes, text):
    return next((n for n in nodes if n.get("text") == text
                 and n.get("class") != "android.widget.EditText"), None)


def title_field(nodes, expected):
    field = by_id(nodes, "page-title-input")
    if field is not None and any(
        child.get("text") in expected and child.get("class") == "android.widget.EditText"
        for child in field.iter("node")
    ):
        return field
    return None


def wait_for(evidence, description, predicate):
    deadline = time.monotonic() + 75
    last = ""
    while time.monotonic() < deadline:
        try:
            # Remove the previous snapshot so a failed UI dump can never pass.
            shell("rm", "-f", "/data/local/tmp/mica-smoke.xml")
            dump = adb("shell", "uiautomator", "dump", "/data/local/tmp/mica-smoke.xml")
            message = (dump.stdout + dump.stderr).decode(errors="replace").strip()
            if "ERROR:" in message:
                raise RuntimeError(message)
            data = adb("exec-out", "cat", "/data/local/tmp/mica-smoke.xml").stdout
            nodes = resources(data)
            (evidence / "latest.xml").write_bytes(data)
            result = predicate(nodes)
            if result is not None:
                return result
        except (ET.ParseError, RuntimeError) as exc:
            last = str(exc)
        time.sleep(0.5)
    raise RuntimeError(f"Timed out waiting for {description}; {last}")


def tap(node):
    left, top, right, bottom = map(int, re.fullmatch(
        r"\[(\d+),(\d+)\]\[(\d+),(\d+)\]", node.attrib["bounds"]
    ).groups())
    if right <= left or bottom <= top:
        raise RuntimeError(f"Control is not visible: {node.attrib}")
    shell("input", "tap", (left + right) // 2, (top + bottom) // 2)


def installed():
    data = shell("dumpsys", "package", PACKAGE)
    def field(key):
        match = re.search(rf"^\s*{key}=([^\r\n]+)", data, re.MULTILINE)
        if not match:
            raise RuntimeError(f"Package has no {key}")
        return match[1].strip()
    return {
        "version": field("versionName"),
        "abi": field("primaryCpuAbi"),
        "code": int(field("versionCode").split()[0]),
        "first_install": field("firstInstallTime"),
        "uid": shell("pm", "list", "packages", "-U", PACKAGE),
    }


def launch(component):
    result = shell("am", "start", "-W", "-n", component)
    if "Status: ok" not in result:
        raise RuntimeError(result)


def launcher():
    return shell("cmd", "package", "resolve-activity", "--brief", "-a", "android.intent.action.MAIN",
                 "-c", "android.intent.category.LAUNCHER", PACKAGE).splitlines()[-1]


def foreground():
    pid = shell("pidof", "-s", PACKAGE)
    state = shell("dumpsys", "activity", "activities")
    if not pid.isdigit() or not any(
        ("ResumedActivity" in line or "topResumedActivity" in line)
        and f"{PACKAGE}/{ACTIVITY}" in line for line in state.splitlines()
    ):
        raise RuntimeError("Rust activity did not stay resumed")
    return pid


def screenshot(path):
    path.write_bytes(adb("exec-out", "screencap", "-p").stdout)


def first_visible(nodes, *ids):
    for target in ids:
        n = by_id(nodes, target)
        if n is not None:
            return n
    return None


def verify(version, old, new, evidence):
    if not any(shell("getprop", prop) == "1" for prop in ("ro.kernel.qemu", "ro.boot.qemu")):
        raise RuntimeError("Use a fresh Android emulator for this upgrade smoke")
    if shell("pm", "list", "packages", PACKAGE):
        raise RuntimeError("Mica is already installed; start a fresh AVD")
    abis = shell("getprop", "ro.product.cpu.abilist").split(",")
    if "arm64-v8a" not in abis:
        raise RuntimeError(f"AVD does not support the published ARM64 APK: {abis}")
    if old == "clean":
        # First release under the rotated official release certificate: verify clean ARM64
        # install, cold-start persistence, and an in-place reinstall preserving UID & data.
        adb("install", "--abi", "arm64-v8a", new)
        baseline = installed()
        if baseline["version"] != version or baseline["abi"] != "arm64-v8a":
            raise RuntimeError(f"Unexpected clean release install: {baseline}")
        shell("input", "keyevent", "KEYCODE_WAKEUP")
        shell("wm", "dismiss-keyguard")
        candidate = baseline
        print(f"Clean release install verified: {candidate}", flush=True)
    else:
        adb("install", old)
        baseline = installed()
        if baseline["abi"] != "arm64-v8a":
            raise RuntimeError(f"Unexpected public baseline ABI: {baseline}")
        shell("input", "keyevent", "KEYCODE_WAKEUP")
        shell("wm", "dismiss-keyguard")
        launch(launcher())
        # A universal APK otherwise silently switches to the emulator's native x86_64.
        adb("install", "-r", "--abi", baseline["abi"], new)
        candidate = installed()
        if (candidate["version"] != version or candidate["abi"] != baseline["abi"]
                or candidate["code"] <= baseline["code"]
                or candidate["uid"] != baseline["uid"] or candidate["first_install"] != baseline["first_install"]):
            raise RuntimeError(f"Package update mismatch: {baseline} -> {candidate}")
        print(f"In-place upgrade verified: {baseline} -> {candidate}", flush=True)
    component = launcher()
    if component != f"{PACKAGE}/{ACTIVITY}":
        raise RuntimeError(f"Wrong Rust launcher: {component}")
    launch(component)
    foreground()
    button = wait_for(evidence, "new page or sidebar", lambda n: first_visible(n, "new-page-btn", "toggle-sidebar-btn"))
    screenshot(evidence / "workspace.png")
    (evidence / "workspace.xml").write_bytes((evidence / "latest.xml").read_bytes())
    (evidence / "display.txt").write_text(shell("dumpsys", "window", "displays"))
    print(f"First tap: {button.get('resource-id')} {button.get('bounds')}", flush=True)
    if by_id([button], "new-page-btn") is None:
        tap(button)
        button = wait_for(evidence, "new page", lambda n: by_id(n, "new-page-btn"))
    tap(button)
    title = "MicaSmoke" + uuid.uuid4().hex[:10]
    body = "ColdStart" + uuid.uuid4().hex[:10]
    title_input = wait_for(evidence, "new page title", lambda n: title_field(n, {"", "新页面"}))
    tap(title_input)
    shell("input", "text", title)
    def has_title(nodes):
        return title_field(nodes, {title})
    wait_for(evidence, "edited title", has_title)
    shell("input", "keyevent", "KEYCODE_ENTER")
    shell("input", "text", body)
    # The editor draws its own blinking caret. Move focus back to the native title
    # before UiAutomator waits for a quiet accessibility tree to read the body.
    tap(title_input)
    wait_for(evidence, "rendered note body", lambda n: by_text(n, body))
    print(f"New note is visible: {title}, {body}", flush=True)
    screenshot(evidence / "edited.png")
    old_pid = foreground()
    shell("am", "force-stop", PACKAGE)
    if adb("shell", "pidof", PACKAGE, check=False).stdout.strip():
        raise RuntimeError("Force-stop left the old process alive")
    launch(component)
    nodes = wait_for(evidence, "cold-start Rust workspace", lambda n: n if first_visible(
        n, "page-title-input", "new-page-btn", "toggle-sidebar-btn"
    ) is not None else None)
    if has_title(nodes) is None:
        # Startup can reopen the welcome page. Navigate the existing tree, just as a user does.
        if by_id(nodes, "new-page-btn") is None:
            tap(wait_for(evidence, "sidebar toggle", lambda n: by_id(n, "toggle-sidebar-btn")))
        def page_or_folder(items):
            row = by_label(items, "打开页面 " + title)
            return row if row is not None else by_label(items, "展开或收起文件夹 知识库")
        row = wait_for(evidence, "saved page or its folder", page_or_folder)
        if row.get("content-desc") != "打开页面 " + title:
            tap(row)
            row = wait_for(evidence, "saved page row", lambda n: by_label(n, "打开页面 " + title))
        tap(row)
    wait_for(evidence, "restored page title", has_title)
    wait_for(evidence, "restored note body", lambda n: by_text(n, body))
    if old == "clean":
        # Exercise in-place reinstall (`adb install -r`) with the same signed release APK
        # and verify UID, firstInstallTime, ABI, and persisted note survive untouched.
        shell("am", "force-stop", PACKAGE)
        adb("install", "-r", "--abi", "arm64-v8a", new)
        reinstalled = installed()
        if (reinstalled["version"] != version or reinstalled["abi"] != "arm64-v8a"
                or reinstalled["uid"] != baseline["uid"]
                or reinstalled["first_install"] != baseline["first_install"]):
            raise RuntimeError(f"In-place reinstall mismatch: {baseline} -> {reinstalled}")
        launch(component)
        nodes2 = wait_for(evidence, "post-reinstall Rust workspace", lambda n: n if first_visible(
            n, "page-title-input", "new-page-btn", "toggle-sidebar-btn"
        ) is not None else None)
        if has_title(nodes2) is None:
            if by_id(nodes2, "new-page-btn") is None:
                tap(wait_for(evidence, "sidebar toggle after reinstall", lambda n: by_id(n, "toggle-sidebar-btn")))
            def page_or_folder2(items):
                row = by_label(items, "打开页面 " + title)
                return row if row is not None else by_label(items, "展开或收起文件夹 知识库")
            row2 = wait_for(evidence, "saved page after reinstall", page_or_folder2)
            if row2.get("content-desc") != "打开页面 " + title:
                tap(row2)
                row2 = wait_for(evidence, "saved page row after reinstall", lambda n: by_label(n, "打开页面 " + title))
            tap(row2)
        wait_for(evidence, "restored page title after reinstall", has_title)
        wait_for(evidence, "restored note body after reinstall", lambda n: by_text(n, body))
        candidate = reinstalled
    new_pid = foreground()
    screenshot(evidence / "cold-start.png")
    receipt = dict(baseline=baseline, candidate=candidate, abis=abis, component=component,
                   title=title, body=body, editing_pid=old_pid, cold_start_pid=new_pid)
    (evidence / "receipt.json").write_text(json.dumps(receipt, indent=2))
    print("Signed release APK verified; Rust note restored after force-stop & reinstall.", receipt)


if __name__ == "__main__":
    version, old, new, out = sys.argv[1:]
    evidence = Path(out)
    try:
        verify(version, old, new, evidence)
    finally:
        (evidence / "logcat.txt").write_bytes(adb("logcat", "-d", "-t", "1500", check=False).stdout)
        (evidence / "activities.txt").write_bytes(adb("shell", "dumpsys", "activity", "activities", check=False).stdout)
        (evidence / "last-screen.png").write_bytes(adb("exec-out", "screencap", "-p", check=False).stdout)
