use crate::mitm::protos::{
    AudioFocusNotification, AudioFocusRequestNotification, AudioFocusRequestType,
    AudioFocusStateType, ControlMessageType, MediaMessageId as AudioMsgId, Start as AudioStart,
    Stop as AudioStop,
};
use crate::packet_fragment::{
    fragment_plain_payload, openauto_continuation_fragment_payload_bytes,
    PlainPayloadFragmentOptions, DEFAULT_FIRST_FRAGMENT_PAYLOAD_BYTES,
};
use simplelog::*;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use crate::mitm::protos::{
    InputReport, MediaMessageId, PointerAction, VideoFocusMode, VideoFocusNotification,
};
use protobuf::Message;

const ACTIVE_FLAG: &str = "/tmp/hdmi_active";
const BIND_ADDR: &str = "127.0.0.1:5055";
const MEDIA_MESSAGE_DATA: u16 = 0x0000;
const MEDIA_MESSAGE_CODEC_CONFIG: u16 = 0x0001;
const FRAME_FIRST: u8 = 1 << 0;
const FRAME_LAST: u8 = 1 << 1;
const FRAME_CONTROL: u8 = 1 << 2;
const WAIT_PHONE_IDR_TIMEOUT: Duration = Duration::from_secs(4);

// Touch-trigger zones (gebaseerd op 1920x1080; pas zonodig aan op basis van de touch-log)
const SCREEN_W: i64 = 1920;
const SCREEN_H: i64 = 1080;
const CENTER_X: i64 = 760;
const CENTER_Y: i64 = 330;
const CENTER_RADIUS_PX: i64 = 150;
const CORNER_X: i64 = 1270;
const CORNER_Y: i64 = 590;
const CORNER_RADIUS_PX: i64 = 200;
const HOLD_DURATION: Duration = Duration::from_secs(3);

struct GateState {
    was_active: bool,
    wait_phone_idr_since: Option<Instant>,
    phone_sent_codec_since_wait: bool,
    drop_continuation: bool,
}

static SERVER_STARTED: AtomicBool = AtomicBool::new(false);
static MAIN_VIDEO_CHANNEL: AtomicU8 = AtomicU8::new(0);
static LAST_PHONE_TS_US: AtomicU64 = AtomicU64::new(0);
static HU_SENDER: OnceLock<Mutex<Option<tokio::sync::mpsc::Sender<crate::mitm::Packet>>>> =
    OnceLock::new();
static MD_SENDER: OnceLock<Mutex<Option<tokio::sync::mpsc::Sender<crate::mitm::Packet>>>> =
    OnceLock::new();
static PHONE_CODEC_CONFIG: OnceLock<Mutex<Option<Vec<u8>>>> = OnceLock::new();
static GATE_STATE: OnceLock<Mutex<GateState>> = OnceLock::new();

fn sender_slot() -> &'static Mutex<Option<tokio::sync::mpsc::Sender<crate::mitm::Packet>>> {
    HU_SENDER.get_or_init(|| Mutex::new(None))
}

fn md_sender_slot() -> &'static Mutex<Option<tokio::sync::mpsc::Sender<crate::mitm::Packet>>> {
    MD_SENDER.get_or_init(|| Mutex::new(None))
}

fn phone_codec_slot() -> &'static Mutex<Option<Vec<u8>>> {
    PHONE_CODEC_CONFIG.get_or_init(|| Mutex::new(None))
}

fn gate_slot() -> &'static Mutex<GateState> {
    GATE_STATE.get_or_init(|| {
        Mutex::new(GateState {
            was_active: false,
            wait_phone_idr_since: None,
            phone_sent_codec_since_wait: false,
            drop_continuation: false,
        })
    })
}

pub fn is_active() -> bool {
    Path::new(ACTIVE_FLAG).exists()
}

pub fn is_video_channel(channel: u8) -> bool {
    let locked = MAIN_VIDEO_CHANNEL.load(Ordering::Relaxed);
    locked != 0 && channel == locked
}

#[allow(dead_code)]
pub fn should_drop_phone_video(channel: u8) -> bool {
    is_active() && is_video_channel(channel)
}

pub fn is_h264_media_payload(data: &[u8]) -> bool {
    if data.len() >= 14 && data[0] == 0x00 && data[1] == 0x00 {
        let slice = &data[8..];
        let is_h264 = slice.starts_with(&[0x00, 0x00, 0x00, 0x01])
            || slice.starts_with(&[0x00, 0x00, 0x01]);
        if is_h264 {
            if let Ok(arr) = <[u8; 8]>::try_from(&data[..8]) {
                let ts = u64::from_be_bytes(arr);
                if ts > 0 {
                    LAST_PHONE_TS_US.store(ts, Ordering::Relaxed);
                }
            }
        }
        is_h264
    } else if data.len() >= 6 && data[0] == 0x00 && data[1] == 0x01 {
        let slice = &data[2..];
        slice.starts_with(&[0x00, 0x00, 0x00, 0x01]) || slice.starts_with(&[0x00, 0x00, 0x01])
    } else {
        false
    }
}

/// Publieke API: koppel de `md_tx` (zender naar de telefoon).
pub fn set_md_sender(md_tx: &tokio::sync::mpsc::Sender<crate::mitm::Packet>) {
    if let Ok(mut guard) = md_sender_slot().lock() {
        *guard = Some(md_tx.clone());
    }
    info!("hdmi_switch: registered MD sender (HU->MD tx)");
}

/// Publieke API: koppel de zender naar de auto/head unit (`tx` in MD-proxy).
pub fn set_hu_sender(hu_tx: &tokio::sync::mpsc::Sender<crate::mitm::Packet>) {
    if let Ok(mut guard) = sender_slot().lock() {
        *guard = Some(hu_tx.clone());
    }
    info!("hdmi_switch: registered HU sender (MD->HU tx)");
}

fn cache_phone_codec_config(channel: u8, payload: &[u8]) {
    if payload.len() < 6 || payload[0] != 0x00 || payload[1] != 0x01 {
        return;
    }
    if let Ok(mut guard) = phone_codec_slot().lock() {
        if guard.as_deref() != Some(payload) {
            *guard = Some(payload.to_vec());
            info!(
                "hdmi_switch: cached phone CODEC_CONFIG ch={} ({} bytes, hex={})",
                channel,
                payload.len() - 2,
                hex_preview(&payload[2..], 16)
            );
        }
    }
}

/// Publieke API: cache optioneel telefoon-SPS/PPS via de bestaande overlay-hook.
pub fn observe_phone_codec_config(channel: u8, payload: &[u8]) {
    if !is_video_channel(channel) || payload.len() < 4 {
        return;
    }
    if payload[0] == 0x00 && payload[1] == 0x01 {
        cache_phone_codec_config(channel, payload);
    }
}

fn hex_preview(data: &[u8], n: usize) -> String {
    data.iter()
        .take(n)
        .map(|b| format!("{:02x}", b))
        .collect::<Vec<_>>()
        .join("")
}

pub fn update_session(channel: u8, hu_tx: &tokio::sync::mpsc::Sender<crate::mitm::Packet>) {
    if channel == 0 {
        return;
    }
    let prev = MAIN_VIDEO_CHANNEL.load(Ordering::Relaxed);
    if prev == 0 {
        MAIN_VIDEO_CHANNEL.store(channel, Ordering::Relaxed);
        info!(
            "hdmi_switch: locked onto H.264 video channel {} (prev={})",
            channel, prev
        );
    }
    let _ = hu_tx;
    start();
}

fn find_start_code(buf: &[u8], from: usize) -> Option<(usize, usize)> {
    let mut i = from;
    while i + 3 < buf.len() {
        if buf[i] == 0 && buf[i + 1] == 0 {
            if buf[i + 2] == 1 {
                return Some((i, 3));
            }
            if buf[i + 2] == 0 && buf[i + 3] == 1 {
                return Some((i, 4));
            }
        }
        i += 1;
    }
    None
}

fn payload_contains_idr(annex_b: &[u8]) -> bool {
    let mut pos = 0;
    while let Some((sc_pos, sc_len)) = find_start_code(annex_b, pos) {
        let Some(&nal_hdr) = annex_b.get(sc_pos + sc_len) else {
            break;
        };
        if (nal_hdr & 0x80) == 0 && (nal_hdr & 0x1F) == 5 {
            return true;
        }
        pos = sc_pos + sc_len + 1;
    }
    false
}

fn arm_wait_phone_idr() {
    if let Ok(mut g) = gate_slot().lock() {
        g.was_active = false;
        if g.wait_phone_idr_since.is_none() {
            g.wait_phone_idr_since = Some(Instant::now());
            g.phone_sent_codec_since_wait = false;
            g.drop_continuation = false;
            info!("hdmi_switch: waiting for fresh phone IDR before resuming phone video");
        }
    }
}

/// Retourneert `true` als dit telefoonpakket gedropt moet worden (tijdens HDMI óf
/// tijdens het wachten op een vers telefoon-IDR na terugkeer).
pub fn filter_phone_video_packet(channel: u8, flags: u8, payload: &[u8]) -> bool {
    if !is_video_channel(channel) {
        return false;
    }
    let active = is_active();
    let is_first = (flags & FRAME_FIRST) != 0;
    let is_last = (flags & FRAME_LAST) != 0;
    let is_control = (flags & FRAME_CONTROL) != 0;

    if active {
        if let Ok(mut g) = gate_slot().lock() {
            g.was_active = true;
            g.wait_phone_idr_since = None;
            g.phone_sent_codec_since_wait = false;
            g.drop_continuation = false;
        }
        return true;
    }

    let mut replay_codec: Option<Vec<u8>> = None;
    let mut drop_pkt = false;

    if let Ok(mut g) = gate_slot().lock() {
        if g.was_active {
            g.was_active = false;
            g.wait_phone_idr_since = Some(Instant::now());
            g.phone_sent_codec_since_wait = false;
            g.drop_continuation = false;
            info!("hdmi_switch: HDMI flag cleared -> waiting for fresh phone IDR");
        }

        if let Some(since) = g.wait_phone_idr_since {
            if since.elapsed() >= WAIT_PHONE_IDR_TIMEOUT {
                warn!("hdmi_switch: timed out waiting for phone IDR -> resuming phone video");
                g.wait_phone_idr_since = None;
                g.phone_sent_codec_since_wait = false;
                g.drop_continuation = false;
            } else if !is_control {
                if !is_first {
                    drop_pkt = g.drop_continuation;
                    if is_last {
                        g.drop_continuation = false;
                    }
                } else if payload.len() >= 2 {
                    let msg_id = u16::from_be_bytes([payload[0], payload[1]]);
                    if msg_id == MEDIA_MESSAGE_CODEC_CONFIG {
                        g.phone_sent_codec_since_wait = true;
                        g.drop_continuation = false;
                        if is_last && payload.len() >= 6 {
                            cache_phone_codec_config(channel, payload);
                        }
                    } else if msg_id == MEDIA_MESSAGE_DATA {
                        let has_idr = payload.len() > 10 && payload_contains_idr(&payload[10..]);
                        if has_idr {
                            if !g.phone_sent_codec_since_wait {
                                if let Ok(cg) = phone_codec_slot().lock() {
                                    replay_codec = cg.clone();
                                }
                            }
                            g.wait_phone_idr_since = None;
                            g.phone_sent_codec_since_wait = false;
                            g.drop_continuation = false;
                            info!(
                                "hdmi_switch: fresh phone IDR received on ch={} (elapsed={}ms, replay_codec={})",
                                channel,
                                since.elapsed().as_millis(),
                                replay_codec.is_some()
                            );
                        } else {
                            g.drop_continuation = !is_last;
                            drop_pkt = true;
                        }
                    }
                }
            }
        } else if !is_control && is_first && is_last && payload.len() >= 6 {
            let msg_id = u16::from_be_bytes([payload[0], payload[1]]);
            if msg_id == MEDIA_MESSAGE_CODEC_CONFIG {
                cache_phone_codec_config(channel, payload);
            }
        }
    }

    if let Some(cfg_payload) = replay_codec {
        let ok = send_frame_nonblocking(channel, &cfg_payload);
        info!(
            "hdmi_switch: replayed cached phone CODEC_CONFIG ch={} bytes={} ok={}",
            channel,
            cfg_payload.len(),
            ok
        );
    }

    drop_pkt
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
        base_flags: 0x08,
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

fn send_frame_nonblocking(channel: u8, payload: &[u8]) -> bool {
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
        base_flags: 0x08,
        first_fragment_payload_bytes: first_chunk,
        continuation_fragment_payload_bytes: cont_chunk,
        first_final_length: u32::try_from(payload.len()).ok(),
    };
    for pkt in fragment_plain_payload(payload, opts) {
        if out_tx.try_send(pkt).is_err() {
            return false;
        }
    }
    true
}

fn send_frame_md(channel: u8, payload: &[u8]) -> Option<bool> {
    let tx = match md_sender_slot().lock() {
        Ok(g) => g.clone(),
        Err(_) => return None,
    };
    let Some(out_tx) = tx else {
        return None;
    };
    let first_chunk = DEFAULT_FIRST_FRAGMENT_PAYLOAD_BYTES;
    let cont_chunk = openauto_continuation_fragment_payload_bytes(first_chunk);
    let opts = PlainPayloadFragmentOptions {
        channel,
        base_flags: 0x08,
        first_fragment_payload_bytes: first_chunk,
        continuation_fragment_payload_bytes: cont_chunk,
        first_final_length: u32::try_from(payload.len()).ok(),
    };
    for pkt in fragment_plain_payload(payload, opts) {
        if out_tx.blocking_send(pkt).is_err() {
            return Some(false);
        }
    }
    Some(true)
}

fn send_video_focus_mode(channel: u8, mode: VideoFocusMode, label: &str) {
    if channel == 0 {
        return;
    }
    let mut notif = VideoFocusNotification::new();
    notif.set_focus(mode);
    notif.set_unsolicited(true);
    let Ok(encoded) = notif.write_to_bytes() else {
        return;
    };
    let msg_id = (MediaMessageId::MEDIA_MESSAGE_VIDEO_FOCUS_NOTIFICATION as i32) as u16;
    let mut payload = Vec::with_capacity(2 + encoded.len());
    payload.extend_from_slice(&msg_id.to_be_bytes());
    payload.extend_from_slice(&encoded);

    let md_ok = send_frame_md(channel, &payload);
    info!(
        "hdmi_switch: sent {} to MD on channel {} md_ok={:?}",
        label, channel, md_ok
    );
}

struct StreamState {
    local_sps_pps: Vec<u8>,
    last_sent_sps_pps: Vec<u8>,
    au_nals: Vec<u8>,
    au_has_idr: bool,
    au_has_vcl: bool,
    sps_collecting: bool,
    saw_aud: bool,
    sent_first_idr: bool,
    start_time: Instant,
    base_ts_us: Option<u64>,
    prev_ts_us: u64,
    frames_sent: u64,
    idrs_sent: u64,
    send_fail: u64,
}

impl StreamState {
    fn new() -> Self {
        Self {
            local_sps_pps: Vec::new(),
            last_sent_sps_pps: Vec::new(),
            au_nals: Vec::new(),
            au_has_idr: false,
            au_has_vcl: false,
            sps_collecting: false,
            saw_aud: false,
            sent_first_idr: false,
            start_time: Instant::now(),
            base_ts_us: None,
            prev_ts_us: 0,
            frames_sent: 0,
            idrs_sent: 0,
            send_fail: 0,
        }
    }

    fn flush_au(&mut self, channel: u8) {
        if !self.au_has_vcl || self.au_nals.is_empty() || channel == 0 {
            self.au_nals.clear();
            self.au_has_idr = false;
            self.au_has_vcl = false;
            return;
        }
        if !self.sent_first_idr && !self.au_has_idr {
            self.au_nals.clear();
            self.au_has_idr = false;
            self.au_has_vcl = false;
            return;
        }
        if self.au_has_idr
            && !self.local_sps_pps.is_empty()
            && self.local_sps_pps != self.last_sent_sps_pps
        {
            let mut cfg_msg = Vec::with_capacity(2 + self.local_sps_pps.len());
            cfg_msg.extend_from_slice(&MEDIA_MESSAGE_CODEC_CONFIG.to_be_bytes());
            cfg_msg.extend_from_slice(&self.local_sps_pps);
            let ok = send_frame(channel, &cfg_msg);
            info!(
                "hdmi_switch: sent CODEC_CONFIG ch={} bytes={} ok={} hex={}",
                channel,
                self.local_sps_pps.len(),
                ok,
                hex_preview(&self.local_sps_pps, 16)
            );
            if ok {
                self.last_sent_sps_pps.clear();
                self.last_sent_sps_pps.extend_from_slice(&self.local_sps_pps);
            } else {
                self.send_fail += 1;
            }
        }

        let base = *self.base_ts_us.get_or_insert_with(|| {
            let phone_ts = LAST_PHONE_TS_US.load(Ordering::Relaxed);
            info!("hdmi_switch: stream timestamp base_us={}", phone_ts);
            phone_ts
        });
        let mut ts_us = base.saturating_add(self.start_time.elapsed().as_micros() as u64);
        if ts_us <= self.prev_ts_us {
            ts_us = self.prev_ts_us.saturating_add(33_333);
        }
        self.prev_ts_us = ts_us;

        let mut data_msg = Vec::with_capacity(10 + self.au_nals.len());
        data_msg.extend_from_slice(&MEDIA_MESSAGE_DATA.to_be_bytes());
        data_msg.extend_from_slice(&ts_us.to_be_bytes());
        data_msg.extend_from_slice(&self.au_nals);

        let ok = send_frame(channel, &data_msg);
        if ok {
            self.frames_sent += 1;
            if self.au_has_idr {
                self.idrs_sent += 1;
                self.sent_first_idr = true;
            }
        } else {
            self.send_fail += 1;
        }

        if self.frames_sent == 1 || self.frames_sent % 60 == 0 || !ok {
            info!(
                "hdmi_switch: sent frame #{} (idr={}) ch={} bytes={} ts_us={} ok={} fail={}",
                self.frames_sent,
                self.idrs_sent,
                channel,
                data_msg.len(),
                ts_us,
                ok,
                self.send_fail
            );
        }

        self.au_nals.clear();
        self.au_has_idr = false;
        self.au_has_vcl = false;
    }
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
        let mut buf: Vec<u8> = Vec::with_capacity(256 * 1024);
        let mut tmp = [0u8; 32768];
        let mut st = StreamState::new();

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
                    9 => {
                        st.saw_aud = true;
                        st.sps_collecting = false;
                        if st.au_has_vcl {
                            st.flush_au(ch);
                        }
                    }
                    7 => {
                        if st.au_has_vcl {
                            st.flush_au(ch);
                        }
                        st.local_sps_pps.clear();
                        st.local_sps_pps.extend_from_slice(nal_with_sc);
                        st.sps_collecting = true;
                        st.au_nals.extend_from_slice(nal_with_sc);
                    }
                    8 => {
                        if st.sps_collecting {
                            st.local_sps_pps.extend_from_slice(nal_with_sc);
                        }
                        st.au_nals.extend_from_slice(nal_with_sc);
                    }
                    5 => {
                        st.sps_collecting = false;
                        if st.au_has_vcl && !st.au_has_idr {
                            st.flush_au(ch);
                        }
                        st.au_has_idr = true;
                        st.au_has_vcl = true;
                        st.au_nals.extend_from_slice(nal_with_sc);
                    }
                    1 => {
                        st.sps_collecting = false;
                        if st.au_has_vcl && !st.saw_aud {
                            st.flush_au(ch);
                        }
                        st.au_has_vcl = true;
                        st.au_nals.extend_from_slice(nal_with_sc);
                    }
                    _ => {
                        st.sps_collecting = false;
                    }
                }
                search_from = next_pos;
            }
            if search_from > 0 {
                buf.drain(..search_from);
            }
        }

        let ch_end = MAIN_VIDEO_CHANNEL.load(Ordering::Relaxed);
        st.flush_au(ch_end);
        info!(
            "hdmi_switch: ffmpeg HDMI grabber disconnected (frames={} idr={} fail={})",
            st.frames_sent, st.idrs_sent, st.send_fail
        );
        let ch_after = MAIN_VIDEO_CHANNEL.load(Ordering::Relaxed);
        arm_wait_phone_idr();
        send_video_focus_mode(ch_after, VideoFocusMode::VIDEO_FOCUS_NATIVE, "VIDEO_FOCUS_NATIVE");
        thread::sleep(Duration::from_millis(150));
        if !is_active() {
            send_video_focus_mode(
                ch_after,
                VideoFocusMode::VIDEO_FOCUS_PROJECTED,
                "VIDEO_FOCUS_PROJECTED",
            );
        }
    }
}

const TRIGGER_FILE: &str = "/tmp/aaw_toggle_trigger";
static TOUCH_STATE: OnceLock<Mutex<Option<(Instant, bool, &'static str)>>> = OnceLock::new();

fn touch_slot() -> &'static Mutex<Option<(Instant, bool, &'static str)>> {
    TOUCH_STATE.get_or_init(|| Mutex::new(None))
}

fn dist_sq(x1: i64, y1: i64, x2: i64, y2: i64) -> i64 {
    let dx = x1 - x2;
    let dy = y1 - y2;
    dx * dx + dy * dy
}

fn touch_zone(x: i64, y: i64) -> Option<&'static str> {
    if dist_sq(x, y, CENTER_X, CENTER_Y) <= CENTER_RADIUS_PX * CENTER_RADIUS_PX {
        Some("center")
    } else if dist_sq(x, y, CORNER_X, CORNER_Y) <= CORNER_RADIUS_PX * CORNER_RADIUS_PX {
        Some("bottom-right")
    } else {
        None
    }
}

const TOUCH_BIND_ADDR: &str = "0.0.0.0:5056";
static TOUCH_TX: OnceLock<SyncSender<String>> = OnceLock::new();

fn touch_tx() -> &'static SyncSender<String> {
    TOUCH_TX.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<String>(256);
        thread::spawn(move || run_touch_tcp_server(rx));
        tx
    })
}

fn run_touch_tcp_server(rx: mpsc::Receiver<String>) {
    let listener = match TcpListener::bind(TOUCH_BIND_ADDR) {
        Ok(l) => {
            let _ = l.set_nonblocking(true);
            info!("hdmi_switch: touch TCP server listening on {}", TOUCH_BIND_ADDR);
            l
        }
        Err(e) => {
            error!("hdmi_switch: failed to bind touch TCP {}: {}", TOUCH_BIND_ADDR, e);
            return;
        }
    };

    let mut clients: Vec<TcpStream> = Vec::new();
    loop {
        loop {
            match listener.accept() {
                Ok((stream, addr)) => {
                    let _ = stream.set_nodelay(true);
                    let _ = stream.set_write_timeout(Some(Duration::from_millis(50)));
                    let _ = stream.set_nonblocking(false);
                    info!("hdmi_switch: touch TCP client connected from {}", addr);
                    clients.push(stream);
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(_) => break,
            }
        }

        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(line) => {
                let bytes = line.as_bytes();
                clients.retain_mut(|c| c.write_all(bytes).is_ok());
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn emit_touch_event(action: PointerAction, x: i64, y: i64, zone: Option<&'static str>) {
    let zone_json = match zone {
        Some(z) => format!("\"{}\"", z),
        None => "null".to_string(),
    };
    let line = format!(
        "{{\"action\":\"{:?}\",\"x\":{},\"y\":{},\"hdmi_active\":true,\"zone\":{}}}\n",
        action, x, y, zone_json
    );
    let _ = touch_tx().try_send(line);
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
    let Some(te) = report
        .touch_event
        .as_ref()
        .or(report.touchpad_event.as_ref())
    else {
        return false;
    };
    let Some(ptr) = te.pointer_data.first() else {
        return false;
    };
    let action = te
        .action
        .and_then(|a| a.enum_value().ok())
        .unwrap_or(PointerAction::ACTION_DOWN);

    let x = ptr.x.unwrap_or(9999) as i64;
    let y = ptr.y.unwrap_or(9999) as i64;
    let zone = touch_zone(x, y);
    let hdmi_active = is_active();

    if hdmi_active {
        emit_touch_event(action, x, y, zone);
    }

    if action == PointerAction::ACTION_DOWN {
        info!(
            "hdmi_switch: touch down x={} y={} zone={:?} hdmi_active={}",
            x, y, zone, hdmi_active
        );
    }

    let mut triggered = false;
    if let Ok(mut guard) = touch_slot().lock() {
        match action {
            PointerAction::ACTION_UP | PointerAction::ACTION_POINTER_UP => {
                if let Some((started, was_triggered, cur_zone)) = guard.take() {
                    if was_triggered {
                        triggered = true;
                    } else if zone == Some(cur_zone) && started.elapsed() >= HOLD_DURATION {
                        let _ = std::fs::write(TRIGGER_FILE, b"1\n");
                        info!(
                            "hdmi_switch: 3s {} touchscreen hold detected on release (x={}, y={}) -> toggling HDMI",
                            cur_zone, x, y
                        );
                        triggered = true;
                    }
                }
            }
            _ => {
                if let Some(z) = zone {
                    match *guard {
                        None => {
                            *guard = Some((Instant::now(), false, z));
                        }
                        Some((started, false, cur_zone)) => {
                            if cur_zone != z {
                                *guard = Some((Instant::now(), false, z));
                            } else if started.elapsed() >= HOLD_DURATION {
                                *guard = Some((started, true, cur_zone));
                                let _ = std::fs::write(TRIGGER_FILE, b"1\n");
                                info!(
                                    "hdmi_switch: 3s {} touchscreen hold detected (x={}, y={}) -> toggling HDMI",
                                    cur_zone, x, y
                                );
                                triggered = true;
                            }
                        }
                        Some((_, true, _)) => {
                            triggered = true;
                        }
                    }
                } else {
                    *guard = None;
                }
            }
        }
    }

    triggered || hdmi_active
}


const AUDIO_MIX_BIND_ADDR: &str = "127.0.0.1:5057";
const AUDIO_FRAME_BYTES: usize = 3840; // 20ms @ 48kHz stereo S16_LE (960 frames)
const AUDIO_MAX_RING_BYTES: usize = 46080; // 240ms max buffer
const AUDIO_SOLO_PEAK_THRESHOLD: i16 = 256;
const AUDIO_SOLO_STOP_SILENCE_MS: u64 = 2000;
const AUDIO_SOLO_SESSION_ID: i32 = 0x4844_4d01_i32; // "HDM\x01"

struct AudioMixState {
    ring: std::collections::VecDeque<u8>,
    client_connected: bool,
    phone_playing: bool,
    started_by_us: bool,
    solo_focus_held: bool,
    solo_focus_ack: bool,
    suppress_gain_until: Option<std::time::Instant>,
    suppress_loss_until: Option<std::time::Instant>,
    last_phone_data: Option<std::time::Instant>,
    last_nonzero_audio: Option<std::time::Instant>,
    mixed_packets: u64,
    solo_packets: u64,
    last_log: Option<std::time::Instant>,
}

static AUDIO_CH: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static AUDIO_SERVER_STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static AUDIO_STATE: std::sync::OnceLock<std::sync::Mutex<AudioMixState>> = std::sync::OnceLock::new();

fn audio_tx_slot() -> &'static std::sync::Mutex<Option<tokio::sync::mpsc::Sender<crate::mitm::Packet>>> {
    sender_slot()
}

fn audio_state() -> &'static std::sync::Mutex<AudioMixState> {
    AUDIO_STATE.get_or_init(|| {
        std::sync::Mutex::new(AudioMixState {
            ring: std::collections::VecDeque::with_capacity(AUDIO_MAX_RING_BYTES),
            client_connected: false,
            phone_playing: false,
            started_by_us: false,
            solo_focus_held: false,
            solo_focus_ack: false,
            suppress_gain_until: None,
            suppress_loss_until: None,
            last_phone_data: None,
            last_nonzero_audio: None,
            mixed_packets: 0,
            solo_packets: 0,
            last_log: None,
        })
    })
}

pub fn is_audio_channel(channel: u8) -> bool {
    let ch = AUDIO_CH.load(std::sync::atomic::Ordering::SeqCst);
    ch != 0 && ch == channel
}

pub fn update_audio_session(
    channel: u8,
    hu_tx: &tokio::sync::mpsc::Sender<crate::mitm::Packet>,
) {
    let prev = AUDIO_CH.swap(channel, std::sync::atomic::Ordering::SeqCst);
    let _ = hu_tx;
    if prev != channel {
        if let Ok(mut st) = audio_state().lock() {
            st.phone_playing = false;
            st.started_by_us = false;
            st.solo_focus_held = false;
            st.solo_focus_ack = false;
            st.suppress_gain_until = None;
            st.suppress_loss_until = None;
            st.last_phone_data = None;
            st.last_nonzero_audio = None;
        }
        info!("hdmi_switch: registered PCM media audio channel ch={}", channel);
    }
}

pub fn on_md_audio_focus_request(data: &[u8]) {
    let Ok(msg) = AudioFocusRequestNotification::parse_from_bytes(data) else {
        return;
    };
    let req = msg.request();
    info!("hdmi_switch: MD audio focus req={:?}", req);
    if let Ok(mut st) = audio_state().lock() {
        match req {
            AudioFocusRequestType::AUDIO_FOCUS_GAIN
            | AudioFocusRequestType::AUDIO_FOCUS_GAIN_TRANSIENT
            | AudioFocusRequestType::AUDIO_FOCUS_GAIN_TRANSIENT_MAY_DUCK => {
                st.started_by_us = false;
                st.solo_focus_held = false;
                st.solo_focus_ack = false;
                st.suppress_gain_until = None;
                st.suppress_loss_until = None;
            }
            AudioFocusRequestType::AUDIO_FOCUS_RELEASE => {
                st.phone_playing = false;
            }
        }
    }
}

pub fn on_hu_audio_focus_notification(data: &[u8]) -> bool {
    let Ok(msg) = AudioFocusNotification::parse_from_bytes(data) else {
        return false;
    };
    let state = msg.focus_state();
    let unsolicited = msg.unsolicited();
    let now = std::time::Instant::now();
    let mut drop_pkt = false;

    if let Ok(mut st) = audio_state().lock() {
        match state {
            AudioFocusStateType::AUDIO_FOCUS_STATE_GAIN
            | AudioFocusStateType::AUDIO_FOCUS_STATE_GAIN_MEDIA_ONLY => {
                if st.solo_focus_held {
                    st.solo_focus_ack = true;
                }
                if st.suppress_gain_until.map_or(false, |u| now <= u) {
                    st.suppress_gain_until = None;
                    drop_pkt = true;
                }
            }
            AudioFocusStateType::AUDIO_FOCUS_STATE_LOSS => {
                if st.suppress_loss_until.map_or(false, |u| now <= u) {
                    st.suppress_loss_until = None;
                    drop_pkt = true;
                } else if st.solo_focus_held {
                    st.solo_focus_held = false;
                    st.solo_focus_ack = false;
                    st.started_by_us = false;
                }
            }
            AudioFocusStateType::AUDIO_FOCUS_STATE_LOSS_TRANSIENT => {
                if st.solo_focus_held {
                    st.solo_focus_held = false;
                    st.solo_focus_ack = false;
                    st.started_by_us = false;
                }
            }
            _ => {}
        }
    }

    info!(
        "hdmi_switch: HU audio focus notif state={:?} unsolicited={} dropped={}",
        state, unsolicited, drop_pkt
    );
    drop_pkt
}

fn audio_soft_limit_i16(sample: i32) -> i16 {
    const THRESHOLD: i32 = 24_000;
    const MAX: i32 = i16::MAX as i32;
    let abs = sample.abs();
    if abs <= THRESHOLD {
        return sample as i16;
    }
    let excess = (abs - THRESHOLD) as f32;
    let headroom = (MAX - THRESHOLD) as f32;
    let compressed = THRESHOLD as f32 + headroom * (excess / (excess + headroom));
    let limited = (compressed.round() as i32).min(MAX);
    if sample < 0 { (-limited) as i16 } else { limited as i16 }
}

fn audio_peak_s16le(pcm: &[u8]) -> i16 {
    let mut peak = 0i32;
    for c in pcm.chunks_exact(2) {
        let s = (i16::from_le_bytes([c[0], c[1]]) as i32).abs();
        if s > peak {
            peak = s;
        }
    }
    peak.min(i16::MAX as i32) as i16
}

fn audio_mix_in_place(pcm: &mut [u8], ring: &mut std::collections::VecDeque<u8>) -> (usize, i16) {
    let mut mixed_frames = 0usize;
    let mut hdmi_peak = 0i32;
    for chunk in pcm.chunks_exact_mut(4) {
        if ring.len() < 4 {
            break;
        }
        let hl = i16::from_le_bytes([ring.pop_front().unwrap(), ring.pop_front().unwrap()]) as i32;
        let hr = i16::from_le_bytes([ring.pop_front().unwrap(), ring.pop_front().unwrap()]) as i32;
        if hl.abs() > hdmi_peak {
            hdmi_peak = hl.abs();
        }
        if hr.abs() > hdmi_peak {
            hdmi_peak = hr.abs();
        }
        let pl = i16::from_le_bytes([chunk[0], chunk[1]]) as i32;
        let pr = i16::from_le_bytes([chunk[2], chunk[3]]) as i32;
        let out_l = audio_soft_limit_i16(pl + hl).to_le_bytes();
        let out_r = audio_soft_limit_i16(pr + hr).to_le_bytes();
        chunk[0] = out_l[0];
        chunk[1] = out_l[1];
        chunk[2] = out_r[0];
        chunk[3] = out_r[1];
        mixed_frames += 1;
    }
    (mixed_frames, hdmi_peak.min(i16::MAX as i32) as i16)
}

fn audio_send_focus_request(
    tx: &tokio::sync::mpsc::Sender<crate::mitm::Packet>,
    req: AudioFocusRequestType,
) -> bool {
    let mut msg = AudioFocusRequestNotification::new();
    msg.set_request(req);
    let Ok(mut payload) = msg.write_to_bytes() else {
        return false;
    };
    let id = ControlMessageType::MESSAGE_AUDIO_FOCUS_REQUEST as u16;
    payload.insert(0, (id & 0xff) as u8);
    payload.insert(0, (id >> 8) as u8);
    let pkt = crate::mitm::Packet {
        channel: 0,
        flags: crate::mitm::ENCRYPTED
            | crate::mitm::FRAME_TYPE_FIRST
            | crate::mitm::FRAME_TYPE_LAST,
        final_length: None,
        payload,
    };
    tx.blocking_send(pkt).is_ok()
}

fn audio_send_start(tx: &tokio::sync::mpsc::Sender<crate::mitm::Packet>, ch: u8) -> bool {
    let mut msg = AudioStart::new();
    msg.set_session_id(AUDIO_SOLO_SESSION_ID);
    msg.set_configuration_index(0);
    let mut payload = msg.write_to_bytes().unwrap_or_default();
    let id = AudioMsgId::MEDIA_MESSAGE_START as u16;
    payload.insert(0, (id & 0xff) as u8);
    payload.insert(0, (id >> 8) as u8);
    let pkt = crate::mitm::Packet {
        channel: ch,
        flags: crate::mitm::ENCRYPTED
            | crate::mitm::FRAME_TYPE_FIRST
            | crate::mitm::FRAME_TYPE_LAST,
        final_length: None,
        payload,
    };
    tx.blocking_send(pkt).is_ok()
}

fn audio_send_stop(tx: &tokio::sync::mpsc::Sender<crate::mitm::Packet>, ch: u8) -> bool {
    let msg = AudioStop::new();
    let mut payload = msg.write_to_bytes().unwrap_or_default();
    let id = AudioMsgId::MEDIA_MESSAGE_STOP as u16;
    payload.insert(0, (id & 0xff) as u8);
    payload.insert(0, (id >> 8) as u8);
    let pkt = crate::mitm::Packet {
        channel: ch,
        flags: crate::mitm::ENCRYPTED
            | crate::mitm::FRAME_TYPE_FIRST
            | crate::mitm::FRAME_TYPE_LAST,
        final_length: None,
        payload,
    };
    tx.blocking_send(pkt).is_ok()
}

fn audio_send_data(
    tx: &tokio::sync::mpsc::Sender<crate::mitm::Packet>,
    ch: u8,
    pts_us: u64,
    pcm: &[u8],
) -> bool {
    let mut payload = Vec::with_capacity(2 + 8 + pcm.len());
    let id = AudioMsgId::MEDIA_MESSAGE_DATA as u16;
    payload.push((id >> 8) as u8);
    payload.push((id & 0xff) as u8);
    payload.extend_from_slice(&pts_us.to_be_bytes());
    payload.extend_from_slice(pcm);
    let pkt = crate::mitm::Packet {
        channel: ch,
        flags: crate::mitm::ENCRYPTED
            | crate::mitm::FRAME_TYPE_FIRST
            | crate::mitm::FRAME_TYPE_LAST,
        final_length: None,
        payload,
    };
    tx.blocking_send(pkt).is_ok()
}

pub fn handle_phone_audio_packet(channel: u8, flags: u8, message_id: i32, payload: &mut Vec<u8>) {
    if !is_audio_channel(channel) {
        return;
    }
    if message_id == AudioMsgId::MEDIA_MESSAGE_START as i32 {
        if let Ok(mut st) = audio_state().lock() {
            st.phone_playing = true;
            st.started_by_us = false;
            st.solo_focus_held = false;
            st.solo_focus_ack = false;
            st.suppress_gain_until = None;
            st.suppress_loss_until = None;
            st.last_phone_data = Some(std::time::Instant::now());
        }
        info!("hdmi_switch: phone audio START on ch={}", channel);
    } else if message_id == AudioMsgId::MEDIA_MESSAGE_STOP as i32 {
        if let Ok(mut st) = audio_state().lock() {
            st.phone_playing = false;
        }
        info!("hdmi_switch: phone audio STOP on ch={}", channel);
    } else if message_id == AudioMsgId::MEDIA_MESSAGE_DATA as i32 {
        if let Ok(mut st) = audio_state().lock() {
            st.last_phone_data = Some(std::time::Instant::now());
            st.phone_playing = true;
            st.started_by_us = false;
            st.solo_focus_held = false;
            st.solo_focus_ack = false;
            st.suppress_gain_until = None;
            st.suppress_loss_until = None;
            let complete = (flags & crate::mitm::FRAME_TYPE_MASK)
                == (crate::mitm::FRAME_TYPE_FIRST | crate::mitm::FRAME_TYPE_LAST);
            if complete
                && st.client_connected
                && payload.len() >= 10
                && (payload.len() - 10) % 4 == 0
                && st.ring.len() >= 4
            {
                let (mixed, hdmi_peak) = audio_mix_in_place(&mut payload[10..], &mut st.ring);
                if mixed > 0 {
                    st.mixed_packets += 1;
                    let should_log = st.mixed_packets <= 3
                        || st.last_log.map_or(true, |t| t.elapsed() >= std::time::Duration::from_secs(5));
                    if should_log {
                        let count = st.mixed_packets;
                        let rem = st.ring.len();
                        st.last_log = Some(std::time::Instant::now());
                        info!(
                            "hdmi_switch: audio MIX pkt #{} ch={} mixed_frames={} hdmi_peak={} ring_left={}B",
                            count, channel, mixed, hdmi_peak, rem
                        );
                    }
                }
            }
        }
    }
}

fn run_audio_tcp_server() {
    let listener = match std::net::TcpListener::bind(AUDIO_MIX_BIND_ADDR) {
        Ok(l) => {
            info!("hdmi_switch: audio PCM TCP server listening on {}", AUDIO_MIX_BIND_ADDR);
            l
        }
        Err(e) => {
            error!("hdmi_switch: failed to bind audio TCP {}: {}", AUDIO_MIX_BIND_ADDR, e);
            return;
        }
    };

    for conn in listener.incoming() {
        let mut stream = match conn {
            Ok(s) => s,
            Err(e) => {
                error!("hdmi_switch: audio TCP accept error: {}", e);
                std::thread::sleep(std::time::Duration::from_millis(200));
                continue;
            }
        };
        let _ = stream.set_nodelay(true);
        let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(250)));
        info!("hdmi_switch: audio PCM feeder connected");

        if let Ok(mut st) = audio_state().lock() {
            st.ring.clear();
            st.client_connected = true;
        }

        let mut buf = [0u8; 4096];
        let mut rem: Vec<u8> = Vec::with_capacity(4);
        loop {
            match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    rem.extend_from_slice(&buf[..n]);
                    let aligned = (rem.len() / 4) * 4;
                    if aligned > 0 {
                        if let Ok(mut st) = audio_state().lock() {
                            for &b in &rem[..aligned] {
                                st.ring.push_back(b);
                            }
                            while st.ring.len() > AUDIO_MAX_RING_BYTES {
                                st.ring.pop_front();
                            }
                            let extra = st.ring.len() % 4;
                            for _ in 0..extra {
                                st.ring.pop_front();
                            }
                        }
                        rem.drain(..aligned);
                    }
                }
                Err(ref e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    continue;
                }
                Err(_) => break,
            }
        }

        let (send_stop_ch, send_release) = {
            let mut st = audio_state().lock().unwrap();
            st.client_connected = false;
            st.ring.clear();
            let was_started = st.started_by_us;
            let had_focus = st.solo_focus_held && !st.phone_playing;
            st.started_by_us = false;
            st.solo_focus_held = false;
            st.solo_focus_ack = false;
            st.suppress_gain_until = None;
            st.last_nonzero_audio = None;
            if had_focus {
                st.suppress_loss_until = Some(
                    std::time::Instant::now() + std::time::Duration::from_millis(1500),
                );
            }
            let ch = AUDIO_CH.load(std::sync::atomic::Ordering::SeqCst);
            let stop_ch = if was_started && ch != 0 { Some(ch) } else { None };
            (stop_ch, had_focus)
        };
        let tx_opt = audio_tx_slot().lock().ok().and_then(|g| g.clone());
        if let Some(tx) = tx_opt {
            if let Some(ch) = send_stop_ch {
                let ok = audio_send_stop(&tx, ch);
                info!("hdmi_switch: audio PCM feeder disconnected -> sent STOP ch={} ok={}", ch, ok);
            }
            if send_release {
                std::thread::sleep(std::time::Duration::from_millis(30));
                let ok = audio_send_focus_request(&tx, AudioFocusRequestType::AUDIO_FOCUS_RELEASE);
                info!("hdmi_switch: audio PCM feeder disconnected -> sent AUDIO_FOCUS_RELEASE ok={}", ok);
            }
        } else {
            info!("hdmi_switch: audio PCM feeder disconnected");
        }
    }
}

fn run_audio_solo_sender() {
    let mut pts_us: u64 = 0;
    let mut next_send = std::time::Instant::now();
    let mut frame = vec![0u8; AUDIO_FRAME_BYTES];

    loop {
        let now = std::time::Instant::now();
        if now < next_send {
            std::thread::sleep((next_send - now).min(std::time::Duration::from_millis(10)));
            continue;
        }

        let ch = AUDIO_CH.load(std::sync::atomic::Ordering::SeqCst);
        let tx_opt = audio_tx_slot().lock().ok().and_then(|g| g.clone());
        if ch == 0 || tx_opt.is_none() {
            next_send = std::time::Instant::now() + std::time::Duration::from_millis(50);
            continue;
        }
        let tx = tx_opt.unwrap();

        let mut need_focus_gain = false;
        let mut need_start = false;
        let mut need_stop = false;
        let mut need_focus_release = false;
        let mut have_frame = false;
        let mut peak: i16 = 0;
        let mut focus_held = false;
        let mut solo_count = 0u64;
        let mut log_solo = false;

        if let Ok(mut st) = audio_state().lock() {
            let phone_idle = st.last_phone_data.map_or(true, |t| {
                let wait_ms = if st.phone_playing { 600 } else { 300 };
                t.elapsed() >= std::time::Duration::from_millis(wait_ms)
            });

            if st.client_connected && phone_idle && st.ring.len() >= AUDIO_FRAME_BYTES {
                for slot in frame.iter_mut() {
                    *slot = st.ring.pop_front().unwrap();
                }
                peak = audio_peak_s16le(&frame);
                if peak >= AUDIO_SOLO_PEAK_THRESHOLD {
                    st.last_nonzero_audio = Some(now);
                }

                if !st.started_by_us {
                    if peak >= AUDIO_SOLO_PEAK_THRESHOLD {
                        st.started_by_us = true;
                        st.last_nonzero_audio = Some(now);
                        if !st.solo_focus_held {
                            st.solo_focus_held = true;
                            st.solo_focus_ack = false;
                            st.suppress_gain_until = Some(
                                now + std::time::Duration::from_millis(1500),
                            );
                            st.suppress_loss_until = None;
                            need_focus_gain = true;
                        }
                        need_start = true;
                        pts_us = 0;
                        have_frame = true;
                    }
                } else {
                    let silent_too_long = st.last_nonzero_audio.map_or(true, |t| {
                        t.elapsed() >= std::time::Duration::from_millis(AUDIO_SOLO_STOP_SILENCE_MS)
                    });
                    if silent_too_long {
                        st.started_by_us = false;
                        st.last_nonzero_audio = None;
                        need_stop = true;
                        if st.solo_focus_held && !st.phone_playing {
                            st.solo_focus_held = false;
                            st.solo_focus_ack = false;
                            st.suppress_gain_until = None;
                            st.suppress_loss_until = Some(
                                now + std::time::Duration::from_millis(1500),
                            );
                            need_focus_release = true;
                        }
                    } else {
                        have_frame = true;
                    }
                }

                if have_frame {
                    focus_held = st.solo_focus_held;
                    st.solo_packets += 1;
                    solo_count = st.solo_packets;
                    if solo_count <= 3
                        || st.last_log.map_or(true, |t| t.elapsed() >= std::time::Duration::from_secs(5))
                    {
                        st.last_log = Some(now);
                        log_solo = true;
                    }
                }
            } else if st.started_by_us && !phone_idle {
                // Telefoon nam het over; geen STOP/RELEASE sturen
                st.started_by_us = false;
                st.solo_focus_held = false;
                st.solo_focus_ack = false;
                st.last_nonzero_audio = None;
            }
        }

        if need_stop {
            let ok_stop = audio_send_stop(&tx, ch);
            info!(
                "hdmi_switch: standalone audio auto-STOP ch={} peak={} ok={}",
                ch, peak, ok_stop
            );
            if need_focus_release {
                std::thread::sleep(std::time::Duration::from_millis(30));
                let ok_rel = audio_send_focus_request(&tx, AudioFocusRequestType::AUDIO_FOCUS_RELEASE);
                info!(
                    "hdmi_switch: standalone audio AUDIO_FOCUS_RELEASE ok={}",
                    ok_rel
                );
            }
            next_send = std::time::Instant::now() + std::time::Duration::from_millis(20);
        } else if have_frame {
            if need_focus_gain {
                let ok_fg = audio_send_focus_request(&tx, AudioFocusRequestType::AUDIO_FOCUS_GAIN);
                info!(
                    "hdmi_switch: standalone audio AUDIO_FOCUS_GAIN ok={} (trigger peak={})",
                    ok_fg, peak
                );
                // Wacht kort op HU-antwoord (max 200ms) of breek af als telefoon overneemt
                for _ in 0..20 {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                    let done = audio_state()
                        .lock()
                        .ok()
                        .map_or(true, |st| st.solo_focus_ack || !st.started_by_us);
                    if done {
                        break;
                    }
                }
            }

            let still_ours = audio_state()
                .lock()
                .ok()
                .map_or(false, |st| st.started_by_us);
            if !still_ours {
                next_send = std::time::Instant::now() + std::time::Duration::from_millis(10);
                continue;
            }

            if need_start {
                let ok_start = audio_send_start(&tx, ch);
                info!(
                    "hdmi_switch: standalone audio START ch={} focus_held={} ok={}",
                    ch, focus_held, ok_start
                );
                std::thread::sleep(std::time::Duration::from_millis(5));
            }

            let still_ours = audio_state()
                .lock()
                .ok()
                .map_or(false, |st| st.started_by_us);
            if still_ours {
                let ok = audio_send_data(&tx, ch, pts_us, &frame);
                if ok {
                    pts_us += 20_000;
                }
                if log_solo {
                    info!(
                        "hdmi_switch: audio SOLO pkt #{} ch={} pts_us={} peak={} focus_held={} ok={}",
                        solo_count, ch, pts_us, peak, focus_held, ok
                    );
                }
            }

            next_send += std::time::Duration::from_millis(20);
            let now2 = std::time::Instant::now();
            if next_send + std::time::Duration::from_millis(100) < now2 {
                next_send = now2 + std::time::Duration::from_millis(20);
            }
        } else {
            next_send = std::time::Instant::now() + std::time::Duration::from_millis(10);
        }
    }
}

fn start_audio_mixer() {
    if !AUDIO_SERVER_STARTED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        std::thread::spawn(run_audio_tcp_server);
        std::thread::spawn(run_audio_solo_sender);
    }
}

pub fn start() {
    let _ = touch_tx();
    start_audio_mixer();
    if !SERVER_STARTED.swap(true, Ordering::SeqCst) {
        thread::spawn(run_tcp_server);
    }
}
