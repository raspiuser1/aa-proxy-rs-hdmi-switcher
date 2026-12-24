#!/usr/bin/env python3
import json
import os
import socket
import threading
import time

from evdev import AbsInfo, UInput, ecodes as e

TCP_HOST = "127.0.0.1"
TCP_PORT = 5056

ACTIVE_FLAG = "/tmp/pi_touch_active"
TOGGLE_FILE = "/tmp/pi_touch_toggle"

# Zet op False als je geen fysieke knop op GPIO 22 aansluit
USE_GPIO = True
BUTTON_PIN = 22  # BCM 22 = fysieke pin 15 (17=DHU, 26=HDMI)

# Schaalbereik van het autoscherm (pas aan na 1x tikken linksboven + uiterst rechtsonder)
MIN_X = 133
MAX_X = 1280
MIN_Y = 0
MAX_Y = 645

# Virtuele resolutie van het uinput-touchscreen
OUT_W = 1920
OUT_H = 1080


def map_coord(val, src_min, src_max, dst_max):
    if src_max <= src_min:
        return 0
    clamped = max(src_min, min(src_max, val))
    return int(round((clamped - src_min) * dst_max / (src_max - src_min)))


def is_enabled():
    return os.path.exists(ACTIVE_FLAG)


def set_enabled(enable):
    if enable:
        with open(ACTIVE_FLAG, "w", encoding="utf-8") as f:
            f.write("1\n")
        print("[INFO] Pi-touch: AAN", flush=True)
    else:
        try:
            os.remove(ACTIVE_FLAG)
        except FileNotFoundError:
            pass
        print("[INFO] Pi-touch: UIT", flush=True)


def toggle_enabled(source):
    new_state = not is_enabled()
    print(f"[INFO] ({source}) toggle -> {'AAN' if new_state else 'UIT'}", flush=True)
    set_enabled(new_state)


def create_touchscreen():
    caps = {
        e.EV_KEY: [e.BTN_LEFT, e.BTN_RIGHT, e.BTN_MIDDLE],
        e.EV_ABS: [
            (e.ABS_X, AbsInfo(value=0, min=0, max=OUT_W - 1, fuzz=0, flat=0, resolution=0)),
            (e.ABS_Y, AbsInfo(value=0, min=0, max=OUT_H - 1, fuzz=0, flat=0, resolution=0)),
        ],
    }
    return UInput(events=caps, name="AA-Pi-Pointer")


def release_touch(ui, ui_lock, touch_state):
    with ui_lock:
        if touch_state["down"]:
            ui.write(e.EV_KEY, e.BTN_LEFT, 0)
            ui.syn()
            touch_state["down"] = False


def trigger_watcher(ui, ui_lock, touch_state):
    if os.path.exists(TOGGLE_FILE):
        try:
            os.remove(TOGGLE_FILE)
        except OSError:
            pass
    prev_enabled = is_enabled()
    while True:
        if os.path.exists(TOGGLE_FILE):
            try:
                os.remove(TOGGLE_FILE)
            except OSError:
                pass
            toggle_enabled("trigger-bestand")
        cur_enabled = is_enabled()
        if prev_enabled and not cur_enabled:
            release_touch(ui, ui_lock, touch_state)
        prev_enabled = cur_enabled
        time.sleep(0.1)


def gpio_watcher():
    try:
        import RPi.GPIO as GPIO
    except Exception as exc:
        print(f"[WARN] RPi.GPIO niet beschikbaar ({exc}); GPIO {BUTTON_PIN} uit.", flush=True)
        return

    GPIO.setwarnings(False)
    GPIO.setmode(GPIO.BCM)
    GPIO.setup(BUTTON_PIN, GPIO.IN, pull_up_down=GPIO.PUD_UP)
    print(f"[INFO] GPIO {BUTTON_PIN} watcher actief (PUD_UP).", flush=True)

    last_state = GPIO.input(BUTTON_PIN)
    try:
        while True:
            state = GPIO.input(BUTTON_PIN)
            if last_state == GPIO.HIGH and state == GPIO.LOW:
                time.sleep(0.05)
                if GPIO.input(BUTTON_PIN) == GPIO.LOW:
                    toggle_enabled(f"GPIO {BUTTON_PIN}")
                    time.sleep(0.4)
            last_state = state
            time.sleep(0.02)
    finally:
        GPIO.cleanup(BUTTON_PIN)


def main():
    ui = create_touchscreen()
    ui_lock = threading.Lock()
    touch_state = {"down": False}

    threading.Thread(target=trigger_watcher, args=(ui, ui_lock, touch_state), daemon=True).start()
    if USE_GPIO:
        threading.Thread(target=gpio_watcher, daemon=True).start()

    print(
        f"[INFO] Pi-touch bridge gestart ({TCP_HOST}:{TCP_PORT} -> /dev/uinput), "
        f"actief={is_enabled()}",
        flush=True,
    )

    try:
        while True:
            try:
                with socket.create_connection((TCP_HOST, TCP_PORT), timeout=5) as sock:
                    sock.settimeout(None)
                    print("[INFO] Verbonden met aa-proxy-rs touch TCP-server.", flush=True)
                    with sock.makefile("r", encoding="utf-8", errors="ignore") as f:
                        for line in f:
                            line = line.strip()
                            if not line:
                                continue
                            if not is_enabled():
                                release_touch(ui, ui_lock, touch_state)
                                continue
                            try:
                                ev = json.loads(line)
                            except json.JSONDecodeError:
                                continue

                            action = str(ev.get("action", ""))
                            raw_x = ev.get("x")
                            raw_y = ev.get("y")
                            if raw_x is None or raw_y is None:
                                continue

                            x = map_coord(int(raw_x), MIN_X, MAX_X, OUT_W - 1)
                            y = map_coord(int(raw_y), MIN_Y, MAX_Y, OUT_H - 1)

                            with ui_lock:
                                if action in ("ACTION_DOWN", "ACTION_POINTER_DOWN"):
                                    ui.write(e.EV_ABS, e.ABS_X, x)
                                    ui.write(e.EV_ABS, e.ABS_Y, y)
                                    ui.syn()
                                    ui.write(e.EV_KEY, e.BTN_LEFT, 1)
                                    ui.syn()
                                    touch_state["down"] = True
                                elif action in ("ACTION_MOVED", "ACTION_MOVE"):
                                    if touch_state["down"]:
                                        ui.write(e.EV_ABS, e.ABS_X, x)
                                        ui.write(e.EV_ABS, e.ABS_Y, y)
                                        ui.syn()
                                elif action in ("ACTION_UP", "ACTION_POINTER_UP"):
                                    ui.write(e.EV_ABS, e.ABS_X, x)
                                    ui.write(e.EV_ABS, e.ABS_Y, y)
                                    ui.syn()
                                    ui.write(e.EV_KEY, e.BTN_LEFT, 0)
                                    ui.syn()
                                    touch_state["down"] = False
            except OSError as exc:
                release_touch(ui, ui_lock, touch_state)
                print(f"[WARN] TCP {TCP_HOST}:{TCP_PORT} verbroken ({exc}), opnieuw proberen...", flush=True)
                time.sleep(1.0)
    except KeyboardInterrupt:
        pass
    finally:
        release_touch(ui, ui_lock, touch_state)
        ui.close()


if __name__ == "__main__":
    main()
