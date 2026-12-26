#!/usr/bin/env python3
"""Inspects MintShell GTK4 dialogs via live AT-SPI and audits accessibility."""

import os
import subprocess
import sys
import time

import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi

INTERACTIVE_ROLES = {
    "push button",
    "toggle button",
    "check box",
    "radio button",
    "text",
    "password text",
    "slider",
    "list",
    "list item",
    "combo box",
}


def find_app(target_names, timeout=6.0):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        desktop = Atspi.get_desktop(0)
        for i in range(desktop.get_child_count()):
            child = desktop.get_child_at_index(i)
            if not child:
                continue
            name = (child.get_name() or "").lower()
            if any(t in name for t in target_names):
                if child.get_child_count() > 0:
                    return child
        time.sleep(0.15)
    return None


def walk(node, depth=0, stats=None, lines=None, max_lines=140):
    if stats is None:
        stats = {
            "total": 0,
            "interactive": 0,
            "unnamed_interactive": [],
            "roles": {},
            "headings": 0,
            "status_or_alerts": 0,
        }
    if lines is None:
        lines = []
    if node is None:
        return stats, lines

    try:
        role = node.get_role_name() or "unknown"
        name = (node.get_name() or "").strip()
        desc = (node.get_description() or "").strip()
        state_set = node.get_state_set()
        states = []
        for sname, st in [
            ("focused", Atspi.StateType.FOCUSED),
            ("focusable", Atspi.StateType.FOCUSABLE),
            ("sensitive", Atspi.StateType.SENSITIVE),
            ("selected", Atspi.StateType.SELECTED),
            ("editable", Atspi.StateType.EDITABLE),
            ("showing", Atspi.StateType.SHOWING),
        ]:
            if state_set.contains(st):
                states.append(sname)
    except Exception:
        return stats, lines

    stats["total"] += 1
    stats["roles"][role] = stats["roles"].get(role, 0) + 1
    if role == "heading":
        stats["headings"] += 1
    if role in ("status bar", "notification", "alert", "label") and role != "label":
        stats["status_or_alerts"] += 1

    if role in INTERACTIVE_ROLES:
        stats["interactive"] += 1
        if not name and role != "list item":
            stats["unnamed_interactive"].append((role, desc, states))
        elif not name and role == "list item" and node.get_child_count() == 0:
            stats["unnamed_interactive"].append((role, desc, states))

    if len(lines) < max_lines and (name or role in INTERACTIVE_ROLES or role in ("frame", "heading", "alert")):
        indent = "  " * min(depth, 6)
        short = name if len(name) <= 72 else name[:69] + "..."
        lines.append(f"{indent}{role}: {short!r} [{', '.join(states)}]")

    try:
        count = node.get_child_count()
        for idx in range(min(count, 40)):
            walk(node.get_child_at_index(idx), depth + 1, stats, lines, max_lines)
    except Exception:
        pass
    return stats, lines


def test_mode(binary, mode):
    print(f"\n=== AT-SPI TEST: {mode} ===")
    t0 = time.monotonic()
    proc = subprocess.Popen(
        [binary, mode],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
        env=os.environ.copy(),
    )
    try:
        app = find_app(["mintshell", "org.mintshell.app"], timeout=6.0)
        elapsed_ms = (time.monotonic() - t0) * 1000.0
        if app is None:
            print(f"FAIL: MintShell did not appear in AT-SPI tree within 6s (mode={mode})")
            return False
        # Allow async backends (NetworkManager, tray, .desktop scan) to populate.
        time.sleep(2.2 if mode == "quick-settings" else 1.0)
        # Re-read root frame from desktop in case child changed.
        app = find_app(["mintshell", "org.mintshell.app"], timeout=2.0) or app
        stats, lines = walk(app)
        print(f"AT-SPI app visible in {elapsed_ms:.0f} ms | nodes={stats['total']} interactive={stats['interactive']} headings={stats['headings']}")
        for ln in lines[:120]:
            print(ln)
        if stats["unnamed_interactive"]:
            print(f"WARNINGS ({len(stats['unnamed_interactive'])} unnamed interactive controls):")
            for item in stats["unnamed_interactive"][:10]:
                print("  -", item)
        else:
            print("PASS: All inspected interactive controls expose accessible names.")
        return True
    finally:
        proc.terminate()
        try:
            _, stderr = proc.communicate(timeout=3.0)
        except subprocess.TimeoutExpired:
            proc.kill()
            _, stderr = proc.communicate()
        if stderr:
            err_text = stderr.decode("utf-8", errors="replace").strip()
            if err_text:
                print(f"STDERR ({mode}): {err_text}")


def main():
    binary = sys.argv[1] if len(sys.argv) > 1 else "./target/release/mintshell"
    modes = sys.argv[2:] if len(sys.argv) > 2 else ["run", "search", "window-switcher", "quick-settings"]
    ok = True
    for m in modes:
        if not test_mode(binary, m):
            ok = False
        time.sleep(0.4)
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
