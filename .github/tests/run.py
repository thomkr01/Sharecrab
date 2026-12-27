"""Builds Sharecrab without warnings and runs all tests: python .github/tests/run.py <h264|webm>.

"webm" is the build without the H.264 encoder (--no-default-features). Run from the repository folder."""
import os
import pathlib
import re
import subprocess
import sys
import tempfile

# (No folder of its own beside it in the repository.)
sys.dont_write_bytecode = True
import notes

SYSTEM = "windows" if os.name == "nt" else "linux"
KIND = sys.argv[1] if len(sys.argv) == 2 else ""
if KIND not in ("h264", "webm"):
    sys.exit(__doc__)
APP = "sharecrab"
# (The setup is the Windows download: it doesn't build on Linux.)
PARTS = ["sharecrab-cores", "sharecrab-swap", *(["sharecrab-setup"] if SYSTEM == "windows" else ["sharecrab-linux", "sharecrab-picker"])]
# The folders in crates/ and where their tests run. A new folder has to be added here.
FOLDERS = {"cores", "libdeflater", "picker", "setup", "swap", "system"}
# On Windows these use shared things (the video system, the clipboard) or measure time: one at a time.
ALONE = ["rec_native::", "mf::", "replay::", "tasks::tests::clip", "sys::windows::"]
# What Clippy finds that is a fault, and not a question of style. The last ones are locks that are held too
# long: through a whole `match` or `if let`, or while waiting for something else.
FAULTS = ["correctness", "suspicious", "significant_drop_in_scrutinee", "if_let_mutex", "await_holding_lock", "await_holding_refcell_ref"]
FEATURES = ["--no-default-features"] if KIND == "webm" else []
os.environ["CARGO_BUILD_WARNINGS"] = "deny"
# Without debug data and increments the build is faster and the folder smaller.
os.environ["CARGO_INCREMENTAL"] = "0"
os.environ["CARGO_PROFILE_DEV_DEBUG"] = "0"


def build(*args):
    """Runs cargo and stops on a failure or on any warning. (cargo's own setting misses those of build.rs.)"""
    # (Before the rest: what comes after a "--" goes to the compiler.)
    command = ["cargo", args[0], "--color", "never", *args[1:]]
    print(">", " ".join(command), flush=True)
    warned = False
    with subprocess.Popen(command, stderr=subprocess.PIPE, text=True, encoding="utf-8", errors="replace") as process:
        for line in process.stderr:
            warned |= line.startswith("warning:")
            print(line, end="", file=sys.stderr, flush=True)
    if process.returncode or warned:
        sys.exit(("Warnings from: " if warned else "Failed: ") + " ".join(command))


def clippy(*args):
    """Checks a release, which has no test code, and stops on a fault of `FAULTS`."""
    build("clippy", "--locked", "--release", *args, "--", "-A", "clippy::all", *(f"-Dclippy::{fault}" for fault in FAULTS))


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


def in_the_code(name, whole=True):
    """Whether the sources have this test, or with `whole=False` one whose name begins like this."""
    *modules, function = name.split("::")
    function = rf"\bfn {function}" + (r"\b" if whole else "")
    for root in [pathlib.Path("src"), *pathlib.Path("crates").glob("*/src")]:
        for n in range(len(modules), -1, -1):
            folder = root.joinpath(*modules[:n])
            files = [folder.with_name(folder.name + ".rs"), folder / "mod.rs"] if n else [root / "main.rs", root / "lib.rs"]
            for file in filter(pathlib.Path.is_file, files):
                text = file.read_text(encoding="utf-8")
                if all(re.search(rf"\bmod {module}\b", text) for module in modules[n:]) and re.search(function, text):
                    return True
    return False


def same_for_all():
    """What differs between computers and changes how the tests go."""
    if SYSTEM != "windows" and os.geteuid() == 0:
        sys.exit("Not as root: it can open every file, so the tests of files that are refused fail.")
    if missing := [name for name in ALONE if not in_the_code(name, whole=False)]:
        sys.exit(f"ALONE in run.py names tests that don't exist: {missing}. Were they renamed?")
    # cargo compares file times: two copies of the code with one folder get each other's programs.
    target = pathlib.Path(os.environ.get("CARGO_TARGET_DIR", "target"))
    target.mkdir(parents=True, exist_ok=True)
    mark, here = target / "made-from.txt", str(pathlib.Path.cwd())
    if not mark.is_file():
        mark.write_text(here, encoding="utf-8")
    elif (other := mark.read_text(encoding="utf-8")) != here:
        sys.exit(f"{target} was built from {other}, and this is {here}. Give each copy its own CARGO_TARGET_DIR. (Was the folder moved? Remove {mark}.)")
    if SYSTEM == "windows":
        return
    # The tests have no screen, on a desktop too: there they would use its clipboard and windows.
    for name in ("DISPLAY", "WAYLAND_DISPLAY", "DBUS_SESSION_BUS_ADDRESS"):
        os.environ.pop(name, None)


def left_out():
    """The reasons of left-out.txt that hold on this system, by test name."""
    rules = {}
    for line in pathlib.Path(__file__).with_name("left-out.txt").read_text(encoding="utf-8").splitlines():
        if not line.strip() or line.startswith("#"):
            continue
        where, name, why = (cell.strip() for cell in line.split("|"))
        if where not in ("all", "linux", "windows") or not why or name in rules:
            sys.exit("left-out.txt has a wrong line: " + line)
        # (Also those of the other system, which this run doesn't build.)
        if not in_the_code(name):
            sys.exit(f"left-out.txt: no test in the code is named {name}. Was it renamed or removed?")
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
    if SYSTEM == "windows" and package == APP:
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
    same_for_all()
    # A wrong line in the text of a commit has to stop here, and not at the release.
    try:
        commits = notes.read()
    except SystemExit as why:
        # (GitHub has them all. On another computer the tests go on without them.)
        if os.environ.get("GITHUB_STEP_SUMMARY"):
            raise
        print(f"The texts of the commits are not checked: {why}", flush=True)
        commits = []
    if bad := notes.faults(commits):
        sys.exit("\n".join(["Wrong texts of commits:", *bad]))
    if SYSTEM == "windows":
        return run()
    # A folder for the session, as a desktop gives one. (With the one of the desktop, the tests would meet the Sharecrab that runs there.)
    with tempfile.TemporaryDirectory(prefix="session-") as folder:
        os.environ["XDG_RUNTIME_DIR"] = folder
        run()


def run():
    folders = {path.name for path in pathlib.Path("crates").iterdir() if path.is_dir()}
    if folders != FOLDERS:
        sys.exit(f"crates/ changed ({sorted(folders ^ FOLDERS)}): add or remove it in .github/tests/run.py")
    rules = left_out()

    # The program as users get it, with no test code: some warnings show only there.
    build("build", "--locked", "-p", APP, *FEATURES)
    clippy("-p", APP, *FEATURES)
    if SYSTEM == "windows":
        # The setup packs the program into itself.
        target = pathlib.Path(os.environ.get("CARGO_TARGET_DIR", "target"))
        os.environ["SHARECRAB_PROGRAM"] = str((target / "debug" / (APP + ".exe")).resolve())
        build("build", "--locked", "-p", "sharecrab-setup")
        clippy("-p", "sharecrab-setup")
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
