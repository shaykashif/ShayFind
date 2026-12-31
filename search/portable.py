"""ShayFind desktop for macOS and Linux. All library requests use private pipes."""
import base64
import io
import json
import os
from pathlib import Path
import queue
import subprocess
import sys
import tempfile
import threading
import time
import tkinter as tk
from tkinter import filedialog, messagebox
from tkinter import font as tkfont

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from PIL import Image, ImageTk, ImageOps
import packs
from unix_local import unlock

BG, PANEL, HOVER, EDGE = "#101a29", "#1c2b40", "#2d455f", "#3a5169"
TEXT, DIM, ICE, INK = "#eff7ff", "#aec2d7", "#9bddff", "#10263b"
FONT = "Helvetica Neue" if sys.platform == "darwin" else "DejaVu Sans"
PURPOSE = {
    "photos": "Find photos by description or example.",
    "recordings": "Transcribe speech. Add Photos to search video scenes.",
    "languages": "Search across languages. Turn it on in Folders.",
    "assistant": "Pick the best quote or refine a suggested filename.",
}


def label(parent, text, size=14, color=TEXT, bold=False, **kw):
    return tk.Label(parent, text=text, font=(FONT, -size, "bold" if bold else "normal"),
                    anchor="w", bg=parent["bg"], fg=color, **kw)


def bar(parent, pad=0, bg=None):
    row = tk.Frame(parent, bg=bg or parent["bg"])
    row.pack(fill="x", pady=pad)
    return row


class Chip(tk.Canvas):
    def __init__(self, parent, title, action, primary=False, image=None):
        font = tkfont.Font(family=FONT, size=-14, weight="bold")
        w, h = (image.width() + 8, image.height() + 8) if image else (font.measure(title) + 32, 38)
        super().__init__(parent, width=w, height=h, bg=parent["bg"], bd=0,
                         highlightthickness=0, takefocus=1, cursor="hand2")
        self.font, self.action = font, action
        self.normal = parent["bg"] if image else ICE if primary else PANEL
        self.hover = "#c6edff" if primary else HOVER
        self.pill = self.create_line(h // 2, h // 2, w - h // 2 + 1, h // 2, fill=self.normal,
                                     width=h - 2, capstyle="round")
        if image:
            self.create_image(w // 2, h // 2, image=image)
        else:
            self.create_text(w // 2, h // 2, font=font, text=title, fill=INK if primary else TEXT)
        for event in ("<Enter>", "<FocusIn>"):
            self.bind(event, lambda _: self.paint(self.hover))
        for event in ("<Leave>", "<FocusOut>"):
            self.bind(event, lambda _: self.paint(self.normal))
        self.bind("<ButtonPress-1>", lambda _: self.paint("#77badc" if primary else EDGE))
        self.bind("<ButtonRelease-1>", lambda e: self.invoke() if 0 <= e.x < w and 0 <= e.y < h else None)
        self.bind("<Return>", lambda _: self.invoke())
        self.bind("<space>", lambda _: self.invoke())

    def paint(self, color):
        self.itemconfigure(self.pill, fill=color)

    def invoke(self):
        self.paint(self.normal)
        self.action()
        return "break"


def chip(parent, title, action, primary=False, side="left", **kw):
    widget = Chip(parent, title, action, primary, **kw)
    widget.pack(side=side, padx=3)
    return widget


def field(parent, secret=False):
    box = bar(parent, 8, PANEL)
    entry = tk.Entry(box, bg=PANEL, fg=TEXT, insertbackground=ICE, relief="flat",
                     highlightthickness=0, font=(FONT, -19), show="•" if secret else "")
    entry.pack(fill="x", expand=True, padx=16, pady=13)
    return entry


def child(script, *args):
    return subprocess.Popen([sys.executable, "-I", "-B", "-u", HERE / script, *args],
                            cwd=HERE.parent, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                            stderr=subprocess.DEVNULL)


class App:
    def __init__(self, window):
        self.root = window
        window.title("ShayFind")
        window.configure(bg=BG)
        window.geometry("860x600")
        window.minsize(720, 544)
        brand = Image.open(HERE / "desktop/Brand.png").convert("RGBA")
        self.icon = ImageTk.PhotoImage(brand.resize((46, 46), Image.Resampling.LANCZOS))
        if sys.platform != "darwin":
            window.iconphoto(True, self.icon)
        self.main = tk.Frame(window, bg=BG)
        self.main.pack(fill="both", expand=True, padx=28, pady=18)
        self.server = self.download = self.timer = None
        self.state, self.callbacks, self.inbox = {}, {}, queue.SimpleQueue()
        self.seq = self.generation = 0
        self.mode, self.view, self.progress = "search", "unlock", ""
        window.protocol("WM_DELETE_WINDOW", self.close)
        window.bind("<Escape>", lambda _: self.home() if self.server else self.close())
        window.bind("<Alt-Home>", lambda _: self.home() if self.server else None)
        window.bind("<Command-f>" if sys.platform == "darwin" else "<Control-f>",
                    lambda _: self.home() if self.server else None)
        self.access()

    def access(self):
        new = not (packs.PROFILE / "catalog.db").exists()
        block = tk.Frame(self.main, bg=BG, width=420)
        block.place(relx=.5, rely=.47, anchor="center", width=435)
        tk.Label(block, image=self.icon, bg=BG).pack(anchor="w")
        label(block, "Create your library" if new else "Welcome back", 28, bold=True).pack(fill="x", pady=8)
        label(block, "A passphrase encrypts the local index. Keep it somewhere safe."
              if new else "Enter your passphrase to search this device.", 13, DIM,
              wraplength=420, justify="left").pack(fill="x")
        prompt = field(block, True)
        self.password_fields = [prompt]
        if new:
            label(block, "Confirm passphrase", 13, DIM).pack(fill="x")
            confirm = field(block, True)
            self.password_fields.append(confirm)
        error = label(block, "", 13, "#ffc7ad")
        error.pack(fill="x", pady=(0, 8))

        def start(*_):
            if new and (len(prompt.get()) < 10 or prompt.get() != confirm.get()):
                error.config(text="Use at least 10 characters and match both entries.")
                return
            try:
                key = unlock(packs.PROFILE, prompt.get())
            except (ValueError, RuntimeError, OSError) as exc:
                error.config(text=str(exc)[:64])
                return
            prompt.delete(0, "end")
            if new:
                confirm.delete(0, "end")
            block.destroy()
            self.start(key)
        prompt.bind("<Return>", (lambda _: confirm.focus_set()) if new else start)
        if new:
            confirm.bind("<Return>", start)
        self.submit_password = chip(block, "Create library" if new else "Unlock", start, True)
        prompt.focus_set()

    def start(self, key):
        self.server = child("server.py")
        self.server.stdin.write(key)
        self.server.stdin.flush()
        head = bar(self.main, (0, 14))
        self.logo = chip(head, "Home", self.home, image=self.icon)
        title = label(head, "ShayFind", 23, bold=True)
        title.pack(side="left", padx=6)
        title.bind("<Button-1>", lambda _: self.home())
        chip(head, "Models", self.models, side="right")
        chip(head, "Folders", self.folders, side="right")
        self.footer = label(self.main, "Opening library…", 13, DIM)
        self.footer.pack(side="bottom", fill="x", pady=(12, 0))
        self.body = tk.Frame(self.main, bg=BG)
        self.body.pack(expand=True, fill="both")
        self.reader(self.server, "service")
        self.home()
        self.poll()
        self.watch()

    def reader(self, process, tag):
        def read():
            try:
                for line in process.stdout:
                    self.inbox.put((tag, json.loads(line)))
            except (ValueError, OSError):
                pass
            finally:
                self.inbox.put((tag, None))
        threading.Thread(target=read, daemon=True).start()

    def send(self, op, callback=None, **fields):
        self.seq += 1
        self.callbacks[self.seq] = (callback, self.generation, op)
        try:
            self.server.stdin.write(json.dumps(dict(op=op, id=self.seq, **fields)).encode() + b"\n")
            self.server.stdin.flush()
        except (BrokenPipeError, ValueError):
            self.footer.config(text="Search stopped. Reopen ShayFind.")

    def poll(self):
        while not self.inbox.empty():
            tag, data = self.inbox.get()
            if tag == "setup":
                if data is None:
                    if self.download is not None:
                        self.download.wait()
                        self.download = None
                        if self.progress.startswith("Downloading"):
                            self.progress = "Download interrupted. Try again."
                        if self.view == "models":
                            self.models()
                elif "progress" in data:
                    p = data["progress"]
                    self.progress = f'{p["stage"]}   {p["received"] / 1e6:.1f} of {p["total"] / 1e6:.1f} MB'
                elif data.get("complete"):
                    self.progress = "Installed"
                    packs.reload_installed()
                    self.send("reload_packs")
                else:
                    self.progress = data.get("error", "Setup failed.")
                self.footer.config(text=self.progress)
            elif data is None:
                self.footer.config(text="The local service stopped. Reopen ShayFind.")
                return
            else:
                done, generation, op = self.callbacks.pop(data["id"])
                if generation != self.generation and op in ("names", "search", "quote", "answer", "related",
                                                              "suggest", "example"):
                    continue
                if not data["ok"]:
                    messagebox.showerror("ShayFind", data["error"], parent=self.root)
                    continue
                if "folders" in data:
                    before = self.state
                    self.state = data
                    message = data["warning"] or data["activity"] or "Ready"
                    self.footer.config(text=self.progress or f'{data["files"]:,} files   ·   {message}')
                    if self.view == "home" and not self.entry.get() and (
                            before.get("folders") != data["folders"] or before.get("photos") != data["photos"]):
                        self.welcome()
                    elif self.view == "home" and before.get("busy") and not data["busy"] and self.entry.get():
                        self.query()
                if done:
                    done(data)
        self.root.after(26, self.poll)

    def watch(self):
        if self.server.poll() is None:
            if len(self.callbacks) < 12:
                self.send("status")
            self.root.after(900, self.watch)

    def clear(self, view):
        self.view = view
        self.generation += 1
        if self.timer:
            self.root.after_cancel(self.timer)
            self.timer = None
        if not self.download:
            self.progress = ""
        for widget in self.body.winfo_children():
            widget.destroy()

    def home(self, mode="search"):
        self.clear("home")
        self.mode = mode
        nav = bar(self.body)
        chip(nav, "Files", self.home, mode == "search")
        chip(nav, "Questions", lambda: self.home("answer"), mode == "answer")
        chip(nav, "By image", self.example, side="right")
        self.entry = field(self.body)
        self.query_text = tk.StringVar()
        self.entry.configure(textvariable=self.query_text)
        self.query_text.trace_add("write", self.changed)
        self.entry.bind("<Return>", lambda _: self.act("open") if self.results else self.query())
        self.entry.bind("<Up>", lambda _: self.move(-1))
        self.entry.bind("<Down>", lambda _: self.move(1))
        self.entry.bind("<Control-Return>", lambda _: self.act("reveal"))
        self.entry.focus_set()
        self.content = tk.Frame(self.body, bg=BG)
        self.content.pack(fill="both", expand=True)
        self.welcome()

    def reset(self):
        self.results, self.selected, self.thumbs = [], 0, []
        for widget in self.content.winfo_children():
            widget.destroy()

    def welcome(self):
        self.reset()
        empty = not self.state.get("folders")
        questions = self.mode == "answer"
        block = tk.Frame(self.content, bg=BG)
        block.place(relx=.5, rely=.43, anchor="center")
        label(block, "Choose where to search" if empty else
              "Ask a question about your files" if questions else "Find something you remember",
              23, bold=True).pack(pady=8)
        label(block, "Only folders you add will be indexed on this device." if empty else
              "Answers show matching passages and their sources." if questions else
              "Search names, contents or a description. Try type:pdf or type:image.", 14, DIM).pack(pady=6)
        if empty:
            chip(bar(block, 14), "Add a folder", self.add, True)
        elif not questions and not self.state.get("photos"):
            chip(bar(block, 14), "Set up photo search", self.models)

    def changed(self, *_):
        self.generation += 1
        if self.timer:
            self.root.after_cancel(self.timer)
        self.reset()
        if self.entry.get().strip():
            self.timer = self.root.after(135, self.query)
        else:
            self.timer = None
            self.welcome()

    def query(self, op=None, **fields):
        if self.timer:
            self.root.after_cancel(self.timer)
        self.timer = None
        self.generation += 1
        generation = self.generation
        op = op or self.mode
        if op in ("search", "answer", "quote"):
            fields["query"] = self.entry.get().strip()
            if not fields["query"]:
                return self.welcome()
        self.reset()
        label(self.content, "Searching…", color=DIM).pack(anchor="w", pady=12)

        def show(reply, quick=False):
            if generation != self.generation or (quick and (self.results or not reply["results"])):
                return
            self.reset()
            self.results = reply["results"]
            if reply.get("suggestion"):
                messagebox.showinfo("Suggested filename", reply["suggestion"], parent=self.root)
            if not self.results:
                label(self.content, "No matches yet. Try fewer words or check Folders.", color=DIM).pack(pady=34)
                return
            actions = bar(self.content, (4, 6))
            chip(actions, "Open", lambda: self.act("open"), True)
            chip(actions, "Show folder", lambda: self.act("reveal"))
            chip(actions, "Related", lambda: self.act("related"))
            if self.state.get("assistant"):
                if self.mode == "answer":
                    chip(actions, "Pick quote", lambda: self.query("quote"))
                chip(actions, "Suggest name", lambda: self.act("suggest"))
            label(actions, "Searching…" if quick else f'{len(self.results)} matches', 13, DIM).pack(side="right")
            self.listing = tk.Canvas(self.content, bg=BG, bd=0, highlightthickness=0)
            self.listing.pack(fill="both", expand=True)
            self.listing.bind("<Configure>", lambda _: self.draw())
            self.listing.bind("<Button-1>", self.pick)
            self.listing.bind("<Double-Button-1>", lambda _: self.act("open"))
            scroll = [("<MouseWheel>", 0)]
            if sys.platform == "linux":
                scroll.extend([("<Button-4>", -1), ("<Button-5>", 1)])
            for event, dy in scroll:
                self.listing.bind(event, lambda e, d=dy: self.listing.yview_scroll(d or (-1 if e.delta > 0 else 1), "units"))
            for hit in self.results:
                thumb = None
                if "thumbnail" in hit:
                    image = Image.open(io.BytesIO(base64.b64decode(hit["thumbnail"])))
                    thumb = ImageTk.PhotoImage(ImageOps.fit(image, (58, 58)))
                self.thumbs.append(thumb)
        if op == "search":
            self.send("names", lambda r: show(r, quick=True), **fields)
        self.send(op, show, **fields)

    def draw(self):
        c = self.listing
        c.delete("all")
        width = c.winfo_width()
        c.configure(scrollregion=(0, 0, width, 96 * len(self.results)), yscrollincrement=32)
        for index, item in enumerate(self.results):
            top = index * 96
            if index == self.selected:
                c.create_rectangle(0, top, width, top+94, fill=PANEL, outline=EDGE)
            x = 15
            if self.thumbs[index]:
                c.create_image(44, top + 46, image=self.thumbs[index])
                x += 74
            path = Path(item["path"])
            detail = item["kind"].upper()
            if item.get("page"):
                detail += f'   ·   p. {item["page"]}'
            elif item.get("start") is not None:
                m, sec = divmod(int(item["start"]), 60)
                detail += f"   ·   {m}:{sec:02d}"
            for pos, line, size, color in (
                (21, path.name, 16, TEXT),
                (46, " ".join(item["snippet"].split()) or str(path.parent), 14, TEXT),
                (71, detail + "     " + str(path.parent), 12, DIM),
            ):
                limit = max(12, int((width-x-26) / (size * .61)))
                if len(line) > limit:
                    line = line[:limit-1] + "…"
                c.create_text(x, top+pos, text=line, anchor="w", fill=color,
                              font=(FONT, -size, "bold" if pos == 21 else "normal"))

    def pick(self, event):
        self.selected = min(len(self.results)-1, int(self.listing.canvasy(event.y) // 96))
        self.draw()

    def move(self, amount):
        if self.results:
            self.selected = min(len(self.results)-1, max(0, self.selected + amount))
            self.draw()
            y = self.listing.canvasy(0)
            bottom = y + self.listing.winfo_height()
            first = self.selected * 96
            if first < y or first + 96 > bottom:
                self.listing.yview_moveto(self.selected / len(self.results))
        return "break"

    def act(self, op):
        if not self.results:
            return
        hit = self.results[self.selected]
        if op == "related":
            return self.query("related", file=hit["file"])
        if op == "suggest":
            return self.send(op, lambda r: messagebox.showinfo("Suggested filename",
                             r.get("suggestion") or "No suggestion available."), file=hit["file"])
        self.send(op, file=hit["file"], start=hit.get("start"), query=self.entry.get().strip())

    def example(self):
        if not self.state.get("photos"):
            return self.models()
        path = filedialog.askopenfilename(title="Choose an example image or clip")
        if path:
            self.query("example", path=path)

    def add(self):
        path = filedialog.askdirectory(mustexist=True, title="Choose a local folder")
        if path:
            self.send("add", lambda _: self.home() if self.view == "folders" else None, path=path)

    def folders(self):
        self.clear("folders")
        row = bar(self.body, (0, 12))
        label(row, "Folders", 24, bold=True).pack(side="left")
        chip(row, "Add a folder", self.add, True, "right")
        chip(row, "Rescan", lambda: self.send("rescan"), side="right")
        rows = tk.Listbox(self.body, bg=PANEL, fg=TEXT, selectbackground=HOVER, selectforeground=ICE,
                          relief="flat", bd=10, highlightthickness=0, font=(FONT, -15),
                          activestyle="none", height=6, exportselection=False)
        for folder in self.state.get("folders", []):
            rows.insert("end", folder)
        rows.pack(fill="both", expand=True)
        def remove():
            if rows.curselection() and messagebox.askyesno("Forget folder", "Remove this folder from the index? Your files will stay in place."):
                self.send("remove", lambda _: self.folders() if self.view == "folders" else None,
                          path=rows.get(rows.curselection()[0]))
        actions = bar(self.body, 12)
        chip(actions, "Remove selected", remove)
        chip(actions, "Clear learned rankings", lambda: self.send("clear_learning"), side="right")
        label(self.body, "Text search", 16, bold=True).pack(anchor="w")
        row = bar(self.body, 6)
        def switch(name):
            if name == "multi" and not self.state.get("languages"):
                return self.models()
            self.send("language", lambda _: self.folders() if self.view == "folders" else None, query=name)
        for model, title in (("mini", "English"), ("multi", "Multilingual")):
            chip(row, title, lambda m=model: switch(m), self.state.get("model", "mini") == model)

    def models(self):
        import install_packs
        self.clear("models")
        row = bar(self.body, (0, 8))
        label(row, "Models", 24, bold=True).pack(side="left")
        for title, file in (("Model terms", "OPTIONAL-MODELS.txt"), ("Licenses", "THIRD-PARTY-NOTICES.txt")):
            chip(row, title, lambda f=file: self.notice(f), side="right")
        for name, items in install_packs.plan().items():
            row = bar(self.body, 8)
            left = tk.Frame(row, bg=BG)
            left.pack(side="left", fill="x", expand=True)
            label(left, name.title(), 17, bold=True).pack(fill="x")
            label(left, PURPOSE[name], 13, DIM).pack(fill="x", pady=4)
            if packs.has_pack(name):
                label(row, "Installed", 14, ICE).pack(side="right", padx=14)
            elif not self.download:
                size = sum(i["size"] for i in items) / 1e6
                chip(row, f"Download   {size:.0f} MB", lambda n=name: self.install(n), side="right")
            elif name == self.installing:
                chip(row, "Cancel", lambda: self.download.stdin.close(), side="right")
        label(self.body, "Only setup connects to download providers. Search runs locally.", 13, DIM).pack(anchor="w", pady=6)

    def notice(self, name):
        path = HERE.parent / name
        if not path.is_file():
            path = HERE / "release" / name
        dialog = tk.Toplevel(self.root, bg=BG)
        dialog.title(name)
        content = tk.Text(dialog, wrap="word", padx=24, pady=20, bg=BG, fg=TEXT, font=(FONT, -14))
        content.pack(fill="both", expand=True)
        content.insert("end", path.read_text(encoding="utf-8") if path.exists() else "See search/release/notices.py in the source checkout.")
        content.config(state="disabled")

    def install(self, name):
        if self.download is None:
            self.installing = name
            self.progress = "Downloading…"
            self.download = child("install_packs.py", name)
            self.reader(self.download, "setup")
            self.models()

    def close(self):
        self.root.withdraw()
        for process in (self.download, self.server):
            if process:
                process.stdin.close()
                try:
                    process.wait(timeout=30 if process == self.download else 5)
                except subprocess.TimeoutExpired:
                    process.terminate()
                    process.wait()
        self.root.destroy()


def smoke():
    # Use real Tk widgets, pipes and an isolated profile without displaying a window.
    with tempfile.TemporaryDirectory(dir="/private/tmp" if sys.platform == "darwin" else "/tmp") as tmp:
        home = Path(tmp) / "profile"
        os.environ["SHAYFIND_TEST_HOME"] = str(home)
        packs.PROFILE = home
        packs.STORE = home / "packs" / (packs.PLATFORM + "-cp312-v1")
        packs.reload_installed()
        window = tk.Tk()
        window.withdraw()
        app = App(window)
        password = os.urandom(24).hex()
        for field_widget in app.password_fields:
            field_widget.insert(0, password)
        app.submit_password.invoke()
        try:
            def wait(predicate):
                end = time.monotonic() + 60
                while not predicate():
                    if time.monotonic() > end:
                        raise RuntimeError("Desktop test timed out")
                    window.update()
                    time.sleep(.025)
            wait(lambda: app.state)
            app.models()
            app.logo.invoke()
            assert app.view == "home"
            app.folders()
            app.logo.invoke()
            docs = Path(tmp) / "Documents"
            docs.mkdir()
            (docs / "Field notes.txt").write_text("The redwood picnic begins on Friday afternoon.")
            app.send("add", path=str(docs))
            wait(lambda: app.state["files"] == 1 and not app.state["busy"])
            for mode in ("search", "answer"):
                app.home(mode)
                app.entry.insert(0, "When is the redwood picnic?")
                wait(lambda: app.results and not any(o in ("search", "answer") for _, _, o in app.callbacks.values()))
                app.draw()
                assert "Friday" in app.results[0]["snippet"]
            app.logo.invoke()
            assert not app.results and not app.entry.get() and app.mode == "search"
        finally:
            app.close()
        print("Desktop passed Home, folders, model list, indexing, search and questions.")


if __name__ == "__main__":
    os.umask(0o077)
    if sys.argv[1:] == ["--self-test"]:
        smoke()
    else:
        root = tk.Tk()
        app = App(root)
        root.mainloop()
