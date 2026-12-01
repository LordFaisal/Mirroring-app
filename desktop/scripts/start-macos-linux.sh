#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")"

if [[ -d "$HOME/Library/Android/sdk/platform-tools" ]]; then
  export PATH="$HOME/Library/Android/sdk/platform-tools:$PATH"
elif [[ -d "$HOME/Android/Sdk/platform-tools" ]]; then
  export PATH="$HOME/Android/Sdk/platform-tools:$PATH"
fi

chmod +x ./mirroring-desktop

(
  sleep 1
  if command -v open >/dev/null 2>&1; then
    open "http://127.0.0.1:8787"
  elif command -v xdg-open >/dev/null 2>&1; then
    xdg-open "http://127.0.0.1:8787" >/dev/null 2>&1 || true
  fi
) &

exec ./mirroring-desktop
