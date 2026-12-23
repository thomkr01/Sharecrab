// Runs inside KWin and tells Sharecrab what only KWin knows. NAME and FOLLOW stand before it.
const say = (what, then) => callDBus(NAME, "/Told", "io.github.thomkr01.Sharecrab.Told", "Told", JSON.stringify(what), then);

const box = (r) => ({ x: Math.round(r.x), y: Math.round(r.y), width: Math.round(r.width), height: Math.round(r.height) });

// (Plasma 5 has other names for some of it.)
const about = (w) => ({
    id: String(w.internalId),
    title: String(w.caption),
    kind: String(w.desktopFileName || w.resourceClass),
    process: w.pid,
    place: box(w.frameGeometry),
    inside: box(w.clientGeometry || w.frameGeometry),
    front: w === (workspace.activeWindow || workspace.activeClient),
    above: w.keepAbove,
    below: w.keepBelow,
    full: w.fullScreen,
    frameless: w.noBorder,
    everywhere: w.onAllDesktops,
    old: Boolean(w.windowId),
    owner: w.transientFor ? { id: String(w.transientFor.internalId), title: String(w.transientFor.caption) } : null,
});

const shown = (w) => {
    if (w.minimized || w.desktopWindow || w.dock || w.popupWindow || w.outline || w.deleted) {
        return false;
    }
    // Layers over the desktop, as Sharecrab's own, are in no list of windows.
    if (w.skipTaskbar && w.skipPager && w.skipSwitcher) {
        return false;
    }
    const here = workspace.currentDesktop;
    return w.onAllDesktops || !w.desktops || w.desktops.length === 0 || w.desktops.indexOf(here) >= 0;
};

if (FOLLOW) {
    // The next place goes only after the last one was heard: when Sharecrab is gone, nothing goes any more.
    let busy = false;
    let last = null;
    const tell = () => {
        const at = workspace.cursorPos;
        const now = [Math.floor(at.x), Math.floor(at.y)];
        if (busy || (last && last[0] === now[0] && last[1] === now[1])) {
            return;
        }
        busy = true;
        last = now;
        say(now, () => {
            busy = false;
            tell();
        });
    };
    workspace.cursorPosChanged.connect(tell);
    tell();
} else {
    const order = workspace.stackingOrder || workspace.clientList();
    const windows = order.filter(shown).map(about).reverse();
    const screen = workspace.screenAt ? workspace.screenAt(workspace.cursorPos) : null;
    say({ windows: windows, screen: screen ? screen.name : null });
}
