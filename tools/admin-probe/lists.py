"""Write damaged admin lists and record what Mojang's list classes make of them."""
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys
import uuid

TOOLS = Path(__file__).resolve().parent.parent
FILES = ("ops", "whitelist", "banned-players", "banned-ips")
TERMS = {"created": "2026-12-06 20:00:00 +0000", "source": "Server",
         "expires": "forever", "reason": "testing"}


def offline(name):
    digest = bytearray(hashlib.md5(f"OfflinePlayer:{name}".encode()).digest())
    digest[6] = digest[6] & 15 | 48
    digest[8] = digest[8] & 63 | 128
    return str(uuid.UUID(bytes=bytes(digest)))


def entry(file, name, number):
    """One good entry. Players are known by name and addresses by number."""
    if file == "banned-ips":
        return {"ip": f"192.0.2.{number}"} | TERMS
    person = {"uuid": offline(name), "name": name}
    if file == "ops":
        return person | {"level": 3, "bypassesPlayerLimit": True}
    return person | (TERMS if file == "banned-players" else {})


def subject(file):
    return "ip" if file == "banned-ips" else "uuid"


def without(key):
    return lambda file, bad: {k: v for k, v in bad.items() if k != key}


def changed(**fields):
    return lambda file, bad: bad | {k: v for k, v in fields.items() if k in bad}


# Each turns a good entry into the one in the middle of the list.
ENTRIES = {
    "good": lambda file, bad: bad,
    "no subject": lambda file, bad: {k: v for k, v in bad.items() if k != subject(file)},
    "no name": without("name"),
    "no level": without("level"),
    "no bypass": without("bypassesPlayerLimit"),
    "no created": without("created"),
    "no source": without("source"),
    "no expires": without("expires"),
    "no reason": without("reason"),
    "number subject": lambda file, bad: bad | {subject(file): 5},
    "null subject": lambda file, bad: bad | {subject(file): None},
    "object subject": lambda file, bad: bad | {subject(file): {}},
    "list subject": lambda file, bad: bad | {subject(file): [bad[subject(file)]]},
    "bad subject": lambda file, bad: bad | {subject(file): "nonsense"},
    "empty subject": lambda file, bad: bad | {subject(file): ""},
    "upper case subject": lambda file, bad: bad | {
        subject(file): "2001:DB8::A" if file == "banned-ips" else bad["uuid"].upper()},
    "bare subject": lambda file, bad: bad | {
        subject(file): "192.0.2.0/24" if file == "banned-ips" else bad["uuid"].replace("-", "")},
    "short subject": lambda file, bad: bad | {
        subject(file): "192.0.2" if file == "banned-ips" else "1-2-3-4-5"},
    "spaced subject": lambda file, bad: bad | {subject(file): f" {bad[subject(file)]} "},
    "long subject": changed(uuid="100000001-0002-0003-0004-000000000005"),
    "uneven subject": changed(uuid="100000001-002-0003-0004-000000000005"),
    "largest group": changed(uuid="7fffffffffffffff-2-3-4-5"),
    "too large group": changed(uuid="8000000000000000-2-3-4-5"),
    "too large last group": changed(uuid="1-2-3-4-8000000000000000"),
    "signed group": changed(uuid="+1-2-3-4-5"),
    "empty group": changed(uuid="1--3-4-5"),
    "four groups": changed(uuid="1-2-3-4"),
    "six groups": changed(uuid="1-2-3-4-5-6"),
    "braced subject": lambda file, bad: changed(uuid=f"{{{bad.get('uuid')}}}")(file, bad),
    "urn subject": lambda file, bad: changed(uuid=f"urn:uuid:{bad.get('uuid')}")(file, bad),
    "number name": changed(name=5),
    "null name": changed(name=None),
    "object name": changed(name={}),
    "text level": changed(level="2"),
    "word level": changed(level="high"),
    "fraction level": changed(level=2.7),
    "high level": changed(level=9),
    "negative level": changed(level=-1),
    "wide level": changed(level=4294967298),
    "null level": changed(level=None),
    "true level": changed(level=True),
    "text bypass": changed(bypassesPlayerLimit="true"),
    "number bypass": changed(bypassesPlayerLimit=1),
    "null bypass": changed(bypassesPlayerLimit=None),
    "object bypass": changed(bypassesPlayerLimit={}),
    "number source": changed(source=5),
    "null source": changed(source=None),
    "object source": changed(source={}),
    "number reason": changed(reason=5),
    "null reason": changed(reason=None),
    "object reason": changed(reason={}),
    "object created": changed(created={}),
    "object expires": changed(expires={}),
    "null expires": changed(expires=None),
    "bad expires": changed(expires="soon"),
    "past expires": changed(expires="2020-01-01 00:00:00 +0000"),
    "unknown field": lambda file, bad: bad | {"note": {"kept": [1, 2]}},
    "duplicate": lambda file, bad: bad | {
        subject(file): entry(file, "First", 1)[subject(file)]} | (
            {"level": 1} if file == "ops" else {"reason": "second"} if "reason" in bad else {}),
    "name only": lambda file, bad: {"name": "Middle"},
    "empty entry": lambda file, bad: {},
    "text entry": lambda file, bad: "Middle",
    "number entry": lambda file, bad: 5,
    "null entry": lambda file, bad: None,
    "list entry": lambda file, bad: [bad],
}


def good_text(file):
    return json.dumps([entry(file, "First", 1), entry(file, "Middle", 2), entry(file, "Last", 3)],
                      indent=2)


# Each takes the text of a good file.
DOCUMENTS = {
    "comment to carriage return": lambda text: "# People\r" + text,
    "slashes to carriage return": lambda text: "// People\r" + text,
    "comment inside to carriage return": lambda text: text.replace("[", "[ # people\r", 1),
    "missing file": lambda text: None,
    "trailing comma": lambda text: text[:-2] + ",\n]",
    "two trailing commas": lambda text: text[:-2] + ",,\n]",
    "comma after field": lambda text: text.replace("\n  },\n", ",\n  },\n", 1),
    "cut short": lambda text: text[:len(text) * 3 // 4],
    "cut between entries": lambda text: text[:text.rindex("{")],
    "empty file": lambda text: "",
    "blank file": lambda text: " \n",
    "null": lambda text: "null",
    "object": lambda text: '{"entries": ' + text + "}",
    "text": lambda text: '"Middle"',
    "empty list": lambda text: "[]",
    "byte order mark": lambda text: "\ufeff" + text,
    "comment": lambda text: "// People\n" + text,
    "comment inside": lambda text: text.replace("[", "[ # people\n", 1),
    "single quotes": lambda text: text.replace('"', "'"),
    "bare names": lambda text: re.sub(r'"(\w+)":', r"\1:", text),
    "semicolons": lambda text: text.replace("},", "};"),
    "extra text": lambda text: text + "\n]",
    "second list": lambda text: text + "\n[]",
    "repeated field": lambda text: re.sub(r'("(?:uuid|ip)": "[^"]*",)', r"\1 \1", text, count=1),
    "utf-16": lambda text: text.encode("utf-16"),
    "invalid utf-8": lambda text: text.encode().replace(b"Middle", b"Mid\xffdle")
        .replace(b"testing", b"test\xffing"),
}


# Written as they are here, since Python would round some of them.
for number in ("18014398509481986.1", "-18014398509481982.9", "18446744073709551618",
               "-4294967294", "42949672980e-1", "0.2E+1", "1e31", "1e999", "1e9999", "1e10000",
               "2e-9999", "2e-10000", "1e99999999999", "[2.7]", '["2"]', '["2.7"]', '"+2"', "-0"):
    DOCUMENTS[f"level {number}"] = lambda text, number=number: text.replace(
        '"level": 3', f'"level": {number}', 1)


def main():
    if len(sys.argv) != 2:
        raise SystemExit("usage: lists.py <directory>")
    out = Path(sys.argv[1]).resolve()
    out.mkdir(parents=True)
    for case in [*ENTRIES, *DOCUMENTS]:
        folder = out / "before" / case
        folder.mkdir(parents=True)
        for file in FILES:
            if case in ENTRIES:
                bad = ENTRIES[case](file, entry(file, "Middle", 2))
                body = json.dumps([entry(file, "First", 1), bad, entry(file, "Last", 3)], indent=2)
            else:
                body = DOCUMENTS[case](good_text(file))
            if body is not None:
                path = folder / f"{file}.json"
                path.write_bytes(body.encode() if isinstance(body, str) else body)
    subprocess.run([TOOLS / "run-java.sh", TOOLS / "admin-probe/ListProbe.java", out], check=True)


if __name__ == "__main__":
    main()
