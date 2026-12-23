#!/usr/bin/env bash
set -euo pipefail

is_niri=0
case "${XDG_CURRENT_DESKTOP:-}" in
  niri|Niri) is_niri=1 ;;
esac
[ -n "${NIRI_SOCKET:-}" ] && is_niri=1

if (( is_niri )); then
  if command -v swaylock >/dev/null 2>&1; then exec swaylock -f; fi
  if command -v hyprlock >/dev/null 2>&1; then exec hyprlock; fi
else
  if command -v hyprlock >/dev/null 2>&1; then exec hyprlock; fi
  if command -v swaylock >/dev/null 2>&1; then exec swaylock -f; fi
fi

loginctl lock-session
