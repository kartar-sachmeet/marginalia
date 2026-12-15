#!/bin/sh
# Runs on the tablet. Swaps the stock interface for Marginalia and always brings
# the stock interface back afterwards, however Marginalia ends.
#
#   run-on-tablet.sh [time-limit-seconds] [trace]
#
# The optional time limit is a safety net for trial runs; "trace" logs display
# latency into the log.
DIR="$(cd "$(dirname "$0")" && pwd)"
LOG="$DIR/marginalia.log"
LIMIT="${1:-0}"
if [ "${2:-}" = "trace" ]; then
  export MARGINALIA_DISPLAY_TRACE=1
  # The e-ink plugin's own logging: which waveform each update used, and timings.
  export QT_LOGGING_RULES="rm.framebuffer*.debug=true;rm.renderer.debug=true;rm.renderloop*.debug=true"
fi

# The tablet's clock runs on UTC; marginalia-device saves the computer's time
# zone here (e.g. Asia/Kolkata) for the status bar's clock.
if [ -z "${TZ:-}" ] && [ -s "$DIR/timezone" ]; then
  export TZ="$(cat "$DIR/timezone")"
fi

restore_stock() {
  # Never leave the display program holding the screen.
  killall marginalia-display 2>/dev/null
  systemctl start xochitl
}
trap restore_stock EXIT

systemctl stop xochitl
"$DIR/marginalia" --device >"$LOG" 2>&1 &
APP=$!
if [ "$LIMIT" -gt 0 ]; then
  ( sleep "$LIMIT"; kill "$APP" 2>/dev/null && echo "time limit reached" >>"$LOG" ) &
  WATCHDOG=$!
fi
wait "$APP"
echo "marginalia exited with status $?" >>"$LOG"
[ -n "${WATCHDOG:-}" ] && kill "$WATCHDOG" 2>/dev/null
exit 0
