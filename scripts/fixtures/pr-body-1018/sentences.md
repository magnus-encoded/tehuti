Closes #1019.

xone puts wired and wireless-adapter pads under the same `gip` bus, so a cabled pad was labelled Dongle. The nearest USB device's id now decides. A known Xbox receiver gives Dongle, and any other id gives USB CABLE. Bluetooth is unchanged.

Proof: tests use a recorded sysfs layout (045e:0b12 under `gip0`). Wired gives Usb, 045e:02fe gives Dongle, and Bluetooth stays Bluetooth.

🤖 Generated with [Claude Code](https://claude.com/claude-code)

https://claude.ai/code/session_01Uc1irkzLXUUMvv3MtQeyay
