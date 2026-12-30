<img src="res/icon.png" width="72" align="right" alt="">

# Enstantane

A screenshot and screen recording tool for Windows that stays out of the way. One 1.5 MB exe, no installer, no account, no network access.

[**Download enstantane.exe**](https://github.com/KkelebekK/enstantane/releases/latest) · Windows 10 (1903) or later, 64-bit

![The editor](docs/editor.png)

## What it does

**Capture**
- Drag an area, click a window, or press Enter for the whole screen. The screen is frozen while you choose, so menus and tooltips can be captured.
- Scrolling capture: pick the moving part of a page, scroll, and it is stitched into one tall image. Sticky headers appear once. It can also scroll by itself.
- Take the last area again (`R`), move the selection while dragging (`Space`), nudge the pointer by a pixel (arrow keys), magnifier with pixel colours (`Z`).
- 3, 5 or 10 second delay, optional pointer, all monitors, mixed scaling.

**Record**
- An area, a window or a whole screen as MP4 (H.264, 30 or 60 frames a second), from the same selector.
- Computer sound and microphone, switched separately (`A` and `M` in the selector), with a countdown.
- A small bar shows the time and stops the recording. Neither the bar nor open editors and pins end up in the video, and screenshots still work meanwhile.

**Read**
- Copy text from anything on the screen, using the recognition built into Windows.
- Decode QR codes. Pick a colour as HEX, RGB, HSL or `new Color(…)`.

**Then**
- A small preview offers edit, copy, save, share, pin, or dragging the image straight into another app. Or skip it and always save, copy or edit.
- Pin a capture above other windows: zoom, fade, click through.
- The last 12 captures are kept on your computer (you can turn that off).

**Edit**
- Arrows (five styles), lines, rectangles, ellipses, pen, highlighter, text, numbers, stickers, spotlight.
- Pixelate, blur or erase, optionally only the text inside the box.
- Crop, expand the canvas, background with margin and rounded corners, watermark, drop in other images.
- Select and copy text right in the picture. Undo for everything.

![Selecting an area](docs/selector.png)

## Default shortcuts

| Keys | Action |
| --- | --- |
| `PrtSc` | Screenshot |
| `Ctrl+PrtSc` | Scrolling capture |
| `Shift+PrtSc` | Full screen |
| `Ctrl+Alt+Shift+R` | Start and stop a screen recording |
| `Ctrl+Alt+Shift+` `T` / `Q` / `C` | Copy text / scan QR code / pick a colour |
| `Ctrl+Alt+Shift+` `E` / `V` / `H` | Edit latest / edit clipboard image / recent captures |

All of them can be changed in the settings, which also tell you when another program already owns one.

Windows 11 opens its Snipping Tool on `PrtSc`. Turn on *PrtSc opens Enstantane* in the settings to switch that off; it is the same option as in Windows Settings › Accessibility › Keyboard, and on some computers it only takes effect after signing out once.

From a script: `enstantane.exe --area`, `--scroll`, `--full`, `--record`, `--text`, `--qr`, `--color`, `--edit-last`, `--edit-clipboard`, `--history`, `--settings`, `--quit`, or an image path to open it in the editor.

## Footprint

Measured on a Ryzen laptop with one 1680×1050 display at 125 %:

| | |
| --- | --- |
| Idle after start | 1.6 MB private memory, 0 % CPU (no timers, no polling) |
| Idle after 30 captures | about 13 MB private memory |
| While selecting / editing | about 24 / 30 MB |
| Shortcut to selector | 35 ms the first time, 8 ms after that |
| While recording 1700×950 at 60 fps | 6 to 12% of one core and about 110 MB, in a second process that ends with the recording |

It draws on the CPU with Direct2D and never loads a graphics driver into its process, which is where most of the memory of small apps usually goes. Buffers and font caches are released when the last window closes.

Recording needs the graphics driver, so it runs in a second process that exists only while you record. Pictures stay on the graphics card from capture to encoding, using the encoder of the card that drives the screen, and a screen that stands still costs almost nothing.

## Good to know

- The exe is not signed, so SmartScreen may warn on the first start (*More info › Run anyway*).
- Settings live in `%APPDATA%\Enstantane`. For a portable copy, create an empty `enstantane.ini` next to the exe.
- Windows only allows screen capture of what it shows: protected video and windows of apps that opt out stay black.
- Recordings are saved in `Videos\Enstantane`, or in the folder chosen in the settings. An area is recorded from one screen, not across two.
- The "N" editions of Windows need the Media Feature Pack for recording.
- The interface speaks English and Turkish.

## Build

Rust (`x86_64-pc-windows-gnullvm`) and [LLVM-MinGW](https://github.com/mstorsjo/llvm-mingw) with its `bin` folder on `PATH`:

```
cargo build --release
cargo test
```

## Credits

The idea and many of the behaviours come from the screenshot tools of [Vorssaint](https://github.com/vorssaint/vorssaint-utils), a macOS menu bar app. Enstantane is an independent project with its own code; it is not affiliated with or endorsed by Vorssaint.

Built on [windows-rs](https://github.com/microsoft/windows-rs), [rqrr](https://github.com/WanzenBug/rqrr) and [png](https://github.com/image-rs/image-png). MIT licence.
