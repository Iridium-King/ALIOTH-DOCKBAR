import math
import time
import tkinter as tk
from datetime import datetime, timedelta
from tkinter import messagebox, ttk

from desktop_widgets import SUBCLASSPROC, comctl32, _apply_win11_rounded_modal
from window_utils import get_screen_metrics, set_tool_window


TITLES = {"alarm": "Alarma", "countdown": "Temporizador"}
PLACES = {"center": "Centro de la pantalla", "top_left": "Esquina superior izquierda",
          "top_right": "Esquina superior derecha", "bottom_left": "Esquina inferior izquierda",
          "bottom_right": "Esquina inferior derecha", "windows": "Solo notificaciones de Windows"}
SOUNDS = {"SystemAsterisk": "Información", "SystemExclamation": "Atención",
          "SystemHand": "Alerta", "silent": "Sin sonido"}
BG, FG, MUTED = "#111827", "#f1f5f9", "#a5b4ca"
FIELD, ACCENT = "#202f47", "#c1a5ff"
DAYS = ("Lun", "Mar", "Mié", "Jue", "Vie", "Sáb", "Dom")


def is_alarm(key):
    return key == "alarm" or (isinstance(key, str) and key.startswith("alarm:") and key[6:].isdecimal())


def repeat_text(days):
    if not days:
        return "Una vez"
    if len(days) == 7:
        return "Todos los días"
    if days == [0, 1, 2, 3, 4]:
        return "Lunes a viernes"
    if days == [5, 6]:
        return "Fin de semana"
    return " · ".join(DAYS[d] for d in days)


def hms(seconds):
    minutes, seconds = divmod(max(0, math.ceil(seconds)), 60)
    hours, minutes = divmod(minutes, 60)
    return f"{hours:02}:{minutes:02}:{seconds:02}"


def next_alarm(value, now, days=()):
    local = datetime.fromtimestamp(now)
    target = local.replace(hour=value // 3600, minute=value // 60 % 60,
                           second=value % 60, microsecond=0)
    if target.timestamp() <= now:
        target += timedelta(days=1)
    if days:
        target += timedelta(days=min((day - target.weekday()) % 7 for day in days))
    return target.timestamp()


def position(metrics, width, height, place):
    dx, dy = metrics["work_w"] - width, metrics["work_h"] - height
    gap = round(16 * metrics["dpi_scale"])
    x, y = dx // 2, dy // 2
    if place in PLACES and "_" in place:
        x = gap if place.endswith("left") else dx - gap
        y = gap if place.startswith("top") else dy - gap
    return metrics["work_left"] + max(0, x), metrics["work_top"] + max(0, y)


def popup_position(metrics, w, h, place, occupied):
    x, y = position(metrics, w, h, place)
    if not occupied:
        return x, y
    left, top = metrics["work_left"], metrics["work_top"]
    right, bottom = left + metrics["work_w"], top + metrics["work_h"]
    xs, ys = [x], [y]
    for ox, oy, ow, oh in occupied:
        xs.extend((ox-w-10, ox+ow+10))
        ys.extend((oy+oh+10, oy-h-10))
    for px in xs:
        for py in ys:
            if left <= px <= right-w and top <= py <= bottom-h and not any(
                ox < px+w and px < ox+ow and oy < py+h and py < oy+oh for ox, oy, ow, oh in occupied
            ):
                return px, py
    return x, y


def play_sound(sound):
    if sound not in SOUNDS or sound == "silent":
        return
    import winsound
    try:
        winsound.PlaySound(sound, winsound.SND_ALIAS | winsound.SND_ASYNC)
    except RuntimeError:
        try:
            winsound.MessageBeep()
        except RuntimeError:
            pass


class TimeAlerts:
    """Los vencimientos siguen activos aunque el panel suspenda el dibujo."""

    def __init__(self, owner):
        self.owner, self.root = owner, owner.root
        saved = owner.get_cfg("time_alerts", {})
        self.items = {}
        self.deadline = None
        self.job = None
        self.notices = {}
        self.focus_alarm = None
        self.editing = None
        self.summary = None
        for kind, data in (saved.items() if isinstance(saved, dict) else ()):
            if not isinstance(data, dict) or (kind != "countdown" and not is_alarm(kind)):
                continue
            item = dict(data)
            if item.get("place") not in PLACES or item.get("sound") not in SOUNDS:
                continue
            if type(item.get("snooze")) is not int or not 1 <= item["snooze"] <= 60:
                continue
            if type(item.get("seconds")) is not int or not 0 <= item["seconds"] < 360000:
                continue
            if any(type(item[key]) not in (int, float) or not 0 <= item[key] <= 32503680000
                   for key in ("at", "remaining", "finished") if key in item):
                continue
            if is_alarm(kind):
                if item["seconds"] >= 86400:
                    continue
                days = item.get("days")
                item["days"] = sorted({d for d in days if type(d) is int and 0 <= d < 7}) if isinstance(days, list) else []
                name = item.get("name")
                item["name"] = name[:40] if isinstance(name, str) else ""
            self.items[kind] = item
            if kind == "countdown" and "at" in item:
                self.deadline = time.monotonic() + item["at"] - time.time()
        self._schedule()

    def alarm_keys(self):
        return [k for k in self.items if is_alarm(k)]

    def new_alarm_key(self):
        key, number = "alarm", 1
        while key in self.items:
            number += 1
            key = f"alarm:{number}"
        return key

    def options(self, kind):
        alarm = is_alarm(kind)
        previous = self.items.get(kind, {})
        options = dict(place=previous.get("place", "center" if alarm else "bottom_right"),
                       sound=previous.get("sound", "SystemExclamation" if alarm else "SystemAsterisk"),
                       intrusive=previous.get("intrusive", alarm), snooze=previous.get("snooze", 5))
        if alarm:
            options.update(name=previous.get("name", ""), days=previous.get("days", []))
        return options

    def remaining(self, kind):
        item = self.items.get(kind, {})
        if "at" not in item:
            return item.get("remaining", 0)
        if kind == "countdown":
            return max(0, self.deadline - time.monotonic())
        return max(0, item["at"] - time.time())

    def _schedule(self):
        if self.job is not None:
            self.root.after_cancel(self.job)
            self.job = None
        active = [self.remaining(k) for k, item in self.items.items() if "at" in item]
        if active:
            self.job = self.root.after(max(1, min(1000, math.ceil(1000 * min(active)))), self._tick)

    def _save(self):
        self._schedule()
        try:
            self.owner.set_cfg("time_alerts", {key: dict(value) for key, value in self.items.items()})
        except (OSError, ValueError, TimeoutError) as exc:
            print(f"[Cronómetro] No se guardó el aviso: {exc}")
        self.owner._render()

    def _tick(self):
        self.job = None
        due = [k for k, item in self.items.items() if "at" in item and self.remaining(k) <= 0]
        if not due:
            self._schedule()
            if self.editing == "countdown" and self.summary and self.summary.winfo_exists():
                self.summary.configure(text="En curso · " + hms(self.remaining("countdown")))
            if self.owner.view == "countdown" and "at" in self.items.get("countdown", {}):
                self.owner._render()
            return
        for kind in due:
            item = self.items[kind]
            item["finished"] = item.pop("at")
            item.pop("snoozed", None)
            if is_alarm(kind):
                if item.get("days"):
                    item["at"] = next_alarm(item["seconds"], time.time(), item["days"])
                self.focus_alarm = kind
        self._save()
        for kind in due:
            if self.editing == kind:
                self.owner._close_modal()
                self.editing = None
            self._notify(kind)

    def start(self, kind, seconds, options):
        if not (0 <= seconds < 86400 if is_alarm(kind) else 1 <= seconds < 360000):
            raise ValueError("Hora o duración inválida")
        self._clear_notice(kind)
        now = time.time()
        if is_alarm(kind):
            at = next_alarm(seconds, now, options.get("days"))
            self.focus_alarm = kind
        else:
            at = now + seconds
            self.deadline = time.monotonic() + seconds
        self.items[kind] = dict(options, seconds=seconds, at=at)
        self._save()

    def save_alarm(self, kind, seconds, options, enabled):
        item = self.items.get(kind, {})
        same_time = seconds == item.get("seconds") and options["days"] == item.get("days", [])
        if enabled and not (same_time and "at" in item):
            return self.start(kind, seconds, options)
        self._clear_notice(kind)
        if enabled:
            item.update(options)
            item.pop("finished", None)
        else:
            self.items[kind] = dict(options, seconds=seconds)
        self.focus_alarm = kind
        self._save()

    def toggle_alarm(self, kind):
        item = self.items[kind]
        enabled = "at" not in item and "finished" not in item
        self.save_alarm(kind, item["seconds"], self.options(kind), enabled)

    def remove_alarm(self, kind):
        self._clear_notice(kind)
        del self.items[kind]
        self._save()

    def pause_resume(self):
        item = self.items.get("countdown", {})
        if "at" in item:
            remaining = self.remaining("countdown")
            if remaining <= 0:
                return
            item.pop("at")
            item["remaining"] = remaining
        elif "remaining" in item:
            remaining = item.pop("remaining")
            self.deadline = time.monotonic() + remaining
            item["at"] = time.time() + remaining
        else:
            return
        self._save()

    def dismiss(self, kind, minutes=None):
        item = self.items.get(kind, {})
        if minutes is not None and (not is_alarm(kind) or "finished" not in item or not 1 <= minutes <= 60):
            return
        self._clear_notice(kind)
        finished = item.pop("finished", None)
        item.pop("remaining", None)
        item.pop("snoozed", None)
        if minutes:
            until = time.time() + minutes * 60
            if "at" not in item or until < item["at"]:
                item.update(at=until, snoozed=True)
        elif finished is None or not item.get("days"):
            item.pop("at", None)
        self._save()

    def status(self, kind):
        item = self.items.get(kind, {})
        if "finished" in item:
            return "Aplazar o cerrar" if is_alarm(kind) else "Tiempo cumplido"
        if "remaining" in item:
            return "Ⅱ " + hms(item["remaining"])
        if "at" not in item:
            return ""
        if is_alarm(kind):
            return datetime.fromtimestamp(item["at"]).strftime("%H:%M:%S")
        return hms(self.remaining(kind))

    def _clear_notice(self, kind):
        notice = self.notices.pop(kind, None)
        if notice:
            notice.close()

    def close(self):
        if self.job is not None:
            self.root.after_cancel(self.job)
            self.job = None
        for kind in list(self.notices):
            self._clear_notice(kind)

    def _notify(self, kind):
        item = self.items[kind]
        self._clear_notice(kind)
        title = (item.get("name") or TITLES["alarm"]) if is_alarm(kind) else TITLES[kind]
        detail = ("Programada para las " + datetime.fromtimestamp(item["finished"]).strftime("%H:%M:%S")
                  if is_alarm(kind) else "Tiempo cumplido · " + hms(item["seconds"]))
        play_sound(item["sound"])
        if item["place"] == "windows":
            if is_alarm(kind):
                detail += f". Pulsa para aplazar {item['snooze']} min."
            try:
                self.notices[kind] = WindowsNotice(self, kind, title, detail)
            except Exception as exc:
                print(f"[Cronómetro] Windows no recibió el aviso: {exc}")
            return
        self.notices[kind] = Popup(self, kind, title, detail)

    def edit(self, kind):
        owner = self.owner
        owner._close_modal()
        self.editing = kind
        item = self.items.get(kind, {})
        alarm = is_alarm(kind)
        make_button = rounded_button if alarm else button
        active = "at" in item or "remaining" in item
        finished = "finished" in item
        win = owner._active_modal = tk.Toplevel(self.root, bg=BG)
        win.withdraw()
        title = ("Editar alarma" if item else "Nueva alarma") if alarm else TITLES[kind]
        win.title(title)
        win.resizable(False, False)
        win.attributes("-topmost", True)
        if alarm:
            footer = tk.Frame(win, bg=BG, padx=18, pady=10)
            footer.pack(side="bottom", fill="x")
            viewport = tk.Canvas(win, bg=BG, bd=0, highlightthickness=0)
            body = tk.Frame(viewport, bg=BG, padx=18)
            viewport.create_window(0, 0, window=body, anchor="nw")
        else:
            body = tk.Frame(win, bg=BG, padx=20, pady=16)
            body.pack(fill="both", expand=True)

        def close(action=None):
            self.editing = None
            self.summary = None
            owner._close_modal()
            if action:
                action()

        win.protocol("WM_DELETE_WINDOW", close)
        win.bind("<Escape>", lambda _: close())
        options = self.options(kind)
        if alarm:
            header = tk.Frame(body, bg=BG)
            header.pack(fill="x", pady=(10, 0))
            enabled = tk.BooleanVar(win, not item or active or finished)
            tk.Checkbutton(header, text="Activa", variable=enabled, bg=BG, fg=FG, activebackground=BG,
                           activeforeground=FG, selectcolor=FIELD, highlightthickness=0,
                           font=("Segoe UI", 10), cursor="hand2").pack(side="right")
            heading(header, title)
            name = tk.StringVar(win, options["name"])
            row = line(body)
            tk.Label(row, text="Nombre", bg=BG, fg=MUTED, font=("Segoe UI", 10)).pack(side="left", padx=(0, 10))
            box = rounded(row)
            box.pack(fill="x", expand=True)
            entry = tk.Entry(box, textvariable=name, width=25, bg=FIELD, fg=FG, insertbackground=FG,
                             relief="flat", bd=0, highlightthickness=0, font=("Segoe UI", 11))
            entry.pack(fill="x", padx=11, pady=7)
        else:
            heading(body, title)
        if finished:
            label(body, "Alarma cumplida" if alarm else "Tiempo cumplido · " + hms(item["seconds"]))
            row = line(body)
            if alarm:
                make_button(row, f"Aplazar {item['snooze']} min",
                            lambda: close(lambda: self.dismiss(kind, item["snooze"])), primary=True)
            make_button(row, "Descartar", lambda: close(lambda: self.dismiss(kind)), primary=not alarm)
        if alarm:
            initial = hms(item["seconds"]) if item else datetime.fromtimestamp(time.time() + 300).strftime("%H:%M:00")
            days = set(options["days"])
        else:
            initial = hms(item.get("seconds", 300))
            caption = "Duración del temporizador"
            if active:
                caption = ("En pausa · " if "remaining" in item else "En curso · ") + hms(self.remaining(kind))
        summary = label(footer, "") if alarm else label(body, caption)
        self.summary = summary if not alarm and "at" in item else None
        row = line(body)
        fields = []
        for col, (part, unit) in enumerate(zip(initial.split(":"), ("Horas", "Minutos", "Segundos"))):
            row.columnconfigure(col, weight=1, uniform="clock")
            tk.Label(row, text=unit, bg=BG, fg=MUTED, font=("Segoe UI", 9)).grid(row=0, column=col)
            value = tk.StringVar(win, part)
            fields.append(value)
            box = rounded(row) if alarm else row
            spin = tk.Spinbox(box, from_=0, to=(23 if alarm else 99) if not col else 59,
                              textvariable=value, format="%02.0f", wrap=True, width=4, justify="center",
                              bg=FIELD, fg=FG, buttonbackground=FIELD if alarm else "#344865", insertbackground=FG,
                              relief="flat", font=("Consolas", 18, "bold"))
            if alarm:
                spin.configure(bd=0, highlightthickness=0, buttonuprelief="flat", buttondownrelief="flat")
                spin.pack(fill="x", padx=9, pady=5)
            (box if alarm else spin).grid(row=1, column=col, sticky="ew", padx=3, pady=3)
            value.set(part)
        if alarm:
            def preview(*_):
                seconds = read_time(fields, True)
                if seconds is None:
                    text = "Usa el formato de 24 horas"
                elif not enabled.get():
                    text = "Desactivada"
                else:
                    same = seconds == item.get("seconds") and sorted(days) == options["days"]
                    when = item["at"] if same and "at" in item else next_alarm(seconds, time.time(), days)
                    prefix = "Aplazada" if same and item.get("snoozed") else "Próxima"
                    text = prefix + datetime.fromtimestamp(when).strftime(" · %d/%m a las %H:%M:%S")
                summary.configure(text=text, fg=ACCENT)
            traces = [(v, v.trace_add("write", preview)) for v in [*fields, enabled]]
            def release_traces(event):
                if event.widget is win:
                    for var, token in traces:
                        var.trace_remove("write", token)
            win.bind("<Destroy>", release_traces)
            preview()
            repeat = label(body, "Repetir · " + repeat_text(sorted(days)))
            row = line(body)
            def toggle_day(day):
                days.symmetric_difference_update({day})
                day_buttons[day].select_day(day in days)
                repeat.configure(text="Repetir · " + repeat_text(sorted(days)))
                preview()
            day_buttons = [rounded_button(row, day[:2], lambda d=i: toggle_day(d), selected=i in days)
                           for i, day in enumerate(DAYS)]
        if active and not alarm:
            button(line(body), "Reanudar" if "remaining" in item else "Pausar",
                   lambda: close(self.pause_resume))

        def dropdown(parent, options, key):
            box = rounded(parent) if alarm else parent
            style = {}
            if alarm:
                box.pack(side="left", fill="x", expand=True, padx=3)
                style = dict(style=alarm_combo_style(win), cursor="hand2", font=("Segoe UI", 10))
            combo = ttk.Combobox(box, values=list(options.values()), state="readonly",
                                 width=16 if alarm else 22, **style)
            combo.current(list(options).index(key))
            combo.pack(side="left", fill="x", expand=True, ipady=3, padx=10 if alarm else 0, pady=5 if alarm else 0)
            return combo

        label(body, "Mostrar aviso en")
        place = dropdown(line(body), PLACES, options["place"])
        intrusive = tk.BooleanVar(win, options["intrusive"])
        check = tk.Checkbutton(body, text="Intrusivo · repetir hasta responder", variable=intrusive,
                               bg=BG, fg=FG, activebackground=BG, activeforeground=FG,
                               selectcolor="#253654", highlightthickness=0, anchor="w")
        check.pack(fill="x", pady=(6, 0))
        hint = label(body, "")

        def sync_place(_event=None):
            native = place.get() == PLACES["windows"]
            check.configure(state="disabled" if native else "normal")
            hint.configure(text="Windows controla la visibilidad y duración." if native else
                           "Se mantiene al frente hasta responder." if intrusive.get() else
                           "Discreto · 15 segundos sin quitar el foco.")

        place.bind("<<ComboboxSelected>>", sync_place)
        check.configure(command=sync_place)
        sync_place()
        label(body, "Sonido")
        row = line(body)
        sound = dropdown(row, SOUNDS, options["sound"])
        make_button(row, "Probar", lambda: play_sound(list(SOUNDS)[sound.current()]))
        snooze = tk.StringVar(win, str(options["snooze"]))
        if alarm:
            row = line(body)
            tk.Label(row, text="Aplazar de 1 a 60 min", bg=BG, fg=MUTED, font=("Segoe UI", 10)).pack(side="left")
            box = rounded(row)
            box.pack(side="right", padx=3)
            tk.Spinbox(box, from_=1, to=60, textvariable=snooze, width=5, justify="center", relief="flat",
                       bg=FIELD, fg=FG, insertbackground=FG, bd=0, highlightthickness=0, buttonbackground=FIELD,
                       buttonuprelief="flat", buttondownrelief="flat", font=("Segoe UI", 11)).pack(padx=9, pady=5)
        error = summary if alarm else label(body, "")

        def save():
            seconds = read_time(fields, alarm)
            if seconds is None:
                error.configure(text="Revisa la hora o la duración.", fg="#fda4af")
                return
            delay = snooze.get().strip()
            if not delay.isdecimal() or len(delay) > 2 or not 1 <= int(delay) <= 60:
                error.configure(text="Elige de 1 a 60 minutos.", fg="#fda4af")
                return
            options = dict(place=list(PLACES)[place.current()], sound=list(SOUNDS)[sound.current()],
                           intrusive=intrusive.get(), snooze=int(delay))
            if alarm:
                clean_name = " ".join(name.get().split())
                if len(clean_name) > 40:
                    error.configure(text="El nombre admite hasta 40 caracteres.", fg="#fda4af")
                    return
                options.update(name=clean_name, days=sorted(days))
                on = enabled.get()
                close(lambda: self.save_alarm(kind, seconds, options, on))
            elif active and hms(seconds) == initial:
                item.update(options)
                close(self._save)
            else:
                close(lambda: self.start(kind, seconds, options))

        def delete():
            if messagebox.askyesno("Eliminar alarma", f"¿Eliminar «{item.get('name') or initial}»?", parent=win):
                close(lambda: self.remove_alarm(kind))

        row = line(footer if alarm else body)
        if alarm and item:
            rounded_button(row, "Eliminar", delete, danger=True)
        elif active:
            button(row, "Detener", lambda: close(lambda: self.dismiss(kind)))
        else:
            make_button(row, "Volver", close)
        action = ("Guardar" if item else "Programar") if alarm else ("Guardar" if active else "Iniciar")
        make_button(row, action, save, primary=True)
        win.bind("<Return>", lambda _: save())
        win.update_idletasks()
        metrics = get_screen_metrics(owner.window)
        if alarm:
            w, h = int(body.winfo_reqwidth()), int(body.winfo_reqheight())
            available = max(1, metrics["work_h"]-int(footer.winfo_reqheight())-round(48*metrics["dpi_scale"]))
            viewport.configure(width=w, height=min(h, available), scrollregion=(0, 0, w, h))
            if h > available:
                scroll = ttk.Scrollbar(win, orient="vertical", command=viewport.yview)
                viewport.configure(yscrollcommand=scroll.set)
                scroll.pack(side="right", fill="y")
                win.bind("<MouseWheel>", lambda e: viewport.yview_scroll(-1 if e.delta > 0 else 1, "units"))
            viewport.pack(fill="both", expand=True)
            win.update_idletasks()
        x, y = position(metrics, win.winfo_reqwidth(), win.winfo_reqheight(), "center")
        win.geometry(f"+{x}+{y}")
        _apply_win11_rounded_modal(win)
        win.deiconify()
        win.lift()
        win.focus_force()
        if alarm:
            entry.focus_set()


def read_time(fields, alarm):
    values = [v.get().strip() for v in fields]
    if not all(v.isdecimal() and len(v) <= 2 for v in values):
        return None
    h, m, s = map(int, values)
    seconds = 3600*h + 60*m + s
    if m <= 59 and s <= 59 and (h <= 23 if alarm else seconds > 0):
        return seconds


def alarm_combo_style(win):
    style = ttk.Style(win)
    key = "Alarm.TCombobox"
    if "Alarm.downarrow" not in style.element_names():
        style.element_create("Alarm.downarrow", "from", "clam", "Combobox.downarrow")
        style.layout(key, [("Alarm.downarrow", {"side":"right", "sticky":"ns"}),
                           ("Combobox.textarea", {"sticky":"nswe"})])
        style.configure(key, background=FIELD, fieldbackground=FIELD, foreground=FG,
                        bordercolor=FIELD, lightcolor=FIELD, darkcolor=FIELD,
                        arrowcolor=ACCENT, arrowsize=15, selectforeground=FG, selectbackground=FIELD)
        style.map(key, fieldbackground=[("readonly", FIELD)], foreground=[("readonly", FG)],
                  background=[("readonly", FIELD)], selectbackground=[("readonly", FIELD)],
                  selectforeground=[("readonly", FG)])
    return key


def rounded(parent, fill=FIELD):
    box = tk.Canvas(parent, bg=BG, width=1, height=1, bd=0, highlightthickness=0)
    def draw(event):
        w, h = event.width - 1, event.height - 1
        r = min(13, w/2, h/2)
        box.delete("surface")
        box.create_polygon(r, 0, w-r, 0, w, 0, w, r, w, h-r, w, h, w-r, h, r, h,
                           0, h, 0, h-r, 0, r, 0, 0, smooth=True, fill=box.fill,
                           outline="", tags="surface")
    box.fill = fill
    box.bind("<Configure>", draw)
    return box


def rounded_button(row, text, command, primary=False, *, selected=None, danger=False):
    day = selected is not None
    box = rounded(row)
    box.pack(side="left", fill="x", expand=True, padx=2 if day else 3)
    box.configure(cursor="hand2")
    btn = tk.Button(box, text=text, command=command, cursor="hand2", relief="flat",
                    bd=0, highlightthickness=0, font=("Segoe UI", 10, "bold"),
                    width=2 if day else 0, padx=0 if day else 6, pady=0)
    btn.pack(fill="x", padx=7 if day else 10, pady=6 if day else 8)
    def paint(hover=False):
        if day and btn.selected:
            color, fg = ("#d6c3ff" if hover else ACCENT), BG
        elif primary:
            color, fg = ("#059669" if hover else "#047857"), FG
        elif danger:
            color, fg = ("#602e43" if hover else "#392538"), "#ffb4c4"
        else:
            color, fg = ("#374b6b" if hover else "#26354d"), FG
        box.fill = color
        box.itemconfigure("surface", fill=color)
        btn.configure(bg=color, activebackground=color, fg=fg, activeforeground=fg)
    def select_day(value):
        btn.selected = value
        paint()
    btn.select_day = select_day
    select_day(selected)
    box.bind("<Enter>", lambda _: paint(True))
    box.bind("<Leave>", lambda _: paint())
    box.bind("<Button-1>", lambda _: btn.invoke())
    btn.bind("<Return>", lambda _: (btn.invoke(), "break")[1])
    return btn


def heading(parent, text, wraplength=0):
    tk.Label(parent, text=text, bg=BG, fg=FG, font=("Segoe UI", 15, "bold"),
             wraplength=wraplength, justify="left").pack(anchor="w")


def label(parent, text):
    field = tk.Label(parent, text=text, bg=BG, fg=MUTED, font=("Segoe UI", 10), anchor="w")
    field.pack(fill="x", pady=(7, 0))
    return field


def line(parent):
    row = tk.Frame(parent, bg=BG)
    row.pack(fill="x", pady=(6, 0))
    return row


def button(row, text, command, primary=False):
    normal, hover = ("#047857", "#059669") if primary else ("#26354d", "#374b6b")
    btn = tk.Button(row, text=text, command=command, font=("Segoe UI", 10, "bold"), bg=normal, fg=FG,
                    activebackground=hover, activeforeground=FG, cursor="hand2", relief="flat",
                    borderwidth=0, padx=12, pady=6)
    btn.pack(side="left", fill="x", expand=True, padx=3)
    btn.bind("<Enter>", lambda _: btn.configure(bg=hover))
    btn.bind("<Leave>", lambda _: btn.configure(bg=normal))
    return btn


class Popup:
    def __init__(self, alerts, kind, title, detail):
        self.root, self.job = alerts.root, None
        item = alerts.items[kind]
        win = self.win = tk.Toplevel(self.root, bg="#344861")
        win.withdraw()
        win.overrideredirect(True)
        win.attributes("-topmost", True)
        body = tk.Frame(win, bg=BG, padx=20, pady=16)
        body.pack(fill="both", expand=True, padx=1, pady=1)
        metrics = get_screen_metrics(alerts.owner.window)
        heading(body, title, round(310*metrics["dpi_scale"]) if is_alarm(kind) else 0)
        label(body, detail)
        actions = line(body)
        if is_alarm(kind):
            button(actions, f"Aplazar {item['snooze']} min", lambda: alerts.dismiss(kind, item["snooze"]), True)
        stop = button(actions, "Descartar", lambda: alerts.dismiss(kind), not is_alarm(kind))
        win.protocol("WM_DELETE_WINDOW", stop.invoke)
        win.bind("<Escape>", lambda _: stop.invoke())
        win.update_idletasks()
        w = max(round(310 * metrics["dpi_scale"]), win.winfo_reqwidth())
        h = win.winfo_reqheight()
        occupied = [notice.rect for notice in alerts.notices.values() if isinstance(notice, Popup)]
        x, y = popup_position(metrics, w, h, item["place"], occupied)
        self.rect = x, y, w, h
        win.geometry(f"{w}x{h}+{x}+{y}")
        intrusive = item.get("intrusive", False)
        set_tool_window(win, no_activate=not intrusive, owner_group="timer-alerts")
        _apply_win11_rounded_modal(win)
        win.deiconify()
        if intrusive:
            win.lift()
            stop.focus_force()
            if item["sound"] != "silent":
                def repeat():
                    play_sound(item["sound"])
                    self.job = self.root.after(6000, repeat)
                self.job = self.root.after(6000, repeat)
        else:
            self.job = self.root.after(15000, lambda: alerts._clear_notice(kind))

    def close(self):
        if self.job is not None:
            self.root.after_cancel(self.job)
            self.job = None
        self.win.destroy()


class WindowsNotice:
    """Usa el área de notificaciones de Windows y la ventana raíz ya existente."""

    def __init__(self, alerts, kind, title, detail):
        import win32con
        import win32gui as gui

        self.root = alerts.root
        self.job = None
        self.hwnd = self.root.winfo_id()
        self.uid = 501 if is_alarm(kind) else 502
        used = {notice.uid for notice in alerts.notices.values() if isinstance(notice, WindowsNotice)}
        while self.uid in used or (self.uid == 502 and is_alarm(kind)):
            self.uid += 1
        message = win32con.WM_APP + self.uid

        def clicked():
            if alerts.notices.get(kind) is self:
                delay = alerts.items[kind]["snooze"] if is_alarm(kind) else None
                alerts.dismiss(kind, delay)

        def callback(hwnd, msg, wp, lp, subclass_id, data):
            if msg == message and wp == self.uid and lp in (win32con.WM_USER + 5, win32con.WM_LBUTTONUP):
                self.root.after_idle(clicked)
                return 0
            return comctl32.DefSubclassProc(hwnd, msg, wp, lp)

        self.proc = SUBCLASSPROC(callback)
        if not comctl32.SetWindowSubclass(self.hwnd, self.proc, self.uid, 0):
            raise OSError("Windows no pudo registrar el aviso.")
        try:
            icon = gui.LoadIcon(0, win32con.IDI_INFORMATION)
            flags = gui.NIF_ICON | gui.NIF_MESSAGE | gui.NIF_TIP
            gui.Shell_NotifyIcon(gui.NIM_ADD, (self.hwnd, self.uid, flags, message, icon, "Alioth · " + title))
            gui.Shell_NotifyIcon(gui.NIM_MODIFY, (self.hwnd, self.uid, gui.NIF_INFO, message, icon, "",
                                                detail, 15000, "Alioth · " + title, gui.NIIF_INFO | gui.NIIF_NOSOUND))
            self.job = self.root.after(60000, lambda: alerts._clear_notice(kind))
        except Exception:
            self.close()
            raise

    def close(self):
        import win32gui as gui
        if self.job is not None:
            self.root.after_cancel(self.job)
            self.job = None
        try:
            gui.Shell_NotifyIcon(gui.NIM_DELETE, (self.hwnd, self.uid))
        except gui.error:
            pass
        finally:
            comctl32.RemoveWindowSubclass(self.hwnd, self.proc, self.uid)
