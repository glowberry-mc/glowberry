"""Watch the temporary loopback server before its game port is ready."""
import sys
from pathlib import Path

from remote import MANAGEMENT, Management, Server, notice


def startup(work, binary):
    server = Server(work, binary, **MANAGEMENT)
    try:
        while server.process.poll() is None:
            try:
                client = Management(server.management)
                break
            except TimeoutError:
                continue
        else:
            raise RuntimeError("server stopped before management opened")
        try:
            for method in ("server/status", "players", "gamerules", "serversettings/max_players",
                           "serversettings/difficulty", "allowlist"):
                reply = client.call(method)
                if not isinstance(reply, dict) or "code" not in reply:
                    raise RuntimeError("missed startup, try a fresh cache")
                print(method, reply)
            for item in client.heard:
                print(item)
                if item[0] == "server/started":
                    return
            while isinstance(message := client.read(60), dict):
                item = notice(message)
                print(item)
                if item[0] == "server/started":
                    return
            raise RuntimeError("no startup notice")
        finally:
            client.close()
    finally:
        server.__exit__()


if __name__ == "__main__":
    startup(Path(sys.argv[1]).resolve(), str(Path(sys.argv[2]).resolve()) if len(sys.argv) > 2 else None)
