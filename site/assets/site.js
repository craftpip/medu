// MĒDU site motion. Everything scroll-linked writes a CSS variable (--p, 0..1); the CSS does the moving.
(() => {
  const root = document.documentElement;
  const still = matchMedia("(prefers-reduced-motion: reduce)").matches;
  const clamp = (v, a = 0, b = 1) => Math.min(b, Math.max(a, v));

  /* ---------- Theme: dark unless the visitor picks light ---------- */
  const btn = document.getElementById("theme");
  const isDark = () => root.dataset.theme !== "light";
  function applyTheme() {
    const mode = isDark() ? "dark" : "light";
    document.querySelectorAll("img.themed").forEach(img => {
      const src = img.dataset[mode];
      if (src && img.getAttribute("src") !== src) img.src = src;
    });
    if (btn) btn.querySelector("use").setAttribute("href", isDark() ? "#i-sun" : "#i-moon");
  }
  if (btn) btn.addEventListener("click", () => {
    root.dataset.theme = isDark() ? "light" : "dark";
    const meta = document.querySelector('meta[name="color-scheme"]');
    if (meta) meta.content = root.dataset.theme;
    try { localStorage.setItem("medu-theme", root.dataset.theme); } catch {}
    applyTheme();
  });
  applyTheme();

  /* ---------- Screenshot tabs ---------- */
  document.querySelectorAll("[role=tablist][data-target]").forEach(list => {
    const img = document.getElementById(list.dataset.target);
    const tabs = list.querySelectorAll(".tab");
    tabs.forEach(tab => tab.addEventListener("click", () => {
      tabs.forEach(t => t.setAttribute("aria-selected", t === tab));
      img.style.opacity = 0;
      setTimeout(() => {
        img.dataset.light = tab.dataset.light;
        img.dataset.dark = tab.dataset.dark || tab.dataset.light;
        if (tab.dataset.alt) img.alt = tab.dataset.alt;
        applyTheme();
        img.onload = () => (img.style.opacity = 1);
        setTimeout(() => (img.style.opacity = 1), 400);
      }, 180);
    }));
  });

  /* ---------- Split headings into words that rise ---------- */
  document.querySelectorAll("[data-split]").forEach(el => {
    let i = 0;
    const walk = node => {
      [...node.childNodes].forEach(n => {
        if (n.nodeType === 3) {
          const frag = document.createDocumentFragment();
          n.textContent.split(/(\s+)/).forEach(part => {
            if (!part) return;
            if (/^\s+$/.test(part)) { frag.append(part); return; }
            const w = document.createElement("span"); w.className = "w";
            const inner = document.createElement("span"); inner.textContent = part; inner.style.setProperty("--i", i++);
            w.append(inner); frag.append(w);
          });
          n.replaceWith(frag);
        } else if (n.nodeType === 1 && n.tagName !== "BR") walk(n);
      });
    };
    walk(el);
    el.classList.add("split-words", "reveal-words");
  });

  /* ---------- Scrubbed text: words light up as you scroll ---------- */
  document.querySelectorAll(".scrub").forEach(el => {
    const hl = (el.dataset.hl || "").split("|");
    const words = el.textContent.trim().split(/\s+/);
    el.textContent = "";
    words.forEach((w, i) => {
      const s = document.createElement("span");
      s.className = "sw" + (hl.some(h => h && w.replace(/[.,]/g, "").toLowerCase() === h) ? " hl" : "");
      s.textContent = w;
      el.append(s, i < words.length - 1 ? " " : "");
    });
  });

  /* ---------- Reveal on enter, with stagger inside grids ---------- */
  document.querySelectorAll(".grid, .cards, .stats, .dl, .list, .steps").forEach(g =>
    [...g.children].forEach((c, i) => { if (c.classList.contains("reveal")) c.style.setProperty("--d", i * 90); }));
  const io = new IntersectionObserver(es => es.forEach(e => {
    if (e.isIntersecting) { e.target.classList.add("in"); io.unobserve(e.target); }
  }), {
    // Phones: start just before a box scrolls in, since one tall box can fill the small
    // screen; desktop waits until it's a little way in, for the effect.
    rootMargin: matchMedia("(max-width: 760px)").matches ? "0px 0px 12% 0px" : "0px 0px -10% 0px",
  });
  document.querySelectorAll(".reveal, .reveal-words").forEach(el => (still ? el.classList.add("in") : io.observe(el)));

  /* ---------- Count-up numbers ---------- */
  const cio = new IntersectionObserver(es => es.forEach(e => {
    if (!e.isIntersecting) return;
    cio.unobserve(e.target);
    const el = e.target, to = parseFloat(el.dataset.count), suffix = el.dataset.suffix || "", from = parseFloat(el.dataset.from || 0);
    if (still) { el.textContent = to + suffix; return; }
    const t0 = performance.now(), dur = 1600;
    const step = now => {
      const k = clamp((now - t0) / dur), eased = 1 - Math.pow(1 - k, 4);
      el.textContent = Math.round(from + (to - from) * eased) + suffix;
      if (k < 1) requestAnimationFrame(step);
    };
    requestAnimationFrame(step);
  }), { threshold: .6 });
  document.querySelectorAll("[data-count]").forEach(el => cio.observe(el));

  /* ---------- Cursor spotlight on cards, magnetic buttons ---------- */
  document.addEventListener("pointermove", e => {
    const card = e.target.closest(".feature, a.card, .stat");
    if (card) {
      const r = card.getBoundingClientRect();
      card.style.setProperty("--mx", `${e.clientX - r.left}px`);
      card.style.setProperty("--my", `${e.clientY - r.top}px`);
    }
  }, { passive: true });
  if (!still && matchMedia("(hover: hover)").matches) {
    document.querySelectorAll(".btn, .play-orb").forEach(b => {
      b.addEventListener("pointermove", e => {
        const r = b.getBoundingClientRect();
        const x = (e.clientX - r.left - r.width / 2) * .25, y = (e.clientY - r.top - r.height / 2) * .35;
        b.style.transform = `translate(${x}px, ${y}px)`;
      });
      b.addEventListener("pointerleave", () => (b.style.transform = ""));
    });
  }

  /* ---------- Cover colours: the hero glow cycles through palettes, as the app does with album art ---------- */
  const palettes = [
    ["#f5bd41", "#f0655d", "#7f86f0", "amber · coral · violet"],
    ["#c0573f", "#e8a46a", "#3e6f8f", "rust · sand · sea"],
    ["#45c1d6", "#4fd0a8", "#b47ee8", "teal · mint · lilac"],
    ["#ee6aa7", "#f59a3c", "#5b4ad6", "rose · tangerine · indigo"],
  ];
  const swatchName = document.getElementById("swatch-name");
  // The cycle runs on the wall clock, not per page, so moving between pages carries on from the
  // colours already showing instead of starting over.
  const STEP = 5200;
  function applyPalette(i) {
    const [a1, a2, a3, name] = palettes[i % palettes.length];
    root.style.setProperty("--a1", a1); root.style.setProperty("--a2", a2); root.style.setProperty("--a3", a3);
    if (swatchName) swatchName.textContent = name;
  }
  function tick() {
    const now = Date.now();
    applyPalette(Math.floor(now / STEP));
    setTimeout(tick, STEP - (now % STEP) + 20);
  }
  if (document.querySelector(".aurora") && !still) {
    // Land on the current colours instantly, then let later changes glide as usual.
    root.classList.add("no-fade");
    applyPalette(Math.floor(Date.now() / STEP));
    requestAnimationFrame(() => requestAnimationFrame(() => root.classList.remove("no-fade")));
    setTimeout(tick, STEP - (Date.now() % STEP) + 20);
  }

  /* ---------- The living waveform behind the hero ---------- */
  const canvas = document.querySelector("canvas.hero-wave");
  if (canvas) {
    const ctx = canvas.getContext("2d");
    let w = 0, h = 0, mouse = .5, mouseTarget = .5, visible = true, t = 0;
    const size = () => {
      const dpr = Math.min(devicePixelRatio || 1, 2);
      w = canvas.clientWidth; h = canvas.clientHeight;
      canvas.width = w * dpr; canvas.height = h * dpr; ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    };
    size(); addEventListener("resize", size);
    addEventListener("pointermove", e => (mouseTarget = e.clientX / innerWidth), { passive: true });
    new IntersectionObserver(([e]) => (visible = e.isIntersecting)).observe(canvas);
    const css = n => getComputedStyle(root).getPropertyValue(n).trim();
    const layers = [
      { amp: 1, speed: 1, width: 2.6, col: "--accent", alpha: 1 },
      { amp: .7, speed: .7, width: 1.4, col: "--a2", alpha: .55 },
      { amp: .5, speed: 1.3, width: 1, col: "--a3", alpha: .45 },
    ];
    function frame() {
      if (visible) {
        t += still ? 0 : .012;
        mouse += (mouseTarget - mouse) * .05;
        ctx.clearRect(0, 0, w, h);
        layers.forEach((L, li) => {
          ctx.beginPath();
          for (let x = 0; x <= w; x += 3) {
            const u = x / w;
            // A burst in the middle (like the logo), a swell where the pointer is, calm at the edges.
            const env = Math.exp(-Math.pow((u - .5) / .22, 2)) * .9 + Math.exp(-Math.pow((u - mouse) / .1, 2)) * .55;
            const y = h / 2 + env * h * .36 * L.amp *
              (Math.sin(u * 38 + t * 3 * L.speed + li) * .55 + Math.sin(u * 17 - t * 2.1 * L.speed) * .3 + Math.sin(u * 71 + t * 5 * L.speed) * .15);
            x === 0 ? ctx.moveTo(x, y) : ctx.lineTo(x, y);
          }
          ctx.strokeStyle = css(L.col); ctx.globalAlpha = L.alpha; ctx.lineWidth = L.width;
          ctx.shadowColor = css(L.col); ctx.shadowBlur = li === 0 ? 18 : 0;
          ctx.lineJoin = "round"; ctx.stroke();
        });
        ctx.globalAlpha = 1;
      }
      if (!still) requestAnimationFrame(frame);
    }
    frame();
  }

  /* ---------- Vibe search demo: types queries, then the steering chips appear ---------- */
  const vibe = document.getElementById("vibe-text");
  if (vibe) {
    const chips = [...document.querySelectorAll("#vibe-chips .chip")];
    const queries = (vibe.dataset.queries || "").split("|");
    let qi = 0, started = false;
    const sleep = ms => new Promise(r => setTimeout(r, ms));
    async function loop() {
      for (;;) {
        const q = queries[qi++ % queries.length];
        chips.forEach(c => c.classList.remove("on"));
        for (let i = vibe.textContent.length; i >= 0; i--) { vibe.textContent = vibe.textContent.slice(0, i); await sleep(18); }
        for (let i = 1; i <= q.length; i++) { vibe.textContent = q.slice(0, i); await sleep(45 + Math.random() * 50); }
        for (const c of chips) { await sleep(260); c.classList.add("on"); }
        await sleep(2600);
      }
    }
    if (still) { vibe.textContent = queries[0]; chips.forEach(c => c.classList.add("on")); }
    else new IntersectionObserver(([e]) => { if (e.isIntersecting && !started) { started = true; loop(); } }).observe(vibe);
  }

  /* ---------- Scroll-linked progress (--p) ---------- */
  const nav = document.querySelector("nav.top");
  const bar = document.querySelector(".scroll-bar");
  const pins = [...document.querySelectorAll(".pin")];
  const tilts = [...document.querySelectorAll(".tilt, .phones, .painted .phone-frame, .marquee")];
  const galleries = [...document.querySelectorAll(".hgallery")];
  const scrubs = [...document.querySelectorAll(".scrub")];
  const captionSets = [...document.querySelectorAll("[data-captions]")];
  let lastY = 0;

  function measureGalleries() {
    galleries.forEach(g => {
      const track = g.querySelector(".track");
      track.style.setProperty("--overflow", `${Math.max(0, track.scrollWidth - innerWidth)}px`);
    });
  }
  measureGalleries();
  addEventListener("resize", measureGalleries);
  addEventListener("load", measureGalleries);

  // Each animated element eases toward where the scroll says it should be, so a wheel notch or a
  // trackpad flick glides instead of jumping. Scrolling itself stays native.
  const state = new Map(); // element -> { cur, target }
  const SMOOTH = 0.09;     // share of the remaining distance covered per 60 Hz frame
  function target(el, p) {
    const s = state.get(el);
    if (s) s.target = p; else state.set(el, { cur: p, target: p });
  }
  function update() {
    const y = scrollY, vh = innerHeight;
    if (nav) nav.classList.toggle("solid", y > 30);
    lastY = y;
    if (bar) target(bar, clamp(y / (document.body.scrollHeight - vh)));
    if (!still) {
      // Pinned scenes: progress through the scene's extra height.
      pins.forEach(el => {
        const r = el.getBoundingClientRect();
        target(el, clamp(-r.top / Math.max(1, r.height - vh)));
      });
      // Free elements: progress as they cross the viewport (0 entering at the bottom, 1 leaving at the top).
      tilts.forEach(el => {
        const r = el.getBoundingClientRect();
        if (r.bottom < -200 || r.top > vh + 200) return;
        target(el, clamp((vh - r.top) / (vh + r.height)));
      });
      scrubs.forEach(el => { if (!el.closest(".pin")) target(el, clamp((vh * .85 - el.getBoundingClientRect().top) / (vh * .7))); });
    }
    kick();
  }
  function paint(el, p) {
    el.style.setProperty("--p", p.toFixed(4));
    if (el.classList.contains("pin")) el.dataset.p = p;
  }
  function paintDerived() {
    scrubs.forEach(el => {
      const scene = el.closest(".pin");
      const p = scene ? +(scene.dataset.p || 0) : (state.get(el)?.cur ?? 0);
      const words = el.querySelectorAll(".sw"), lit = Math.round(clamp(p * 1.25) * words.length);
      words.forEach((s, i) => s.classList.toggle("lit", i < lit));
    });
    captionSets.forEach(set => {
      const p = +(set.closest(".pin").dataset.p || 0);
      const caps = set.querySelectorAll("p"), stops = (set.dataset.captions || "").split(",").map(Number);
      let on = -1; stops.forEach((s, i) => { if (p >= s) on = i; });
      caps.forEach((c, i) => c.classList.toggle("on", i === on));
    });
    document.querySelectorAll("[data-swap]").forEach(el => {
      const p = +(el.closest(".pin").dataset.p || 0), at = +el.dataset.swap;
      const text = p >= at ? el.dataset.after : el.dataset.before;
      if (el.textContent !== text) el.textContent = text;
    });
  }
  let running = false, last = 0;
  function loop(now) {
    const dt = last ? Math.min(64, now - last) : 16.7;
    last = now;
    const k = 1 - Math.pow(1 - SMOOTH, dt / 16.7);
    let moving = false;
    state.forEach((s, el) => {
      const d = s.target - s.cur;
      if (Math.abs(d) < 0.0004) { if (s.cur !== s.target) { s.cur = s.target; paint(el, s.cur); } return; }
      s.cur += d * k; moving = true;
      paint(el, s.cur);
    });
    paintDerived();
    if (moving) requestAnimationFrame(loop); else { running = false; last = 0; }
  }
  function kick() { if (!running) { running = true; requestAnimationFrame(loop); } }
  addEventListener("scroll", update, { passive: true });
  addEventListener("resize", update);
  update();
  state.forEach((s, el) => { s.cur = s.target; paint(el, s.cur); });
  paintDerived();
})();
