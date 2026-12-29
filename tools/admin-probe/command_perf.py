"""Store the callbacks of perf requests grouped into two ticks."""
import io
import sys

from command_values import compare
from locations import FLAT, Server, field, root

sys.path.insert(0, str(root / "tools/datapack-probe"))
from functions import pack  # noqa: E402


def record(work, binary):
    groups = {"first": ("start", "start", "stop"), "later": ("start", "stop", "stop")}
    files = {}
    rows = []
    for name, actions in groups.items():
        lines = []
        for action in actions:
            index = len(rows)
            rows.append([name, action])
            lines.append(f"execute store success storage probe:out s{index} int 1 "
                         f"store result storage probe:out n{index} int 1 run perf {action}")
        files[f"p:{name}"] = "\n".join(lines)
    pack(work / "world/datapacks", "controls", files)
    server = Server(work, io.StringIO(), binary, **FLAT, **{"function-permission-level": 4})
    try:
        server.join()
        for name in groups:
            server.do(f"function p:{name}")
            server.idle(0.25)
        for i, row in enumerate(rows):
            row.extend(field(server, "storage probe:out", f"{key}{i}") for key in ("s", "n"))
    finally:
        server.stop()
    return rows


if __name__ == "__main__":
    compare(record, "GLOWBERRY_COMMAND_PERF", "perf.json", 2)
