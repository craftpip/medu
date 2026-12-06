"""Writes the MĒDU website pages into <repo>/site. usage: python3 scripts/site/build_site.py .
(home_page.py holds the home page; shoot.mjs screenshots pages through headless Chrome.)"""
import re
import sys
from pathlib import Path

REPO = Path(sys.argv[1])
SITE = REPO / "site"
ICONS = REPO / "ui" / "icons"


def lucide(name, sym):
    body = (ICONS / f"{name}.svg").read_text()
    inner = re.search(r"<svg[^>]*>(.*)</svg>", body, re.S).group(1).strip()
    inner = re.sub(r"<!--.*?-->", "", inner, flags=re.S)
    return (f'<symbol id="{sym}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" '
            f'stroke-linecap="round" stroke-linejoin="round">{" ".join(inner.split())}</symbol>')


def raw(sym, inner):
    return (f'<symbol id="{sym}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" '
            f'stroke-linecap="round" stroke-linejoin="round">{inner}</symbol>')


WAVE = ('<symbol id="wave" viewBox="20 60 226 120"><path d="M30 128 H41 C46 128 47 126 50 118 C52 112 54 108 56 114 C59 122 60 145 64 149 '
        'C68 154 70 133 73 111 C76 88 78 70 82 70 C86 70 88 94 91 119 C94 145 96 167 100 172 C104 176 107 153 110 136 C113 118 115 100 119 99 '
        'C123 98 125 114 128 128 C131 141 133 145 136 144 C140 143 142 125 146 120 C149 116 151 120 153 127 C156 135 157 139 160 137 '
        'C164 135 166 110 170 107 C174 104 176 116 179 127 C182 139 184 144 188 141 C192 138 195 119 199 118 C203 117 205 126 208 130 '
        'C211 135 213 134 216 129 C219 124 221 124 224 127 C227 130 228 130 231 130 H236" fill="none" stroke="currentColor" stroke-width="9" '
        'stroke-linecap="round" stroke-linejoin="round"/></symbol>')

SPRITE = "\n  ".join([
    WAVE,
    raw("i-check", '<circle cx="12" cy="12" r="10"/><path d="m9 12 2 2 4-4"/>'),
    raw("i-arrow", '<path d="M5 12h14"/><path d="m12 5 7 7-7 7"/>'),
    raw("i-sun", '<circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2 12h2M20 12h2M6.3 17.7l-1.4 1.4M19.1 4.9l-1.4 1.4"/>'),
    '<symbol id="i-github" viewBox="0 0 24 24"><path fill="currentColor" stroke="none" d="M12 .297c-6.63 0-12 5.373-12 12 0 5.303 3.438 9.8 8.205 11.385.6.113.82-.258.82-.577 0-.285-.01-1.04-.015-2.04-3.338.724-4.042-1.61-4.042-1.61C4.422 18.07 3.633 17.7 3.633 17.7c-1.087-.744.084-.729.084-.729 1.205.084 1.838 1.236 1.838 1.236 1.07 1.835 2.809 1.305 3.495.998.108-.776.417-1.305.76-1.605-2.665-.3-5.466-1.332-5.466-5.93 0-1.31.465-2.38 1.235-3.22-.135-.303-.54-1.523.105-3.176 0 0 1.005-.322 3.3 1.23.96-.267 1.98-.399 3-.405 1.02.006 2.04.138 3 .405 2.28-1.552 3.285-1.23 3.285-1.23.645 1.653.24 2.873.12 3.176.765.84 1.23 1.91 1.23 3.22 0 4.61-2.805 5.625-5.475 5.92.42.36.81 1.096.81 2.22 0 1.606-.015 2.896-.015 3.286 0 .315.21.69.825.57C20.565 22.092 24 17.592 24 12.297c0-6.627-5.373-12-12-12"/></symbol>',
    raw("i-shield", '<path d="M20 13c0 5-3.5 7.5-7.7 9a1 1 0 0 1-.7 0C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.2-2.7a1.2 1.2 0 0 1 1.6 0C14.5 3.8 17 5 19 5a1 1 0 0 1 1 1z"/>'),
    raw("i-lock", '<rect width="18" height="11" x="3" y="11" rx="2"/><path d="M7 11V7a5 5 0 0 1 10 0v4"/>'),
    raw("i-zap", '<path d="M4 14a1 1 0 0 1-.78-1.63l9.9-10.2a.5.5 0 0 1 .86.46l-1.92 6.02A1 1 0 0 0 13 10h7a1 1 0 0 1 .78 1.63l-9.9 10.2a.5.5 0 0 1-.86-.46l1.92-6.02A1 1 0 0 0 11 14z"/>'),
    raw("i-server", '<rect width="20" height="8" x="2" y="2" rx="2"/><rect width="20" height="8" x="2" y="14" rx="2"/><path d="M6 6h.01M6 18h.01"/>'),
    raw("i-sparkles", '<path d="M9.9 15.5a2 2 0 0 0-1.4-1.4L2.4 12.5a.5.5 0 0 1 0-1l6.1-1.6A2 2 0 0 0 9.9 8.5l1.6-6.1a.5.5 0 0 1 1 0l1.6 6.1a2 2 0 0 0 1.4 1.4l6.1 1.6a.5.5 0 0 1 0 1l-6.1 1.6a2 2 0 0 0-1.4 1.4l-1.6 6.1a.5.5 0 0 1-1 0z"/>'),
    raw("i-terminal", '<path d="M12 19h8"/><path d="m4 17 6-6-6-6"/>'),
    lucide("moon", "i-moon"), lucide("play", "i-play"), lucide("download", "i-download"), lucide("audio-lines", "i-lines"),
    lucide("sliders-vertical", "i-sliders"), lucide("cloud-off", "i-cloud-off"), lucide("radio", "i-radio"),
    lucide("cast", "i-cast"), lucide("search", "i-search"), lucide("heart", "i-heart"), lucide("disc-3", "i-disc"),
    lucide("palette", "i-palette"), lucide("speaker", "i-speaker"), lucide("monitor", "i-monitor"),
    lucide("smartphone", "i-phone"), lucide("history", "i-history"), lucide("timer", "i-timer"),
    lucide("picture-in-picture-2", "i-pip"), lucide("list-music", "i-list"), lucide("volume-2", "i-volume"),
    lucide("globe", "i-globe"), lucide("shuffle", "i-shuffle"), lucide("panel-left", "i-panel"),
])

exec(open(__file__.replace("build_site.py", "server_map.py")).read())
SPRITE += "\n  " + JELLYFIN + "\n  " + FOLDER

NAV = [("desktop.html", "Desktop"), ("android.html", "Android"), ("echo.html", "Echo"),
       ("party.html", "Party"), ("server.html", "Server")]

GH = "https://github.com/craftpip"
# The released versions the download page links to. Desktop comes from Cargo.toml; bump the other
# two here when medu-android or medu-server is released (each repo's RELEASING.md says so).
DESKTOP_VERSION = re.search(r'^version = "(.*)"', (REPO / "Cargo.toml").read_text(), re.M).group(1)
ANDROID_VERSION = "0.1.0"
SERVER_VERSION = "0.2.0"


CUR = ' aria-current="page"'


def page(file, title, description, body, og="assets/shots/desktop-d-home.webp"):
    links = "\n      ".join(
        f'<a href="{href}"{CUR if href == file else ""}>{name}</a>' for href, name in NAV)
    full_title = "MĒDU · The one Jellyfin music player for all your devices" if file == "index.html" else f"{title} · MĒDU for Jellyfin"
    html = f"""<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{full_title}</title>
<meta name="description" content="{description}">
<meta property="og:title" content="{full_title}">
<meta property="og:description" content="{description}">
<meta property="og:image" content="{og}">
<link rel="icon" href="assets/app-icon.svg" type="image/svg+xml">
<meta name="color-scheme" content="dark">
<script>try {{ const t = localStorage.getItem("medu-theme"); if (t) {{ document.documentElement.dataset.theme = t; if (t === "light") document.querySelector('meta[name="color-scheme"]').content = "light"; }} }} catch {{}}</script>
<style>html {{ background: #0b0a09; scrollbar-gutter: stable; }} html[data-theme="light"] {{ background: #f6f3ee; }}</style>
<link rel="preload" href="assets/fonts/inter-tight-normal-latin.woff2" as="font" type="font/woff2" crossorigin>
<link rel="preload" href="assets/fonts/playfair-display-italic-latin.woff2" as="font" type="font/woff2" crossorigin>
<link rel="preload" href="assets/fonts/inter-tight-normal-latin-ext.woff2" as="font" type="font/woff2" crossorigin>
<link rel="stylesheet" href="assets/fonts.css">
<link rel="stylesheet" href="assets/site.css">
</head>
<body>
<div class="scroll-bar" aria-hidden="true"></div>

<svg width="0" height="0" style="position:absolute" aria-hidden="true">
  <!-- Lucide icons (ISC), the same set the app uses -->
  {SPRITE}
</svg>

<nav class="top">
  <div class="wrap">
    <a class="brand" href="index.html"><svg class="mark"><use href="#wave"/></svg>MĒDU</a>
    <div class="links">
      {links}
    </div>
    <a class="btn primary" href="download.html"><svg><use href="#i-download"/></svg>Download</a>
    <a class="icon-btn" href="{GH}/medu" aria-label="MĒDU on GitHub" title="MĒDU on GitHub"><svg><use href="#i-github"/></svg></a>
    <button class="icon-btn" id="theme" aria-label="Switch light or dark"><svg><use href="#i-moon"/></svg></button>
  </div>
</nav>
{body}
<footer>
  <div class="wrap">
    <span class="brand"><svg class="mark" style="width:26px;height:26px"><use href="#wave"/></svg>MĒDU</span>
    <span>Made with love for Jellyfin. Not affiliated with the Jellyfin project. Icons by Lucide.</span>
    <nav>
      <a href="desktop.html">Desktop</a>
      <a href="android.html">Android</a>
      <a href="echo.html">Echo</a>
      <a href="party.html">Party</a>
      <a href="server.html">Server</a>
      <a href="download.html">Download</a>
      <a href="{GH}/medu/issues/new">Report a bug</a>
      <a href="{GH}/medu" class="gh"><svg><use href="#i-github"/></svg>GitHub</a>
    </nav>
  </div>
</footer>

<script src="assets/site.js"></script>
</body>
</html>
"""
    (SITE / file).write_text(html)
    print("wrote", file)


def feature(icon, title, text):
    return (f'<div class="feature reveal"><div class="ic"><svg><use href="#{icon}"/></svg></div>'
            f'<h3>{title}</h3><p>{text}</p></div>')


def card(href, icon, title, text, more):
    return (f'<a class="card reveal" href="{href}"><div class="feature" style="padding:0;border:0;background:none">'
            f'<div class="ic"><svg><use href="#{icon}"/></svg></div></div><h3>{title}</h3><p>{text}</p>'
            f'<span class="more">{more} <svg><use href="#i-arrow"/></svg></span></a>')


def item(icon, bold, text):
    return f'<li><svg><use href="#{icon}"/></svg><span><b>{bold}</b> {text}</span></li>'


def shot(file, alt, light, dark=None, eager=False, cls="shot", w=1800, h=1106, id_=None):
    dark = dark or light
    lazy = "" if eager else ' loading="lazy"'
    i = f' id="{id_}"' if id_ else ""
    return (f'<img{i} class="{cls} themed" width="{w}" height="{h}" alt="{alt}"{lazy} '
            f'data-light="assets/shots/{light}.webp" data-dark="assets/shots/{dark}.webp" src="assets/shots/{light}.webp">')


def phone(name, alt, style=""):
    st = f' style="{style}"' if style else ""
    return f'<img{st} width="540" height="1200" loading="lazy" alt="{alt}" src="assets/shots/{name}.webp">'


def next_links(prev, nxt):
    def a(x, label):
        if not x:
            return "<span></span>"
        return f'<a class="btn ghost" href="{x[0]}">{label}{x[1]}</a>'
    p = f'<a class="btn ghost" href="{prev[0]}">← {prev[1]}</a>' if prev else "<span></span>"
    n = f'<a class="btn ghost" href="{nxt[0]}">{nxt[1]} <svg><use href="#i-arrow"/></svg></a>' if nxt else "<span></span>"
    return f'<section style="padding:0 0 80px"><div class="wrap next">{p}{n}</div></section>'


def desk_tabs(target, names):
    tabs = []
    for i, (key, label) in enumerate(names):
        tabs.append(f'<button class="tab" role="tab" aria-selected="{"true" if i == 0 else "false"}" '
                    f'data-light="assets/shots/desktop-l-{key}.webp" data-dark="assets/shots/desktop-d-{key}.webp">{label}</button>')
    return f'<div class="tabs" role="tablist" aria-label="Screens" data-target="{target}">{"".join(tabs)}</div>'


ECHO_STAGE = """<div class="echo-stage" aria-label="Echo: a desktop streams its sound to a phone and another computer">
  <div class="device">
    <span class="label">Sending</span>
    <h3>Desk PC</h3>
    <div class="pill"><span class="dot"></span>Streaming to 2 devices<span class="meter"><i></i><i></i><i></i><i></i><i></i></span></div>
  </div>
  <div class="waves"><svg viewBox="0 0 64 34" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"><path d="M6 17h6l4-9 6 18 6-14 5 10 4-5h21"/></svg><small>direct · encrypted</small></div>
  <div class="listeners">
    <div class="device"><span class="label">Your phone</span><div class="pill"><span class="dot"></span>Echo from Desk PC<span class="ms">38 ms</span></div></div>
    <div class="device"><span class="label">Kitchen laptop</span><div class="pill"><span class="dot"></span>Echo from Desk PC<span class="ms">31 ms</span></div></div>
  </div>
</div>"""


def bugs_block():
    def b(repo, label):
        return f'<a class="btn ghost" href="{GH}/{repo}/issues/new"><svg><use href="#i-github"/></svg>{label}</a>'
    return f"""
<section class="bugs-sec">
  <div class="wrap">
    <div class="bugs reveal">
      <div>
        <span class="eyebrow"><svg><use href="#i-heart"/></svg>Help make it perfect</span>
        <h2 data-split>Found a bug? <em>Tell us.</em></h2>
        <p class="lede left">MĒDU is polished with a lot of care, and you can help keep it that way. If anything looks wrong, sounds wrong or just feels off, however small, please report it. Every report makes MĒDU better for everyone.</p>
        <ul class="list" style="margin-top:22px">
          <li><svg><use href="#i-check"/></svg><span><b>What you did,</b> and what you expected to happen.</span></li>
          <li><svg><use href="#i-check"/></svg><span><b>What happened instead.</b> A screenshot or a short recording helps a lot.</span></li>
          <li><svg><use href="#i-check"/></svg><span><b>Your device:</b> Linux, Windows, macOS or Android, and the app version.</span></li>
        </ul>
      </div>
      <div class="bug-btns">
        {b("medu", "Report a desktop bug")}
        {b("medu-android", "Report an Android bug")}
        {b("medu-server", "Report a server bug")}
      </div>
    </div>
  </div>
</section>
"""

exec(open(__file__.replace("build_site.py", "home_page.py")).read())

# ---------------------------------------------------------------- Desktop
page("desktop.html", "Desktop",
     "MĒDU for Linux, Windows and macOS: a native Jellyfin music player written in Rust, with gapless playback, a 10-band equaliser, a cover-coloured player window and offline downloads.",
     f"""
<header class="page-hero">
  <div class="aurora" aria-hidden="true"><i></i><i></i><i></i></div>
  <div class="wrap">
    <span class="eyebrow"><svg width="18" height="18"><use href="#i-monitor"/></svg>Desktop · for Jellyfin · Linux, Windows &amp; macOS</span>
    <h1 data-split>The Jellyfin music player <em>your desktop deserves.</em></h1>
    <p class="lede">Made only for Jellyfin, and built for big libraries. Written in Rust with a Slint interface, with no browser engine inside. It opens instantly, scrolls through tens of thousands of tracks without a stutter, and copes with a slow connection by buffering instead of breaking up.</p>
    <div class="cta"><a class="btn primary" href="download.html"><svg><use href="#i-download"/></svg>Download for desktop</a></div>
  </div>
</header>

<section style="padding-top:40px">
  <div class="wrap reveal">
    {desk_tabs("desk-shot", [("home", "Home"), ("albums", "Albums"), ("album", "Album")])}
    <div class="shot-frame tilt">{shot("", "MĒDU desktop: Home", "desktop-l-home", "desktop-d-home", eager=True, id_="desk-shot")}</div>
  </div>
</section>

<section class="band">
  <div class="wrap">
    <div class="head reveal">
      <span class="eyebrow">Sound</span>
      <h2 data-split>The music first. Always.</h2>
      <p>Playback is the part we were most careful with. Decoding happens on your machine, so what you hear is your file, as it was made.</p>
    </div>
    <div class="grid">
      {feature("i-lines", "Gapless, normalised", "Live albums and DJ mixes flow without a click between tracks, and loudness is evened out using the gain data Jellyfin already has.")}
      {feature("i-sliders", "10-band equaliser", "Presets or your own curve, with a preamp. FLAC, MP3, AAC, ALAC, Vorbis, WAV and AIFF are all decoded locally.")}
      {feature("i-cloud-off", "Offline when you need it", "Save tracks, albums and playlists to your computer and play them without an internet connection.")}
      {feature("i-radio", "Radio that keeps going", "Start a radio from any song, artist or search. It keeps finding music that fits, and follows you to your other devices. <a class='needs' href='server.html'><svg><use href='#i-server'/></svg>With MĒDU Server</a>")}
      {feature("i-timer", "Sleep timer", "Fall asleep to an album. The music stops when you asked it to, not three songs later.")}
      {feature("i-history", "A queue that remembers", "History, Now Playing and Next Up, restored exactly where you left them, even after a restart.")}
    </div>
  </div>
</section>

<section>
  <div class="wrap">
    <div class="head reveal">
      <span class="eyebrow">Resources</span>
      <h2 data-split>Light on <em>your computer.</em></h2>
      <p>No browser engine in the background, so the music doesn't cost you a fan spinning up or a gigabyte of memory.</p>
    </div>
    <div class="stats">
      <div class="stat reveal"><b>&lt;1%</b><span>of one CPU core while playing music</span></div>
      <div class="stat reveal"><b>~120 MB</b><span>of memory while playing, with a 25,000-song library</span></div>
    </div>
    <p class="reveal" style="color:var(--dim);font-size:14px;margin-top:22px">Measured on Linux with an Intel Core i5-8600K: MĒDU playing music after 16 hours open, sampled over a minute. Browsing lots of album covers raises memory for a while (up to about 400 MB in that session).</p>
  </div>
</section>

<section>
  <div class="wrap split">
    <div class="reveal">
      <span class="eyebrow">The player window</span>
      <h2 data-split>A little window that takes its colours from the cover.</h2>
      <p class="lede left">Press <kbd>Ctrl</kbd>+<kbd>P</kbd> and MĒDU folds into a compact player that floats above your work. Its background is painted from the album art, a calm neutral grey when there's none, and you can drag it from anywhere.</p>
      <ul class="list">
        {item("i-panel", "Adaptive sidebar art:", "the cover in the main window rolls away while the player window is open, and comes back when it closes. Or keep it always visible, or hidden.")}
        {item("i-disc", "A tray that stays out of the way:", "open the library, show the player, play, skip or like a song without opening a window.")}
        {item("i-volume", "Media keys everywhere:", "through MPRIS on Linux and the system media controls on Windows and macOS.")}
      </ul>
    </div>
    <div class="reveal" style="display:flex;justify-content:center">
      {shot("", "The player window, coloured from the cover", "desktop-l-mini", "desktop-d-mini", w=560, h=872, cls="shot").replace('class="shot themed"', 'class="shot themed" style="max-width:360px"')}
    </div>
  </div>
</section>

<section class="band">
  <div class="wrap">
    <div class="head reveal">
      <span class="eyebrow">Details</span>
      <h2 data-split>Small things, done properly.</h2>
    </div>
    <div class="grid">
      {feature("i-palette", "Yours to tune", "Auto, light or dark, and eleven accent colours, with a quiet grey by default.")}
      {feature("i-search", "Search that understands", "Search by name, or, with MĒDU Server, describe a vibe like “late night drive” and get songs that sound like it.")}
      {feature("i-list", "Sort it your way", "Albums, playlists and tracks by name, date added, play count or release date, and every page keeps its place when you go back.")}
      {feature("i-speaker", "MĒDU Echo", "Stream this computer's sound live to your phone or another computer. <a href='echo.html'>How it works →</a>")}
      {feature("i-cast", "MĒDU Party", "See and control every device you're playing on, and move the music between them. <a href='party.html'>More →</a>")}
      {feature("i-shield", "Your account, your music", "Signs in to your own Jellyfin as you. Your password is never saved, only the sign-in token Jellyfin hands back.")}
    </div>
    <div class="reveal" style="margin-top:56px">
      <h3 style="font-size:22px;margin-bottom:14px">Keys you already know</h3>
      <div class="keys" style="margin-top:0">
        <span><kbd>Space</kbd> / <kbd>K</kbd> play / pause</span>
        <span><kbd>J</kbd> <kbd>L</kbd> ±10 s</span>
        <span><kbd>←</kbd> <kbd>→</kbd> ±5 s</span>
        <span><kbd>↑</kbd> <kbd>↓</kbd> volume</span>
        <span><kbd>M</kbd> mute</span>
        <span><kbd>Shift</kbd>+<kbd>N</kbd> / <kbd>P</kbd> next / previous</span>
        <span><kbd>Ctrl</kbd>+<kbd>P</kbd> player window</span>
        <span><kbd>/</kbd> search</span>
      </div>
    </div>
  </div>
</section>
{next_links(("index.html", "Home"), ("android.html", "MĒDU for Android"))}
""")

# ---------------------------------------------------------------- Android
page("android.html", "Android",
     "MĒDU for Android: the same Jellyfin music player in your pocket, with background playback, offline downloads, a player coloured by the album art and MĒDU Echo.",
     f"""
<header class="page-hero">
  <div class="aurora" aria-hidden="true"><i></i><i></i><i></i></div>
  <div class="wrap split" style="align-items:center">
    <div>
      <span class="eyebrow"><svg width="18" height="18"><use href="#i-phone"/></svg>Android · for Jellyfin</span>
      <h1 data-split>Your Jellyfin music, <em>in your pocket.</em></h1>
      <p class="lede">Built with Kotlin, Jetpack Compose and Media3. It looks and feels like the desktop app, down to the colours, and it's made for the real world: patchy mobile data, a locked screen, and a pocket.</p>
      <div class="cta"><a class="btn primary" href="download.html"><svg><use href="#i-download"/></svg>Download the APK</a></div>
    </div>
    <div class="phones reveal">
      {phone("android-library", "Android: Library")}
      {phone("android-player", "Android: the full-screen player, coloured from the album art")}
      {phone("android-a1", "Android: Home")}
    </div>
  </div>
</header>

<section class="band">
  <div class="wrap">
    <div class="head reveal">
      <span class="eyebrow">Built for real life</span>
      <h2 data-split>Keeps playing when the signal doesn't.</h2>
      <p>A train tunnel, a lift, a weak café Wi-Fi. MĒDU reads ahead so the music doesn't stop just because the network did.</p>
    </div>
    <div class="grid">
      {feature("i-zap", "Three minutes ahead", "A read-ahead buffer and a 1 GB audio cache, so a dropped connection is something you never hear.")}
      {feature("i-cloud-off", "Offline downloads", "Keep the original files on your phone. Force Offline shows only what's downloaded, for flights and roaming.")}
      {feature("i-volume", "Plays in the background", "Notification, lock-screen and headset controls, like any music app should have.")}
      {feature("i-history", "A queue that remembers", "History, Now Playing and Next Up come back exactly as you left them.")}
      {feature("i-palette", "Painted by the cover", "The player and the mini player take their colours from the album art, and a calm grey when there's none.")}
      {feature("i-timer", "Sleep timer", "Plus shuffle, repeat, playlists, favourites, radios and similar tracks.")}
    </div>
  </div>
</section>

<section>
  <div class="wrap split">
    <div class="reveal">
      <span class="eyebrow">Works with everything else</span>
      <h2 data-split>Part of one MĒDU.</h2>
      <ul class="list">
        {item("i-cast", "MĒDU Party:", "pick up on your phone the song that's playing on your desk, at the same second, with the same queue. <a href='party.html'>More →</a>")}
        {item("i-speaker", "MĒDU Echo:", "hear your computer's sound on your phone, live, mixed over your music. <a href='echo.html'>More →</a>")}
        {item("i-sparkles", "Vibe search and taste:", "with MĒDU Server, describe a sound to find it, or tap a pill that describes what you're into. <a href='server.html'>More →</a>")}
      </ul>
    </div>
    <div class="phones reveal" style="justify-content:center">{phone("android-devices", "Android: the Devices sheet", "width:56%;transform:none")}</div>
  </div>
</section>
{next_links(("desktop.html", "Desktop"), ("echo.html", "MĒDU Echo"))}
""", og="assets/shots/android-player.webp")

# ---------------------------------------------------------------- Echo
page("echo.html", "MĒDU Echo",
     "MĒDU Echo streams whatever your computer is playing to your phone or another computer, live, over your home network, mixed over your music.",
     f"""
<header class="page-hero">
  <div class="aurora" aria-hidden="true"><i></i><i></i><i></i></div>
  <div class="wrap">
    <span class="eyebrow"><svg width="18" height="18"><use href="#i-speaker"/></svg>MĒDU Echo · for Jellyfin, with MĒDU Server</span>
    <h1 data-split>Your computer's sound, <em>wherever you are.</em></h1>
    <p class="lede">Echo sends whatever your computer is playing (a film, a match, a game, a video call) live to your phone or another computer in the house. It plays over the music that's already on, so nothing pauses and nothing needs pairing.</p>
  </div>
</header>

<section style="padding-top:40px">
  <div class="wrap reveal">{ECHO_STAGE}</div>
</section>

<section class="band">
  <div class="wrap">
    <div class="head reveal">
      <span class="eyebrow">Why it feels instant</span>
      <h2 data-split>Built for a delay you won't notice.</h2>
      <p>Most streaming adds a second or more of delay. Echo was designed from the first line for the opposite: sound that arrives as you see it happen.</p>
    </div>
    <div class="stats">
      <div class="stat reveal"><b>30–60 ms</b><span>design target from your computer to your phone's speaker, less than a phone call's delay</span></div>
      <div class="stat reveal"><b>5 ms</b><span>audio frames, so nothing waits to fill a big packet</span></div>
      <div class="stat reveal"><b>×2</b><span>every packet is sent twice, so a Wi-Fi hiccup costs nothing</span></div>
      <div class="stat reveal"><b>Lossless</b><span>by default on your home network, with compressed options for mobile data</span></div>
    </div>
    <div class="grid" style="margin-top:48px">
      {feature("i-zap", "Straight to the device", "Sound travels directly from your computer to each listener over your home network, not around the internet and back.")}
      {feature("i-lock", "Encrypted", "Every packet is encrypted with a fresh key for each stream. Only your own signed-in devices can listen.")}
      {feature("i-lines", "Adapts to your Wi-Fi", "A small buffer grows only when packets actually arrive late, and shrinks back when the network calms down.")}
    </div>
  </div>
</section>

<section>
  <div class="wrap split">
    <div class="reveal">
      <span class="eyebrow">How you use it</span>
      <h2 data-split>One click to start. Nothing to set up.</h2>
      <ol class="steps" style="margin-top:28px">
        <li><span><b>Press Stream sound</b> next to the devices button in the desktop app, or <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>L</kbd>.</span></li>
        <li><span><b>Pick who hears it:</b> your phone, another computer, or all your devices at once.</span></li>
        <li><span><b>Choose what to send:</b> everything, everything except MĒDU's own music, or just one app.</span></li>
        <li><span><b>That's it.</b> Your phone starts playing on its own and shows who it's hearing and the delay, with its own volume and a Leave button.</span></li>
      </ol>
    </div>
    <div class="reveal">
      <div class="callout">
        <h3>Your music keeps playing</h3>
        <p>Echo plays on its own channel, mixed over whatever your phone is already playing. Your music isn't paused, lowered or touched, and Echo has its own volume.</p>
      </div>
      <div class="callout" style="margin-top:18px">
        <h3>You decide who can start it</h3>
        <p>Each device chooses: play Echo automatically, ask first, or never. Pick lowest delay, balanced, or smooth for weak Wi-Fi.</p>
      </div>
    </div>
  </div>
</section>

<section class="band">
  <div class="wrap">
    <div class="head reveal">
      <span class="eyebrow">Where it works</span>
      <h2 data-split>Send from Linux. Listen on everything.</h2>
    </div>
    <div class="table-wrap reveal">
      <table class="table">
        <tr><th></th><th>Send its sound</th><th>Listen</th></tr>
        <tr><td>Linux desktop</td><td><b>Yes</b> (needs PipeWire, standard on modern distributions)</td><td><b>Yes</b></td></tr>
        <tr><td>Windows desktop</td><td>Coming soon</td><td><b>Yes</b></td></tr>
        <tr><td>macOS desktop</td><td>Not yet</td><td><b>Yes</b></td></tr>
        <tr><td>Android</td><td>Not yet</td><td><b>Yes</b>, with an option to save mobile data</td></tr>
      </table>
    </div>
    <details class="faq reveal"><summary>Do I need MĒDU Server?</summary><p>Yes. Your devices find each other through MĒDU Server, which also relays the sound when a direct path isn't possible (with a bit more delay). The sound itself goes device to device whenever it can.</p></details>
    <details class="faq reveal"><summary>Can I use Bluetooth headphones?</summary><p>Yes, but Bluetooth adds its own delay on top of Echo's, and the app tells you when it does.</p></details>
    <details class="faq reveal"><summary>Does it use the microphone?</summary><p>No. Echo only sends what your computer is playing. There is no microphone source.</p></details>
    <details class="faq reveal"><summary>How much data does it use?</summary><p>Lossless is about 3 Mbit/s per listener on your home network. On mobile data, a phone can ask for compressed audio instead.</p></details>
  </div>
</section>
{next_links(("android.html", "Android"), ("party.html", "MĒDU Party"))}
""")

# ---------------------------------------------------------------- Party
page("party.html", "MĒDU Party",
     "MĒDU Party shows every device you're signed in on, lets you control any of them from any other, and moves the music to the device in your hand.",
     f"""
<header class="page-hero">
  <div class="aurora" aria-hidden="true"><i></i><i></i><i></i></div>
  <div class="wrap split" style="align-items:center">
    <div>
      <span class="eyebrow"><svg width="18" height="18"><use href="#i-cast"/></svg>MĒDU Party · for Jellyfin, with MĒDU Server</span>
      <h1 data-split>Start on the desk. <em>Finish on the phone.</em></h1>
      <p class="lede">Every device you're signed in on shows up in one list. Control any of them from any other, or bring what's playing to the device in your hand, same song, same second, same queue.</p>
    </div>
    <div class="phones reveal" style="justify-content:center">{phone("android-devices", "Android: the Devices sheet, with a desktop and the phone", "width:60%;transform:none")}</div>
  </div>
</header>

<section class="band">
  <div class="wrap">
    <div class="grid">
      {feature("i-cast", "Continue here", "Your laptop went to sleep mid-album? Tap it in the list and the track, queue and position pick up on the device you're holding.")}
      {feature("i-phone", "A remote for everything", "Play, pause, skip, seek and change the volume on any of your devices from any other, including the web dashboard.")}
      {feature("i-volume", "One device at a time", "When one device starts playing, your others pause, so the kitchen and the study never fight.")}
      {feature("i-history", "Remembers offline devices", "A device that's switched off still shows what it last played, ready to continue anywhere.")}
      {feature("i-list", "Send songs anywhere", "Play a song next or add it to the end of the queue on another device, without walking over to it.")}
      {feature("i-shield", "Built on Jellyfin", "Party uses Jellyfin's own session control, so play counts and history stay right on your server.")}
    </div>
  </div>
</section>

<section>
  <div class="wrap split">
    <div class="reveal">
      <h2 style="font-size:clamp(26px,3.4vw,38px)">Yours to control.</h2>
      <p class="lede left">Every device has a name you choose and a switch for whether others may control it. Party runs through <a href='server.html'>MĒDU Server</a>, which keeps track of your devices; one-device-at-a-time can be turned off there if you'd rather play in several rooms at once.</p>
    </div>
    <div class="callout reveal">
      <h3>Echo, too</h3>
      <p>The same device list is where you start <a href="echo.html">MĒDU Echo</a>: stream your computer's sound to any of them, live.</p>
    </div>
  </div>
</section>
{next_links(("echo.html", "MĒDU Echo"), ("server.html", "MĒDU Server"))}
""", og="assets/shots/android-devices.webp")

# ---------------------------------------------------------------- Server
page("server.html", "MĒDU Server",
     "MĒDU Server is an optional, self-hosted gateway in front of Jellyfin: vibe search, neural Instant Mix, endless radio, taste that learns, and the hub for MĒDU Party and Echo.",
     f"""
<header class="page-hero">
  <div class="aurora" aria-hidden="true"><i></i><i></i><i></i></div>
  <div class="wrap">
    <span class="eyebrow"><svg width="18" height="18"><use href="#i-server"/></svg>MĒDU Server · for Jellyfin · optional</span>
    <h1 data-split>Discovery for your <em>Jellyfin library.</em></h1>
    <p class="lede"><b style="color:var(--text)">Optional.</b> MĒDU plays your Jellyfin library without it. Add it for rich suggestions, radio, MĒDU Echo and MĒDU Party. It's a gateway that sits in front of your Jellyfin server. Point any MĒDU app at it, sign in with your usual Jellyfin account, and your library starts to understand what you like. It all runs on your own hardware.</p>
    <div class="cta">
      <a class="btn primary" href="#setup"><svg><use href="#i-terminal"/></svg>Set it up</a>
      <a class="btn ghost" href="{GH}/medu-server"><svg><use href="#i-github"/></svg>Source &amp; docs</a>
    </div>
  </div>
</header>

<section style="padding-top:24px">
  <div class="wrap">
    <div class="head reveal">
      <span class="eyebrow">How it connects</span>
      <h2 data-split>One address, <em>in front of Jellyfin.</em></h2>
      <p>Your apps sign in to MĒDU Server instead of Jellyfin, with the same account. It answers what it makes better and hands everything else to Jellyfin untouched.</p>
    </div>
    {SERVER_MAP}
  </div>
</section>

<section class="band">
  <div class="wrap">
    <div class="head reveal">
      <span class="eyebrow">What goes where</span>
      <h2 data-split>Three parts, <em>one job each.</em></h2>
    </div>
    {SERVER_LANES}
  </div>
</section>

<section>
  <div class="wrap">
    <div class="head reveal">
      <span class="eyebrow">What it adds</span>
      <h2 data-split>Your library, but it gets you.</h2>
      <p>Jellyfin is brilliant at keeping your music. MĒDU Server is about finding the right song in it.</p>
    </div>
    <div class="grid plain">
      {feature("i-search", "Vibe search", "Describe a sound, like “warm acoustic music for a quiet evening”, and get songs that sound like it. Steer it with “more piano” or “less vocals”. Weak matches are dropped, and songs you love rise to the top.")}
      {feature("i-sparkles", "Taste, in words", "MĒDU describes what you're into (“relaxed jazz”, “indie”, an artist) from your favourites, plays, likes and recent listening. Tap one and it plays.")}
      {feature("i-lines", "Smart Instant Mix", "Similar tracks from a neural model that listened to your music, then a local acoustic analysis, then Jellyfin's own mix as a last resort. Works for other Jellyfin apps too.")}
      {feature("i-radio", "Radio that never loops", "Radio sessions remember what they've already played, so a station keeps moving forward instead of circling back.")}
      {feature("i-heart", "Learns as you listen", "Suggestions grow from favourites, likes, what you queue and what you play. Skips count for a while; a dislike means never.")}
      {feature("i-history", "Follows you everywhere", "Your radios and your recently played and updated playlists stay in step across every device.")}
      {feature("i-cast", "The hub for MĒDU Party", "Knows every device you're on, remembers the ones that are off, moves playback between them in one step, and keeps one playing at a time.")}
      {feature("i-speaker", "The hub for MĒDU Echo", "Introduces your devices to each other so they can stream directly, and relays the sound when a direct path isn't possible.")}
      {feature("i-globe", "A dashboard in your browser", "Search, taste, radio previews and your devices at <code>/backend/</code>. Admins also get server status and analysis controls, and every endpoint is documented at <code>/backend/docs</code>.")}
    </div>
  </div>
</section>

<section>
  <div class="wrap">
    <div class="head reveal">
      <span class="eyebrow"><svg width="18" height="18"><use href="#i-globe"/></svg>The dashboard</span>
      <h2 data-split>Everything, in your browser.</h2>
      <p>Open <code>/backend/</code> on your server and sign in with your Jellyfin account. Nothing to install.</p>
    </div>
    <div class="split dash-row">
      <div class="reveal">
        <span class="eyebrow">Discover</span>
        <h3 class="dash-h">Describe it. Hear it.</h3>
        <p>Type a feeling, like “playful chiptune adventure”, and get songs from your own library that sound like it. Shape the sound with more or less of anything, start a radio from it, or save it as a playlist.</p>
        <ul class="list">
          {item("i-sparkles", "You're into:", "your taste in a few words. Tap one and it plays.")}
          {item("i-radio", "Mix for me:", "a fresh mix from what you've been playing.")}
        </ul>
      </div>
      <div class="tilt reveal">{shot("", "MĒDU Server dashboard: Discover, with a vibe search", "server-l-discover", "server-d-discover", w=1800, h=1438)}</div>
    </div>
    <div class="split rev dash-row">
      <div class="tilt reveal">{shot("", "MĒDU Server dashboard: your devices and what each is playing", "server-l-devices", "server-d-devices", w=1800, h=1438)}</div>
      <div class="reveal">
        <span class="eyebrow">Devices</span>
        <h3 class="dash-h">Every device, one place.</h3>
        <p>See what your desktop and your phone are playing right now. Pause, skip, or move the music to the device in your hand. A device that's switched off still shows what it last played, ready to continue.</p>
      </div>
    </div>
    <div class="split dash-row">
      <div class="reveal">
        <span class="eyebrow">Status · for admins</span>
        <h3 class="dash-h">Know what your server is doing.</h3>
        <p>Songs in the catalogue, how much has been analysed, and what's ready for vibe search, all live. A chart shows songs added and analysed over the last day, and a list explains any file that couldn't be read.</p>
        <ul class="list">
          {item("i-server", "One-click controls:", "sync the catalogue, analyse local files, or run AudioMuse.")}
        </ul>
      </div>
      <div class="tilt reveal">{shot("", "MĒDU Server dashboard: server status and analysis progress", "server-l-status", "server-d-status", w=1800, h=1438)}</div>
    </div>
    <div class="split rev dash-row">
      <div class="tilt reveal">{shot("", "MĒDU Server dashboard: your listening data", "server-l-data", "server-d-data", w=1800, h=1438)}</div>
      <div class="reveal">
        <span class="eyebrow">Your data</span>
        <h3 class="dash-h">Yours to see, yours to delete.</h3>
        <p>Your likes, history and radio sessions belong only to your account. Delete them all in one step, and Jellyfin's own history stays untouched.</p>
      </div>
    </div>
  </div>
</section>

<section>
  <div class="wrap split" style="align-items:start">
    <div class="reveal">
      <span class="eyebrow">Private by design</span>
      <h2 data-split>Your account. Your rules. Your network.</h2>
      <p class="lede left">Every request runs as the person who signed in, with their Jellyfin permissions. There is no shared admin account deciding what anyone can see.</p>
    </div>
    <ul class="list reveal" style="margin-top:0">
      {item("i-shield", "Signed in as you:", "favourites, history and library permissions stay with your own Jellyfin user. Other people's libraries are never mixed in.")}
      {item("i-lock", "Passwords are never stored.", "The dashboard keeps only a session token, and only until you close the tab.")}
      {item("i-cloud-off", "Nothing leaves your network.", "The neural analysis runs on your own machine through AudioMuse-AI. Your music files are read-only and never modified.")}
      {item("i-history", "Your history is yours to delete,", "in one step, without touching Jellyfin's own history.")}
    </ul>
  </div>
</section>

<section class="band" id="setup">
  <div class="wrap">
    <div class="head reveal">
      <span class="eyebrow">Setup</span>
      <h2 data-split>Up in a few minutes with Docker.</h2>
      <p>Already have Jellyfin? You're most of the way there.</p>
    </div>
    <div class="split" style="align-items:start">
      <ol class="steps reveal">
        <li><span><b>Tell it where Jellyfin is.</b> Copy <code>.env.example</code> to <code>.env</code> and set <code>JELLYFIN_URL</code>.</span></li>
        <li><span><b>Start it</b> with Docker Compose, or with Python 3.11+ if you prefer.</span></li>
        <li><span><b>Point your apps at it.</b> In MĒDU, sign in to <code>http://your-server:8097</code> with your usual Jellyfin account.</span></li>
        <li><span><b>Add the brains (optional).</b> Run AudioMuse-AI next to it for neural similarity and vibe search, with an optional NVIDIA GPU worker.</span></li>
      </ol>
      <pre class="reveal"><span class="c"># .env</span>
JELLYFIN_URL=http://jellyfin:8096

<span class="c"># start the gateway</span>
docker compose up --build -d

<span class="c"># optional: neural analysis and vibe search</span>
docker compose -f compose.yaml \\
  -f compose.audiomuse.yaml up -d

<span class="c"># check the setup without printing secrets</span>
python -m medu_server doctor --live</pre>
    </div>
    <div class="table-wrap reveal" style="margin-top:56px">
      <table class="table">
        <tr><th>You need</th><th>For</th></tr>
        <tr><td>Jellyfin</td><td><b>Everything.</b> MĒDU Server sits in front of it and passes everything else through unchanged.</td></tr>
        <tr><td>Docker or Python 3.11+</td><td>Running the server itself. It's one process.</td></tr>
        <tr><td>AudioMuse-AI <span class="muted">(optional)</span></td><td><b>Vibe search and neural mixes.</b> A GPU with 8 GB is recommended; it also runs on CPU.</td></tr>
        <tr><td>FFmpeg + a read-only music mount <span class="muted">(optional)</span></td><td>A lightweight local acoustic analysis, for similar tracks without AudioMuse.</td></tr>
      </table>
    </div>
  </div>
</section>

<section>
  <div class="wrap" style="max-width:820px">
    <div class="head reveal"><h2 style="font-size:clamp(26px,3.4vw,38px)">Questions</h2></div>
    <details class="faq reveal"><summary>Do I need MĒDU Server to use MĒDU?</summary><p>No, it's optional. The desktop and Android apps play straight from Jellyfin. Add the server for rich suggestions (vibe search, taste, smart mixes), radio, MĒDU Echo and MĒDU Party.</p></details>
    <details class="faq reveal"><summary>Does it change my Jellyfin server?</summary><p>No. It's a gateway in front of Jellyfin. It answers the requests it improves, such as Instant Mix and suggestions, and passes everything else through as it is.</p></details>
    <details class="faq reveal"><summary>Can other Jellyfin apps use it?</summary><p>Yes. Point any Jellyfin client at it and its Instant Mix gets the smarter mixes. The MĒDU apps get everything else too.</p></details>
    <details class="faq reveal"><summary>Is my music or listening sent anywhere?</summary><p>No. The server, the analysis and your listening history all stay on your own machines.</p></details>
  </div>
</section>
{next_links(("party.html", "MĒDU Party"), ("download.html", "Download"))}
""", og="assets/shots/server-l-discover.webp")

# ---------------------------------------------------------------- Download
def dl(title, text, small, files, repo, notes, icon="i-download"):
    """A download card: the first file is the main button, the rest are smaller choices."""
    btns = "".join(f'<a class="btn {"primary" if i == 0 else "ghost"}" href="{href}"><svg><use href="#{icon if i == 0 else "i-download"}"/></svg>{label}</a>'
                   for i, (label, href) in enumerate(files))
    return (f'<div class="feature reveal"><h3>{title}</h3><p>{text}</p><small>{small}</small>'
            f'<div class="dl-btns">{btns}</div>'
            f'<p class="dl-more"><a href="{notes}">Release notes</a> · <a href="{GH}/{repo}"><svg><use href="#i-github"/></svg>Code</a></p></div>')


def rel(repo, version, file):
    return f"{GH}/{repo}/releases/download/v{version}/{file}"


D, A, S = DESKTOP_VERSION, ANDROID_VERSION, SERVER_VERSION


page("download.html", "Download",
     "Download MĒDU for Linux, Windows, macOS and Android, and MĒDU Server for Docker. Bring your own Jellyfin server.",
     f"""
<header class="page-hero">
  <div class="aurora" aria-hidden="true"><i></i><i></i><i></i></div>
  <div class="wrap">
    <span class="eyebrow"><svg width="18" height="18"><use href="#i-download"/></svg>Download</span>
    <h1 data-split>Get MĒDU <em>for Jellyfin.</em></h1>
    <p class="lede">Bring your own Jellyfin server. MĒDU plays what's already on it, beautifully.</p>
  </div>
</header>

<section style="padding-top:32px">
  <div class="wrap">
    <div class="dl">
      {dl("Linux", "Native build with a tray icon, media keys and desktop integration. <code>Flatpak</code> runs on any distro, <code>.deb</code> on Ubuntu and Debian, <code>.rpm</code> on Fedora and openSUSE, and <code>Snap</code> wherever snaps work.", f"Version {D} · Wayland or X11 · PipeWire or ALSA",
          [("Flatpak", rel("medu", D, f"medu-{D}-x86_64.flatpak")), (".deb", rel("medu", D, f"medu_{D}-1_amd64.deb")), (".rpm", rel("medu", D, f"medu-{D}-1.x86_64.rpm")),
           ("Snap", rel("medu", D, f"medu-{D}-amd64.snap")), (".tar.gz", rel("medu", D, f"medu-{D}-linux-x86_64.tar.gz"))],
          "medu", f"{GH}/medu/releases/tag/v{D}")}
      {dl("Windows", "A single portable <code>.exe</code> with media keys through the system media controls.", f"Version {D} · Windows 10 or 11 · no installer",
          [("Download", rel("medu", D, f"medu-{D}-windows-x86_64.exe"))], "medu", f"{GH}/medu/releases/tag/v{D}")}
      {dl("macOS", "A native app for your Mac, with media keys through the system's Now Playing controls.", f"Version {D} · macOS 11+ · Apple Silicon and Intel",
          [("Download", rel("medu", D, f"medu-{D}-macos-universal.zip"))], "medu", f"{GH}/medu/releases/tag/v{D}")}
      {dl("Android", "Install the APK directly. Background playback, downloads and Echo included.", f"Version {A} · Android 8.0+",
          [("Download APK", rel("medu-android", A, f"medu-android-{A}.apk"))], "medu-android", f"{GH}/medu-android/releases/tag/v{A}")}
      {dl("MĒDU Server", "Optional. Adds rich suggestions, radio, MĒDU Echo and MĒDU Party. Docker image <code>ghcr.io/craftpip/medu-server</code>, or Python 3.11+.", f"Version {S} · Docker · Python",
          [("Setup guide", "server.html#setup")], "medu-server", f"{GH}/medu-server/releases/tag/v{S}", icon="i-server")}
    </div>
  </div>
</section>

{bugs_block()}
<section class="band">
  <div class="wrap" style="max-width:820px">
    <div class="head reveal"><h2 style="font-size:clamp(26px,3.4vw,38px)">Before you start</h2></div>
    <details class="faq reveal"><summary>What do I need?</summary><p>A Jellyfin server with your music on it, and an account on that server. Sign in to MĒDU with the same address, username and password you use for Jellyfin.</p></details>
    <details class="faq reveal"><summary>Is there a version for iPhone?</summary><p>Not yet. MĒDU runs on Linux, Windows, macOS and Android today.</p></details>
    <details class="faq reveal"><summary>Should I install MĒDU Server too?</summary><p>It's optional. Install it if you want rich suggestions, radio, MĒDU Echo or MĒDU Party. Install it once on the machine that runs Jellyfin (or next to it), then sign in to the server's address instead of Jellyfin's. <a href="server.html">Read more →</a></p></details>
  </div>
</section>
""")
