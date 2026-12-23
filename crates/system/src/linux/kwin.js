// Runs inside KWin and tells Sharecrab what only KWin knows. NAME stands before it.
const say = (what) => callDBus(NAME, "/Told", "io.github.thomkr01.Sharecrab.Told", "Told", JSON.stringify(what));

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

const order = workspace.stackingOrder || workspace.clientList();
const windows = order.filter(shown).map(about).reverse();
const screen = workspace.screenAt ? workspace.screenAt(workspace.cursorPos) : null;
say({ windows: windows, screen: screen ? screen.name : null });
