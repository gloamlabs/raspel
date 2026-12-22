#!/usr/bin/env bash
# Extract a matching Ubuntu kernel and modules without installing a bootloader.
set -euo pipefail
mkdir -m 700 "$1"
cd "$1"
package=$(apt-cache depends linux-image-virtual | awk '/Depends: linux-image-[0-9].*-generic$/ {print $2; exit}')
version=${package#linux-image-}
[[ "$version" =~ ^[0-9.]+-[0-9]+-generic$ ]]
apt-get download "$package" "linux-modules-$version"
for file in ./*.deb; do dpkg-deb -x "$file" .; done
cp "boot/vmlinuz-$version" kernel
chmod u+r kernel
# Ubuntu's packages may use either /lib or /usr/lib.
if [[ ! -d lib/modules ]]; then ln -s usr/lib lib; fi
depmod -b "$PWD" "$version"
mkdir modules
modprobe -d "$PWD" -S "$version" --show-depends -a virtio_pci virtio_net virtio_rng > dependencies
while read -r action file rest; do
    [[ "$action" == insmod ]] || continue
    dest="modules/$(basename "${file%.zst}")"
    [[ ! -f "$dest" ]] || continue
    case "$file" in
        *.zst) zstd -dc "$file" > "$dest" ;;
        *.ko) cp "$file" "$dest" ;;
        *) echo "Unexpected module compression"; exit 1 ;;
    esac
    echo "/busybox insmod /$dest" >> modules/load
done < dependencies
touch modules/load
