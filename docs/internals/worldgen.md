# Generation boundaries

Read [worlddiff](../worlddiff.md) for comparisons. Use the
[preset probe](../../tools/preset-probe/README.md) for creation and
[pack recordings](../../tools/datapack-probe/README.md) for overrides.

## Creation and recovery

Creation properties select the three preset generators once. Honour saved
generator settings even if a crash prevented the first `level.dat` write.
Resolve extra dimensions from active packs on each start. Refuse oversized
settings and unsupported generators before saving anything.

A complete flat or debug chunk can arrive straight from IO. It still needs
first entities and any bonus chest, but no shape pass. Drop unclaimed new
whole chunks at shutdown or those first placements can disappear. Check
saved UUIDs, including dormant ones, if debug entities reached disk first.
Keep the original bonus chest chunk even if spawn moves. Flat layers that
allow movement go on as a feature after the solid terrain.

## Neighbour dependencies

Structure starts use seed and terrain estimates so a distant chunk never
has to finish first. Filter sets by possible biomes. Keep jigsaw junctions
for ground shaping before carving. Save starts in the origin and references
where pieces reach. Never save a start we cannot build. Vanilla would treat
it as complete. Place each step's pieces before its features. A live
`place` command leaves no generation records.

Terrain through carving must agree across worker counts. Carved floors use
the water level before surface pools. Decoration owns a writable three by
three square, including block entities. Two overlapping jobs can run in
either order. Use [recorded order](../worlddiff.md#exact-decoration-order)
before diagnosing a difference.

Keep terrain fluid marks unique across filling and carving. Decoration
marks can repeat. Preserve section and insertion order because the first
visit can build a bubble column for the second. Feature edges schedule
gravity immediately. Promotion checks use a two tick delay. Compare both
[saved queues](../worlddiff.md#scheduled-ticks).

Check lichen and vein support in both directions before separating chunks
for lighting. Retain only marked support positions. If a cardinal neighbour
unloads in flight, its mask and light apply only to that reply. Prefer live
blocks for shape checks. Light the centre first and include neighbours
within reach of dark animal checks at either surface height, even for
inset checks. A queued full save supersedes a diagonal generation snapshot.
Replay both `edge-growth` seeds after changing the handover.
