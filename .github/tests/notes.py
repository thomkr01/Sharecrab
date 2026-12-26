"""Makes the release notes from the texts of the commits: python .github/tests/notes.py [<from>..<to>] [--out <file>]

A commit that people notice has one line in its text:   Changelog: New|Changes|Fixes: <one line>
At most one commit of a release also has:               Highlight: <one line>
Without a range it takes all commits since the last release. It stops and names every wrong commit, and when the notes
are too long."""
import re
import subprocess
import sys

LINK = "https://github.com/thomkr01/Sharecrab/commit/"
# The update window shows 4,000 characters. The release adds up to 200: the link to all changes and the checksum.
MOST = 3800
KINDS = ("New", "Changes", "Fixes")
RIGHT = {"Changelog": re.compile(rf"Changelog: ({'|'.join(KINDS)}): (\S.{{0,198}}\S)"), "Highlight": re.compile(r"Highlight: (\S.{0,298}\S)")}


def lines(text, word):
    """All lines of a text that are meant as a line of this kind, also misspelled ones."""
    return [line.strip() for line in text.splitlines() if re.match(rf"\W*{word.replace('elog', 'e-?log')}\s*:", line.strip(), re.I)]


def wrong(text):
    """What is wrong with the lines in the text of a commit, or nothing."""
    for word, right in RIGHT.items():
        found = lines(text, word)
        if len(found) > 1:
            return f"{len(found)} {word} lines, and one is the most: make it several commits"
        if found and not right.fullmatch(found[0]):
            return f"{found[0]!r} has to be: " + ("Changelog: New|Changes|Fixes: <one short line>" if word == "Changelog" else "Highlight: <one short line>")
    return None


def try_samples():
    """Stops when a wrong text goes past the rules above."""
    line = "Changelog: New: A thing."
    good = ["Say why\n\nMore.\n\nChangelog: Fixes: One thing.\n", "The changelog page scrolls\n", f"{line}\nHighlight: A big thing"]
    bad = [f"{line}\n{line}", f"{line}\n\n{line}", f"{line}\r\n{line}", "Changelog: Fixed: A thing.", "changelog: New: A thing.", "Changelog: New:", "Changelog:New: A thing.",
           "- " + line, "Change-log: New: A thing.", "Changelog: New: " + "a" * 201, "highlight: A thing", "Highlight: One\nHighlight: Two"]
    if any(map(wrong, good)) or not all(map(wrong, bad)):
        sys.exit("the rules in notes.py don't find what they look for")


def git(*args):
    done = subprocess.run(["git", *args], stdout=subprocess.PIPE)
    return done.stdout.decode("utf-8", "replace").strip() if done.returncode == 0 else None


def since_the_last_release():
    if git("rev-parse", "--is-shallow-repository") != "false":
        sys.exit("git has only a part of the commits here, so their texts can't be checked: fetch them all, with the tags")
    last = git("describe", "--tags", "--abbrev=0", "--match", "v[0-9]*")
    return f"{last}..HEAD" if last else sys.exit("git finds no release tag before this commit: fetch the tags")


def read(span=None):
    """The id and the text of each commit, the oldest first. Without a range: all since the last release."""
    span = span or since_the_last_release()
    log = git("log", "--reverse", "--format=%H%x00%B%x01", span, "--")
    if log is None:
        sys.exit(f"git doesn't know the commits {span}")
    return [tuple(part.strip().split("\0", 1)) for part in log.split("\1") if part.strip()]


def faults(found):
    """One line for each wrong commit: which one, what is wrong and what to do. Empty when all are right."""
    try_samples()
    bad = [f"{commit[:7]}: {why}" for commit, text in found if (why := wrong(text))]
    big = [commit[:7] for commit, text in found if lines(text, "Highlight")]
    if len(big) > 1:
        bad.append(f"{', '.join(big)}: only one commit of a release may have a Highlight line")
    return bad


def notes(found):
    groups, top = {kind: {} for kind in KINDS}, ""
    for commit, text in found:
        for line in lines(text, "Changelog"):
            kind, says = RIGHT["Changelog"].fullmatch(line).groups()
            # The same line on several commits is one line with all their links. All lines end the same way: without a full stop.
            groups[kind].setdefault(says.removesuffix("."), []).append(f"[{commit[:7]}]({LINK}{commit})")
        for line in lines(text, "Highlight"):
            top = f"\n**{RIGHT['Highlight'].fullmatch(line)[1]}**\n"
    if not any(groups.values()):
        sys.exit("No commit has a Changelog line, so the notes would be empty")
    text = "## What's new\n" + top
    for kind, says in groups.items():
        if says:
            text += f"\n### {kind}\n\n" + "".join(f"- {line} ({', '.join(links)})\n" for line, links in says.items())
    return text.strip()


def main():
    args = sys.argv[1:]
    out = args.pop() if args[-2:-1] == ["--out"] else None
    if out:
        args.pop()
    if len(args) > 1 or args and ".." not in args[0]:
        sys.exit(__doc__)
    found = read(*args)
    if bad := faults(found):
        sys.exit("\n".join(["Wrong texts of commits:", *bad]))
    text = notes(found)
    print(f"The notes have {len(text)} characters, {MOST} is the most", file=sys.stderr)
    if len(text) > MOST:
        sys.exit("Shorten the Changelog lines, let related commits share one line, or release fewer changes at once")
    text = text.encode("utf-8")
    if out:
        with open(out, "wb") as file:
            file.write(text)
    else:
        sys.stdout.buffer.write(text)


if __name__ == "__main__":
    main()
