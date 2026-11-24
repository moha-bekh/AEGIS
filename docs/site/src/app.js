/* Aegis site shell, 2026-11-23 redesign.
   React 18 (UMD) + htm. The page content stays authored HTML (reference-page*.html, one template per
   language); this shell adds the header, routing, per-page contents rail, pager and the effects.
   Effects are ports of React Bits components (reactbits.dev, copy-paste source, no npm build here):
   Aurora (WebGL background, lavender theme), SplitText, BlurText, CountUp, ShinyText, SpotlightCard, Magnet,
   AnimatedContent (reveal on scroll) and a PillNav-style sliding indicator. */
(function () {
  "use strict";
  var R = window.React, RD = window.ReactDOM;
  var html = window.htm.bind(R.createElement);
  var useState = R.useState, useEffect = R.useEffect, useRef = R.useRef, useLayoutEffect = R.useLayoutEffect;
  var reduce = window.matchMedia && matchMedia("(prefers-reduced-motion: reduce)").matches;

  var TXT = {
    en: { toc: "On this page", prev: "Previous", next: "Next", older: function (n) { return "Show " + n + " older updates"; },
      fewer: "Show fewer", read: "Read the update", theme: "Switch theme", lang: "Lire en français", langBtn: "FR",
      project: "Aegis project", tag: "sched_ext · eBPF" },
    fr: { toc: "Sur cette page", prev: "Précédent", next: "Suivant", older: function (n) { return "Afficher " + n + " mises à jour plus anciennes"; },
      fewer: "Afficher moins", read: "Lire la mise à jour", theme: "Changer de thème", lang: "Read in English", langBtn: "EN",
      project: "Projet Aegis", tag: "sched_ext · eBPF" }
  };
  /* old view ids and anchors that moved in the redesign: [view, element to scroll to] */
  var ALIAS = { accueil: ["presentation"], mesures: ["classement", "ch-mesures"], steamdeck: ["jeu", "ch-steamdeck"],
    inference: ["serveur", "ch-inference"], manuels: ["classement", "s-manuels"], "phase-28": ["classement", "s-p28"],
    journal: ["historique"], news: ["historique", "s-news"] };

  function store(k, v) { try { if (v === undefined) return localStorage.getItem(k); localStorage.setItem(k, v); } catch (e) { return null; } }
  function getLang() {
    var v = store("aegis-lang"); if (v === "en" || v === "fr") return v;
    var m = /(?:^|;)aegis-lang=(en|fr)/.exec(window.name || ""); return m ? m[1] : "en";
  }
  function setLang(v) {
    store("aegis-lang", v);
    window.name = (window.name || "").replace(/(?:^|;)aegis-lang=(en|fr)/, "") + ";aegis-lang=" + v;
  }
  function themeNow() {
    var t = document.documentElement.getAttribute("data-theme");
    if (t === "dark" || t === "light") return t;
    return window.matchMedia && matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
  }
  var bus = document.createElement("i");
  function emit(name, detail) { bus.dispatchEvent(new CustomEvent(name, { detail: detail })); }
  function useBus(name, fn) { useEffect(function () { var h = function (e) { fn(e.detail); }; bus.addEventListener(name, h); return function () { bus.removeEventListener(name, h); }; }, []); }
  function mount(el, node) { RD.createRoot(el).render(node); }

  /* ---------------- React Bits ports ---------------- */

  /* Aurora: simplex-noise ribbon, three colour stops (blue, lavender, lilac) */
  var AURORA_FS = "precision highp float;uniform float uTime;uniform vec2 uRes;uniform vec3 uC0,uC1,uC2;uniform float uAmp,uBlend,uDark;" +
    "vec3 permute(vec3 x){return mod(((x*34.0)+1.0)*x,289.0);}" +
    "float snoise(vec2 v){const vec4 C=vec4(0.211324865405187,0.366025403784439,-0.577350269189626,0.024390243902439);" +
    "vec2 i=floor(v+dot(v,C.yy));vec2 x0=v-i+dot(i,C.xx);vec2 i1=(x0.x>x0.y)?vec2(1.0,0.0):vec2(0.0,1.0);" +
    "vec4 x12=x0.xyxy+C.xxzz;x12.xy-=i1;i=mod(i,289.0);vec3 p=permute(permute(i.y+vec3(0.0,i1.y,1.0))+i.x+vec3(0.0,i1.x,1.0));" +
    "vec3 m=max(0.5-vec3(dot(x0,x0),dot(x12.xy,x12.xy),dot(x12.zw,x12.zw)),0.0);m=m*m;m=m*m;" +
    "vec3 x=2.0*fract(p*C.www)-1.0;vec3 h=abs(x)-0.5;vec3 ox=floor(x+0.5);vec3 a0=x-ox;" +
    "m*=1.79284291400159-0.85373472095314*(a0*a0+h*h);vec3 g;g.x=a0.x*x0.x+h.x*x0.y;g.yz=a0.yz*x12.xz+h.yz*x12.yw;return 130.0*dot(m,g);}" +
    "void main(){vec2 uv=gl_FragCoord.xy/uRes;vec3 ramp=uv.x<0.5?mix(uC0,uC1,uv.x*2.0):mix(uC1,uC2,(uv.x-0.5)*2.0);" +
    "float h=snoise(vec2(uv.x*2.0+uTime*0.1,uTime*0.25))*0.5*uAmp;h=exp(h);h=(uv.y*2.0-h+0.2);float inten=0.6*h;" +
    "float a=smoothstep(0.2-uBlend*0.5,0.2+uBlend*0.5,inten);vec3 col=mix(ramp,inten*ramp,uDark);" +
    "float h2=snoise(vec2(uv.x*1.3-uTime*0.07,uTime*0.18+3.0))*0.5*uAmp;h2=exp(h2);float i2=0.45*(uv.y*2.0-h2+0.35);" +
    "float a2=smoothstep(0.2-uBlend*0.5,0.2+uBlend*0.5,i2)*0.55;col=mix(col,mix(ramp.zyx,i2*ramp.zyx,uDark),a2*(1.0-a));a=max(a,a2);" +
    "a*=mix(0.55,1.0,uDark);gl_FragColor=vec4(col*a,a);}";
  function hex3(h) { h = h.trim().replace("#", ""); if (h.length === 3) h = h.replace(/./g, "$&$&"); var n = parseInt(h, 16); return [(n >> 16 & 255) / 255, (n >> 8 & 255) / 255, (n & 255) / 255]; }
  function Aurora() {
    var ref = useRef(null);
    useEffect(function () {
      var cv = ref.current, gl = cv.getContext("webgl", { premultipliedAlpha: true, alpha: true, antialias: false });
      if (!gl) return;
      function sh(t, src) { var s = gl.createShader(t); gl.shaderSource(s, src); gl.compileShader(s); return s; }
      var pr = gl.createProgram();
      gl.attachShader(pr, sh(gl.VERTEX_SHADER, "attribute vec2 p;void main(){gl_Position=vec4(p,0.0,1.0);}"));
      gl.attachShader(pr, sh(gl.FRAGMENT_SHADER, AURORA_FS));
      gl.linkProgram(pr); if (!gl.getProgramParameter(pr, gl.LINK_STATUS)) return;
      gl.useProgram(pr);
      var b = gl.createBuffer(); gl.bindBuffer(gl.ARRAY_BUFFER, b);
      gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
      var loc = gl.getAttribLocation(pr, "p"); gl.enableVertexAttribArray(loc); gl.vertexAttribPointer(loc, 2, gl.FLOAT, false, 0, 0);
      gl.enable(gl.BLEND); gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
      var U = {}; ["uTime", "uRes", "uC0", "uC1", "uC2", "uAmp", "uBlend", "uDark"].forEach(function (n) { U[n] = gl.getUniformLocation(pr, n); });
      function colours() {
        var cs = getComputedStyle(document.documentElement);
        gl.uniform3fv(U.uC0, hex3("#6a9cff"));
        gl.uniform3fv(U.uC1, hex3(cs.getPropertyValue("--accent-2") || "#8f91fa"));
        gl.uniform3fv(U.uC2, hex3("#c9a7ff"));
        gl.uniform1f(U.uDark, themeNow() === "dark" ? 1 : 0);
      }
      gl.uniform1f(U.uAmp, 1.1); gl.uniform1f(U.uBlend, 0.55); colours();
      var raf = 0, vis = true, t0 = performance.now();
      function size() { var d = Math.min(devicePixelRatio || 1, 1.5), w = cv.clientWidth, h = cv.clientHeight; cv.width = Math.max(1, w * d); cv.height = Math.max(1, h * d); gl.viewport(0, 0, cv.width, cv.height); gl.uniform2f(U.uRes, cv.width, cv.height); }
      function frame(now) {
        gl.uniform1f(U.uTime, reduce ? 4.0 : (now - t0) / 1000);
        gl.clearColor(0, 0, 0, 0); gl.clear(gl.COLOR_BUFFER_BIT); gl.drawArrays(gl.TRIANGLES, 0, 3);
        if (!reduce && vis) raf = requestAnimationFrame(frame);
      }
      size(); frame(t0);
      var ro = new ResizeObserver(function () { size(); if (reduce || !vis) frame(performance.now()); }); ro.observe(cv);
      var io = new IntersectionObserver(function (e) { var v = e[0].isIntersecting; if (v && !vis && !reduce) { vis = true; raf = requestAnimationFrame(frame); } vis = v; }); io.observe(cv);
      var mo = new MutationObserver(function () { colours(); if (reduce) frame(performance.now()); }); mo.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });
      return function () { cancelAnimationFrame(raf); ro.disconnect(); io.disconnect(); mo.disconnect(); };
    }, []);
    return html`<canvas ref=${ref} class="aurora" aria-hidden="true"></canvas>`;
  }

  /* SplitText: per-character rise, words kept unbroken */
  function SplitText(p) {
    var k = 0;
    return html`<span class="split" aria-hidden="true">${p.text.split(" ").map(function (w, i, a) {
      return html`<span class="tw" key=${i}>${Array.from(w).map(function (c, j) { return html`<span class="tc" key=${j} style=${{ "--d": k++ }}>${c}</span>`; })}</span>${i < a.length - 1 ? " " : ""}`;
    })}</span>`;
  }
  /* BlurText: per-word unblur */
  function BlurText(p) {
    return html`<span class="blur" aria-hidden="true">${p.text.split(" ").map(function (w, i, a) {
      return html`<span key=${i}><span class="tw" style=${{ "--d": i }}>${w}</span>${i < a.length - 1 ? " " : ""}</span>`;
    })}</span>`;
  }
  /* CountUp: eases to the authored value when first seen, then shows the authored text verbatim */
  function CountUp(p) {
    var ref = useRef(null), st = useState(reduce ? p.final : p.fmt(0)), txt = st[0], set = st[1];
    useEffect(function () {
      if (reduce) return;
      var el = ref.current, raf = 0, done = false;
      var io = new IntersectionObserver(function (e) {
        if (!e[0].isIntersecting || done) return; done = true; io.disconnect();
        var t0 = performance.now(), D = 1600;
        (function tick(now) {
          var t = Math.min(1, (now - t0) / D), k = t === 1 ? 1 : 1 - Math.pow(2, -10 * t);
          if (t < 1) { set(p.fmt(p.to * k)); raf = requestAnimationFrame(tick); } else set(p.final);
        })(t0);
      }, { threshold: 0.6 });
      io.observe(el);
      return function () { io.disconnect(); cancelAnimationFrame(raf); };
    }, []);
    return html`<span ref=${ref}>${txt}</span>`;
  }

  /* ---------------- shell ---------------- */
  var LOGO = html`<svg viewBox="0 0 32 32" aria-hidden="true"><defs><linearGradient id="lg" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="var(--accent-2)"/><stop offset="1" stop-color="#c9a7ff"/></linearGradient></defs>
    <rect x="1" y="1" width="30" height="30" rx="9" fill="url(#lg)"/>
    <rect x="7" y="9" width="7" height="3.2" rx="1.6" fill="#fff"/><rect x="15.5" y="9" width="9.5" height="3.2" rx="1.6" fill="#fff" opacity=".55"/>
    <rect x="7" y="14.4" width="12" height="3.2" rx="1.6" fill="#fff" opacity=".55"/><rect x="20.5" y="14.4" width="4.5" height="3.2" rx="1.6" fill="#fff"/>
    <rect x="7" y="19.8" width="4" height="3.2" rx="1.6" fill="#fff"/><rect x="12.5" y="19.8" width="12.5" height="3.2" rx="1.6" fill="#fff" opacity=".55"/></svg>`;
  var SUN = html`<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2 12h2M20 12h2M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4"/></svg>`;
  var MOON = html`<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M21 12.8A9 9 0 1 1 11.2 3a7 7 0 0 0 9.8 9.8z"/></svg>`;

  function Header(p) {
    var T = TXT[p.lang], cs = useState(p.initial), cur = cs[0], setCur = cs[1];
    var ts = useState(themeNow()), theme = ts[0], setTheme = ts[1];
    var nav = useRef(null), bg = useRef(null), prog = useRef(null);
    useBus("route", setCur);
    function place() {
      var n = nav.current; if (!n) return; var a = n.querySelector('a[aria-current="page"]');
      if (!a) { bg.current.style.width = "0px"; return; }
      bg.current.style.width = a.offsetWidth + "px"; bg.current.style.transform = "translateX(" + a.offsetLeft + "px)";
      var l = a.offsetLeft - n.scrollLeft; if (l < 0 || l + a.offsetWidth > n.clientWidth) n.scrollTo({ left: a.offsetLeft - 24, behavior: "smooth" });
    }
    useLayoutEffect(place, [cur]);
    useEffect(function () {
      var f = function () { place(); }; addEventListener("resize", f);
      if (document.fonts && document.fonts.ready) document.fonts.ready.then(f);
      var g = function () { var h = document.documentElement, m = h.scrollHeight - innerHeight; if (prog.current) prog.current.style.setProperty("--p", m > 0 ? Math.min(1, scrollY / m) : 0); };
      addEventListener("scroll", g, { passive: true }); g();
      return function () { removeEventListener("resize", f); removeEventListener("scroll", g); };
    }, []);
    function toggleTheme() {
      var t = theme === "dark" ? "light" : "dark"; document.documentElement.setAttribute("data-theme", t); store("aegis-theme", t); setTheme(t);
    }
    return html`<header class="hdr"><div class="hdr-in">
      <a class="brand" href="#presentation" aria-label="Aegis">${window.AEGIS_LOGO ? html`<img class="logo" src=${window.AEGIS_LOGO} alt="" width="30" height="30"/>` : LOGO}<span>Aegis</span><small>${T.tag}</small></a>
      <nav class="pillnav" ref=${nav} aria-label="Pages"><span class="pill-bg" ref=${bg}></span>
        ${p.views.map(function (v) { return html`<a key=${v.id} href=${"#" + v.id} aria-current=${cur === v.id ? "page" : null}>${v.label}</a>`; })}</nav>
      <div class="hdr-act">
        <button type="button" class="iconbtn" onClick=${toggleTheme} title=${T.theme} aria-label=${T.theme}>${theme === "dark" ? SUN : MOON}</button>
        <button type="button" class="iconbtn" title=${T.lang} aria-label=${T.lang} onClick=${function () { setLang(p.lang === "fr" ? "en" : "fr"); location.reload(); }}>${T.langBtn}</button>
      </div></div><div class="progress" ref=${prog}></div></header>`;
  }

  /* contents rail with scrollspy (desktop) and chip row (narrow screens) */
  function tocItems(view) {
    var out = [];
    view.querySelectorAll(":scope > .vbody > header.chapter, :scope > .vbody > section").forEach(function (el) {
      if (el.matches("header.chapter")) { var t = el.querySelector(".ch-title"); if (t) out.push({ id: el.id, label: t.textContent, ch: true }); return; }
      var h = el.querySelector(":scope > h2"); if (h) out.push({ id: el.id, label: h.textContent.replace(/^\s+|\s+$/g, ""), ch: false });
    });
    return out;
  }
  function Rail(p) {
    var T = TXT[p.lang], items = p.items, s = useState(items.length ? items[0].id : null), on = s[0], setOn = s[1];
    useEffect(function () {
      var f = function () {
        if (p.view.hidden) return; var best = items[0] && items[0].id, y = (parseFloat(getComputedStyle(document.documentElement).getPropertyValue("--hdr")) || 60) + 120;
        items.forEach(function (it) { var el = document.getElementById(it.id); if (el && el.getBoundingClientRect().top < y) best = it.id; });
        setOn(best);
      };
      addEventListener("scroll", f, { passive: true }); f();
      return function () { removeEventListener("scroll", f); };
    }, []);
    if (p.mobile) return html`${items.filter(function (i) { return !i.ch; }).map(function (it) { return html`<a key=${it.id} href=${"#" + it.id}>${it.label}</a>`; })}`;
    return html`<div class="rt">${T.toc}</div>${items.map(function (it) {
      return html`<a key=${it.id} href=${"#" + it.id} class=${(it.ch ? "ch " : "") + (on === it.id ? "on" : "")}>${it.label}</a>`;
    })}`;
  }
  function Pager(p) {
    var T = TXT[p.lang], i = p.views.findIndex(function (v) { return v.id === p.id; }), a = p.views[i - 1], b = p.views[i + 1];
    return html`${a ? html`<a href=${"#" + a.id}><small>← ${T.prev}</small><b>${a.label}</b></a>` : html`<span></span>`}
      ${b ? html`<a class="next" href=${"#" + b.id}><small>${T.next} →</small><b>${b.label}</b></a>` : null}`;
  }
  function splitTitle(t) { var i = t.indexOf(":"); if (!(i > 0 && i < 40)) return ["", t]; var r = t.slice(i + 1).trim(); return [t.slice(0, i), r.charAt(0).toUpperCase() + r.slice(1)]; }
  function LatestNews(p) {
    var T = TXT[p.lang];
    return html`<div class="news-grid">${p.items.map(function (n) {
      return html`<a key=${n.id} class="news-card spot" href=${"#" + n.id}><span class="date">${n.date}</span><b>${n.title}</b><p>${n.text}</p><span class="go">${T.read} →</span></a>`;
    })}</div>`;
  }
  function OlderToggle(p) {
    var T = TXT[p.lang], s = useState(false), open = s[0], set = s[1];
    useEffect(function () { p.items.forEach(function (a) { a.hidden = !open; }); if (open) emit("reveal"); }, [open]);
    useBus("open-news", function (id) { if (p.items.some(function (a) { return a.id === id; })) set(true); });
    return html`<button type="button" class="btn" onClick=${function () { set(!open); }}>${open ? T.fewer : T.older(p.items.length)}</button>`;
  }

  /* ---------------- start ---------------- */
  function start(lang) {
    var app = document.getElementById("app"), main = app.querySelector("main");
    var views = Array.prototype.slice.call(app.querySelectorAll(".view"));
    var nav = views.map(function (v) { return { id: v.id.slice(2), label: v.getAttribute("data-nav") || v.id.slice(2) }; });
    var foot = main.querySelector(":scope > footer"); if (foot) main.after(foot);
    var stored = store("aegis-theme"); if (stored === "dark" || stored === "light") document.documentElement.setAttribute("data-theme", stored);

    /* media figures: one shared data URI per image (window.AEGIS_MEDIA); a figure without its image is removed */
    var MEDIA = window.AEGIS_MEDIA || {};
    /* lavender duotone for clips: luminance mapped from deep indigo to lavender (site palette) */
    if (app.querySelector("figure.meme[data-media]")) {
      var ns = "http://www.w3.org/2000/svg", sv = document.createElementNS(ns, "svg");
      sv.setAttribute("aria-hidden", "true"); sv.setAttribute("width", "0"); sv.setAttribute("height", "0"); sv.style.position = "absolute";
      sv.innerHTML = '<filter id="aegis-duo" color-interpolation-filters="sRGB">' +
        '<feColorMatrix type="matrix" values="0.30 0.59 0.11 0 0  0.30 0.59 0.11 0 0  0.30 0.59 0.11 0 0  0 0 0 1 0"/>' +
        '<feComponentTransfer><feFuncR type="table" tableValues="0.05 0.45 0.91"/><feFuncG type="table" tableValues="0.05 0.44 0.90"/><feFuncB type="table" tableValues="0.08 0.62 0.99"/></feComponentTransfer>' +
        '<feComponentTransfer><feFuncR type="linear" slope="1.08" intercept="-0.03"/><feFuncG type="linear" slope="1.08" intercept="-0.03"/><feFuncB type="linear" slope="1.08" intercept="-0.03"/></feComponentTransfer></filter>';
      document.body.appendChild(sv);
    }
    app.querySelectorAll("figure.meme[data-media]").forEach(function (f) {
      var src = MEDIA[f.getAttribute("data-media")]; if (!src) { f.remove(); return; }
      var img = document.createElement("img"); img.src = src; img.alt = f.getAttribute("data-alt") || ""; if (!f.classList.contains("hero-meme")) img.loading = "lazy"; img.decoding = "async";
      f.prepend(img);
    });

    /* journal: dates out of the headings, older updates folded */
    var arts = Array.prototype.slice.call(app.querySelectorAll("article.news"));
    var latest = arts.slice(0, 3).map(function (a) {
      var h = a.querySelector("h3"), st = splitTitle(h.textContent), p = a.querySelector("p");
      var txt = p ? p.textContent.replace(/\s+/g, " ").trim() : "";
      return { id: a.id, date: st[0], title: st[1], text: txt.length > 260 ? txt.slice(0, 250).replace(/\s\S*$/, "") + "…" : txt };
    });
    arts.forEach(function (a) {
      var h = a.querySelector("h3"), st = splitTitle(h.textContent);
      if (st[0]) { h.textContent = ""; var d = document.createElement("span"); d.className = "date"; d.textContent = st[0]; h.append(d, st[1]); }
    });
    var older = arts.slice(5);
    if (older.length) { var hold = document.createElement("div"); hold.className = "older"; older[0].before(hold); mount(hold, html`<${OlderToggle} lang=${lang} items=${older}/>`); }
    var ln = document.getElementById("latest-news"); if (ln) mount(ln, html`<${LatestNews} lang=${lang} items=${latest}/>`);

    /* per view: body wrapper, numbered sections, rail, chips, pager */
    views.forEach(function (v) {
      var body = document.createElement("div"); body.className = "vbody";
      while (v.firstChild) body.appendChild(v.firstChild);
      v.appendChild(body);
      var n = 0, i = 0;
      Array.prototype.forEach.call(body.children, function (s) {
        if (s.matches("header.chapter")) { n = 0; return; }   /* numbering restarts in each chapter */
        if (!s.matches("section")) return;
        if (!s.id) s.id = v.id.slice(2) + "-s" + i;
        i++;
        var h = s.querySelector(":scope > h2"); if (h) h.setAttribute("data-n", String(++n).padStart(2, "0"));
      });
      var items = tocItems(v);
      if (v.id !== "v-presentation" && items.length >= 3) {
        var rail = document.createElement("aside"); rail.className = "rail"; rail.setAttribute("aria-label", TXT[lang].toc); v.appendChild(rail);
        mount(rail, html`<${Rail} lang=${lang} view=${v} items=${items}/>`);
        var chips = document.createElement("nav"); chips.className = "mtoc"; chips.setAttribute("aria-label", TXT[lang].toc);
        var anchor = body.querySelector(":scope > .kpis") || body.querySelector(":scope > header.vhead");
        if (anchor) { anchor.after(chips); mount(chips, html`<${Rail} lang=${lang} view=${v} items=${items} mobile=${true}/>`); }
      }
      var pg = document.createElement("nav"); pg.className = "pager"; body.appendChild(pg);
      mount(pg, html`<${Pager} lang=${lang} views=${nav} id=${v.id.slice(2)}/>`);
    });

    /* titles: SplitText on the hero, BlurText on page titles */
    views.forEach(function (v) {
      var h1 = v.querySelector("h1"); if (!h1 || h1.children.length) return;
      var t = h1.textContent; h1.setAttribute("aria-label", t);
      var hero = h1.closest(".hero");
      if (!reduce) mount(h1, hero ? html`<${SplitText} text=${t}/>` : html`<${BlurText} text=${t}/>`);
      if (hero) { var c = document.createElement("div"); c.style.display = "contents"; hero.prepend(c); mount(c, html`<${Aurora}/>`); }
    });
    var eb = app.querySelector(".hero .eyebrow"); if (eb) { var sp = document.createElement("span"); sp.className = "shiny"; sp.textContent = eb.textContent; eb.textContent = ""; eb.appendChild(sp); }

    /* CountUp on KPI values with a plain number */
    var loc = lang === "fr" ? "fr-FR" : "en-US";
    app.querySelectorAll(".kv").forEach(function (el) {
      if (el.children.length) return;
      var t = el.textContent, m = /^([^\d]*?)(\d[\d,.   ]*\d|\d)(.*)$/.exec(t); if (!m) return;
      var num = m[2], dec = lang === "fr" ? "," : ".", grp = lang === "fr" ? /[   .]/g : /,/g;
      var clean = num.replace(grp, ""), d = clean.indexOf(dec) >= 0 ? clean.length - clean.indexOf(dec) - 1 : 0;
      var to = parseFloat(clean.replace(dec, ".")); if (!isFinite(to)) return;
      var grouped = clean.length !== num.length;
      var fmt = function (x) { return m[1] + x.toLocaleString(loc, { minimumFractionDigits: d, maximumFractionDigits: d, useGrouping: grouped }) + m[3]; };
      mount(el, html`<${CountUp} to=${to} fmt=${fmt} final=${t}/>`);
    });

    /* ratio charts (Aegis against EEVDF): diverging bars on a log axis centred on 1 */
    var tipEl = document.getElementById("tip"), nf = function (v) { return v >= 100 ? Math.round(v).toLocaleString(loc) : v.toLocaleString(loc, { maximumSignificantDigits: 3 }); };
    app.querySelectorAll(".ratio-chart[data-ratio]").forEach(function (el) {
      var D; try { D = JSON.parse(el.getAttribute("data-ratio")); } catch (e) { return; }
      var rows = D.rows.map(function (r) { var q = r[2] / r[1], g = r[3] ? 1 / q : q; return { l: r[0], e: r[1], a: r[2], q: q, g: g }; });
      rows.sort(function (x, y) { return y.g - x.g; });
      var mx = Math.max.apply(null, rows.map(function (r) { return Math.abs(Math.log10(r.g)); }).concat([1]));
      var span = Math.min(3, Math.ceil(mx)), W = 640, L = 230, R = 56, bh = 13, gp = 9, T = 8, H = T + rows.length * (bh + gp) + 22;
      var x = function (g) { var lg = Math.max(-span, Math.min(span, Math.log10(g))); return L + (W - L - R) * (lg + span) / (2 * span); }, x1 = x(1);
      var lbl = function (q) { var pc = Math.round(Math.abs(q - 1) * 100); return q <= 0.5 ? "÷" + nf(1 / q) : q >= 2 ? "×" + nf(q) : pc === 0 ? "≈" : (q >= 1 ? "+" : "−") + pc + "%"; };
      var svg = '<svg viewBox="0 0 ' + W + " " + H + '" width="100%" class="hb rc" role="img" aria-label="' + D.title + '">';
      for (var t = -span; t <= span; t++) { var xx = x(Math.pow(10, t)); svg += '<line class="gl' + (t === 0 ? " base" : "") + '" x1="' + xx + '" x2="' + xx + '" y1="' + (T - 4) + '" y2="' + (H - 18) + '"/><text class="tk" x="' + xx + '" y="' + (H - 5) + '" text-anchor="middle">' + (t === 0 ? "=" : (t > 0 ? "×" : "÷") + Math.pow(10, Math.abs(t))) + "</text>"; }
      rows.forEach(function (r, i) {
        var y = T + i * (bh + gp), xv = x(r.g), a0 = Math.min(xv, x1), w = Math.max(Math.abs(xv - x1), 2), col = r.g >= 1.1 ? "var(--s2)" : r.g <= 1 / 1.1 ? "var(--bad)" : "var(--s0)";
        var tt = r.l + ": EEVDF " + nf(r.e) + " · Aegis " + nf(r.a);
        svg += '<g class="row k-' + (r.g >= 1.1 ? "a" : "o") + '" style="--i:' + i + '" data-t="' + tt + '"><rect class="hit" x="0" y="' + (y - gp / 2) + '" width="' + W + '" height="' + (bh + gp) + '"/>';
        svg += '<text class="lb" x="' + (L - 10) + '" y="' + (y + bh * 0.8) + '" text-anchor="end">' + r.l + "</text>";
        svg += '<rect class="bar" x="' + a0 + '" y="' + y + '" width="' + w + '" height="' + bh + '" rx="3" fill="' + col + '" style="transform-origin:' + (r.g >= 1 ? "0" : "100%") + ' 50%"/>';
        svg += '<text class="vl" x="' + (r.g >= 1 ? Math.max(xv, x1) + 5 : Math.min(xv, x1) - 5) + '" y="' + (y + bh * 0.8) + '"' + (r.g >= 1 ? "" : ' text-anchor="end"') + ">" + lbl(r.q) + "</text></g>";
      });
      svg += '<line class="ref" x1="' + x1 + '" x2="' + x1 + '" y1="' + (T - 6) + '" y2="' + (H - 18) + '"/></svg>';
      el.className = "ratio-chart panel"; el.innerHTML = "<h3>" + D.title + '</h3><div class="sub">' + D.sub + "</div>" + svg;
      el.addEventListener("mousemove", function (e) { var h = e.target.closest && e.target.closest("[data-t]"); if (h && tipEl) { tipEl.textContent = h.getAttribute("data-t"); tipEl.hidden = false; tipEl.style.left = Math.min(e.clientX + 12, innerWidth - 300) + "px"; tipEl.style.top = (e.clientY + 12) + "px"; } else if (tipEl) tipEl.hidden = true; });
      el.addEventListener("mouseleave", function () { if (tipEl) tipEl.hidden = true; });
    });

    /* SpotlightCard + Magnet: one delegated listener each */
    var SPOT = ".kpi,.card,.step,.panel,.news-card,.pager a";
    app.querySelectorAll(SPOT).forEach(function (e) { e.classList.add("spot"); });
    document.addEventListener("pointermove", function (e) {
      var c = e.target.closest && e.target.closest(".spot"); if (!c) return;
      var r = c.getBoundingClientRect(); c.style.setProperty("--mx", (e.clientX - r.left) + "px"); c.style.setProperty("--my", (e.clientY - r.top) + "px");
    }, { passive: true });
    if (!reduce) app.querySelectorAll(".hero-cta .btn").forEach(function (b) {
      b.addEventListener("pointermove", function (e) { var r = b.getBoundingClientRect(); b.style.transform = "translate(" + ((e.clientX - r.left - r.width / 2) * 0.18) + "px," + ((e.clientY - r.top - r.height / 2) * 0.3) + "px)"; });
      b.addEventListener("pointerleave", function () { b.style.transform = ""; });
    });

    /* AnimatedContent: reveal blocks as they enter the viewport */
    var RV = ".vbody > section, .vbody > .kpis, .vbody > header.chapter, .grid > .panel, .kpis > .kpi, .cards > .card, .steps > .step, article.news, .radarwrap, .chart, .news-grid > a, figure.meme, .ratio-chart";
    var io = new IntersectionObserver(function (es) { es.forEach(function (e) { if (e.isIntersecting) { e.target.classList.add("in"); io.unobserve(e.target); } }); }, { rootMargin: "0px 0px -8% 0px", threshold: 0.05 });
    function observe() { app.querySelectorAll(RV).forEach(function (e) { if (!e.classList.contains("in")) { e.classList.add("rv"); io.observe(e); } }); }
    observe(); bus.addEventListener("reveal", observe);
    app.querySelectorAll(".hero, .hero ~ .kpis, .hero-meme").forEach(function (e) { e.classList.remove("rv"); e.classList.add("in"); });

    /* header */
    var shell = document.getElementById("shell");
    var tip = document.getElementById("tip");

    /* router */
    function show(first) {
      var id = (location.hash || "#presentation").slice(1), target = null;
      try { id = decodeURIComponent(id); } catch (e) {}
      if (ALIAS[id]) { target = ALIAS[id][1] || null; id = ALIAS[id][0]; }
      if (!document.getElementById("v-" + id)) {
        var el = document.getElementById(id), vv = el && el.closest(".view");
        if (vv) { target = id; id = vv.id.slice(2); if (el.matches("article.news") && el.hidden) emit("open-news", el.id); }
      }
      var v = document.getElementById("v-" + id) || document.getElementById("v-presentation");
      views.forEach(function (x) { x.hidden = x !== v; });
      if (tip) tip.hidden = true;
      emit("route", v.id.slice(2));
      var h1 = v.querySelector("h1");
      document.title = (v.id === "v-presentation" ? "" : (h1 ? (h1.getAttribute("aria-label") || h1.textContent) : "") + " · ") + TXT[lang].project;
      if (target) { var t = document.getElementById(target); if (t) requestAnimationFrame(function () { requestAnimationFrame(function () { t.scrollIntoView({ block: "start", behavior: first ? "auto" : "smooth" }); }); }); }
      else if (!first) window.scrollTo({ top: 0, behavior: "auto" });
    }
    var initial = (function () { var id = (location.hash || "#presentation").slice(1); if (ALIAS[id]) return ALIAS[id][0]; if (document.getElementById("v-" + id)) return id; var el = document.getElementById(id), vv = el && el.closest(".view"); return vv ? vv.id.slice(2) : "presentation"; })();
    mount(shell, html`<${Header} lang=${lang} views=${nav} initial=${initial}/>`);
    addEventListener("hashchange", function () { show(false); });
    show(true);
  }

  function boot(SCRIPTS) {
    var lang = getLang(); if (lang !== "fr") lang = "en";
    document.documentElement.lang = lang;
    var app = document.getElementById("app");
    app.appendChild(document.getElementById("t-" + lang).content.cloneNode(true));
    (SCRIPTS[lang] || []).forEach(function (code) { var s = document.createElement("script"); s.textContent = code; document.body.appendChild(s); });
    start(lang);
  }
  window.AegisApp = { boot: boot };
})();
