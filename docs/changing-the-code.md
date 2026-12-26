# Add, change or remove a part

Most parts of Sharecrab are one name in a list and one row in a table. The other code reads the table.
If you forget a row, the compiler tells you. To change a part, change its row. To remove a part,
delete its name. The compiler then shows you the row and each function that has no more use.

## A shape in the editor

1. Add the name to `Kind` in `src/editor/shapes.rs`. The compiler shows you each function there that needs
   it: what the shape can do (`can`), how it looks (`draw`), when the pointer is on it (`hit`), and how
   far its line goes out of its box (`line_pad`). You describe the look one time, and the window and the
   saved picture use it.
2. Add its tool in `src/editor/tools.rs`: a name, and a row with its label, key, tip and action.

A tool that changes the picture itself (as Blur does) has only the second step, with `Change` and a function.

## An action (hotkey, tray, toolbar, command)

1. Add the name to `Action` in `src/kinds.rs`, and its row in `src/action.rs`: label, icon, command, what the desktop must
   allow, and what it does. An action that is not a capture has its function in `src/actions.rs`.
2. A new type of capture also needs a name in `Take`. The compiler shows you the two places in
   `src/actions.rs` that take it: on the desktop, and in a fullscreen game.
3. To show the action in a menu, add a line in `src/traymenu.rs` or `src/ui/home/menu.rs`.
4. Is it an idea of Sharecrab's own? Then add it to `OWN` in `src/action.rs`.

Do not change the name of an action that has been in a release. The settings file contains it.

## A tool on the Tools page

1. Add an entry in `src/toolpage/table.rs`: name, texts, the files it takes, its choices, and its work.
2. Write its work as a function in `src/toolpage/work.rs`. A tool that works on the page itself has its
   card in `src/toolpage/here.rs`.
3. If the tool asks for something new, add the value and its controls in `src/toolpage/choices.rs`.

A button of the viewer is a name in `Act` and a `Button::new` in `src/viewer/look.rs`. The compiler
shows you where the viewer needs to know what it does.

## An upload destination

1. Add the name to `Service` in `src/kinds.rs`, and its row in `src/hosts.rs`: texts, how it uploads and deletes, and what
   it asks for on the page. A host with a sign-in has its addresses there too, and its upload function in
   `src/cloud.rs`.
2. If it keeps a setting, add the field (see below).
3. Add the stored name to the test `stored_names_stay` in `src/hosts.rs`. A new way to delete files also
   goes into `each_key_is_its_own`.

A service that links are shared with is a name in `src/kinds.rs`, a row in `src/shares.rs`, and its stored
name in the test there.

## A setting

1. Add the field to `Settings` in `src/settings.rs`.
2. Add its default in `impl Default for Settings`, in the same file.
3. Add its card on a page in `src/ui/pages/`. The search in Settings finds the card without more work.

An old settings file does not have the field. It then gets the default.

## A part that not every desktop can have

Add a name and a row in `src/sys/depends.rs`: the text on the screen, and the reason. Then say in
`can_have` (`src/sys/linux/mod.rs`) when the desktop has it. The card takes its title from the row.

## A setting whose hardware can be missing

The setting always keeps what the person chose. Do not change it when the hardware is gone.

1. Look for the hardware each time you use the setting. If it is not there, use something else.
2. Add a name to `Hardware` in `src/hardware.rs`, and say there what is missing and what is used.
   Add what the settings want to `Wanted` (`Settings::wants`), and what is there to `Here`
   (`look` in `src/ui/connected.rs`).
3. Put `instead(..)` under the card of the setting. The page looks again while it is open.

## A task, and what it says when it fails

1. Start each thread and each job of a window through `src/faults.rs`: `spawn`, `background`, `run` or
   `attempt`. Then a failure ends only that task. A thread that another thread waits for begins with `part_of`.
2. Give an error to `report` with a code. The window shows it, and the log gets the same code with the cause.
   Do not report what the person cancelled.
3. A new code is one row in `src/faults/codes.rs`: its name, its text, what failed, and what to do.

A code that has been in a release keeps its text. A person can send it a long time after.

## A question to the system

What Windows and Linux answer in their own way is in three folders:

- `src/os` has the low parts: files, the clock, fonts, the clipboard. They use no other module of
  Sharecrab, and each module can use them.
- `src/sys` has the parts that know more: capture, hotkeys, the tray, the setup.
- `src/mf` reads and writes videos.

Put a new function in `src/os` if it can be there.

## Looks

Sizes, corners, spaces, times and fixed colours have names in `src/style.rs`. Use a name before you type
a number. Colours of a theme are in the theme (see [themes](themes.md)).

## The tests that keep it so

`src/rules.rs` counts long files, typed sizes and colours, typed lists, and the modules that depend on
each other in a ring. `src/sys/parity.rs` counts the code for one system. These numbers must only go
down. If a test fails because there is less now, lower the number in the file.

`src/rules/calls.rs` has a table of calls that have caused faults, for example a folder that others can
read, or a wait without an end. Each row says what to use instead. If your new call is right where it is,
add the file and the reason to the row. `src/rules/source.rs` reads the code for these rules: a short name,
an alias or a call over several lines makes no difference.

A new rule needs samples: wrong code that it must find, in each way to write it, and right code that it must
leave alone.

If something can be lost when a window closes, add it to `src/ui/ways_out.rs`. Its test tries each way out
with each of these things.

`.github/tests/run.py` runs all tests. First it looks at the names in its lists and at the texts of the commits
(`notes.py`, which also makes the release notes). Then Clippy looks for faults, for example a lock that is held
too long. The list `FAULTS` in `run.py` has the names of these rules. Clippy says nothing about style there.
