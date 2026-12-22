#!/usr/bin/env python3
"""Woofs inloggningsskärm. Visas i Moonlight innan klienten släpps in i ett skrivbord.
Allt som avgörs (vem som finns, om koden stämmer) avgörs av servern i andra änden av SOCK."""
import glob, json, os, re, socket, struct, sys, threading, time
import gi
gi.require_version("Gtk", "4.0"); gi.require_version("Gdk", "4.0")
from gi.repository import Gdk, GLib, Gtk

SOCK = os.environ.get("WOOF_LOGIN_SOCK", "/run/woof-login/login.sock")
KEYS = [("1", ""), ("2", "ABC"), ("3", "DEF"), ("4", "GHI"), ("5", "JKL"), ("6", "MNO"),
        ("7", "PQRS"), ("8", "TUV"), ("9", "WXYZ"), ("⌫", ""), ("0", ""), ("OK", "")]
DIGIT = {c: d for d, letters in KEYS for c in letters}
ROWS = ["1234567890", "qwertyuiopå", "asdfghjklöä", "zxcvbnm,.-_"]
SYMBOLS = ["!\"#$%&/()=", "?+*'<>@{}[]", "\\|~^`:;", ""]
IDLE = 90  # sekunder utan inmatning tills en påbörjad inloggning avbryts
W, H = int(os.environ.get("GAMESCOPE_WIDTH") or 1280), int(os.environ.get("GAMESCOPE_HEIGHT") or 720)
SCALE = max(0.4, min(W / 1280, H / 760, 4))  # sidorna är ritade för 1280x760
px = lambda n: round(n * SCALE)
CSS = """
window { background:#14161a; color:#e6e8eb; font-size:@22@; }
.title { font-size:@44@; font-weight:700; } .dim { color:#9aa1ab; } .err { color:#e05a5a; }
button { background:#1d2026; color:#e6e8eb; border:2px solid #2c3038; border-radius:@14@; box-shadow:none; }
button:hover { background:#262a31; } button:focus { border-color:#e0a040; outline:none; background:#262a31; }
.user { min-width:@240@; min-height:@130@; font-size:@28@; }
.key { min-width:@140@; min-height:@92@; font-size:@34@; } .key .dim { font-size:@17@; letter-spacing:3px; }
.qkey { min-width:@76@; min-height:@68@; font-size:@26@; padding:0; }
.low { min-height:@64@; } .dots { font-size:@40@; letter-spacing:@10@; min-height:@58@; }
"""
CSS = re.sub(r"@(\d+)@", lambda m: f"{px(int(m[1]))}px", CSS)

def ask(msg):
    with socket.socket(socket.AF_UNIX) as s:
        s.settimeout(60); s.connect(SOCK)
        s.sendall(json.dumps(msg).encode() + b"\n")
        return json.loads(s.makefile().readline())

class Login(Gtk.ApplicationWindow):
    def __init__(self, app):
        super().__init__(application=app, title="Woof")
        self.code, self.user, self.shift, self.busy, self.polling, self.error = "", None, False, False, False, None
        # Wolfs bildyta bryr sig inte om helskärm: fönstret får klientens storlek direkt.
        self.set_decorated(False)
        self.set_default_size(W, H)
        self.mode, self.shown, self.active = "users", None, time.monotonic()
        keys = Gtk.EventControllerKey(propagation_phase=Gtk.PropagationPhase.CAPTURE)
        keys.connect("key-pressed", self.on_key); self.add_controller(keys)
        self.pads = {}
        self.scan_pads(); GLib.timeout_add_seconds(2, self.scan_pads)
        GLib.timeout_add_seconds(3, self.tick)
        self.users_page()

    # --- sidor -------------------------------------------------------------
    def tick(self):
        """Håller listan aktuell och avbryter en inloggning som lämnats halvfärdig."""
        if self.mode == "users": self.fetch()
        elif self.mode != "wait" and time.monotonic() - self.active > IDLE: self.users_page()
        return True

    def page(self, title, sub=""):
        self.active = time.monotonic()
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=px(18),
                      halign=Gtk.Align.CENTER, valign=Gtk.Align.CENTER)
        box.append(Gtk.Label(label=title, css_classes=["title"]))
        self.info = Gtk.Label(label=sub, css_classes=["dim"]); box.append(self.info)
        self.set_child(box); return box

    def say(self, text, err=False):
        self.info.set_text(text); self.info.set_css_classes(["err" if err else "dim"])

    def call(self, msg, done, flag="busy"):
        """Frågar servern i bakgrunden. En fråga i taget per flagga."""
        if getattr(self, flag): return
        setattr(self, flag, True)
        def work():
            try: r = ask(msg)
            except Exception as e: r = {"error": f"Woof svarar inte ({e})"}
            GLib.idle_add(finish, r)
        def finish(r):
            setattr(self, flag, False); done(r)
        threading.Thread(target=work, daemon=True).start()

    def users_page(self, error=None):
        self.user, self.mode, self.code, self.shown = None, "users", "", None
        self.page("Woof", ""); self.error = error
        if error: self.say(error, True)
        self.fetch()

    def fetch(self):
        def done(r):
            if self.mode != "users" or r == self.shown: return
            self.shown, error, self.error = r, r.get("error") or self.error, None
            box = self.page("Woof", "Vem är du?")
            if error: self.say(error, True)
            if "wait" in r: self.say(r["wait"])
            if "users" not in r: return
            flow = Gtk.Grid(row_spacing=px(16), column_spacing=px(16), halign=Gtk.Align.CENTER)
            columns = 3 if len(r["users"]) in (3, 5, 6) else 4
            for i, u in enumerate(r["users"]):
                b = Gtk.Button(css_classes=["user"]); v = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, valign=Gtk.Align.CENTER)
                v.append(Gtk.Label(label=u["name"]))
                if u["running"]: v.append(Gtk.Label(label="skrivbordet är igång", css_classes=["dim"]))
                b.set_child(v); b.connect("clicked", lambda _b, u=u: self.pick(u)); flow.attach(b, i % columns, i // columns, 1, 1)
            if len(r["users"]) > 12:
                scroll = Gtk.ScrolledWindow(hscrollbar_policy=Gtk.PolicyType.NEVER, min_content_height=px(480)); scroll.set_child(flow); box.append(scroll)
            else: box.append(flow)
            if flow.get_first_child(): flow.get_first_child().grab_focus()
        self.call({"op": "users"}, done, "polling")

    def pick(self, u):
        self.user, self.code = u, ""
        if u["kind"] == "none": self.login()
        elif u["kind"] == "digits": self.pad_page()
        else: self.password_page()

    def head(self, sub):
        box = self.page(self.user["name"], sub)
        self.dots = Gtk.Label(css_classes=["dots"]); box.append(self.dots); return box

    def pad_page(self):
        self.mode = "digits"; box = self.head("Skriv din kod")
        grid = Gtk.Grid(row_spacing=px(12), column_spacing=px(12), halign=Gtk.Align.CENTER, row_homogeneous=True, column_homogeneous=True)
        for i, (k, letters) in enumerate(KEYS):
            b = Gtk.Button(css_classes=["key"]); v = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, valign=Gtk.Align.CENTER)
            v.append(Gtk.Label(label=k))
            if letters: v.append(Gtk.Label(label=letters, css_classes=["dim"]))
            b.set_child(v); b.connect("clicked", lambda _b, k=k: self.press(k)); grid.attach(b, i % 3, i // 3, 1, 1)
        box.append(grid); self.back(box); grid.get_child_at(1, 1).grab_focus()

    def password_page(self):
        self.mode = "password"; box = self.head("Skriv ditt lösenord")
        self.shift = self.symbols = False
        self.board = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=px(8)); box.append(self.board)
        line = Gtk.Box(spacing=px(8), halign=Gtk.Align.CENTER)
        for text, what in (("⇧", "shift"), ("!#?", "symbols"), ("⌫", "⌫"), ("OK", "OK")):
            b = Gtk.Button(label=text, css_classes=["key", "low"]); b.connect("clicked", lambda _b, w=what: self.press(w)); line.append(b)
        self.fill_board(); box.append(line); self.back(box); self.board.get_first_child().get_first_child().grab_focus()

    def fill_board(self):
        while self.board.get_first_child(): self.board.remove(self.board.get_first_child())
        for r in SYMBOLS if self.symbols else ROWS:
            line = Gtk.Box(spacing=px(8), halign=Gtk.Align.CENTER, height_request=px(72))
            for c in r.upper() if self.shift and not self.symbols else r:
                b = Gtk.Button(label=c, css_classes=["qkey"]); b.connect("clicked", lambda _b, c=c: self.press(c)); line.append(b)
            self.board.append(line)

    def back(self, box):
        b = Gtk.Button(label="Byt användare", halign=Gtk.Align.CENTER, margin_top=px(10))
        b.connect("clicked", lambda _b: self.users_page()); box.append(b)

    def press(self, k):
        self.active = time.monotonic()
        if k == "OK": return self.login()
        if k in ("shift", "symbols"):
            self.shift, self.symbols = k == "shift" and not self.shift, k == "symbols" and not self.symbols
            return self.fill_board()
        self.code = self.code[:-1] if k == "⌫" else (self.code + k)[:12 if self.mode == "digits" else 64]
        self.dots.set_text("●" * min(len(self.code), 24))

    def login(self):
        def done(r):
            self.code = ""
            if "error" in r:
                if self.mode not in ("digits", "password"): return self.users_page(r["error"])
                self.dots.set_text("")
                return self.say(r["error"], True)
            if r["running"]: self.open(None)
            else: self.choice_page(r["choices"], r.get("last"))
        self.call({"op": "login", "user": self.user["id"], "code": self.code}, done)

    def choice_page(self, choices, last):
        self.mode = "choice"; box = self.page(f"Hej {self.user['name']}!", "Vad vill du starta?")
        line = Gtk.Box(spacing=px(16), halign=Gtk.Align.CENTER); first = None
        for c in choices:
            b = Gtk.Button(label=c["name"], css_classes=["user"]); b.connect("clicked", lambda _b, c=c: self.open(c["id"]))
            line.append(b)
            if first is None or c["id"] == last: first = b
        box.append(line); self.back(box); first.grab_focus()

    def open(self, choice):
        self.mode = "wait"; self.page(self.user["name"], "Öppnar skrivbordet…")
        def ask_again(): self.call({"op": "open", "choice": choice}, done)
        def done(r):
            if "error" in r: self.users_page(r["error"])
            elif "wait" in r:
                self.say(r["wait"]); GLib.timeout_add_seconds(2, lambda: ask_again() or False)
            else: GLib.timeout_add_seconds(2, lambda: self.users_page() or False)  # redo när klienten kommer tillbaka
        ask_again()

    # --- tangentbord och handkontroll ---------------------------------------
    def on_key(self, _c, val, _code, _state):
        self.active = time.monotonic()
        name, ch = Gdk.keyval_name(val) or "", chr(Gdk.keyval_to_unicode(val) or 0)
        if self.mode not in ("digits", "password"): return False
        if name == "BackSpace": self.press("⌫"); return True
        if name == "Escape": self.users_page(); return True
        if name in ("Return", "KP_Enter") and self.code: self.press("OK"); return True
        if self.mode == "digits":
            d = ch if ch in "0123456789" and ch else DIGIT.get(ch.upper())
            if d: self.press(d); return True
        elif ch.isprintable() and ch != "\0" and not (ch == " " and not self.code): self.press(ch); return True
        return False

    def scan_pads(self):
        for p in glob.glob("/dev/input/event*"):
            if p in self.pads: continue
            try: fd = os.open(p, os.O_RDONLY | os.O_NONBLOCK)
            except OSError: continue
            self.pads[p] = fd
            GLib.unix_fd_add_full(GLib.PRIORITY_DEFAULT, fd, GLib.IOCondition.IN | GLib.IOCondition.HUP, self.on_pad, p)
        return True

    def on_pad(self, fd, _cond, path):
        try: data = os.read(fd, 24 * 64)
        except BlockingIOError: return True
        except OSError: data = b""
        if not data: os.close(fd); self.pads.pop(path, None); return False
        D, self.active = Gtk.DirectionType, time.monotonic()
        for _s, _u, typ, code, val in struct.iter_unpack("qqHHi", data[:len(data) // 24 * 24]):
            if typ == 3 and code == 16 and val: self.child_focus(D.RIGHT if val > 0 else D.LEFT)
            elif typ == 3 and code == 17 and val: self.child_focus(D.DOWN if val > 0 else D.UP)
            elif typ == 1 and val == 1 and code in (0x220, 0x221, 0x222, 0x223):
                self.child_focus({0x220: D.UP, 0x221: D.DOWN, 0x222: D.LEFT, 0x223: D.RIGHT}[code])
            elif typ == 1 and val == 1 and code == 0x130 and self.get_focus(): self.get_focus().activate()   # A
            elif typ == 1 and val == 1 and code == 0x131:                                                    # B
                if self.mode in ("digits", "password") and self.code: self.press("⌫")
                elif self.mode in ("digits", "password", "choice"): self.users_page()
            elif typ == 1 and val == 1 and code == 0x13b and self.mode in ("digits", "password"): self.press("OK")  # Start
        return True

def main():
    css = Gtk.CssProvider(); css.load_from_string(CSS)
    app = Gtk.Application(application_id="se.servand.woof.login")
    def activate(a):
        Gtk.StyleContext.add_provider_for_display(Gdk.Display.get_default(), css, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION)
        Login(a).present()
    app.connect("activate", activate); return app.run(None)

if __name__ == "__main__": sys.exit(main())
