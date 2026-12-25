- Every command of a sandboxed package's systemd user unit now runs in the
  sandbox. A unit can hold several commands in one `Exec` line, separated by
  `;`. In 0.1.0 to 0.3.5 only the first one ran in the sandbox. The others ran
  on the host when the unit was started. A unit file that is a link could run on
  the host as a whole. Update, then restart your apps and your user services.
