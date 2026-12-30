# Azalea for Minecraft 26.4

Azalea is MIT licensed, copyright (c) 2022 mat. Its licence is included in
[LICENSE-AZALEA](LICENSE-AZALEA). We pin revision
`b596da0f7e2d37ace08cbc6e4001adfe6f5b7f27` (26.4 snapshot 8).

From the repository root, run `tools/azbot/azalea/fetch.sh`. It puts the patched
checkout in `data/azalea`. Then run `cargo run --release` from `tools/azbot`.
For a changed pin or patch set, move the old checkout aside and run the script
again.

- `0001-use-26.4-offline-login.patch` sets protocol 778 and enables compression
  after sending the login acknowledgement. The bot uses offline login.
- `0002-use-26.4-command-and-registry-codecs.patch` updates the command arguments,
  item components and sound IDs for the release.
- `0003-use-26.4-play-packet-codecs.patch` updates world entry, digging and item actions,
  and decodes the explosion sound as a registry holder.
- `0004-read-per-block-biome-palette.patch` reads biomes at block resolution in
  each chunk section.
- `0005-read-recipe-display-stack-templates.patch` reads recipe display stacks
  as templates, with the item before the count.
- `0006-read-stepped-movement-start-flag.patch` reads the start flag before the
  steps in relative entity movement packets and after them in absolute ones.
- `0007-remove-socks5-proxy-support.patch` removes the unused SOCKS5 path and
  its GPL-licensed dependency.
- `0008-read-workstation-components.patch` reads armour trim materials, trim
  patterns and banner patterns as registry holders.
- `0009-send-sign-side-after-lines.patch` puts the sign side after the four
  lines in the serverbound edit packet.
- `0010-decode-cooldown-groups.patch` reads the namespaced cooldown group
  sent when throwing a pearl or wind charge.
- `0011-read-container-components.patch` reads packed slots as optional stack
  templates and the lock as an NBT item predicate.
- `0012-wait-for-container-content.patch` stops a player inventory update
  from completing a pending request to open a container.
- `0013-decode-chunks-before-respawn.patch` decodes queued chunks with the
  old world's height before a respawn switches the client to the new world.
- `0014-wait-for-terrain.patch` pauses travel after a teleport until the
  destination chunk supplies collision shapes.
- `0015-send-initial-config-packets-on-login.patch` sends the client brand,
  mod list and client information immediately on leaving login so a fast
  configuration exchange cannot finish before `Update` sends them.
- `0090-report-vehicle-ground.patch` sends the on-ground flag after the
  vehicle position and rotation so the ride bot can report a landing.
- `0100-map-destinations.patch` decodes the destination icons on exploration
  maps, including the plains village in the restart test.
- `0160-read-charged-projectiles.patch` decodes the item templates in
  a charged crossbow and the empty NBT marker on Multishot copies.
- `0320-read-bundle-contents.patch` reads bundle entries as stack templates,
  with the item id before the count.
- `0330-read-tooltip-lines.patch` reads the line splitting flag before
  tooltip visibility and the list of hidden components on ominous banners.
- `0640-painting-holder.patch` reads the painting's variant as a registry holder,
  including the offset for references and the inline form.
