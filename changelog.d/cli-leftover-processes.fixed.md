- The terminal comes back when a tool in a CLI sandbox exits. Before, the
  launcher waited for every background process the tool had left, and ^C did
  not help. Now a process that still works gets up to five seconds. One that
  only waits, such as a server, is asked to exit after 0.3 seconds and killed
  two seconds later. The launcher names what it stops
  ([cli-sandbox.md](docs/cli-sandbox.md#513-processes-and-the-terminal)).
