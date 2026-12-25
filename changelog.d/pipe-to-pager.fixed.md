- Sandboxed programs work in pipes with a pager or a chooser, such as
  `app | less` and `x=$(app | fzf)`. Before, the launcher took the terminal
  and the other program stopped. The same happened to a script that starts an
  app with `&` and then reads from the terminal. The password prompt of
  `openssl` and similar programs works in `openssl ... <in >out`, but no
  longer in a pipe, in `$(...)` or with `/dev/null` as stdin.
