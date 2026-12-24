// SPDX-License-Identifier: GPL-3.0-only
// Runs inside GNOME Shell and tells Sharecrab what only the Shell knows. It answers the program that
// the file `program` beside it names, and no other. (GNOME 45 or later.)
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Meta from 'gi://Meta';

import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';

const PLACE = '/io/github/thomkr01/Sharecrab/Shell';
const METHODS = `<node><interface name="io.github.thomkr01.Sharecrab.Shell">
    <method name="Look"><arg name="told" type="s" direction="out"/></method>
    <method name="Raise">
        <arg name="id" type="s" direction="in"/>
        <arg name="found" type="b" direction="out"/>
    </method>
</interface></node>`;

const LISTED = [Meta.WindowType.NORMAL, Meta.WindowType.DIALOG, Meta.WindowType.MODAL_DIALOG, Meta.WindowType.UTILITY];

const box = r => ({x: r.x, y: r.y, width: r.width, height: r.height});

// The front one first.
const order = () => global.get_window_actors()
    .map(actor => actor.meta_window)
    .filter(w => w && !w.is_override_redirect() && LISTED.includes(w.get_window_type()))
    .reverse();

const about = w => {
    const place = w.get_frame_rect();
    const inside = w.frame_rect_to_client_rect(place);
    const owner = w.get_transient_for();
    const process = w.get_pid();
    // With one row of workspaces for the first screen only, each window on another screen is on all of them.
    const free = Meta.prefs_get_workspaces_only_on_primary() && w.get_monitor() !== global.display.get_primary_monitor();
    return {
        id: String(w.get_id()),
        title: w.get_title() ?? '',
        kind: w.get_wm_class() ?? w.get_gtk_application_id() ?? '',
        process: process > 0 ? process : null,
        place: box(place),
        // (Of a window that draws its own title bar and shadow, this is larger than the window.)
        inside: box(inside.width > place.width ? place : inside),
        // All that the program draws, also its own shadow.
        drawn: box(w.get_buffer_rect()),
        front: w === global.display.focus_window,
        above: w.is_above(),
        below: false,
        full: w.is_fullscreen(),
        frameless: false,
        everywhere: w.is_on_all_workspaces() && !free,
        old: w.get_client_type() === Meta.WindowClientType.X11,
        seen: !w.minimized && w.located_on_workspace(global.workspace_manager.get_active_workspace()),
        owner: owner ? {id: String(owner.get_id()), title: owner.get_title() ?? ''} : null,
    };
};

const pointer = () => {
    const [x, y] = global.get_pointer();
    return [Math.floor(x), Math.floor(y)];
};

export default class Sharecrab extends Extension {
    enable() {
        const [, program] = GLib.file_get_contents(this.dir.get_child('program').get_path());
        this._program = new TextDecoder().decode(program);
        this._methods = Gio.DBusExportedObject.wrapJSObject(METHODS, this);
        this._methods.export(Gio.DBus.session, PLACE);
    }

    disable() {
        this._methods?.unexport();
        this._methods = null;
    }

    LookAsync(_, asked) {
        this._answer(asked, () => new GLib.Variant('(s)', [JSON.stringify({windows: order().map(about), pointer: pointer()})]));
    }

    RaiseAsync([id], asked) {
        this._answer(asked, () => {
            const window = order().find(w => String(w.get_id()) === id);
            if (window)
                Main.activateWindow(window);
            return new GLib.Variant('(b)', [Boolean(window)]);
        });
    }

    // Answers only Sharecrab: the bus knows which process asks, and the system which program that is.
    _answer(asked, answer) {
        const refuse = () => asked.return_dbus_error('org.freedesktop.DBus.Error.AccessDenied', 'This answers only Sharecrab');
        asked.get_connection().call('org.freedesktop.DBus', '/org/freedesktop/DBus', 'org.freedesktop.DBus',
            'GetConnectionUnixProcessID', new GLib.Variant('(s)', [asked.get_sender()]), new GLib.VariantType('(u)'),
            Gio.DBusCallFlags.NONE, -1, null, (bus, result) => {
                try {
                    const [process] = bus.call_finish(result).deepUnpack();
                    // An update puts a new file in the place of the one that still runs.
                    const program = GLib.file_read_link(`/proc/${process}/exe`).replace(/ \(deleted\)$/, '');
                    if (!this._methods || program !== this._program)
                        refuse();
                    else
                        asked.return_value(answer());
                } catch (error) {
                    console.error(error);
                    refuse();
                }
            });
    }
}
