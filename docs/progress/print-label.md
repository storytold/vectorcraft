# Print labels on printers that are not installed

File › Print Label… sends an artboard or the selection straight to a label, receipt or other thermal printer on the network or a serial port. The printer does not have to be installed in the system. A Bluetooth printer that the system has paired as a serial port works the same way. Sending needs the desktop app, and the Flatpak has no serial ports. The printer languages are TSPL, ZPL and ESC/POS.

The dialog shows the dots that will print as the settings change: the label's size, the printer's resolution, fit or actual size, rotation, dithering or a threshold, darkness, gap or continuous labels and copies. Dry Run shows the commands without sending them, and a running send can be canceled. The dialog remembers the printers it was asked to send to. `labelPrint.preview` and `labelPrint.dryRun` give the same label to scripts and agents, which cannot send it.

`crates/label-print` holds the label's layout, the three languages and the connections. Its tests read each job back into dots and send jobs to a printer played on the same computer. No label has been printed on a real printer yet. Printers on USB and printers that use Bluetooth without a serial port are not reached. Headline scores remain unchanged.
