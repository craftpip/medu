# The "how it connects" diagram and the "what goes where" columns for server.html.
# Exec'd by build_site.py (like home_page.py), so it shares its helpers.

# Jellyfin's own icon (from the Jellyfin project's artwork), used to show what MĒDU works with.
JELLYFIN = ('<symbol id="i-jellyfin" viewBox="0 0 512 512"><defs><linearGradient id="jf-grad" x1="110.25" y1="213.3" '
            'x2="496.14" y2="436.09" gradientUnits="userSpaceOnUse"><stop offset="0" stop-color="#aa5cc3"/>'
            '<stop offset="1" stop-color="#00a4dc"/></linearGradient></defs>'
            '<path d="M256,201.62c-20.44,0-86.23,119.29-76.2,139.43s142.48,19.92,152.4,0S276.47,201.63,256,201.62Z" fill="url(#jf-grad)"/>'
            '<path d="M256,23.3c-61.56,0-259.82,359.43-229.59,420.13s429.34,60,459.24,0S317.62,23.3,256,23.3ZM406.51,390.76'
            'c-19.59,39.33-281.08,39.77-300.89,0S215.71,115.48,256.06,115.48,426.1,351.42,406.51,390.76Z" fill="url(#jf-grad)"/></symbol>')
FOLDER = raw("i-folder", '<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/><path d="M8 13h8"/>')

CHIPS = ["Vibe search", "Taste", "Smart mixes", "Endless mix", "Party", "Echo"]


def _node(cx, cy, icon, r=40, size=34, brand=False):
    cls = "nd brand" if brand else "nd"
    return (f'<circle class="{cls}" cx="{cx}" cy="{cy}" r="{r}"/>'
            f'<use href="#{icon}" x="{cx - size / 2}" y="{cy - size / 2}" width="{size}" height="{size}" class="ni"/>')


def _pill(x, y, text, w):
    return (f'<rect class="pl" x="{x - w / 2}" y="{y - 14}" width="{w}" height="28" rx="14"/>'
            f'<text class="pt" x="{x}" y="{y + 4.5}" text-anchor="middle">{text}</text>')


def _edge(d, optional=False):
    kind = " opt" if optional else ""
    return f'<path class="eg{kind}" d="{d}"/><path class="fl{kind}" d="{d}"/>'


def _server(x, y, w, h, chip_w):
    cx = x + w / 2
    out = [f'<rect class="srv" x="{x}" y="{y}" width="{w}" height="{h}" rx="30"/>',
           f'<use href="#wave" x="{cx - 50}" y="{y + 26}" width="100" height="54" class="wv"/>',
           f'<text class="t1 big" x="{cx}" y="{y + 112}" text-anchor="middle">MĒDU Server</text>',
           f'<text class="t2 mono" x="{cx}" y="{y + 136}" text-anchor="middle">your-server:8097</text>']
    gap = 10
    left = cx - chip_w - gap / 2
    for i, c in enumerate(CHIPS):
        cx2 = left + (i % 2) * (chip_w + gap)
        cy2 = y + 160 + (i // 2) * 40
        out.append(f'<rect class="ch" x="{cx2}" y="{cy2}" width="{chip_w}" height="30" rx="15"/>'
                   f'<text class="ct" x="{cx2 + chip_w / 2}" y="{cy2 + 19.5}" text-anchor="middle">{c}</text>')
    return "".join(out)


def _wide():
    devices = [("i-monitor", "MĒDU desktop", "Linux · Windows · macOS"),
               ("i-phone", "MĒDU for Android", "phone and tablet"),
               ("i-play", "Any Jellyfin app", "its Instant Mix gets smarter")]
    backs = [("i-jellyfin", "Jellyfin", "your library, accounts", "and the audio itself", False, "passes the rest through"),
             ("i-lines", "AudioMuse-AI", "listens to every song", "optional · GPU or CPU", True, "similar songs · vibes"),
             ("i-folder", "Your music files", "a light local analysis", "optional · read-only", True, "read-only")]
    ys = [130, 300, 470]
    s = []
    s.append('<text class="hd" x="110" y="40" text-anchor="middle">YOUR DEVICES</text>'
             '<text class="hd" x="600" y="40" text-anchor="middle">IN THE MIDDLE</text>'
             '<text class="hd" x="1090" y="40" text-anchor="middle">YOUR SERVER</text>')
    for i, y in enumerate(ys):
        ty = 240 + i * 60
        s.append(_edge(f"M152 {y} C300 {y} 300 {ty} 450 {ty}"))
        s.append(_edge(f"M750 {ty} C850 {ty} 850 {y} 948 {y}", optional=backs[i][4]))
    s.append(_server(450, 150, 300, 300, 124))
    s.append(_pill(301, 300, "sign in with your Jellyfin login", 236))
    for i, y in enumerate(ys):
        icon, t, sub = devices[i]
        s.append(_node(110, y, icon))
        s.append(f'<text class="t1" x="110" y="{y + 68}" text-anchor="middle">{t}</text>'
                 f'<text class="t2" x="110" y="{y + 89}" text-anchor="middle">{sub}</text>')
        icon, t, a, b, _opt, label = backs[i]
        s.append(_node(990, y, icon, size=46 if icon == "i-jellyfin" else 34, brand=icon == "i-jellyfin"))
        s.append(f'<text class="t1" x="1046" y="{y - 10}">{t}</text>'
                 f'<text class="t2" x="1046" y="{y + 12}">{a}</text><text class="t2" x="1046" y="{y + 32}">{b}</text>')
        ty = 240 + i * 60
        s.append(_pill(850, (ty + y) / 2, label, 168 if i == 0 else 158 if i == 1 else 96))
    return ('<svg class="map wide" viewBox="0 0 1280 580" role="img" aria-labelledby="map-t">'
            '<title id="map-t">Your MĒDU apps and other Jellyfin apps sign in to MĒDU Server. It answers mixes, '
            'search, mixes, Party and Echo itself, asks AudioMuse-AI and your music files for similar songs, '
            'and passes everything else through to Jellyfin.</title>' + "".join(s) + "</svg>")


def _tall():
    devices = [("i-monitor", "Desktop"), ("i-phone", "Android"), ("i-play", "Jellyfin apps")]
    backs = [("i-jellyfin", "Jellyfin", "the rest passes", "straight through"),
             ("i-lines", "AudioMuse-AI", "similar songs", "optional"),
             ("i-folder", "Music files", "read-only", "optional")]
    xs = [70, 200, 330]
    s = ['<text class="hd" x="200" y="24" text-anchor="middle">YOUR DEVICES</text>']
    for i, x in enumerate(xs):
        s.append(_edge(f"M{x} 152 C{x} 210 {140 + i * 60} 210 {140 + i * 60} 270"))
        s.append(_edge(f"M{140 + i * 60} 570 C{140 + i * 60} 630 {x} 630 {x} 680", optional=i > 0))
    s.append(_pill(200, 222, "sign in with your Jellyfin login", 236))
    s.append(_server(60, 270, 280, 300, 112))
    for i, x in enumerate(xs):
        icon, t = devices[i]
        s.append(_node(x, 80, icon, r=32, size=28))
        s.append(f'<text class="t1 sm" x="{x}" y="{136}" text-anchor="middle">{t}</text>')
        icon, t, a, b = backs[i]
        s.append(_node(x, 716, icon, r=34, size=40 if icon == "i-jellyfin" else 28, brand=icon == "i-jellyfin"))
        s.append(f'<text class="t1 sm" x="{x}" y="776" text-anchor="middle">{t}</text>'
                 f'<text class="t2 sm" x="{x}" y="795" text-anchor="middle">{a}</text>'
                 f'<text class="t2 sm" x="{x}" y="812" text-anchor="middle">{b}</text>')
    s.append('<text class="hd" x="200" y="846" text-anchor="middle">YOUR SERVER</text>')
    return ('<svg class="map tall" viewBox="0 0 400 860" role="img" aria-hidden="true">' + "".join(s) + "</svg>")


def _lane(icon, who, role, items, note="", brand=False):
    lis = "".join(f"<li>{t}</li>" for t in items)
    n = f'<span class="lane-note">{note}</span>' if note else ""
    b = " brand" if brand else ""
    return (f'<div class="lane reveal"><div class="lane-ic{b}"><svg><use href="#{icon}"/></svg></div>'
            f'<h3>{who}{n}</h3><p class="lane-role">{role}</p><ul>{lis}</ul></div>')


SERVER_MAP = f"""
<figure class="map-fig reveal">
  {_wide()}
  {_tall()}
  <figcaption>No MĒDU Server? Your apps sign in to Jellyfin directly, and your music still plays.</figcaption>
</figure>
"""

SERVER_LANES = f"""
<div class="lanes">
  {_lane("i-jellyfin", "Jellyfin", "Keeps your music.", [
      "Your library, artwork and lyrics", "Your account and what you're allowed to see",
      "Streaming the audio, and offline downloads", "Playlists, favourites and play counts"], brand=True)}
  {_lane("wave", "MĒDU Server", "Makes it personal.", [
      "Vibe search and your taste, in words", "Instant Mix and mixes that never loop",
      "Party: one device plays, hand off in a tap", "Echo: introduces your devices, relays the sound",
      "Mixes and recent playlists on every device", "A dashboard at <code>/backend/</code>"])}
  {_lane("i-lines", "AudioMuse-AI", "Listens to it.", [
      "Runs a neural model over every song", "Finds songs that really sound alike",
      "Matches words to sounds, for vibe search", "Runs next to Jellyfin, on a GPU or the CPU"], note="optional")}
</div>
"""
