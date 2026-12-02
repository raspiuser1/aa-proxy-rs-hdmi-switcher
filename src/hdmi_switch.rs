use crate::packet_fragment::{
    fragment_plain_payload, openauto_continuation_fragment_payload_bytes,
    PlainPayloadFragmentOptions, DEFAULT_FIRST_FRAGMENT_PAYLOAD_BYTES,
};
use simplelog::*;
use std::io::Read;
use std::net::TcpListener;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

const ACTIVE_FLAG: &str = "/tmp/hdmi_active";
const BIND_ADDR: &str = "127.0.0.1:5055";
const MEDIA_MESSAGE_DATA: u16 = 0x0000;
const MEDIA_MESSAGE_CODEC_CONFIG: u16 = 0x0001;

static SERVER_STARTED: AtomicBool = AtomicBool::new(false);
static MAIN_VIDEO_CHANNEL: AtomicU8 = AtomicU8::new(0);
static HU_SENDER: OnceLock<Mutex<Option<tokio::sync::mpsc::Sender<crate::mitm::Packet>>>> =
    OnceLock::new();

fn sender_slot() -> &'static Mutex<Option<tokio::sync::mpsc::Sender<crate::mitm::Packet>>> {
    HU_SENDER.get_or_init(|| Mutex::new(None))
}

pub fn is_active() -> bool {
    Path::new(ACTIVE_FLAG).exists()
}

pub fn is_h264_media_payload(data: &[u8]) -> bool {
    let slice = if data.len() >= 14 && data[0] == 0x00 && data[1] == 0x00 {
        &data[10..]
    } else if data.len() >= 6 && data[0] == 0x00 && data[1] == 0x01 {
        &data[2..]
    } else {
        return false;
    };
    slice.starts_with(&[0x00, 0x00, 0x00, 0x01]) || slice.starts_with(&[0x00, 0x00, 0x01])
}

pub fn update_session(channel: u8, hu_tx: &tokio::sync::mpsc::Sender<crate::mitm::Packet>) {
    if channel == 0 {
        return;
    }
    let prev = MAIN_VIDEO_CHANNEL.load(Ordering::Relaxed);
    if prev != channel {
        MAIN_VIDEO_CHANNEL.store(channel, Ordering::Relaxed);
        info!("hdmi_switch: locked onto H.264 video channel {} (prev={})", channel, prev);
    }
    if let Ok(mut guard) = sender_slot().lock() {
        *guard = Some(hu_tx.clone());
    }
    if !SERVER_STARTED.swap(true, Ordering::SeqCst) {
        thread::spawn(run_tcp_server);
    }
}

pub fn should_drop_phone_video(channel: u8) -> bool {
    is_active() && channel == MAIN_VIDEO_CHANNEL.load(Ordering::Relaxed)
}

fn send_frame(channel: u8, payload: &[u8]) -> bool {
    let tx = match sender_slot().lock() {
        Ok(g) => g.clone(),
        Err(_) => return false,
    };
    let Some(out_tx) = tx else {
        return false;
    };
    let first_chunk = DEFAULT_FIRST_FRAGMENT_PAYLOAD_BYTES;
    let cont_chunk = openauto_continuation_fragment_payload_bytes(first_chunk);
    let opts = PlainPayloadFragmentOptions {
        channel,
        base_flags: 0x08, // ENCRYPTED (MobileDevice -> HU)
        first_fragment_payload_bytes: first_chunk,
        continuation_fragment_payload_bytes: cont_chunk,
        first_final_length: u32::try_from(payload.len()).ok(),
    };
    for pkt in fragment_plain_payload(payload, opts) {
        if out_tx.blocking_send(pkt).is_err() {
            return false;
        }
    }
    true
}

fn find_start_code(buf: &[u8], from: usize) -> Option<(usize, usize)> {
    let mut i = from;
    while i + 3 < buf.len() {
        if buf[i] == 0 && buf[i + 1] == 0 {
            if buf[i + 2] == 1 {
                return Some((i, 3));
            }
            if i + 4 <= buf.len() && buf[i + 2] == 0 && buf[i + 3] == 1 {
                return Some((i, 4));
            }
        }
        i += 1;
    }
    None
}

fn run_tcp_server() {
    let listener = match TcpListener::bind(BIND_ADDR) {
        Ok(l) => {
            info!("hdmi_switch: listening for H.264 stream on {}", BIND_ADDR);
            l
        }
        Err(e) => {
            error!("hdmi_switch: failed to bind {}: {}", BIND_ADDR, e);
            return;
        }
    };

    for stream in listener.incoming() {
        let mut stream = match stream {
            Ok(s) => s,
            Err(_) => continue,
        };
        info!("hdmi_switch: ffmpeg HDMI grabber connected");
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let start_time = Instant::now();
        let mut buf: Vec<u8> = Vec::with_capacity(256 * 1024);
        let mut tmp = [0u8; 32768];
        let mut sps_pps: Vec<u8> = Vec::new();
        let mut config_sent = false;
        let mut au_nals: Vec<u8> = Vec::new();

        loop {
            if !is_active() {
                break;
            }
            match stream.read(&mut tmp) {
                Ok(0) => break,
                Ok(n) => buf.extend_from_slice(&tmp[..n]),
                Err(ref e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    continue;
                }
                Err(_) => break,
            }

            let mut search_from = 0;
            while let Some((sc_pos, sc_len)) = find_start_code(&buf, search_from) {
                let Some((next_pos, _)) = find_start_code(&buf, sc_pos + sc_len) else {
                    search_from = sc_pos;
                    break;
                };

                let nal_with_sc = &buf[sc_pos..next_pos];
                let nal_header = buf.get(sc_pos + sc_len).copied().unwrap_or(0);
                let nal_type = nal_header & 0x1F;
                let ch = MAIN_VIDEO_CHANNEL.load(Ordering::Relaxed);

                match nal_type {
                    7 | 8 => {
                        // SPS (7) or PPS (8)
                        if nal_type == 7 {
                            sps_pps.clear();
                        }
                        sps_pps.extend_from_slice(nal_with_sc);
                        config_sent = false;
                    }
                    1 | 5 => {
                        // Non-IDR (1) or IDR keyframe (5)
                        if nal_type == 5 && !sps_pps.is_empty() && !config_sent && ch != 0 {
                            let mut cfg_msg = Vec::with_capacity(2 + sps_pps.len());
                            cfg_msg.extend_from_slice(&MEDIA_MESSAGE_CODEC_CONFIG.to_be_bytes());
                            cfg_msg.extend_from_slice(&sps_pps);
                            if send_frame(ch, &cfg_msg) {
                                config_sent = true;
                            }
                        }
                        if config_sent && ch != 0 {
                            au_nals.extend_from_slice(nal_with_sc);
                            let ts_us = start_time.elapsed().as_micros() as u64;
                            let mut data_msg = Vec::with_capacity(10 + au_nals.len());
                            data_msg.extend_from_slice(&MEDIA_MESSAGE_DATA.to_be_bytes());
                            data_msg.extend_from_slice(&ts_us.to_be_bytes());
                            data_msg.extend_from_slice(&au_nals);
                            let _ = send_frame(ch, &data_msg);
                            au_nals.clear();
                        }
                    }
                    _ => {}
                }
                search_from = next_pos;
            }
            if search_from > 0 {
                buf.drain(..search_from);
            }
        }
        info!("hdmi_switch: ffmpeg HDMI grabber disconnected");
    }
}

use crate::mitm::protos::{InputReport, PointerAction};
use protobuf::Message;

const TRIGGER_FILE: &str = "/tmp/aaw_toggle_trigger";
static TOUCH_STATE: OnceLock<Mutex<Option<(Instant, bool)>>> = OnceLock::new();

fn touch_slot() -> &'static Mutex<Option<(Instant, bool)>> {
    TOUCH_STATE.get_or_init(|| Mutex::new(None))
}

pub fn inspect_hu_input(payload: &[u8]) -> bool {
    if payload.len() < 4 {
        return false;
    }
    let msg_id = u16::from_be_bytes([payload[0], payload[1]]);
    if msg_id != 0x8001 {
        return false;
    }
    let Ok(report) = InputReport::parse_from_bytes(&payload[2..]) else {
        return false;
    };
    let Some(te) = report.touch_event.as_ref().or(report.touchpad_event.as_ref()) else {
        return false;
    };
    let Some(ptr) = te.pointer_data.first() else {
        return false;
    };
    let action = te.action.and_then(|a| a.enum_value().ok()).unwrap_or(PointerAction::ACTION_DOWN);
    let in_corner = ptr.x.unwrap_or(9999) < 150 && ptr.y.unwrap_or(9999) < 150;

    let Ok(mut guard) = touch_slot().lock() else {
        return false;
    };

    match action {
        PointerAction::ACTION_UP | PointerAction::ACTION_POINTER_UP => {
            let was_triggered = guard.map(|(_, trig)| trig).unwrap_or(false);
            *guard = None;
            return was_triggered;
        }
        _ => {}
    }

    if !in_corner {
        *guard = None;
        return false;
    }

    match *guard {
        None => {
            *guard = Some((Instant::now(), false));
            false
        }
        Some((started, false)) => {
            if started.elapsed() >= Duration::from_secs(3) {
                *guard = Some((started, true));
                let _ = std::fs::write(TRIGGER_FILE, b"1\n");
                info!("hdmi_switch: 3s top-left touchscreen hold detected -> toggling HDMI");
                true
            } else {
                false
            }
        }
        Some((_, true)) => true,
    }
}

pub fn start() {
    std::thread::spawn(|| {
        run_tcp_server();
    });
}
