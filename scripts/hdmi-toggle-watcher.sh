#!/usr/bin/env bash
set -u

TRIGGER="/tmp/aaw_toggle_trigger"
ACTIVE="/tmp/hdmi_active"
PID_FILE="/tmp/hdmi_ffmpeg.pid"
AUDIO_PID_FILE="/tmp/hdmi_audio.pid"
SPINNER_PNG="/usr/local/share/hdmi_spinner.png"
LOADER_SECS="7"
AUDIO_GAIN_DB="16"

# Verhouding behouden binnen zichtbaar 1412x654 vlak (centered in 1920x1080):
FIT_VF="scale=1160:652,pad=1920:1080:380:214:black,format=yuv420p"
# Wil je liever schermvullend zonder smalle zwarte zijranden (~21% breder uitgerekt):
# FIT_VF="scale=1412:652,pad=1920:1080:254:214:black,format=yuv420p"

stop_hdmi() {
  rm -f "$ACTIVE"
  for pf in "$PID_FILE" "$AUDIO_PID_FILE"; do
    if [ -f "$pf" ]; then
      PID="$(cat "$pf" 2>/dev/null || true)"
      if [ -n "${PID:-}" ] && kill -0 "$PID" 2>/dev/null; then
        kill "$PID" 2>/dev/null || true
        for _ in 1 2 3 4 5; do
          kill -0 "$PID" 2>/dev/null || break
          sleep 0.1
        done
        kill -9 "$PID" 2>/dev/null || true
      fi
      rm -f "$pf"
    fi
  done
  pkill -f "^ffmpeg .*127.0.0.1:5055" 2>/dev/null || true
  pkill -f "127.0.0.1:5057" 2>/dev/null || true
  pkill -f "arecord .*plughw:3,0" 2>/dev/null || true
}

start_hdmi() {
  stop_hdmi
  amixer -c 3 cset numid=2 on >/dev/null 2>&1 || true
  touch "$ACTIVE"
  if [ -f "$SPINNER_PNG" ]; then
    ffmpeg -nostdin -loglevel warning \
      -f v4l2 -input_format mjpeg -video_size 1280x720 -framerate 30 -i /dev/video0 \
      -loop 1 -framerate 30 -t "$LOADER_SECS" -i "$SPINNER_PNG" \
      -filter_complex "[0:v]setpts=PTS-STARTPTS,format=yuv420p[hdmi];color=c=0x0d1117:s=1280x720:r=30:d=${LOADER_SECS},format=yuv420p[bg];[1:v]setpts=PTS-STARTPTS,format=rgba,rotate=a='2*PI*t/1.1':c=none:ow=iw:oh=ih[spin];[bg][spin]overlay=x='(W-w)/2':y='(H-h)/2':shortest=1[loader];[hdmi][loader]overlay=x=0:y=0:eof_action=pass:repeatlast=0,${FIT_VF}[out]" \
      -map "[out]" \
      -threads 1 -c:v libx264 -preset ultrafast -tune zerolatency \
      -profile:v baseline -level 4.2 \
      -color_primaries bt709 -color_trc bt709 -colorspace bt709 -color_range tv \
      -g 15 -keyint_min 15 -sc_threshold 0 -bf 0 -refs 1 \
      -x264-params "repeat-headers=1:annexb=1:aud=1:sliced-threads=0:slices=1:weightp=0:no-mbtree=1:fullrange=off:colorprim=bt709:transfer=bt709:colormatrix=bt709" \
      -f h264 "tcp://127.0.0.1:5055?tcp_nodelay=1" &
  else
    ffmpeg -nostdin -loglevel warning \
      -f v4l2 -input_format mjpeg -video_size 1280x720 -framerate 30 -i /dev/video0 \
      -vf "${FIT_VF}" \
      -threads 1 -c:v libx264 -preset ultrafast -tune zerolatency \
      -profile:v baseline -level 4.2 \
      -color_primaries bt709 -color_trc bt709 -colorspace bt709 -color_range tv \
      -g 15 -keyint_min 15 -sc_threshold 0 -bf 0 -refs 1 \
      -x264-params "repeat-headers=1:annexb=1:aud=1:sliced-threads=0:slices=1:weightp=0:no-mbtree=1:fullrange=off:colorprim=bt709:transfer=bt709:colormatrix=bt709" \
      -f h264 "tcp://127.0.0.1:5055?tcp_nodelay=1" &
  fi
  echo $! > "$PID_FILE"

  if ss -tln | grep -qE ':5057[[:space:]]'; then
    (
      sleep 0.5
      exec arecord -q -D plughw:3,0 -f S16_LE -r 48000 -c 2 \
        --buffer-time=500000 --period-time=50000 -t raw | \
        ffmpeg -nostdin -loglevel warning -f s16le -ar 48000 -ac 2 -i pipe:0 \
        -af "volume=${AUDIO_GAIN_DB}dB,alimiter=limit=0.95" \
        -f s16le -acodec pcm_s16le -ar 48000 -ac 2 \
        "tcp://127.0.0.1:5057?tcp_nodelay=1"
    ) &
    echo $! > "$AUDIO_PID_FILE"
  fi
}

while true; do
  if [ -f "$PID_FILE" ]; then
    PID="$(cat "$PID_FILE" 2>/dev/null || true)"
    if [ -z "${PID:-}" ] || ! kill -0 "$PID" 2>/dev/null; then
      stop_hdmi
    fi
  fi
  if [ -f "$TRIGGER" ]; then
    rm -f "$TRIGGER"
    if [ -f "$ACTIVE" ]; then
      echo "hdmi-toggle: switching HDMI -> Maps"
      stop_hdmi
    else
      echo "hdmi-toggle: switching Maps -> HDMI (loader ${LOADER_SECS}s)"
      start_hdmi
    fi
  fi
  sleep 0.2
done
