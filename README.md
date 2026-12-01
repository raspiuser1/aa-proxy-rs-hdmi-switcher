1.  aa-proxy-rs HDMI Grabber Switcher (Audi MIB3)
    =============================================

    A customized fork of [`aa-proxy/aa-proxy-rs`](https://github.com/aa-proxy/aa-proxy-rs) designed to run on a **Raspberry Pi 4 Model B** in USB Gadget (FunctionFS) mode.

    This project enables seamless switching between **Wireless Android Auto** and an **external HDMI video source** on the factory infotainment display of an **Audi A1 (MIB3)**.

    Using a USB 3.0 HDMI capture device and real-time H.264 video stream injection, the system allows you to display an external HDMI source (such as an N100 mini PC, dashcam, or media player) directly on the original Audi infotainment screen without disconnecting the Android Auto session.

    * * * * *

    ✨ Features
    ----------

    ### Real-Time HDMI Video Injection

    Implemented in `src/hdmi_switch.rs`.

    -   Opens a local TCP listener on `127.0.0.1:5055`.
    -   Receives an H.264 video stream from the HDMI capture pipeline.
    -   Replaces the original Android Auto video stream while HDMI mode is active.
    -   Keeps the existing Android Auto USB session alive.
    -   Instantly restores the smartphone video stream when switching back.

    ### Dual Switching Mechanism

    Two independent methods are available to switch between Android Auto and HDMI mode.

    **1\. Physical GPIO Button**

    -   Uses Raspberry Pi BCM GPIO 26 (physical pin 37).
    -   Configured with an internal pull-up resistor (`PUD_UP`).
    -   A momentary normally-open push button toggles the display mode.
    -   Connect the button between GPIO 26 and GND.

    **2\. Audi MMI Touchscreen Gesture**

    -   Implemented in `src/mitm.rs`.
    -   Touch and hold the top-left corner of the touchscreen for **3 seconds**.
    -   Trigger zone: `x < 150 && y < 150`.
    -   Touch events are intercepted and swallowed during the gesture to prevent accidental input from reaching the smartphone.

    ### On-Demand HDMI Capture & Transcoding

    Implemented in `hdmi-switcher/infotainment_switcher.py`.

    -   Captures video from `/dev/video0`.
    -   Input format: MJPEG, 1280 × 720 at 30 FPS.
    -   Transcodes to H.264 Baseline using FFmpeg.
    -   Optimized for low latency using `ultrafast` and `zerolatency` encoding presets.
    -   FFmpeg only runs while HDMI mode is active.
    -   Automatically stops transcoding when switching back to Android Auto, minimizing CPU usage.

    ### Automatic Startup with systemd

    Two systemd services manage the application:

    -   `aaw-bridge.service` – Starts the aa-proxy-rs USB FunctionFS bridge.
    -   `infotainment-switcher.service` – Monitors GPIO and touchscreen triggers and manages HDMI switching.

    Both services are configured to start automatically at boot.

    * * * * *

    🛠️ Hardware Requirements
    -------------------------

    | Component | Specification |
    | --- | --- |
    | Single-board computer | Raspberry Pi 4 Model B |
    | Vehicle head unit | Audi A1 MIB3 infotainment system |
    | USB connection | USB-C data connection between Raspberry Pi and Audi |
    | HDMI capture device | Guermok USB 3.0 HDMI Video Grabber |
    | Capture device | Detected as `/dev/video0`, MJPEG capable |
    | HDMI source | N100 Mini PC, dashcam, media player, or another HDMI device |
    | Physical switch | Momentary normally-open push button |

    ### GPIO Wiring (Raspberry Pi 4B)

    Connect the physical push button as follows:

    | Signal | BCM GPIO | Physical Pin |
    | --- | --- | --- |
    | Button input | GPIO 26 | 37 |
    | Ground | GND | 39 |

    The GPIO input uses the internal pull-up resistor (`PUD_UP`), so the button is active LOW.

    When the button is pressed, GPIO 26 is connected to GND.

    * * * * *

    🏗️ System Architecture
    -----------------------

    text

    ```
                        Wireless Android Auto
                                |
                                v
                        +---------------+
                        |  Smartphone   |
                        +---------------+
                                |
                             Wi-Fi/BT
                                |
                                v
                      +-------------------+
                      |     aa-proxy-rs   |
                      |      (MITM)       |
                      +-------------------+
                                |
                           USB FunctionFS
                                |
                                v
                      +-------------------+
                      |   Audi MIB3      |
                      | Infotainment     |
                      |     Display      |
                      +-------------------+
                                ^
                                |
                      H.264 Video Injection
                                |
                         TCP 127.0.0.1:5055
                                |
                      +-------------------+
                      |      FFmpeg       |
                      +-------------------+
                                ^
                                |
                      +-------------------+
                      |  HDMI Capture     |
                      |     /dev/video0   |
                      +-------------------+
                                ^
                                |
                      +-------------------+
                      | External HDMI     |
                      |      Source       |
                      +-------------------+

           Switching Controller: infotainment_switcher.py

              GPIO 26 (Physical Pin 37)
                           |
                           +------+
                                  |
              3-second MMI Touch  |
              Hold (Top-Left)     |
                           |      |
                           v      v
                      Mode Toggle

    ```

    ### Switching Logic

    **Default State – Android Auto Mode**

    -   aa-proxy-rs bridges the wireless Android Auto connection.
    -   The original smartphone video stream is displayed.
    -   FFmpeg is stopped.
    -   The HDMI capture device is not actively transcoded.

    **Switch to HDMI Mode**

    1.  Press the GPIO button or hold the top-left touchscreen corner for 3 seconds.
    2.  The switching controller creates `/tmp/aaw_toggle_trigger`.
    3.  HDMI mode is activated by creating `/tmp/hdmi_active`.
    4.  FFmpeg starts capturing `/dev/video0`.
    5.  The captured video is transcoded to H.264.
    6.  The video stream is sent to `127.0.0.1:5055`.
    7.  aa-proxy-rs injects the HDMI video stream into the Audi MIB3 display.

    **Switch Back to Android Auto**

    1.  Trigger either switching method again.
    2.  FFmpeg is stopped.
    3.  `/tmp/hdmi_active` is removed.
    4.  The original Android Auto video stream is restored.

    The Android Auto connection remains active throughout the switching process.

    * * * * *

    🚀 Installation & Build Guide
    -----------------------------

    The following instructions assume a Raspberry Pi 4B running Raspberry Pi OS.

    ### 1\. Install Dependencies

    Update the system and install the required packages:

    bash

    ```
    sudo apt-get update

    sudo apt-get install -y\
        ffmpeg\
        python3-rpi.gpio\
        build-essential\
        pkg-config\
        libssl-dev\
        libclang-dev

    ```

    Install the Rust toolchain if it is not already available:

    bash

    ```
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
    source "$HOME/.cargo/env"

    ```

    ### 2\. Clone and Build aa-proxy-rs

    Clone this repository:

    bash

    ```
    cd /opt

    sudo git clone\
        https://github.com/raspiuser1/aa-proxy-rs-hdmi-switcher.git\
        aa-proxy-rs

    sudo chown -R "$USER":"$USER" /opt/aa-proxy-rs

    cd /opt/aa-proxy-rs

    ```

    **Important: Build without default Cargo features!**

    The Raspberry Pi USB FunctionFS gadget configuration is incompatible with the `io-uring` backend used by the default Cargo feature set.

    Therefore, the application must be compiled using `--no-default-features`.

    The following build configuration also reduces compilation and linking overhead on the Raspberry Pi 4B:

    bash

    ```
    CARGO_PROFILE_RELEASE_LTO=false\
    CARGO_PROFILE_RELEASE_CODEGEN_UNITS=4\
    cargo build --release --no-default-features -j 3

    ```

    After compilation, stop the running bridge service and install the new binary:

    bash

    ```
    sudo systemctl stop aaw-bridge.service 2>/dev/null || true

    sudo cp target/release/aa-proxy-rs /usr/local/bin/aa-proxy-rs

    ```

    ### 3\. Install the HDMI Switcher

    Copy the Python switching script:

    bash

    ```
    sudo cp\
        /opt/aa-proxy-rs/hdmi-switcher/infotainment_switcher.py\
        /home/pi/infotainment_switcher.py

    sudo chmod +x /home/pi/infotainment_switcher.py

    ```

    Install the systemd service files:

    bash

    ```
    sudo cp /opt/aa-proxy-rs/hdmi-switcher/*.service\
        /etc/systemd/system/

    ```

    Reload systemd and enable both services:

    bash

    ```
    sudo systemctl daemon-reload

    sudo systemctl enable --now\
        aaw-bridge.service\
        infotainment-switcher.service

    ```

    ### 4\. Verify Installation

    Check the status of both services:

    bash

    ```
    systemctl status\
        aaw-bridge.service\
        infotainment-switcher.service\
        --no-pager

    ```

    Both services should report:

    text

    ```
    Active: active (running)

    ```

    The `aaw-bridge.service` logs should also contain:

    text

    ```
    Initializing USB Manager (FunctionFS)

    ```

    * * * * *

    ⚙️ Configuration & Customization
    --------------------------------

    ### Touchscreen Gesture

    The default touchscreen trigger zone is located in the top-left corner.

    Configured in the relevant touch handling implementation:

    rust

    ```
    ptr.x < 150 && ptr.y < 150

    ```

    Default hold duration:

    rust

    ```
    Duration::from_secs(3)

    ```

    You can adjust the coordinates and hold duration to suit your infotainment display.

    ### HDMI Video Encoding

    Configured in:

    `hdmi-switcher/infotainment_switcher.py`

    Default capture and encoding parameters:

    | Parameter | Value |
    | --- | --- |
    | Input device | `/dev/video0` |
    | Input format | MJPEG |
    | Resolution | 1280 × 720 |
    | Frame rate | 30 FPS |
    | Output codec | H.264 |
    | H.264 profile | Baseline |
    | H.264 level | 3.1 |
    | Bitrate | 4000 kbps |
    | B-frames | 0 |
    | GOP size | 30 |
    | Preset | ultrafast |
    | Tune | zerolatency |

    The H.264 Baseline profile and low-latency encoding settings are selected for compatibility with the Audi MIB3 hardware video decoder.

    ### GPIO Button

    The default GPIO configuration is:

    python

    ```
    BUTTON_PIN = 26

    ```

    If you use another BCM GPIO pin, update this value accordingly.

    Remember to change the physical wiring as well.

    * * * * *

    🧪 Bench Testing (Without the Vehicle)
    --------------------------------------

    You can test the switching functionality without connecting the Raspberry Pi to the Audi head unit.

    ### Simulate a Switching Event

    Connect to the Raspberry Pi over SSH and execute:

    bash

    ```
    touch /tmp/aaw_toggle_trigger

    ```

    This simulates a physical button press.

    Check whether FFmpeg starts:

    bash

    ```
    pgrep -a ffmpeg

    ```

    Execute the trigger again to switch back to Android Auto mode:

    bash

    ```
    touch /tmp/aaw_toggle_trigger

    ```

    FFmpeg should stop.

    ### Test with Google's Desktop Head Unit (DHU)

    The Android Auto video pipeline can also be tested using Google's Desktop Head Unit.

    1.  Open the aa-proxy-rs configuration file:

        bash

        ```
        sudo nano /etc/aa-proxy-rs/config.toml

        ```

    2.  Enable DHU mode:

        toml

        ```
        dhu = true

        ```

    3.  Restart the bridge:

        bash

        ```
        sudo systemctl restart aaw-bridge.service

        ```

    4.  Connect Google's Desktop Head Unit or Headunit Reloaded over TCP port `5277`.
    5.  Test both switching methods:
        -   GPIO 26 physical button.
        -   Three-second touchscreen hold gesture in the top-left corner.

    **Important:** Set `dhu = false` again before connecting the Raspberry Pi to the Audi vehicle.

    * * * * *

    🔧 Troubleshooting
    ------------------

    | Problem | Possible Cause | Solution |
    | --- | --- | --- |
    | `aaw-bridge.service` exits with an io-uring error | Binary compiled with default Cargo features | Rebuild using `--no-default-features` |
    | `cp: Text file busy` when updating the binary | Bridge service is still running | Stop `aaw-bridge.service` before copying |
    | `/dev/video0` not found | HDMI capture card not detected | Check the USB connection and run `ls -l /dev/video*` |
    | Black screen in HDMI mode | Unsupported capture format or resolution | Check supported formats using `v4l2-ctl --list-formats-ext -d /dev/video0` |
    | FFmpeg does not start | HDMI mode was not activated or capture device is unavailable | Check the switcher logs and verify `/tmp/hdmi_active` |
    | GPIO button does not work | Incorrect wiring or GPIO configuration | Verify GPIO 26, GND and the `PUD_UP` configuration |
    | Touchscreen gesture does not work | Incorrect trigger coordinates or hold duration | Check the touchscreen event handling in `src/mitm.rs` |

    ### Useful Diagnostic Commands

    Check service logs:

    bash

    ```
    journalctl -u aaw-bridge.service -f

    ```

    bash

    ```
    journalctl -u infotainment-switcher.service -f

    ```

    Check HDMI capture devices:

    bash

    ```
    ls -l /dev/video*

    ```

    Check available capture formats:

    bash

    ```
    v4l2-ctl --list-formats-ext -d /dev/video0

    ```

    Check whether FFmpeg is running:

    bash

    ```
    pgrep -a ffmpeg

    ```

    Check the HDMI mode status:

    bash

    ```
    ls -l /tmp/hdmi_active

    ```

    * * * * *

    📁 Project Structure
    --------------------

    text

    ```
    aa-proxy-rs/
    │
    ├── src/
    │   ├── hdmi_switch.rs
    │   ├── mitm.rs
    │   └── ...
    │
    ├── hdmi-switcher/
    │   ├── infotainment_switcher.py
    │   ├── aaw-bridge.service
    │   └── infotainment-switcher.service
    │
    ├── Cargo.toml
    └── README.md

    ```

    * * * * *

    🙏 Credits & Upstream
    ---------------------

    This project is based on the original:

    -   **Upstream project:** [aa-proxy/aa-proxy-rs](https://github.com/aa-proxy/aa-proxy-rs)
    -   **Customized fork:** raspiuser1/aa-proxy-rs-hdmi-switcher

    All original aa-proxy-rs functionality and development credit belongs to the upstream project and its contributors.

    The HDMI capture integration, video stream switching functionality, GPIO trigger and touchscreen switching modifications are part of this customized fork.

    **Maintainer:** @raspiuser1

    * * * * *

    ⚠️ Disclaimer
    -------------

    This project is an independent, community-developed modification and is not affiliated with, endorsed by, or supported by Audi, Google, or the original aa-proxy-rs developers.

    Use this software at your own risk. Always test the setup safely before using it in a vehicle. Do not operate external video sources while driving if doing so could distract the driver or violate local regulations.

    **Tip voor GitHub:** voeg eventueel nog een foto of korte video van het werkende systeem toe bovenaan de README. Een foto van de Raspberry Pi, HDMI grabber en het Audi MMI-scherm maakt het project meteen een stuk aantrekkelijker en begrijpelijker voor andere ontwikkelaars.

ChatGPT is AI en kan fouten maken.
