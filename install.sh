#!/bin/sh
set -eu
cd "$(dirname "$0")"
cargo build --release
prefix="${HOME}/.local"
mkdir -p "$prefix/bin" "$prefix/share/applications" "$prefix/share/icons/hicolor/scalable/apps" "$prefix/share/mime/packages"
install -m 755 target/release/jonio-package-manager "$prefix/bin/jonio-package-manager"
if [ ! -e "$prefix/bin/jpm" ] && [ ! -L "$prefix/bin/jpm" ]; then
  ln -s jonio-package-manager "$prefix/bin/jpm"
elif [ "$(readlink "$prefix/bin/jpm" 2>/dev/null || true)" != "jonio-package-manager" ]; then
  printf '%s\n' "Il comando $prefix/bin/jpm esiste già: non è stato modificato." >&2
fi
sed "s|^Exec=.*|Exec=$prefix/bin/jonio-package-manager %f|; s|^Icon=.*|Icon=$prefix/share/icons/hicolor/scalable/apps/io.github.jonio.PackageManager-cube-83a73413.svg|" assets/io.github.jonio.PackageManager.desktop > "$prefix/share/applications/io.github.jonio.PackageManager.desktop"
install -m 644 assets/io.github.jonio.PackageManager.svg "$prefix/share/icons/hicolor/scalable/apps/io.github.jonio.PackageManager-cube-83a73413.svg"
install -m 644 assets/io.github.jonio.PackageManager.xml "$prefix/share/mime/packages/io.github.jonio.PackageManager.xml"
command -v update-mime-database >/dev/null 2>&1 && update-mime-database "$prefix/share/mime" || true
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$prefix/share/applications" || true
if command -v xdg-mime >/dev/null 2>&1; then
  for mime in application/vnd.debian.binary-package application/x-debian-package application/vnd.appimage application/x-appimage application/vnd.flatpak; do
    xdg-mime default io.github.jonio.PackageManager.desktop "$mime"
  done
fi
printf '%s\n' 'Installazione completata. Cerca Jonio Package Manager nel menu applicazioni.'
