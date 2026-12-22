"""Checks the remote services from outside while a bot plays, for run-e2e.sh."""
import sys
import time

from clients import Management, Query, Rcon, packet

game, rcon, management = map(int, sys.argv[1:])

query = Query(game)
deadline = time.monotonic() + 60
# The server keeps a full status for five seconds, half the bot's visit, so
# wait on the basic one.
while query.status().split(b"\0")[4:5] != [b"1"]:
    assert time.monotonic() < deadline, "the bot never showed in the basic status"
    time.sleep(.2)
assert b"\0\1player_\0\0alice\0\0" in query.status(bytes(4))
print("Query lists the bot")

stranger = Rcon(rcon, login=False)
assert stranger.exchange(packet(5, 3, b"guess")) == [-1, 2, ""]
stranger.close()
console = Rcon(rcon)
assert console.run("list") == [[9, 0, "There are 1 of a max of 20 players online: alice"]]

panel = Management(management)
assert [player["name"] for player in panel.call("players")] == ["alice"]
assert console.run("say hello over RCON") == [[9, 0, ""]]
assert panel.call("server/system_message", [{
    "message": {"literal": "hello from a panel"}, "overlay": False}]) is True
panel.close()
console.close()
print("RCON and the management server reached the bot")
