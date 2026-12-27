- `options.dconf`: a crafted value in a dconf database could keep the
  launcher busy for more than a minute or use hundreds of megabytes of
  memory before the app started. The reader now counts the values inside a
  value towards its work limit and skips a value with more than about a
  million of them.
