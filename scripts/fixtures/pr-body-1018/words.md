Closes #1019.

## Why
A cable-connected Xbox pad running on the xone driver showed as Dongle. xone puts wired pads and wireless-adapter pads under the same `gip` bus, and `classify_origin` treated any `gip` path as a dongle.

## What
- `PadOrigin` gains `usb_device`, the vendor and product id of the nearest USB device above the event node, read from sysfs.
- On a `gip` path, a known Xbox receiver id gives Dongle, and any other USB id gives Usb (shown as USB CABLE).
- Bluetooth and uhid handling are unchanged.

## Proof
- Regression tests build a sysfs tree laid out like a pad recorded on a real machine: `usb1/1-14` → `1-14:1.0/gip0/gip0.0/input`, with the USB device at 045e:0b12.
- With that tree, 045e:0b12 is Usb and 045e:02fe (the wireless adapter) is Dongle.
- A Bluetooth pad stays Bluetooth whether or not it has a USB ancestor id.

🤖 Generated with [Claude Code](https://claude.com/claude-code)

https://claude.ai/code/session_01Uc1irkzLXUUMvv3MtQeyay
