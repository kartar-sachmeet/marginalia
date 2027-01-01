# shellcheck shell=bash
# Shared by the tools in this folder: your settings, and finding the tablet.
# Settings come from the environment first, then from the settings file
# (tools/computer.conf.example says what can go in it).

readonly SETTINGS_FILE="${MARGINALIA_SETTINGS:-${XDG_CONFIG_HOME:-$HOME/.config}/marginalia/computer.conf}"
readonly USB_TABLET_HOST=10.11.99.1
readonly DEFAULT_TABLET_HOSTS="$USB_TABLET_HOST marginalia-tablet:2222"
readonly TABLET_PROBE_SECONDS=3

# The file is read, never run: only NAME=value lines count, and a name already
# set in the environment wins.
load_settings() {
  [[ -f "$SETTINGS_FILE" ]] || return 0
  local line name value
  while IFS= read -r line || [[ -n "$line" ]]; do
    [[ "$line" =~ ^[[:space:]]*([A-Z][A-Z0-9_]*)=(.*)$ ]] || continue
    name="${BASH_REMATCH[1]}" value="${BASH_REMATCH[2]}"
    case "$name" in
      RM_* | REMOUSE_ARGS | TAILSCALE_HOSTNAME | LOCK_SCREEN_ART | AGENT_FOLDERS) ;;
      *) echo "ignoring $name in $SETTINGS_FILE: not a setting" >&2; continue ;;
    esac
    value="${value%"${value##*[![:space:]]}"}"
    # Shown as ~/Pictures in the file; the shell only expands that when it runs code.
    [[ "$value" == "~/"* ]] && value="$HOME/${value:2}"
    [[ -n "${!name+set}" || -z "$value" ]] || export "$name=$value"
  done < "$SETTINGS_FILE"
}

# Sets RM_HOST and RM_PORT to the first of the tablet's addresses that answers.
# An RM_HOST given by hand is used as it is. Fails, leaving both unset, if none answers.
find_tablet() {
  local address
  if [[ -n "${RM_HOST:-}" ]]; then
    RM_PORT="${RM_PORT:-22}"
    return 0
  fi
  for address in ${RM_HOSTS:-$DEFAULT_TABLET_HOSTS}; do
    RM_HOST="${address%%:*}" RM_PORT=22
    [[ "$address" == *:* ]] && RM_PORT="${address##*:}"
    if ssh -n -o BatchMode=yes -o ConnectTimeout="$TABLET_PROBE_SECONDS" -o "Port=$RM_PORT" "root@$RM_HOST" true 2>/dev/null; then
      return 0
    fi
  done
  unset RM_HOST RM_PORT
  return 1
}

need_tablet() {
  find_tablet && return 0
  echo "No tablet answers at: ${RM_HOSTS:-$DEFAULT_TABLET_HOSTS}" >&2
  echo "Wake it and plug in its USB cable. First time here? Run tools/setup." >&2
  exit 1
}

load_settings
