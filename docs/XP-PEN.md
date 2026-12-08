# InkBoard with the XP-Pen Star G960S Plus

InkBoard is tuned for this tablet, but any pen tablet that reports pressure through Windows Ink or
XInput2 works the same way.

## The tablet

Figures from the maker:

| | |
|---|---|
| Active area | 9 × 6 in (about 229 × 153 mm) |
| Pressure | 8192 levels |
| Tilt | 60° (PH2 pen) |
| Report rate | up to 220 RPS on the product page; regional store pages give other values |
| Pen | battery-free PH2 with an eraser end and side buttons |
| Keys | 4 express keys on the tablet |

Sources: [product page](https://www.xp-pen.com/product/star-g960s-star-g960s-plus.html),
[store page](https://www.xp-pen.com/store/buy/star-g960s-plus-link.html),
[FAQ](https://www.xp-pen.com/faq/star-g960s-plus.html),
[driver downloads](https://www.xp-pen.com/download/star-g960s-plus.html).

The tablet has no screen: while the pen hovers your eyes are on the monitor. That is why InkBoard
draws a brush cursor while the pen hovers. It shows the exact width of the next stroke.

## First check: Pen test

**File menu → Pen test** (or Settings → Pen and tablet → Open the pen test). The window shows live:

- the input path: "Windows Ink", "X11 XInput2" or "XWayland XInput2",
- raw pressure and pressure after the curve, with a graph of the last 3 seconds,
- a tilt compass (the rim is 60°),
- lights for the lower and upper side buttons,
- the report rate while the pen moves,
- a try-out pad that uses the real ink engine.

If the pressure stays at 0 or at the maximum, the window and the status bar show a warning.

## Windows

1. Install the XP-Pen driver ([downloads](https://www.xp-pen.com/download/star-g960s-plus.html)).
2. Turn on **Windows Ink** in the driver's pen settings. Without it applications get no pressure;
   the pen looks like a mouse.
3. InkBoard turns off Windows pen gestures (press-and-hold right-click ring, tap feedback, flicks)
   for its own window, so holding the pen still never breaks a stroke.
4. Side buttons: Windows Ink reports the pen's side button as the "barrel" button; InkBoard treats
   it as the lower button. If the driver maps a button to a middle or right mouse click, InkBoard
   recognizes that as a side button too. Keyboard shortcuts assigned in the driver are handled by
   the driver before they reach InkBoard.

## Linux

InkBoard reads pressure, tilt and side buttons through X11 XInput2.

- **X11 session:** works directly.
- **Wayland session:** InkBoard opens through XWayland by itself, so pressure still works.
  `INKBOARD_NATIVE_WAYLAND=1` tries native Wayland; then there is no pressure and no side buttons
  (winit does not implement the Wayland tablet protocol yet).
- **Driver:** XP-Pen publishes a Linux driver for this tablet (download page above). It adds key
  mapping and active-area settings. We could not verify whether the kernel's built-in tablet support
  is enough for this model without it; the Pen test window tells you at once. Another option is
  [OpenTabletDriver](https://opentabletdriver.net); check its list of supported tablets.
- **Several monitors:** map the tablet to one screen, or strokes get stretched horizontally:

  ```sh
  xinput list                               # find the pen device's name
  xinput map-to-output "<pen device>" HDMI-1
  ```

On Linux the side buttons arrive as X buttons 2 (lower) and 3 (upper). InkBoard tells them apart
from the mouse's middle and right clicks: while the pen is near, those clicks do not reach the
app, and the action from Settings → Pen buttons runs instead.

## Recommended settings for studying

| Setting | Suggestion | Why |
|---|---|---|
| Pressure curve | Normal; Soft for a light hand | Line width changes naturally |
| Minimum pressure | 0.02–0.05 | Removes hairlines when the pen lifts |
| Smoothing | 40–60 % | Smoother handwriting without noticeable lag |
| Lower button | Quick menu (default) or Eraser | Tools and colors at the pen tip / erase without flipping the pen |
| Upper button | Pan | Scroll the page with the pen |
| Brush cursor | on | Shows where you will write on a screenless tablet |
| Draw with mouse | your choice | Off: the mouse pans and only the pen writes |

Setting the active area to the monitor's aspect ratio (the driver's "screen ratio" option) keeps
circles round.

## Troubleshooting

| Symptom | Fix |
|---|---|
| Pressure always 0 | Windows: turn on Windows Ink in the driver. Linux: make sure you are in an X11 or XWayland session. |
| Pressure always at maximum | The driver sends the pen as a mouse: turn on Windows Ink and restart the driver. |
| A side button does nothing | Check its light in the Pen test. If it does not light up, the button may be mapped to a keyboard shortcut in the driver. |
| Broken, dotted strokes | Look at the report rate. Plug the USB cable straight into the computer, not into a hub. |
| Cursor not aligned with the pen | Check the active area and monitor mapping in the driver. |
