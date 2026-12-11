#!/bin/sh
# A second copy beside the usual one, "MĒDU Jellyfin", to try another server (plain Jellyfin, say)
# at the same time. It is the same program, run with MEDU_INSTANCE=side: its own settings, sign-in,
# window and media controls. Installs the program first, as install-linux.sh does.
set -e
cd "$(dirname "$0")/.."
sh scripts/install-linux.sh
sed -e "s|^Exec=.*|Exec=env MEDU_INSTANCE=side $HOME/.local/bin/medu|" \
    -e "s|^Name=.*|Name=MĒDU Jellyfin|" \
    -e "s|^StartupWMClass=.*|StartupWMClass=pe.boniface.medu.side|" \
    packaging/linux/pe.boniface.medu.desktop > "$HOME/.local/share/applications/pe.boniface.medu.side.desktop"
command -v kbuildsycoca6 >/dev/null 2>&1 && kbuildsycoca6 >/dev/null 2>&1 || true
echo "Installed MĒDU Jellyfin beside MĒDU."
