#!/usr/bin/env python3
import time
import RPi.GPIO as GPIO

BUTTON_PIN = 26
TRIGGER_FILE = "/tmp/aaw_toggle_trigger"

GPIO.setwarnings(False)
GPIO.setmode(GPIO.BCM)
GPIO.setup(BUTTON_PIN, GPIO.IN, pull_up_down=GPIO.PUD_UP)

print("GPIO 26 trigger actief -> schrijft naar /tmp/aaw_toggle_trigger.", flush=True)

last_state = GPIO.input(BUTTON_PIN)
try:
    while True:
        state = GPIO.input(BUTTON_PIN)
        if last_state == GPIO.HIGH and state == GPIO.LOW:
            time.sleep(0.05)
            if GPIO.input(BUTTON_PIN) == GPIO.LOW:
                with open(TRIGGER_FILE, "w", encoding="utf-8") as f:
                    f.write("1\n")
                print("[INFO] (GPIO 26) trigger geschreven.", flush=True)
                time.sleep(0.4)
        last_state = state
        time.sleep(0.02)
except KeyboardInterrupt:
    pass
finally:
    GPIO.cleanup()
