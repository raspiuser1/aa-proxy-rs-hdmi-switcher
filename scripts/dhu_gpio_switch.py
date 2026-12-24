#!/usr/bin/env python3
import subprocess
import time
import RPi.GPIO as GPIO

SWITCH_PIN = 17  # Fysieke pin 11 (schakelaar naar GND pin 9)
LED_PIN = 27     # Fysieke pin 13 (LED + weerstand naar GND pin 14)
CONFIG_PATH = "/etc/aa-proxy-rs/config.toml"

GPIO.setmode(GPIO.BCM)
GPIO.setup(SWITCH_PIN, GPIO.IN, pull_up_down=GPIO.PUD_UP)
GPIO.setup(LED_PIN, GPIO.OUT, initial=GPIO.LOW)

def get_desired_dhu():
    return GPIO.input(SWITCH_PIN) == GPIO.LOW

def set_led(is_on):
    GPIO.output(LED_PIN, GPIO.HIGH if is_on else GPIO.LOW)

def apply_dhu_state(desired, restart_service=True):
    set_led(desired)
    with open(CONFIG_PATH, "r") as f:
        content = f.read()

    target_line = f"dhu = {'true' if desired else 'false'}"
    other_line = f"dhu = {'false' if desired else 'true'}"

    if target_line in content:
        return False

    if other_line in content:
        content = content.replace(other_line, target_line, 1)
    else:
        content = target_line + "\n" + content

    with open(CONFIG_PATH, "w") as f:
        f.write(content)

    print(f"[DHU-GPIO] Stand gewijzigd naar {target_line} (LED={'AAN' if desired else 'UIT'})")
    if restart_service:
        subprocess.run(["systemctl", "restart", "aaw-bridge.service"], check=False)
    return True

current_state = get_desired_dhu()
apply_dhu_state(current_state, restart_service=False)

try:
    while True:
        time.sleep(0.3)
        new_state = get_desired_dhu()
        if new_state != current_state:
            time.sleep(0.05)  # debounce
            if get_desired_dhu() == new_state:
                current_state = new_state
                apply_dhu_state(current_state, restart_service=True)
finally:
    GPIO.cleanup()
