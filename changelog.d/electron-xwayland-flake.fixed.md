- `vm-electron`: the x11-only Electron subtests no longer fail when sway
  never makes a view of the app's X11 window (wlroots sometimes does not
  pair a mapped X11 window with its Wayland surface, about 1 in 100 starts
  on CI). They now wait for and assert the app's viewable window on
  Xwayland, and log sway's view with the window manager's client lists.
