# Ground navigation probe

This runs the vanilla 26.3 game test server without opening a network listener.
It prints each path and whether it reached its destination, followed by the
path types inside, above and beside common hazards and partial blocks. The
layouts cover a wall, open and closed doors, a one-block step and three- and
four-block drops.

Run `cargo xtask datagen` first, then use a fresh scratch directory:

```sh
tools/run-java.sh tools/path-probe/PathProbe.java "$(mktemp -d)"
```

The Rust tests under `entity::mob::navigation` use the same layouts. The wall
and closed door checks allow either end of the wall, since equivalent routes
can tie. The open door and step checks compare the node positions.
