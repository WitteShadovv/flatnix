- `flatnix run --app-id` now follows the global `strictness = "narrowed"`. In
  0.1.0 to 0.3.5 the app got its broad Flathub grants, such as `home`, without a
  message. You are affected if you use that setting together with
  `imperativeRun.enable`.
