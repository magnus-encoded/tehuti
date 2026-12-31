import os
from pathlib import Path

import gi

os.environ.update(XDG_DATA_DIRS="/usr/share", GSETTINGS_BACKEND="memory", NO_AT_BRIDGE="1")
gi.require_version("Gdk", "3.0")
gi.require_version("Gtk", "3.0")
from gi.repository import Gdk, Gtk


def save_text(name):
    (Path.home() / name).write_text(draft.get_text())


def close_editor(window, event):
    dialog = Gtk.MessageDialog(transient_for=window, modal=True, title="Save changes?",
                               text="Save changes?", buttons=Gtk.ButtonsType.CANCEL)
    if dialog.run() in (Gtk.ResponseType.CANCEL, Gtk.ResponseType.DELETE_EVENT):
        save_text("cancelled")
    dialog.destroy()
    return True


def busy_key(window, event):
    if event.keyval == Gdk.KEY_Escape:
        save_text("alive")


def open_busy(entry):
    busy = Gtk.Window(title="Busy")
    busy.add(Gtk.Label(label="Busy"))
    busy.connect("delete-event", lambda *_: True)
    busy.connect("key-press-event", busy_key)
    busy.show_all()


editor = Gtk.Window(title="Draft")
draft = Gtk.Entry(text="Meet at noon")
save_text("draft")
draft.connect("activate", open_busy)
editor.connect("delete-event", close_editor)
editor.add(draft)
editor.show_all()
Gtk.main()
