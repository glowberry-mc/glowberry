"""Record client disconnects on a fresh, loopback-only vanilla server."""
import os
from pathlib import Path
import subprocess
import sys
import time

jar, bot = sys.argv[1:]
port = int(os.environ.get("GLOWBERRY_TEST_PORT", "25659"))
settings = Path("server.properties")
settings.write_text(settings.read_text().replace("server-port=0\n", f"server-port={port}\n") + "white-list=false\n")
log = Path("disconnects.log")


def wait_for(proc, path, text):
    deadline = time.monotonic() + 300
    while text not in path.read_text(errors="replace"):
        if proc.poll() is not None or time.monotonic() > deadline:
            raise RuntimeError(f"Missing {text!r} in {path}")
        time.sleep(0.1)


with log.open("w") as output, subprocess.Popen(
    ["java", "-Djdk.net.hosts.file=hosts", "-XX:ActiveProcessorCount=2", "-Xmx1G",
     "-jar", jar, "nogui"], stdin=subprocess.PIPE, stdout=output, stderr=subprocess.STDOUT,
    text=True,
) as server:
    try:
        wait_for(server, log, "Done (")
        for name in ("timed", "snow"):
            path = Path(f"{name}.log")
            with path.open("w") as trace:
                subprocess.run([bot, name, f"127.0.0.1:{port}", "--admin-watch"],
                               stdout=trace, stderr=subprocess.STDOUT, timeout=30)
            if "multiplayer.disconnect.banned.expiration" not in path.read_text():
                raise RuntimeError(f"Missing expiry in {path}")
        for command, undo, expected in [
            ("kick observer testing", "", "testing"),
            ("ban observer testing", "pardon observer", "multiplayer.disconnect.banned"),
            ("ban-ip observer testing", "pardon-ip 127.0.0.1", "multiplayer.disconnect.ip_banned"),
            ("op observer\nwhitelist on", "whitelist off\ndeop observer", "multiplayer.disconnect.not_whitelisted"),
        ]:
            path = Path(command.split()[0] + ".log")
            with path.open("w") as trace, subprocess.Popen(
                [bot, "observer", f"127.0.0.1:{port}", "--admin-watch"],
                stdout=trace, stderr=subprocess.STDOUT,
                env=dict(os.environ, RUST_LOG="info,azalea_protocol::read=trace" if command.startswith("kick") else "info"),
            ) as client:
                try:
                    wait_for(client, path, "Ready for admin")
                    if command.startswith("kick"):
                        print("say hello\nme waves\nmsg observer private", file=server.stdin, flush=True)
                    print(command, file=server.stdin, flush=True)
                    client.wait(timeout=30)
                    if expected not in path.read_text():
                        raise RuntimeError(f"Expected {expected} in {path}")
                finally:
                    if client.poll() is None:
                        client.terminate()
            if undo:
                print(undo, file=server.stdin, flush=True)
    finally:
        if server.poll() is None:
            print("stop", file=server.stdin, flush=True)
            server.wait(timeout=180)
