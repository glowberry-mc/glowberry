# Commands and permissions

## Who can see a command

Use `Game::is_builder` for command block edits and nested debug queries.
Only level 2 or higher may see embedded commands in public data. This is
deliberately stricter than vanilla, including creative pick block, cart
metadata, equipment and displayed items. Validate item patches before
placement. Use `ItemStack::public` or `public_data` on public paths. Keep
the whole stack in storage, the owner's inventory and open containers.
Drop operator subscriptions on deop and logout. Respawning or changing
dimension clears the overlay value cache but retains subscriptions.

Keep console input separate from networking so an open terminal cannot
prevent shutdown. Recheck permissions by connection id after profile
lookups. A join supersedes conflicting older lookups even after logout.
Never infer identity from admin lists. Refuse startup on an unreadable
ban list. Preserve malformed entries and back up unreadable operator or
whitelist files before replacing them.

## Commands that wait

Use the [runner](../../crates/glowberry-server/src/commands/run.rs) for
anything that can call a function. Parse arguments for all branches before
executing any. Charge commands and execute steps against the sequence
budget. Keep pending entry and byte limits even with shared branch lists.

Park the entire run in `Game::later` when chunks are missing. Continue
unrelated commands. Recheck permission each tick. Store results and send
feedback on completion. RCON needs the final waiting branch. A restart
loses the suspended stack. Keep scheduled events saved until completion
so they restart from the beginning. Defer advancement functions until the
current command, packet or dimension tick finishes. They can remove players.

A command chain can wait while the world ticks, unlike vanilla. Replacing
the source invalidates both the result and continuation. Game tests also
need a generation check. A suspended hook can outlive its batch. Validate
the entire selection before changing the live environment. Save original
settings during overrides. Hooks must undo their own effects. A saved
running status never resumes the batch on restart.

## Editing safely

* Selectors, text paths and `data` use the save representation. Decode the
  original and edited copies and transfer changed fields through
  `Entities::rewrite`. Add new editable fields there. Keep ids, seats,
  routes, timers and open menus intact. Report even partial changes before
  a bad position. Update `prop::forget` and `MobHooks::tidy` for new fields
  so commands cannot inject opaque data preserved for disk round trips.
* Size path writes before mutation. Tell comparators on the edited half
  only, respecting `ContainerRules::command_tells`. Read effective attributes
  through `Player::tuned` or `game/attributes.rs`. Before seating a vehicle
  check `Entities::stacks` against the save depth.
* Hold all affected chunks before a world edit, including feature reach
  beyond piece bounds. Reject failed loads before the first write. Use
  the live canvas and current terrain even for foreign structures.
* Use the same template resolver for editors and commands. Search world,
  enabled packs, then jar. Only overworld IO accesses the generated folder.
  Reject links and escaping paths. Enforce read limits on capture too.
  Redstone-only saves stay in memory. Recheck the block and builder after
  a wait.

Compare [admin](../../tools/admin-probe/README.md),
[scoreboard](../../tools/scoreboard-probe/README.md) and
[data pack](../../tools/datapack-probe/README.md) recordings for the same
action. A correct world edit can still send the wrong feedback or leak a
command to the second viewer.
