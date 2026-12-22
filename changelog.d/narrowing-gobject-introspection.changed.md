- `strictness = "narrowed"` now also narrows apps that load GTK through
  GObject introspection (Python and JavaScript GTK apps). The search for
  the FileChooser portal's client code follows the typelibs in the
  directories the app's wrapper names (`GI_TYPELIB_PATH`) to the library
  each one loads. In the app matrix, PDF Arranger and Gear Lever lose
  `host` under the option; no measured app of the matrix keeps the whole home
  directory or host any more. The X11 policy's search is unchanged, and the
  option stays off by default.
