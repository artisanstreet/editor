import Clutter from 'gi://Clutter';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Meta from 'gi://Meta';
import Shell from 'gi://Shell';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

const PROGRAM = @PROGRAM@;
const NAME = 'org.cua.WinRects';
const PATH = '/org/cua/WinRects';
const VERSION = 9;
const KEEP_DRAWN_MS = 4000;
const LARGEST_PICTURE = 32 * 1024 * 1024;

const INTERFACE = `<node><interface name="${NAME}">
<method name="GetVersion"><arg type="u" direction="out" name="version"/></method>
<method name="GetRects"><arg type="s" direction="out" name="json"/></method>
<method name="CaptureWindow"><arg type="u" direction="in" name="id"/><arg type="u" direction="in" name="pid"/><arg type="s" direction="out" name="png_base64"/></method>
<method name="Activate"><arg type="u" direction="in" name="id"/><arg type="b" direction="out" name="activated"/></method>
</interface></node>`;

Gio._promisify(Shell.Screenshot, 'composite_to_stream');
Gio._promisify(Gio.DBusConnection.prototype, 'call');

const locked = () => Main.sessionMode.isLocked || Main.sessionMode.isGreeter;

const working = () => Main.actionMode === Shell.ActionMode.NORMAL;

const reachable = () => working() || Main.actionMode === Shell.ActionMode.OVERVIEW;

const POPUPS = [
  Meta.WindowType.DROPDOWN_MENU,
  Meta.WindowType.POPUP_MENU,
  Meta.WindowType.TOOLTIP,
  Meta.WindowType.NOTIFICATION,
  Meta.WindowType.COMBO,
  Meta.WindowType.DND,
  Meta.WindowType.OVERRIDE_OTHER,
];

const actors = () => global.get_window_actors().filter(({meta_window: window}) =>
  window && !POPUPS.includes(window.get_window_type()));

const actorOf = id => actors().find(actor => actor.meta_window.get_stable_sequence() === id);

const describe = (window, visible, stacking) => {
  const frame = window.get_frame_rect();
  return {
    id: window.get_stable_sequence(),
    pid: window.get_pid(),
    title: window.get_title() ?? '',
    x: frame.x,
    y: frame.y,
    w: frame.width,
    h: frame.height,
    focused: working() && global.display.focus_window === window,
    minimized: window.minimized,
    visible: visible && !window.minimized,
    stacking,
  };
};

export default class ComputerUse extends Extension {
  enable() {
    this._kept = new Map();
    this._object = Gio.DBusExportedObject.wrapJSObject(INTERFACE, this);
    this._object.export(Gio.DBus.session, PATH);
    this._owner = Gio.bus_own_name(
      Gio.BusType.SESSION, NAME, Gio.BusNameOwnerFlags.NONE, null, null, null);
  }

  disable() {
    Gio.bus_unown_name(this._owner);
    this._object.unexport();
    this._object = null;
    for (const {clone, timer} of this._kept.values()) {
      GLib.source_remove(timer);
      clone.destroy();
    }
    this._kept.clear();
  }

  GetVersionAsync(_arguments, invocation) {
    this._answer(invocation, '(u)', () => [VERSION]);
  }

  GetRectsAsync(_arguments, invocation) {
    this._answer(invocation, '(s)', () => {
      const shown = new Map(actors().map(actor => [actor.meta_window, actor.visible]));
      const windows = global.display.sort_windows_by_stacking([...shown.keys()]);
      return [JSON.stringify(windows.map((window, stacking) =>
        describe(window, shown.get(window), stacking)))];
    });
  }

  ActivateAsync([id], invocation) {
    this._answer(invocation, '(b)', () => {
      const actor = actorOf(id);
      if (!actor || !reachable())
        return [false];
      Main.activateWindow(actor.meta_window);
      return [true];
    });
  }

  CaptureWindowAsync([id, pid], invocation) {
    this._answer(invocation, '(s)', async () => {
      const actor = actorOf(id);
      const window = actor?.meta_window;
      if (!window || window.minimized || (pid !== 0 && window.get_pid() !== pid))
        throw new Error('the window is not there');
      this._keepDrawn(id, actor);
      return [await this._picture(actor, window)];
    });
  }

  async _answer(invocation, signature, work) {
    try {
      await this._recognize(invocation.get_sender());
      if (locked())
        throw new Error('the desktop is locked');
      const answer = await work();
      if (locked())
        throw new Error('the desktop is locked');
      invocation.return_value(new GLib.Variant(signature, answer));
    } catch (error) {
      invocation.return_dbus_error(`${NAME}.Refused`, String(error));
    }
  }

  async _recognize(sender) {
    const answer = await Gio.DBus.session.call(
      'org.freedesktop.DBus', '/org/freedesktop/DBus', 'org.freedesktop.DBus',
      'GetConnectionUnixProcessID', new GLib.Variant('(s)', [sender]),
      new GLib.VariantType('(u)'), Gio.DBusCallFlags.NONE, 1000, null);
    const [process] = answer.deepUnpack();
    if (GLib.file_read_link(`/proc/${process}/exe`) !== PROGRAM)
      throw new Error('only Artisan may ask');
  }

  _keepDrawn(id, actor) {
    const known = this._kept.get(id);
    if (known)
      GLib.source_remove(known.timer);
    const clone = known?.clone ??
      new Clutter.Clone({source: actor, opacity: 0, width: 1, height: 1, reactive: false});
    if (!known)
      global.stage.add_child(clone);
    const timer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, KEEP_DRAWN_MS, () => {
      clone.destroy();
      this._kept.delete(id);
      return GLib.SOURCE_REMOVE;
    });
    this._kept.set(id, {clone, timer});
  }

  async _picture(actor, window) {
    const frame = window.get_frame_rect();
    const buffer = window.get_buffer_rect();
    const scale = actor.get_resource_scale();
    const texture = actor.paint_to_content(null)?.get_texture();
    if (!texture)
      throw new Error('the window has no picture');
    const [x, y, width, height] = [
      frame.x - buffer.x, frame.y - buffer.y, frame.width, frame.height,
    ].map(length => Math.round(length * scale));
    if (x < 0 || y < 0 || width <= 0 || height <= 0 ||
        x + width > texture.get_width() || y + height > texture.get_height())
      throw new Error('the window changed while it was pictured');
    const stream = Gio.MemoryOutputStream.new_resizable();
    await Shell.Screenshot.composite_to_stream(
      texture, x, y, width, height, 1, null, 0, 0, 1, stream);
    stream.close(null);
    if (stream.get_data_size() > LARGEST_PICTURE)
      throw new Error('the picture is too large');
    return GLib.base64_encode(stream.steal_as_bytes().get_data());
  }
}
