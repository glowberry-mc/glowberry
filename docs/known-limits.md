# Is Glowberry ready for my world?

Not if it's a world you can't afford to lose. Glowberry is early. Try it on a copy, and keep backups somewhere else.

It reads and writes vanilla's own world format, so you can move the world back to vanilla 26.4. Don't run both on the same world at once. On Linux, [neither notices the other](https://github.com/glowberry-mc/glowberry/issues/793).

## Good for now

- Trying Glowberry out, or running a test world
- A small server with friends, with regular backups

## Not yet

- A world you have no backup of
- A large public server. We've measured up to five bots standing still, not a busy server over several days ([#737](https://github.com/glowberry-mc/glowberry/issues/737))
- A big Fabric modpack. [Three mods](fabric-host.md) are known to work together

## What we're fixing

- **Crashes while saving.** There are still rare moments when a crash can damage a [very large chunk](https://github.com/glowberry-mc/glowberry/issues/795) or [`level.dat` and its backup](https://github.com/glowberry-mc/glowberry/issues/794).
- **Differences from vanilla.** New terrain doesn't match block for block yet, so exploring from an existing world can leave small differences at the edges. [What works](features.md) covers each area, and [open issues](https://github.com/glowberry-mc/glowberry/issues) list the differences we know of.

## Choices we made on purpose

- **`/save-all` answers before it has finished.** Vanilla does the same. Use `/save-all flush` before you copy a world: it waits, and tells you if any chunks or mobs couldn't be saved. Problems with player files only show in the log.
- **Waiting saves have no fixed memory limit.** If the disk is slow, chunks waiting to be saved stay in memory. We tried making the game wait for the disk, and it froze for up to 1.2 seconds. Dropping them would lose builds. [More on autosave](memory.md#chunk-residency).
- **The game runs on one thread.** Vanilla's results depend on the order things happen in. Terrain and saving use other threads.
- **Items we don't recognise are kept until you use their slot.** Glowberry shows the slot as empty. If nothing else goes in it, the item is saved back untouched.
- **A plugin that crashes is unloaded and the server carries on.** If a plugin filters your chat, messages get through without it from then on. The log says when that happens.

## How we check it

- Every change runs the test suite, including saving to a disk that's really full.
- Every night, GitHub records how vanilla behaves and compares Glowberry with it. That shows us where the two still differ.
- AI writes most of the code. A second AI model reviews changes before they go in, and we test against Mojang's own server instead of copying its code.

If you find something that isn't here, please [open an issue](https://github.com/glowberry-mc/glowberry/issues). For a security problem, follow the [security policy](https://github.com/glowberry-mc/glowberry/security/policy).
