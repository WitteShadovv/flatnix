- The terminal comes back when a tool in a CLI sandbox exits. Before, the
  launcher waited for every background process the tool had left, and ^C did
  not help. Now it names what still runs, asks it to exit and kills it two
  seconds later.
