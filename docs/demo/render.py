"""Schermate del README e del sito: il widget vero (ui/) con numeri di esempio, mai dati reali.

Uso: python docs/demo/render.py   (serve playwright con Chromium e Pillow)
Scrive docs/img/widget.png e docs/img/memory.gif.
"""
import base64, io, json, math, pathlib
from PIL import Image, ImageDraw, ImageFilter
from playwright.sync_api import sync_playwright

ROOT = pathlib.Path(__file__).resolve().parents[2]
OUT = ROOT / "docs" / "img"
W, H, PAD, SCALE = 320, 611, 56, 2
GB = 1024 ** 3


def wallpaper(w, h):
    base = Image.new("RGB", (w, h), (11, 14, 18))
    for (cx, cy, r, col) in [(0.12, 0.16, 0.55, (32, 190, 180)), (0.95, 0.42, 0.5, (22, 106, 214)),
                             (0.2, 0.92, 0.55, (99, 102, 241)), (0.75, 0.04, 0.3, (155, 227, 255))]:
        layer = Image.new("RGB", (w, h), col)
        mask = Image.new("L", (w, h), 0)
        R = r * max(w, h) / 2
        ImageDraw.Draw(mask).ellipse((cx * w - R, cy * h - R, cx * w + R, cy * h + R), fill=210)
        base = Image.composite(layer, base, mask.filter(ImageFilter.GaussianBlur(R * 0.5)))
    return base


def data_url(img):
    buf = io.BytesIO()
    img.save(buf, "JPEG", quality=88)
    return "data:image/jpeg;base64," + base64.b64encode(buf.getvalue()).decode()


SNAP = dict(ts=1796466600000, total_w=212, cpu_load=34, cpu_ghz=4.25, gpu_load=41, gpu_temp=62,
            mem_total_gb=32, mem_used_gb=14.6, cost_per_hour=0.053, price_now=0.25, price_from_bill=True, band=None,
            today_kwh=1.42, today_eur=0.36, month_kwh=18.6, month_eur=4.65, budget_pct=None,
            month_proj_kwh=112, month_proj_eur=28.0, month_peak_day="2026-12-03", month_peak_kwh=4.7,
            today_unattended_wh=86, cpu_w=58, gpu_w=74, monitors_w=52, rest_w=28,
            monitors=[{"name": "Monitor 1"}, {"name": "Monitor 2"}], displays_on=True, mode="estimate", gpu_measured=True)
SPARK = [[i, 196 + 26 * math.sin(i / 21) + 14 * math.sin(i / 5.3) + (34 if 180 < i < 214 else 0)] for i in range(299)]
SPARK.append([299, 212])
MEM = dict(used=int(14.6 * GB), total=32 * GB, others=int(2.1 * GB), others_count=84, system=int(3.2 * GB), apps=[
    {"name": n, "bytes": int(b * GB), "count": c, "closable": True} for n, b, c in
    [("Browser", 3.8, 24), ("Editor", 2.2, 9), ("Gioco", 1.6, 1), ("Chat", 0.8, 6), ("Musica", 0.5, 4), ("Posta", 0.4, 3)]])
CPU = dict(used=34, others=1.9, others_count=17, system=3.4, apps=[
    {"name": n, "pct": v, "count": c, "closable": True} for n, v, c in
    [("Gioco", 17.2, 1), ("Browser", 6.1, 24), ("Editor", 2.4, 9), ("Chat", 1.5, 6), ("Musica", 0.9, 4), ("Posta", 0.6, 3)]])


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    cw, ch = (W + 2 * PAD) * SCALE, (H + 2 * PAD) * SCALE
    sharp = wallpaper(cw, ch)
    blurred = sharp.filter(ImageFilter.GaussianBlur(34))
    backdrop = dict(url=data_url(blurred), x=-PAD * SCALE, y=-PAD * SCALE, w=cw, h=ch)
    mock = f"""
      const data = {json.dumps(dict(get_backdrop=dict(backdrop=backdrop, x=0, y=0, on_top=False), get_spark=SPARK, get_snapshot=SNAP, memory_breakdown=MEM, cpu_breakdown=CPU))};
      window.__TAURI__ = {{ core: {{ invoke: async (c) => c === 'close_program' ? 'running' : data[c] }}, event: {{ listen: async () => () => {{}} }} }};
    """
    with sync_playwright() as p:
        browser = p.chromium.launch(channel="msedge")  # lo stesso motore di WebView2
        page = browser.new_page(viewport={"width": W, "height": H}, device_scale_factor=SCALE)
        page.add_init_script(mock)
        page.goto((ROOT / "ui" / "widget.html").as_uri())
        page.wait_for_timeout(1500)

        def shot():
            raw = Image.open(io.BytesIO(page.screenshot(omit_background=True))).convert("RGBA")
            frame = sharp.convert("RGBA")
            frame.alpha_composite(raw, (PAD * SCALE, PAD * SCALE))
            return frame.convert("RGB")

        still = shot()
        still.save(OUT / "widget.png", optimize=True)

        frames, times = [still], [1600]
        page.click("#m-mem")
        page.wait_for_timeout(900)
        frames.append(shot()); times.append(2200)
        page.click("#fan-list li:nth-child(3) .f-x")
        page.wait_for_timeout(300)
        frames.append(shot()); times.append(1500)
        page.click("#fan-list li:nth-child(3) .f-x")
        page.wait_for_timeout(300)
        frames.append(shot()); times.append(2000)
        small = [f.resize((cw // 2, ch // 2), Image.LANCZOS) for f in frames]
        small[0].save(OUT / "memory.gif", save_all=True, append_images=small[1:], duration=times, loop=0, optimize=True)
        browser.close()
    print(*(f"{f.name} {f.stat().st_size // 1024} KB" for f in OUT.glob("*.*")), sep="\n")


if __name__ == "__main__":
    main()
