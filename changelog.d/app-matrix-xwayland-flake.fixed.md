- `vm-app-matrix`: a fixture whose X11 window sway never shows because
  wlroots did not pair it (about 1 in 100 starts) runs once more. Its
  second run has to give the expected verdict. In the app matrix, a
  control run without flatnix that ends that way no longer counts as the
  app's own failure (cause `unknown`, not `environment`).
