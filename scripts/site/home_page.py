# Home page (exec'd by build_site.py, which provides page(), shot(), phone(), feature(), card(), item()).

ECHO_STAGE = """<div class="echo-stage" aria-label="Echo: a desktop streams its sound to a phone and another computer">
  <div class="device">
    <span class="label">Sending</span>
    <h3>Desk PC</h3>
    <div class="pill"><span class="dot"></span>Streaming to 2 devices<span class="meter"><i></i><i></i><i></i><i></i><i></i></span></div>
  </div>
  <div class="waves">
    <svg viewBox="0 0 120 40" style="width:120px;height:40px;overflow:visible" aria-hidden="true">
      <path id="beam" d="M4 20 C 40 -4, 80 44, 116 20" fill="none" stroke="currentColor" stroke-opacity=".35" stroke-width="1.5" stroke-dasharray="3 7"><animate attributeName="stroke-dashoffset" from="0" to="-20" dur="1s" repeatCount="indefinite"/></path>
      <circle r="3.2" fill="currentColor"><animateMotion dur="1.1s" repeatCount="indefinite"><mpath href="#beam"/></animateMotion></circle>
      <circle r="3.2" fill="currentColor"><animateMotion dur="1.1s" begin=".37s" repeatCount="indefinite"><mpath href="#beam"/></animateMotion></circle>
      <circle r="3.2" fill="currentColor"><animateMotion dur="1.1s" begin=".74s" repeatCount="indefinite"><mpath href="#beam"/></animateMotion></circle>
    </svg>
    <small>direct · encrypted</small>
  </div>
  <div class="listeners">
    <div class="device"><span class="label">Your phone</span><div class="pill"><span class="dot"></span>Echo from Desk PC<span class="ms">38 ms</span></div></div>
    <div class="device"><span class="label">Kitchen laptop</span><div class="pill"><span class="dot"></span>Echo from Desk PC<span class="ms">31 ms</span></div></div>
  </div>
</div>"""

AURORA = '<div class="aurora" aria-hidden="true"><i></i><i></i><i></i></div>'


def gpanel(n, title, text, light, dark):
    return (f'<div class="panel">{shot("", title, light, dark)}'
            f'<div class="cap"><b>{n}</b><span><strong style="color:var(--text)">{title}.</strong> {text}</span></div></div>')


page("index.html", "Home",
     "MĒDU is a native Jellyfin music player for Linux, Windows, macOS and Android, made with love. Live sound sharing with MĒDU Echo, device hand-off with Party, and an optional server for vibe search and smart radio.",
     f"""
<header class="hero" id="top">
  {AURORA}
  <canvas class="hero-wave" aria-hidden="true"></canvas>
  <div class="shade" aria-hidden="true"></div>
  <div class="wrap">
    <img class="hero-logo themed reveal in" src="assets/logo-on-dark.svg" data-dark="assets/logo-on-dark.svg" data-light="assets/logo-on-light.svg" width="220" height="220" alt="MĒDU logo">
    <span class="eyebrow reveal in">Made with love, only for Jellyfin</span>
    <h1 data-split>The one Jellyfin music player <em>to rule all your devices.</em></h1>
    <p class="lede reveal" style="--d:500">MĒDU is a music player made only for Jellyfin: a native player for the music on your own Jellyfin server, on Linux, Windows, macOS and Android. Made with love, and polished until there was nothing left to polish. We think it's the best Jellyfin music player there is, and we'd love you to hear why.</p>
    <div class="cta reveal" style="--d:700">
      <a class="btn primary" href="download.html"><svg><use href="#i-download"/></svg>Download MĒDU</a>
      <a class="btn ghost" href="#meet">See it move <svg><use href="#i-arrow"/></svg></a>
    </div>
    <p class="now-colour reveal" style="--d:900"><i></i>Lit by cover colours, like the app: <span id="swatch-name">amber · coral · violet</span></p>
  </div>
  <div class="scroll-cue" aria-hidden="true"></div>
</header>

<section class="pin reveal-scene" id="meet" style="padding:0">
  <div class="sticky">
    <div class="intro"><span class="eyebrow">Meet MĒDU</span><h2 style="margin:10px 0 0">Look closer.</h2></div>
    <div class="stage3d">
      {shot("", "MĒDU on the desktop: Home with For you, Recently Played Playlists and the queue", "desktop-l-home", "desktop-d-home", eager=True, cls="screen")}
      {shot("", "The separate player window, coloured from the cover", "desktop-l-mini", "desktop-d-mini", cls="float-mini", w=560, h=872)}
      <img class="float-phone" width="540" height="1200" alt="MĒDU for Android, the full player" src="assets/shots/android-player.webp">
    </div>
    <div class="captions" data-captions=".2,.42,.58,.8">
      <p>Native. Written in Rust. No browser inside.</p>
      <p>A player window, painted by your covers.</p>
      <p>And the same player, in your pocket.</p>
      <p>One MĒDU. <em>Every screen you own.</em></p>
    </div>
  </div>
</section>

<div class="marquee" aria-hidden="true">
  <div class="row"><span>Gapless</span><span><em>Lossless</em></span><span>10-band EQ</span><span>Offline</span><span><em>Vibe search</em></span><span>Echo</span><span>Party</span><span>Gapless</span><span><em>Lossless</em></span><span>10-band EQ</span></div><br>
  <div class="row rev"><span>Linux</span><span>Windows</span><span>macOS</span><span>Android</span><span>Your server</span><span>Your files</span><span>Linux</span><span>Windows</span><span>Android</span></div>
</div>

<section class="pin scrub-scene" style="padding:0">
  <div class="sticky">
    <div class="wrap">
      <p class="scrub" data-hl="care|music.|love.">We didn't build MĒDU to tick boxes. We built it because a library you've spent years collecting deserves a player that treats every song with care. Fast on a huge library. Calm to look at. Never in the way of the music. Made, start to finish, with love.</p>
    </div>
  </div>
</section>

<section class="pin hgallery" style="padding:0">
  <div class="sticky">
    <div class="track">
      <div class="panel text">
        <span class="eyebrow">The desktop app</span>
        <h2>Take the <em>tour.</em></h2>
        <p class="lede left">Keep scrolling. Every screen is the real app, with a real library.</p>
      </div>
      {gpanel("01", "Home", "For you, your radios, recently played and new music, all at a glance.", "desktop-d-home", "desktop-d-home")}
      {gpanel("02", "Albums", "Thousands of covers that scroll like butter, sorted however you like.", "desktop-d-albums", "desktop-d-albums")}
      {gpanel("03", "Album", "Every track, every detail, and the queue right beside it.", "desktop-d-album", "desktop-d-album")}
      {gpanel("04", "In the light", "Every screen in light too, with eleven accent colours to make it yours.", "desktop-l-home", "desktop-l-home")}
      <div class="panel" style="width:min(70vw,760px)"><div class="phones">{phone("android-library", "Android: Library")}{phone("android-player", "Android: full player")}{phone("android-a1", "Android: Home")}</div>
        <div class="cap"><b>05</b><span><strong style="color:var(--text)">Android.</strong> The same player, the same care, in your pocket.</span></div></div>
    </div>
    <div class="progress"><i></i></div>
  </div>
</section>

<section>
  <div class="wrap">
    <div class="head reveal"><span class="eyebrow">Sound first</span><h2 data-split>The music, <em>as it was made.</em></h2>
      <p>Decoding happens on your machine, so what you hear is your file, untouched. Then everything around it is tuned to keep it that way.</p></div>
    <div class="stats">
      <div class="stat reveal"><b data-count="10">0</b><span>bands of equaliser, with presets, your own curve and a preamp</span></div>
      <div class="stat reveal"><b data-count="0" data-from="100">100</b><span>browser engines inside. MĒDU is native, written in Rust</span></div>
      <div class="stat reveal"><b data-count="3" data-suffix=" min">0</b><span>of music read ahead on Android, so a tunnel never stops a song</span></div>
      <div class="stat reveal"><b data-count="7">0</b><span>formats decoded locally: FLAC, ALAC, MP3, AAC, Vorbis, WAV, AIFF</span></div>
    </div>
    <div class="grid" style="margin-top:16px">
      {feature("i-lines", "Gapless and normalised", "Live albums flow without a click between tracks, and loud songs are evened out with Jellyfin's own gain data.")}
      {feature("i-cloud-off", "Offline, properly", "Save music to your device and play it without an internet connection.")}
      {feature("i-radio", "Radio that keeps going", "Start a radio from any song, artist or search, and it keeps finding music that fits. <a class='needs' href='server.html'><svg><use href='#i-server'/></svg>With MĒDU Server</a>")}
    </div>
  </div>
</section>

<section class="painted">
  <div class="wrap split">
    <div style="display:flex;justify-content:center"><div class="phone-frame"><img width="540" height="1200" loading="lazy" alt="The Android player, coloured from the album art" src="assets/shots/android-player.webp"></div></div>
    <div>
      <span class="eyebrow">Painted by the cover</span>
      <h2 data-split>Every album <em>brings its own colours.</em></h2>
      <p class="lede left reveal">The full player, the mini player and the desktop player window all take their colours from the album art as it changes. No art? A calm neutral grey, never the last song's leftovers.</p>
    </div>
  </div>
</section>

<section class="echo-scene">
  <div class="wrap">
    <div class="head" style="max-width:none">
    <span class="eyebrow"><svg><use href="#i-speaker"/></svg>MĒDU Echo · with MĒDU Server</span>
    <h2 data-split>Your computer's sound.<br><em>On your phone. Live.</em></h2>
    </div>
    <div class="split" style="align-items:center">
      <div>
        <p class="lede left reveal">Watching a film or a match on the desktop and need to step out? Echo streams whatever the computer is playing straight to your phone, mixed over your music. Nothing pauses. Nothing to pair.</p>
        <div class="big-ms reveal" style="margin-top:36px">&lt;<span data-count="60" data-from="999">999</span><small>ms</small></div>
        <p class="muted reveal" style="margin:10px 0 28px">designed for under 60 ms from your computer to your phone's speaker, less than the delay of a phone call</p>
        <a class="btn ghost reveal" href="echo.html">How Echo works <svg><use href="#i-arrow"/></svg></a>
      </div>
      <div class="reveal" style="align-self:end">
        <div class="callout"><h3>Your music keeps playing</h3><p>Echo plays on its own channel over whatever your phone is already playing. Nothing is paused, lowered or touched, and Echo has its own volume.</p></div>
      </div>
    </div>
    <div class="reveal" style="margin-top:72px">{ECHO_STAGE}</div>
  </div>
</section>

<section class="pin party-scene band" style="padding:0">
  <div class="sticky">
    <div style="position:absolute;top:11svh;left:0;right:0;text-align:center;z-index:3">
      <span class="eyebrow"><svg><use href="#i-cast"/></svg>MĒDU Party · with MĒDU Server</span>
      <h2 style="margin:8px 0 0;font-size:clamp(32px,5vw,64px)">Start on the desk. <em>Finish on the phone.</em></h2>
    </div>
    <div class="party-board" style="margin-top:12svh">
      {shot("", "MĒDU on the desktop", "desktop-d-home", "desktop-d-home", cls="desk shot")}
      <img class="handset" width="540" height="1200" loading="lazy" alt="MĒDU on Android" src="assets/shots/android-player.webp">
      <div class="song-card">
        <div class="art"><svg><use href="#i-play"/></svg></div>
        <div><span class="where" data-swap=".62" data-before="Playing on Desk PC" data-after="Continued on your phone">Playing on Desk PC</span><b>Same song. Same second.</b><span>Same queue, on the device in your hand.</span></div>
      </div>
    </div>
  </div>
</section>

<section>
  <div class="wrap">
    <div class="head center">
      <span class="eyebrow reveal"><svg><use href="#i-server"/></svg>MĒDU Server · optional</span>
      <h2 data-split>Describe a feeling. <em>Hear it.</em></h2>
      <p class="reveal">MĒDU plays your Jellyfin library on its own. Add the optional MĒDU Server for rich suggestions, radio, MĒDU Echo and MĒDU Party. With it, your own library learns to understand sound. Search by vibe, steer it, and let MĒDU learn what you love, privately, on your own hardware.</p>
    </div>
    <div class="reveal" style="max-width:860px;margin:0 auto">
      <div class="vibe-box"><svg><use href="#i-search"/></svg><span id="vibe-text" data-queries="warm acoustic music for a quiet evening|late night drive through the city|rainy sunday, slow and soft"></span><span class="caret"></span></div>
      <div class="chips" id="vibe-chips"><span class="chip more">+ more piano</span><span class="chip less">− less vocals</span><span class="chip taste">✦ your taste: relaxed jazz</span></div>
    </div>
    <div class="tilt reveal" style="margin-top:64px">{shot("", "MĒDU Server dashboard: vibe search and taste pills", "server-l-discover", "server-d-discover", w=1800, h=1438)}</div>
    <div class="grid" style="margin-top:40px">
      {feature("i-sparkles", "Smart Instant Mix", "Similar songs from a neural model that actually listened to your music, with sensible fallbacks.")}
      {feature("i-radio", "Radio that never loops", "Stations remember what they've played and keep moving forward.")}
      {feature("i-shield", "Yours alone", "Runs on your hardware, signed in as you. Nothing leaves your network.")}
    </div>
    
    <div class="needs-table reveal">
      <div><b>Works with plain Jellyfin</b><span>Playing your library · gapless and normalised · equaliser · offline downloads · playlists and favourites · the player window · themes</span></div>
      <div class="hot"><b>Add MĒDU Server for</b><span>Rich suggestions and vibe search · radio · MĒDU Echo · MĒDU Party</span></div>
    </div>
    <div class="cta reveal" style="margin-top:48px"><a class="btn ghost" href="server.html">Explore MĒDU Server <svg><use href="#i-arrow"/></svg></a></div>
  </div>
</section>

<section class="band">
  <div class="wrap">
    <div class="head center"><span class="eyebrow reveal">Go deeper</span><h2 data-split>Everything <em>MĒDU.</em></h2></div>
    <div class="cards">
      {card("desktop.html", "i-monitor", "Desktop", "Rust and Slint, no browser inside. Gapless, a 10-band equaliser, a cover-coloured player window and a tray that stays out of the way.", "Linux, Windows &amp; macOS")}
      {card("android.html", "i-phone", "Android", "The same player in your pocket, made for slow networks, offline listening and the lock screen.", "Android")}
      {card("echo.html", "i-speaker", "MĒDU Echo", "Send your computer's sound to your phone, live, mixed over your music.", "Hear it live")}
      {card("party.html", "i-cast", "MĒDU Party", "Every device you're on, in one list. Control any of them, or move the music to the one in your hand.", "Hand it off")}
      {card("server.html", "i-server", "MĒDU Server", "Vibe search, neural mixes, endless radio and taste that learns, self-hosted.", "Discovery")}
      {card("download.html", "i-download", "Download", "Linux, Windows, macOS, Android, and Docker for the server. Bring your own Jellyfin.", "Get MĒDU")}
    </div>
  </div>
</section>

{bugs_block()}

<section class="finale">
  {AURORA}
  <div class="wrap">
    <a class="play-orb reveal" href="download.html" aria-label="Download MĒDU"><svg><use href="#i-play"/></svg></a>
    <h2 data-split>Press <em>play.</em></h2>
    <p class="lede reveal" style="margin-inline:auto;text-align:center">Bring your Jellyfin. MĒDU brings the rest.</p>
    <div class="cta reveal"><a class="btn primary" href="download.html"><svg><use href="#i-download"/></svg>Download MĒDU</a><a class="btn ghost" href="server.html">Set up MĒDU Server</a></div>
  </div>
</section>
""")
