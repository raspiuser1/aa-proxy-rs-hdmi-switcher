#!/usr/bin/env python3
import RPi.GPIO as GPIO
import subprocess
import threading
import time
import os

BUTTON_PIN = 26
ACTIVE_FLAG = "/tmp/hdmi_active"
TRIGGER_FILE = "/tmp/aaw_toggle_trigger"
STREAM_URL = "tcp://127.0.0.1:5055"
CURRENT_MODE = "AA"
switch_lock = threading.Lock()
ffmpeg_proc = None

GPIO.setwarnings(False)
GPIO.setmode(GPIO.BCM)
GPIO.setup(BUTTON_PIN, GPIO.IN, pull_up_down=GPIO.PUD_UP)

def start_hdmi_stream():
    global ffmpeg_proc
    with open(ACTIVE_FLAG, "w") as f:
        f.write("1\n")
    cmd = [
        "ffmpeg", "-hide_banner", "-loglevel", "warning",
        "-f", "v4l2", "-input_format", "mjpeg",
        "-video_size", "1280x720", "-framerate", "30",
        "-i", "/dev/video0",
        "-vf", "format=yuv420p",
        "-c:v", "libx264", "-preset", "ultrafast", "-tune", "zerolatency",
        "-profile:v", "baseline", "-level", "3.1",
        "-bf", "0", "-g", "30", "-keyint_min", "30",
        "-b:v", "4000k", "-maxrate", "4000k", "-bufsize", "1000k",
        "-f", "h264", STREAM_URL
    ]
    ffmpeg_proc = subprocess.Popen(cmd)

def stop_hdmi_stream():
    global ffmpeg_proc
    if os.path.exists(ACTIVE_FLAG):
        try:
            os.remove(ACTIVE_FLAG)
        except OSError:
            pass
    if ffmpeg_proc:
        ffmpeg_proc.terminate()
        try:
            ffmpeg_proc.wait(timeout=1.5)
        except subprocess.TimeoutExpired:
            ffmpeg_proc.kill()
        ffmpeg_proc = None
    subprocess.run(["pkill", "-9", "-f", "127.0.0.1:5055"], stderr=subprocess.DEVNULL)

def toggle_mode(source="GPIO 26"):
    global CURRENT_MODE
    with switch_lock:
        if CURRENT_MODE == "AA":
            if not os.path.exists("/dev/video0"):
                print(f"[WARN] ({source}) /dev/video0 niet gevonden, blijf op Android Auto.", flush=True)
                return
            print(f"[INFO] ({source}) Schakelen naar HDMI grabber (/dev/video0)...", flush=True)
            start_hdmi_stream()
            CURRENT_MODE = "HDMI"
        else:
            print(f"[INFO] ({source}) Terugschakelen naar Android Auto...", flush=True)
            stop_hdmi_stream()
            CURRENT_MODE = "AA"

def trigger_file_watcher():
    if os.path.exists(TRIGGER_FILE):
        try:
            os.remove(TRIGGER_FILE)
        except OSError:
            pass
    while True:
        if os.path.exists(TRIGGER_FILE):
            try:
                os.remove(TRIGGER_FILE)
            except OSError:
                pass
            toggle_mode("Touchscreen 3s Linksboven")
        time.sleep(0.1)

stop_hdmi_stream()
threading.Thread(target=trigger_file_watcher, daemon=True).start()
print("Infotainment switcher actief op GPIO 26 + Touchscreen 3s (startstand: Android Auto).", flush=True)

last_state = GPIO.input(BUTTON_PIN)
try:
    while True:
        state = GPIO.input(BUTTON_PIN)
        if last_state == GPIO.HIGH and state == GPIO.LOW:
            time.sleep(0.05)
            if GPIO.input(BUTTON_PIN) == GPIO.LOW:
                toggle_mode("GPIO 26")
                time.sleep(0.4)
        last_state = state
        time.sleep(0.02)
except KeyboardInterrupt:
    stop_hdmi_stream()
    GPIO.cleanup()
