#!/usr/bin/env bash
set -euo pipefail

if [[ $EUID -ne 0 ]]; then
  echo "Draai dit script als root (bijv. sudo /usr/local/bin/restart-aaw.sh)."
  exit 1
fi

echo "==> Services stoppen..."
systemctl stop hdmi-toggle.service aaw-bridge.service || true

echo "==> Achtergebleven HDMI video/audio-feeders opruimen..."
pkill -f "127\.0\.0\.1:505[57]" 2>/dev/null || true
pkill -f "arecord .*plughw:3,0" 2>/dev/null || true
sleep 0.5
pkill -9 -f "127\.0\.0\.1:505[57]" 2>/dev/null || true
pkill -9 -f "arecord .*plughw:3,0" 2>/dev/null || true

echo "==> Oude /tmp-bestanden verwijderen..."
rm -f /tmp/hdmi_active /tmp/hdmi_audio.pid /tmp/hdmi_ffmpeg.pid /tmp/aaw_toggle_trigger

echo "==> Services opnieuw starten..."
systemctl start aaw-bridge.service hdmi-toggle.service
sleep 2

echo "==> Status:"
for s in aaw-bridge.service hdmi-toggle.service pi-touch-bridge.service; do
  printf "  %-26s %s\n" "$s" "$(systemctl is-active "$s" || true)"
done

echo "==> Luisterende poorten:"
ss -tlnp | grep -E ':5277|:5288|:505[567]' || echo "Geen verwachte poorten gevonden."
