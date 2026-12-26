"""Builds Sharecrab without warnings and runs all tests: python .github/tests/run.py <h264|webm>.

"webm" is the build without the H.264 encoder (--no-default-features). Run from the repository folder."""
import os
import pathlib
import re
import subprocess
import sys

SYSTEM = "windows" if os.name == "nt" else "linux"
KIND = sys.argv[1] if len(sys.argv) == 2 else ""
if KIND not in ("h264", "webm"):
    sys.exit(__doc__)
APP = "sharecrab"
# (The setup is the Windows download: it doesn't build on Linux.)
PARTS = ["sharecrab-swap", *(["sharecrab-setup"] if SYSTEM == "windows" else ["sharecrab-linux", "sharecrab-picker"])]
# The folders in crates/ and where their tests run. A new folder has to be added here.
FOLDERS = {"libdeflater", "picker", "setup", "swap", "system"}
# On Windows these use shared things (the video system, the clipboard) or measure time: one at a time.
ALONE = ["rec_native::", "mf::", "replay::", "tasks::tests::clip", "sys::windows::"] if SYSTEM == "windows" else []
FEATURES = ["--no-default-features"] if KIND == "webm" else []
os.environ["CARGO_BUILD_WARNINGS"] = "deny"
# Without debug data and increments the build is faster and the folder smaller.
os.environ["CARGO_INCREMENTAL"] = "0"
os.environ["CARGO_PROFILE_DEV_DEBUG"] = "0"


def build(*args):
    """Runs cargo and stops on a failure or on any warning. (cargo's own setting misses those of build.rs.)"""
    command = ["cargo", *args, "--color", "never"]
    print(">", " ".join(command), flush=True)
    warned = False
    with subprocess.Popen(command, stderr=subprocess.PIPE, text=True, encoding="utf-8", errors="replace") as process:
        for line in process.stderr:
            warned |= line.startswith("warning:")
            print(line, end="", file=sys.stderr, flush=True)
    if process.returncode or warned:
        sys.exit(("Warnings from: " if warned else "Failed: ") + " ".join(command))


def cargo(*args, read=False, keep=False):
    """Runs cargo and stops on a failure. `read` gives the output back, `keep` also shows it."""
    command = ["cargo", *args]
    print(">", " ".join(command), flush=True)
    if not read and not keep:
        if subprocess.run(command).returncode:
            sys.exit("Failed: " + " ".join(command))
        return ""
    lines = []
    with subprocess.Popen(command, stdout=subprocess.PIPE, text=True, encoding="utf-8", errors="replace") as process:
        for line in process.stdout:
            lines.append(line)
            if keep:
                print(line, end="", flush=True)
    if process.returncode:
        sys.exit("Failed: " + " ".join(command))
    return "".join(lines)


def left_out():
    """The reasons of left-out.txt that hold on this system, by test name."""
    rules = {}
    for line in pathlib.Path(__file__).with_name("left-out.txt").read_text(encoding="utf-8").splitlines():
        if not line.strip() or line.startswith("#"):
            continue
        where, name, why = (cell.strip() for cell in line.split("|"))
        if where not in ("all", "linux", "windows") or not why or name in rules:
            sys.exit("left-out.txt has a wrong line: " + line)
        if where in ("all", SYSTEM):
            rules[name] = why
    return rules


def names(output):
    return [line.removesuffix(": test") for line in output.splitlines() if line.endswith(": test")]


def test(package, rules, found, report):
    """Runs the tests of one package, without those that `rules` leaves out."""
    select = ["test", "--locked", "-p", package, "--no-fail-fast", *(FEATURES if package == APP else [])]
    build(*select, "--no-run")
    every = names(cargo(*select, "--", "--list", read=True))
    ignored = set(names(cargo(*select, "--", "--list", "--ignored", read=True)))
    skip = []
    for name in sorted(rules.keys() & set(every)):
        found.add(name)
        if name not in ignored:
            # (--skip takes a part of a name, so it must not be a part of a second one.)
            if sum(name in other for other in every) != 1:
                sys.exit(f"left-out.txt: {name} is also a part of another test's name")
            skip += ["--skip", name]
            report.append(f"{package}: {name}: {rules[name]}")
    if ALONE and package == APP:
        runs = [[*skip, *(a for part in ALONE for a in ("--skip", part))], ["--test-threads=1", *skip, *ALONE]]
    else:
        runs = [skip]
    passed = 0
    for run in runs:
        output = cargo(*select, "--", *run, keep=True)
        passed += sum(int(n) for n in re.findall(r"^test result: ok\. (\d+) passed", output, re.M))
        # A test that the code ignores: its reason is in the code or in left-out.txt.
        for name, why in re.findall(r"^test (\S+)(?: - should panic)? \.\.\. ignored(?:, (.*))?$", output, re.M):
            why = why.strip() or rules.get(name)
            if not why:
                sys.exit(f"{name} is ignored without a reason. Give one: #[ignore = \"why\"]")
            line = f"{package}: {name}: {why}"
            if line not in report:
                report.append(line)
    print(f"{package}: {passed} tests passed", flush=True)
    return passed


def main():
    folders = {path.name for path in pathlib.Path("crates").iterdir() if path.is_dir()}
    if folders != FOLDERS:
        sys.exit(f"crates/ changed ({sorted(folders ^ FOLDERS)}): add or remove it in .github/tests/run.py")
    rules = left_out()

    # The program as users get it, with no test code: some warnings show only there.
    build("build", "--locked", "-p", APP, *FEATURES)
    build("check", "--locked", "--release", "-p", APP, *FEATURES)
    if SYSTEM == "windows":
        # The setup packs the program into itself.
        target = pathlib.Path(os.environ.get("CARGO_TARGET_DIR", "target"))
        os.environ["SHARECRAB_PROGRAM"] = str((target / "debug" / (APP + ".exe")).resolve())
        build("build", "--locked", "-p", "sharecrab-setup")
        build("check", "--locked", "--release", "-p", "sharecrab-setup")
    found, report = set(), []
    passed = sum(test(package, rules, found, report) for package in [APP, *PARTS])
    cargo("test", "--locked", "--manifest-path", "crates/libdeflater/Cargo.toml")

    if rules.keys() - found:
        sys.exit("left-out.txt names tests that don't exist here: " + ", ".join(sorted(rules.keys() - found)))
    text = f"{passed} tests passed on {SYSTEM} ({KIND}). {len(report)} were left out:\n" + "".join(f"- {line}\n" for line in sorted(report))
    print("\n" + text)
    if summary := os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(summary, "a", encoding="utf-8") as file:
            file.write(text)


main()
