#!/usr/bin/env bash
# A USB device that exists only in the kernel. With the dummy_hcd module a host controller
# and a device controller are wired to each other and binding the gadget plugs it in.
# Without it the usbip modules do the same through a socket on 127.0.0.1: a virtual
# device controller (usbip-vudc) that usbipd serves, and a virtual host controller
# (vhci_hcd) that `usbip attach` plugs it into. Needs root.
# usage: gadget.sh create | plug | unplug | remove
set -euo pipefail

root=/sys/kernel/config/usb_gadget/tripplug

case "${1:-}" in
  create)
    modprobe libcomposite
    if modprobe dummy_hcd 2> /dev/null; then
      echo dummy > /run/tripplug-gadget-mode
    else
      modprobe usbip-vudc
      modprobe vhci-hcd
      echo usbip > /run/tripplug-gadget-mode
    fi
    mountpoint -q /sys/kernel/config || mount -t configfs none /sys/kernel/config
    mkdir -p "$root"
    echo 0x1209 > "$root/idVendor"
    echo 0x0001 > "$root/idProduct"
    mkdir -p "$root/strings/0x409" "$root/configs/c.1/strings/0x409" "$root/functions/acm.usb0"
    printf '%b' "${TRIPPLUG_SERIAL:-TRIPPLUGTEST1}" > "$root/strings/0x409/serialnumber"
    printf '%b' "${TRIPPLUG_MANUFACTURER:-tripplug test}" > "$root/strings/0x409/manufacturer"
    echo "stand-in" > "$root/strings/0x409/product"
    echo "serial" > "$root/configs/c.1/strings/0x409/configuration"
    ln -sfn "$root/functions/acm.usb0" "$root/configs/c.1/acm.usb0"
    if [ "$(cat /run/tripplug-gadget-mode)" = usbip ]; then
      ls /sys/class/udc | head -n 1 > "$root/UDC"
      usbipd --device --daemon
    fi
    ;;
  plug)
    if [ "$(cat /run/tripplug-gadget-mode)" = dummy ]; then
      ls /sys/class/udc | head -n 1 > "$root/UDC"
    else
      usbip attach -r 127.0.0.1 -d "$(ls /sys/class/udc | head -n 1)"
    fi
    ;;
  unplug)
    if [ "$(cat /run/tripplug-gadget-mode)" = dummy ]; then
      echo "" > "$root/UDC"
    else
      usbip detach -p 0
    fi
    ;;
  remove)
    usbip detach -p 0 2> /dev/null || true
    pkill usbipd || true
    [ -d "$root" ] || exit 0
    echo "" > "$root/UDC" 2> /dev/null || true
    rm -f "$root/configs/c.1/acm.usb0"
    rmdir "$root/configs/c.1/strings/0x409" "$root/configs/c.1" "$root/functions/acm.usb0" "$root/strings/0x409" "$root"
    ;;
  *)
    echo "usage: gadget.sh create|plug|unplug|remove" >&2
    exit 2
    ;;
esac
