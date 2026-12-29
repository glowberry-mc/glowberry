"""Which oversized fills report the limit before an unloaded corner?"""
import io

from command_values import compare
from locations import FLAT, Server, text
from replies import components


def record(work, binary):
    rows = []
    for view, simulation in [(5, 3), (3, 5)]:
        settings = {**FLAT, "view-distance": view, "simulation-distance": simulation}
        server = Server(work / str(view), io.StringIO(), binary, **settings)
        try:
            server.join()
            server.do("tp @s 0 -60 0")
            server.idle(4)
            for chunk in range(3, 9):
                x = chunk * 16 + 4
                for z in (4, x):
                    command = f"fill 0 20 0 {x} 180 {z} air"
                    rows.append([view, simulation, command,
                                 [components(text(body)) for body in server.run(command)]])
        finally:
            server.stop()
    return rows


if __name__ == "__main__":
    compare(record, "GLOWBERRY_FILL_LIMITS", "limits.json", 3)
