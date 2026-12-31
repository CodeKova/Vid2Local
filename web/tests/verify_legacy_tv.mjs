import fs from "node:fs";
import path from "node:path";
import vm from "node:vm";
import assert from "node:assert/strict";

const INDEX_PATH = path.resolve(import.meta.dirname, "..", "index.html");
const MARKER = "/*__VID2LOCAL_SESSION_JSON__*/null";
const EXPECTED_SCRIPT_2 = `var __VID2LOCAL__ = ${MARKER};`;
const EXPECTED_CANPLAY_KEYS = [
  "h264_bp",
  "h264_hp",
  "aac",
  "mp3",
  "ac3",
  "eac3",
  "hevc",
  "vp9_mp4",
  "mkv",
  "hls_native"
].sort();

let passed = 0;

function runTest(name, fn) {
  fn();
  passed += 1;
  console.log(`PASS ${name}`);
}

/**
 * Strips JS comments and string literals, replacing their contents with spaces
 * so lexical ES6+ checks do not trigger on comments or literal text.
 */
function stripJsCommentsAndStrings(code) {
  let out = "";
  let i = 0;
  const len = code.length;

  while (i < len) {
    const ch = code[i];
    const next = i + 1 < len ? code[i + 1] : "";

    // Single-line comment
    if (ch === "/" && next === "/") {
      i += 2;
      while (i < len && code[i] !== "\n") {
        i += 1;
      }
      out += " ";
      continue;
    }

    // Multi-line comment
    if (ch === "/" && next === "*") {
      i += 2;
      while (i + 1 < len && !(code[i] === "*" && code[i + 1] === "/")) {
        out += code[i] === "\n" ? "\n" : " ";
        i += 1;
      }
      i += 2;
      out += " ";
      continue;
    }

    // String literal (single or double quotes)
    if (ch === "\"" || ch === "'") {
      const quote = ch;
      out += " ";
      i += 1;
      while (i < len) {
        if (code[i] === "\\") {
          i += 2;
          continue;
        }
        if (code[i] === quote) {
          i += 1;
          break;
        }
        if (code[i] === "\n") {
          out += "\n";
        }
        i += 1;
      }
      out += " ";
      continue;
    }

    out += ch;
    i += 1;
  }

  return out;
}

function stripCssComments(css) {
  return css.replace(/\/\*[\s\S]*?\*\//g, " ");
}

function extractScripts(html) {
  const regex = /<script\b([^>]*)>([\s\S]*?)<\/script>/gi;
  const scripts = [];
  let match;
  while ((match = regex.exec(html)) !== null) {
    scripts.push({
      attrs: match[1] || "",
      body: match[2] || "",
      index: match.index,
      end: match.index + match[0].length
    });
  }
  return scripts;
}

function extractCssRuleBody(css, selectorPattern) {
  const match = css.match(selectorPattern);
  assert.ok(match, `No se encontro la regla CSS: ${selectorPattern}`);
  return match[1];
}

// ---------------------------------------------------------------------------
// Carga inicial de web/index.html
// ---------------------------------------------------------------------------

const rawHtml = fs.readFileSync(INDEX_PATH, "utf8");
const scripts = extractScripts(rawHtml);

// ---------------------------------------------------------------------------
// (a) Auditoria estatica (@sc-legacy-tv-web-client-01..02)
// ---------------------------------------------------------------------------

runTest("@sc-legacy-tv-web-client-01 autocontencion, sin CDN ni crossorigin, CSS de stage/botones", () => {
  const headMatch = rawHtml.match(/<head\b[^>]*>([\s\S]*?)<\/head>/i);
  assert.ok(headMatch, "Falta <head>");
  const styleMatch = rawHtml.match(/<style\b[^>]*>([\s\S]*?)<\/style>/i);
  assert.ok(styleMatch, "Falta <style>");
  const css = stripCssComments(styleMatch[1]);

  // Sin URLs externas ni CDN ni referencias externas en tags
  assert.equal(/https?:\/\//i.test(rawHtml), false, "No debe contener URLs http:// o https://");
  assert.equal(/\bsrc\s*=\s*["']\s*\/\//i.test(rawHtml), false, "No debe contener src protocol-relative");
  assert.equal(/\bhref\s*=\s*["']\s*\/\//i.test(rawHtml), false, "No debe contener href protocol-relative");
  assert.equal(/<link\b/i.test(rawHtml), false, "No debe contener <link> externos");
  assert.equal(/@import\b/i.test(css), false, "No debe contener @import en CSS");
  assert.equal(/@font-face\b/i.test(css), false, "No debe contener @font-face en CSS");
  assert.equal(/\burl\s*\(/i.test(css), false, "No debe contener url() en CSS");

  // Sin crossorigin en ningun elemento
  assert.equal(/\bcrossorigin\b/i.test(rawHtml), false, "No debe contener el atributo crossorigin");

  // Reglas de #player-stage
  const stageBody = extractCssRuleBody(css, /#player-stage\s*\{([^}]*)\}/i);
  assert.match(stageBody, /background\s*:\s*#000000\b/i, "#player-stage debe tener background #000000");
  assert.match(stageBody, /overflow\s*:\s*hidden\b/i, "#player-stage debe tener overflow: hidden");

  // Reglas de botones .tv-btn
  const btnBody = extractCssRuleBody(css, /\.tv-btn\s*\{([^}]*)\}/i);
  assert.match(btnBody, /display\s*:\s*inline-block\b/i, ".tv-btn debe usar display: inline-block");
  const fontSizeMatch = btnBody.match(/font-size\s*:\s*(\d+)px/i);
  assert.ok(fontSizeMatch, ".tv-btn debe declarar font-size en px");
  assert.ok(Number(fontSizeMatch[1]) >= 24, ".tv-btn font-size debe ser >= 24px");

  // Regla de foco 3px solid #FFD600
  const focusBody = extractCssRuleBody(css, /\.tv-btn:focus[\s\S]*?\{([^}]*)\}/i);
  assert.match(focusBody, /3px\s+solid\s+#FFD600\b/i, "El foco de .tv-btn debe ser 3px solid #FFD600");
});

runTest("@sc-legacy-tv-web-client-02 CSS2.1 estricto, 3 bloques <script>, marcador unico y ES5 puro", () => {
  const styleMatch = rawHtml.match(/<style\b[^>]*>([\s\S]*?)<\/style>/i);
  assert.ok(styleMatch, "Falta <style>");
  const css = stripCssComments(styleMatch[1]);

  // Prohibiciones CSS2.1
  assert.equal(/\bdisplay\s*:\s*grid\b/i.test(css), false, "Prohibido display: grid");
  assert.equal(/\bgrid-[a-z-]+\s*:/i.test(css), false, "Prohibido grid-*");
  assert.equal(/--[a-zA-Z0-9_-]+\s*:/.test(css), false, "Prohibido custom properties --*");
  assert.equal(/\bvar\s*\(/i.test(css), false, "Prohibido var()");
  assert.equal(/(?:^|[;\s{])(?:row-|column-)?gap\s*:/i.test(css), false, "Prohibido gap/row-gap/column-gap");
  assert.equal(/\baspect-ratio\s*:/i.test(css), false, "Prohibido aspect-ratio");

  // Exactamente 3 bloques <script> sin src externo
  assert.equal(scripts.length, 3, "Deben existir exactamente 3 bloques <script>");
  for (let i = 0; i < scripts.length; i += 1) {
    assert.equal(/\bsrc\s*=/i.test(scripts[i].attrs), false, `<script> #${i + 1} no debe tener atributo src`);
  }

  // <script> #1 dentro de <head> con window.onerror anti-bucle
  const headStart = rawHtml.indexOf("<head");
  const headEnd = rawHtml.indexOf("</head>");
  assert.ok(scripts[0].index > headStart && scripts[0].end < headEnd, "<script> #1 debe estar dentro de <head>");
  assert.match(scripts[0].body, /window\.onerror\s*=\s*function/, "<script> #1 debe registrar window.onerror");
  assert.match(scripts[0].body, /_errCount\s*>=\s*3|_errCount\s*<\s*3/, "<script> #1 debe tener guarda anti-bucle");

  // <script> #2 marcador exacto y ocurrencia unica en todo el documento
  assert.equal(scripts[1].body.trim(), EXPECTED_SCRIPT_2, "<script> #2 debe ser exactamente el marcador esperado");
  const markerMatches = rawHtml.match(/\/\*__VID2LOCAL_SESSION_JSON__\*\/null/g) || [];
  assert.equal(markerMatches.length, 1, "El marcador literal debe aparecer exactamente 1 vez");

  // <script> #3 inicia con "use strict";
  assert.match(scripts[2].body.trimStart(), /^"use strict";/, "<script> #3 debe iniciar con \"use strict\";");

  // Parseo sintactico limpio antes de sustitucion server-side + prohibicion lexica ES6+
  const forbiddenPatterns = [
    { name: "let", re: /\blet\b/ },
    { name: "const", re: /\bconst\b/ },
    { name: "arrow function =>", re: /=>/ },
    { name: "Promise", re: /\bPromise\b/ },
    { name: "async", re: /\basync\b/ },
    { name: "await", re: /\bawait\b/ },
    { name: "fetch(", re: /\bfetch\s*\(/ },
    { name: "template literal backtick", re: /`/ },
    { name: "destructuring", re: /\b(?:var|let|const)\s*[\[{]/ },
    { name: "class", re: /\bclass\b/ },
    { name: ".includes(", re: /\.includes\s*\(/ },
    { name: "Object.assign", re: /\bObject\.assign\b/ },
    { name: "for..of", re: /\bfor\s*\([^;)]*\bof\b/ },
    { name: "spread ...", re: /\.\.\./ },
    { name: "optional catch binding", re: /\bcatch\s*\{/ }
  ];

  for (let i = 0; i < scripts.length; i += 1) {
    const code = scripts[i].body;
    // Parseo sintactico con vm.Script antes de sustitucion
    new vm.Script(code, { filename: `web/index.html#script-${i + 1}` });

    // Verificar backticks directamente fuera de comentarios/strings normales
    const stripped = stripJsCommentsAndStrings(code);
    for (const rule of forbiddenPatterns) {
      assert.equal(
        rule.re.test(stripped),
        false,
        `<script> #${i + 1} contiene sintaxis prohibida ES6+: ${rule.name}`
      );
    }
  }
});

// ---------------------------------------------------------------------------
// Harness determinista en node:vm para pruebas funcionales (@sc 04..19)
// ---------------------------------------------------------------------------

function makeElement(id, tagName = "div") {
  const listeners = {};
  const attrs = {};
  const el = {
    id,
    tagName: String(tagName).toUpperCase(),
    nodeType: 1,
    style: { display: "", width: "", fontSize: "" },
    className: "",
    textContent: "",
    innerText: "",
    childNodes: [],
    get firstChild() {
      return this.childNodes.length > 0 ? this.childNodes[0] : null;
    },
    onclick: null,
    onmouseover: null,
    focused: false,
    focus() {
      this.focused = true;
    },
    setAttribute(k, v) {
      attrs[k] = String(v);
      this[k] = String(v);
    },
    getAttribute(k) {
      return Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null;
    },
    appendChild(child) {
      this.childNodes.push(child);
      return child;
    },
    removeChild(child) {
      const idx = this.childNodes.indexOf(child);
      if (idx !== -1) {
        this.childNodes.splice(idx, 1);
      }
      return child;
    },
    addEventListener(type, fn) {
      if (!listeners[type]) {
        listeners[type] = [];
      }
      listeners[type].push(fn);
    },
    dispatchEvent(type, evt) {
      const list = listeners[type] || [];
      for (const fn of list) {
        fn(evt || { type });
      }
    }
  };
  return el;
}

function makeTextNode(text) {
  return {
    nodeType: 3,
    nodeName: "#text",
    textContent: String(text),
    data: String(text)
  };
}

function createHarness(options = {}) {
  const opts = options || {};
  const initialSession = opts.initialSession !== undefined ? opts.initialSession : null;
  const xhrHandler = opts.xhrHandler || null;

  let fakeNow = 1000000;
  let nextTimerId = 1;
  const timers = new Map();

  function fakeSetTimeout(fn, delay) {
    const id = nextTimerId++;
    timers.set(id, {
      id,
      fn,
      at: fakeNow + Math.max(0, Number(delay) || 0),
      interval: 0
    });
    return id;
  }

  function fakeClearTimeout(id) {
    timers.delete(id);
  }

  function fakeSetInterval(fn, delay) {
    const id = nextTimerId++;
    const step = Math.max(1, Number(delay) || 1);
    timers.set(id, {
      id,
      fn,
      at: fakeNow + step,
      interval: step
    });
    return id;
  }

  function fakeClearInterval(id) {
    timers.delete(id);
  }

  function advanceTime(ms) {
    const target = fakeNow + ms;
    let safety = 0;
    while (safety < 1000) {
      safety += 1;
      let earliest = null;
      for (const entry of timers.values()) {
        if (entry.at <= target) {
          if (!earliest || entry.at < earliest.at || (entry.at === earliest.at && entry.id < earliest.id)) {
            earliest = entry;
          }
        }
      }
      if (!earliest) {
        break;
      }
      fakeNow = earliest.at;
      if (earliest.interval > 0) {
        earliest.at = fakeNow + earliest.interval;
      } else {
        timers.delete(earliest.id);
      }
      earliest.fn();
    }
    fakeNow = target;
  }

  const elementIds = [
    "player-stage",
    "tv-video",
    "sub-overlay",
    "initial-overlay",
    "status-message",
    "session-meta",
    "controls-bar",
    "subs-menu",
    "subs-menu-status",
    "progress-fill",
    "time-label",
    "toast-banner",
    "diag-panel",
    "diag-error-code",
    "diag-error-detail",
    "diag-body",
    "btn-start",
    "btn-rw",
    "btn-play-pause",
    "btn-ff",
    "btn-stop",
    "btn-subs",
    "btn-diag",
    "btn-sub-mode",
    "btn-sub-size",
    "btn-sub-offset-minus",
    "btn-sub-offset-plus",
    "btn-sub-close",
    "btn-diag-close",
    "btn-diag-reload"
  ];

  const elements = {};
  for (const id of elementIds) {
    elements[id] = makeElement(id);
  }
  elements["btn-start"].className = "tv-btn is-focused";
  elements["sub-overlay"].className = "sub-size-m";
  elements["controls-bar"].style.display = "none";
  elements["subs-menu"].style.display = "none";
  elements["diag-panel"].style.display = "none";
  elements["toast-banner"].style.display = "none";
  elements["initial-overlay"].style.display = "block";

  // Mock #player-stage fullscreen
  const fsCalls = [];
  const stage = elements["player-stage"];
  if (opts.stageFullscreenPrefix === "webkit") {
    stage.webkitRequestFullscreen = function () { fsCalls.push("webkitRequestFullscreen"); };
  } else if (opts.stageFullscreenPrefix === "moz") {
    stage.mozRequestFullScreen = function () { fsCalls.push("mozRequestFullScreen"); };
  } else if (opts.stageFullscreenPrefix === "ms") {
    stage.msRequestFullscreen = function () { fsCalls.push("msRequestFullscreen"); };
  } else {
    stage.requestFullscreen = function () { fsCalls.push("requestFullscreen"); };
  }

  // Mock <video>
  const video = elements["tv-video"];
  video.src = "";
  video.paused = true;
  video.ended = false;
  video.currentTime = 0;
  video.duration = 600;
  video.videoWidth = 1920;
  video.networkState = 2;
  video.readyState = 4;
  video.error = null;
  video.textTracks = [];
  video.playCalls = 0;
  video.pauseCalls = 0;
  video.loadCalls = 0;
  video.play = function () {
    video.playCalls += 1;
    video.paused = false;
    if (typeof opts.videoPlayImpl === "function") {
      return opts.videoPlayImpl(video);
    }
    return undefined;
  };
  video.pause = function () {
    video.pauseCalls += 1;
    video.paused = true;
  };
  video.load = function () {
    video.loadCalls += 1;
  };
  video.canPlayType = function (mime) {
    if (mime.indexOf("avc1.42E01E") !== -1) return "probably";
    if (mime.indexOf("mp4a.40.2") !== -1) return "probably";
    if (mime.indexOf("hvc1") !== -1) return "";
    return "maybe";
  };

  if (opts.videoOverrides) {
    Object.assign(video, opts.videoOverrides);
  }

  // Mock XMLHttpRequest
  const xhrRequests = [];
  function FakeXMLHttpRequest() {
    const rec = {
      method: "",
      url: "",
      async: true,
      headers: {},
      timeoutSetValue: undefined,
      aborted: false,
      readyState: 0,
      status: 0,
      responseText: "",
      bodyRaw: "",
      body: null,
      responseHeaders: {},
      onreadystatechange: null
    };
    xhrRequests.push(rec);

    const api = {
      get readyState() { return rec.readyState; },
      get status() { return rec.status; },
      get responseText() { return rec.responseText; },
      get onreadystatechange() { return rec.onreadystatechange; },
      set onreadystatechange(fn) { rec.onreadystatechange = fn; },
      open(method, url, isAsync) {
        rec.method = method;
        rec.url = url;
        rec.async = isAsync;
        rec.readyState = 1;
      },
      setRequestHeader(k, v) {
        rec.headers[k] = v;
      },
      getResponseHeader(name) {
        const target = String(name || "").toLowerCase();
        for (const k of Object.keys(rec.responseHeaders || {})) {
          if (k.toLowerCase() === target) {
            return rec.responseHeaders[k];
          }
        }
        return null;
      },
      abort() {
        rec.aborted = true;
      },
      send(body) {
        rec.bodyRaw = body;
        try {
          rec.body = JSON.parse(body);
        } catch {
          rec.body = null;
        }
        if (typeof xhrHandler === "function") {
          xhrHandler(rec, api);
        }
      }
    };

    Object.defineProperty(api, "timeout", {
      enumerable: true,
      configurable: true,
      get() {
        return rec.timeoutSetValue;
      },
      set(val) {
        if (opts.xhrTimeoutThrows) {
          throw new Error("timeout not supported on legacy WebKit");
        }
        rec.timeoutSetValue = val;
      }
    });

    return api;
  }

  let reloadCount = 0;
  let exitFullscreenCalls = 0;
  const doc = {
    documentElement: { clientWidth: 1280, clientHeight: 720 },
    fullscreenElement: null,
    webkitFullscreenElement: null,
    mozFullScreenElement: null,
    msFullscreenElement: null,
    onkeydown: null,
    getElementById(id) {
      return elements[id] || null;
    },
    createElement(tag) {
      return makeElement("", tag);
    },
    createTextNode(text) {
      return makeTextNode(text);
    },
    exitFullscreen() {
      exitFullscreenCalls += 1;
      doc.fullscreenElement = null;
    },
    webkitExitFullscreen() {
      exitFullscreenCalls += 1;
      doc.webkitFullscreenElement = null;
    },
    mozCancelFullScreen() {
      exitFullscreenCalls += 1;
      doc.mozFullScreenElement = null;
    },
    msExitFullscreen() {
      exitFullscreenCalls += 1;
      doc.msExitFullscreen = null;
    }
  };

  function FakeDate(...args) {
    if (args.length === 0) {
      return new Date(fakeNow);
    }
    return new Date(...args);
  }
  FakeDate.now = () => fakeNow;

  const sandbox = {
    console,
    XMLHttpRequest: FakeXMLHttpRequest,
    setTimeout: fakeSetTimeout,
    clearTimeout: fakeClearTimeout,
    setInterval: fakeSetInterval,
    clearInterval: fakeClearInterval,
    Date: FakeDate,
    navigator: {
      userAgent: opts.ua || "Mozilla/5.0 (SmartTV; LG NetCast)"
    },
    document: doc,
    location: {
      reload() {
        reloadCount += 1;
      }
    },
    innerWidth: 1280,
    innerHeight: 720,
    onload: null,
    onerror: null
  };
  sandbox.window = sandbox;

  const ctx = vm.createContext(sandbox);

  // <script> #1
  vm.runInContext(scripts[0].body, ctx, { filename: "script-1" });

  // <script> #2 con sustitucion opcional
  const script2Code = scripts[1].body.replace(
    MARKER,
    initialSession === null ? "null" : JSON.stringify(initialSession)
  );
  vm.runInContext(script2Code, ctx, { filename: "script-2" });

  // <script> #3
  if (!opts.skipScript3) {
    vm.runInContext(scripts[2].body, ctx, { filename: "script-3" });
  }

  function fireLoad() {
    if (typeof sandbox.onload === "function") {
      sandbox.onload();
    }
  }

  function triggerKey(keyCode) {
    const evt = {
      keyCode,
      which: keyCode,
      defaultPrevented: false,
      returnValue: true,
      preventDefault() {
        this.defaultPrevented = true;
      }
    };
    if (typeof doc.onkeydown === "function") {
      doc.onkeydown(evt);
    }
    return evt;
  }

  function startPlaybackViaOk() {
    triggerKey(13);
  }

  return {
    window: sandbox,
    document: doc,
    elements,
    stage,
    video,
    xhrRequests,
    fsCalls,
    get reloadCount() { return reloadCount; },
    get exitFullscreenCalls() { return exitFullscreenCalls; },
    get timerCount() { return timers.size; },
    advanceTime,
    fireLoad,
    triggerKey,
    startPlaybackViaOk
  };
}

function makeReadySession(overrides = {}) {
  return Object.assign({
    state: "LoadedProvisional",
    active: true,
    session_id: "sess-001",
    video_url: "/video/movie.mp4",
    mode: "Remux",
    codec_summary: "H.264 L4.0 / AAC 2.0",
    warnings: [],
    error: null
  }, overrides);
}

// ---------------------------------------------------------------------------
// (b) Suite funcional (@sc-legacy-tv-web-client-04..19)
// ---------------------------------------------------------------------------

runTest("@sc-legacy-tv-web-client-04 Empty muestra mensaje y recarga con OK (13)", () => {
  const h = createHarness({
    initialSession: {
      state: "Empty",
      active: false,
      session_id: null,
      video_url: null,
      warnings: [],
      error: null
    }
  });
  h.fireLoad();
  assert.equal(
    h.elements["status-message"].textContent,
    "Sin película cargada en el teléfono — pulsá OK para reintentar"
  );
  h.triggerKey(13);
  assert.equal(h.reloadCount, 1);
});

runTest("@sc-legacy-tv-web-client-05 gesto unico OK/onclick inicia play() defensivo y fullscreen en #player-stage", () => {
  for (const prefix of ["standard", "webkit", "moz", "ms"]) {
    const h = createHarness({
      initialSession: makeReadySession(),
      stageFullscreenPrefix: prefix
    });
    h.fireLoad();
    h.triggerKey(13);
    assert.equal(h.video.src, "/video/movie.mp4");
    assert.equal(h.video.playCalls, 1);
    assert.equal(h.fsCalls.length, 1, `Debe invocar fullscreen con prefijo ${prefix}`);
    assert.equal(h.elements["initial-overlay"].style.display, "none");
    assert.equal(h.elements["controls-bar"].style.display, "none");
  }

  // Tambien via onclick en btn-start
  const hClick = createHarness({ initialSession: makeReadySession() });
  hClick.fireLoad();
  hClick.elements["btn-start"].onclick();
  assert.equal(hClick.video.playCalls, 1);
  assert.equal(hClick.fsCalls.length, 1);
  assert.equal(hClick.elements["initial-overlay"].style.display, "none");
});

runTest("@sc-legacy-tv-web-client-06 preventDefault() en 8, 461, 32, 37, 38, 39, 40", () => {
  const h = createHarness({ initialSession: makeReadySession() });
  h.fireLoad();
  for (const code of [8, 461, 32, 37, 38, 39, 40]) {
    const evt = h.triggerKey(code);
    assert.equal(evt.defaultPrevented, true, `keyCode ${code} debe llamar preventDefault()`);
  }
});

runTest("@sc-legacy-tv-web-client-07 mapeo dedicado Play/Pause/Toggle/RW/FF/Stop/Up/Down", () => {
  const h = createHarness({ initialSession: makeReadySession() });
  h.fireLoad();
  h.startPlaybackViaOk();
  h.video.currentTime = 100;
  h.video.duration = 600;
  h.video.paused = false;

  // Pause dedicada (19)
  h.triggerKey(19);
  assert.equal(h.video.paused, true);

  // Play dedicada (415)
  h.triggerKey(415);
  assert.equal(h.video.paused, false);

  // Toggle (10252) -> pausa, luego (32) -> reanuda
  h.triggerKey(10252);
  assert.equal(h.video.paused, true);
  h.triggerKey(32);
  assert.equal(h.video.paused, false);

  // Seek corto Left (37) / Right (39) en playing_hidden_bar
  h.triggerKey(37);
  assert.equal(h.video.currentTime, 90);
  h.triggerKey(39);
  assert.equal(h.video.currentTime, 100);

  // Seek largo RW (412) / FF (417)
  h.triggerKey(412);
  assert.equal(h.video.currentTime, 70);
  h.triggerKey(417);
  assert.equal(h.video.currentTime, 100);

  // Up (38) y Down (40) muestran controles
  h.triggerKey(38);
  assert.equal(h.elements["controls-bar"].style.display, "block");
  h.triggerKey(461); // ocultar
  assert.equal(h.elements["controls-bar"].style.display, "none");
  h.triggerKey(40);
  assert.equal(h.elements["controls-bar"].style.display, "block");

  // Stop (413) pausa, vuelve a 0, sale de fullscreen y regresa a initial
  h.document.fullscreenElement = h.stage;
  h.triggerKey(413);
  assert.equal(h.video.paused, true);
  assert.equal(h.video.currentTime, 0);
  assert.equal(h.exitFullscreenCalls, 1);
  assert.equal(h.elements["initial-overlay"].style.display, "block");
  assert.equal(h.elements["controls-bar"].style.display, "none");
});

runTest("@sc-legacy-tv-web-client-08 Back (461/27/8) cierra diag, oculta barra y sale de fullscreen", () => {
  for (const backCode of [461, 27, 8]) {
    const h = createHarness({ initialSession: makeReadySession() });
    h.fireLoad();
    h.startPlaybackViaOk();
    h.document.fullscreenElement = h.stage;

    // Mostrar controles y abrir diag
    h.triggerKey(38);
    assert.equal(h.elements["controls-bar"].style.display, "block");
    h.triggerKey(406);
    assert.equal(h.elements["diag-panel"].style.display, "block");

    // 1ra pulsacion cierra diag y mantiene controles visibles
    h.triggerKey(backCode);
    assert.equal(h.elements["diag-panel"].style.display, "none");
    assert.equal(h.elements["controls-bar"].style.display, "block");

    // 2da pulsacion oculta barra hacia playing_hidden_bar
    h.triggerKey(backCode);
    assert.equal(h.elements["controls-bar"].style.display, "none");

    // 3ra pulsacion sale de fullscreen
    h.triggerKey(backCode);
    assert.equal(h.exitFullscreenCalls, 1);
  }
});

runTest("@sc-legacy-tv-web-client-09 Amarilla (405) alterna menu D-Pad de subtitulos sin abrir diag", () => {
  const h = createHarness({ initialSession: makeReadySession() });
  h.fireLoad();
  h.startPlaybackViaOk();
  h.triggerKey(405);
  assert.equal(h.elements["subs-menu"].style.display, "block");
  assert.equal(h.elements["diag-panel"].style.display, "none");
  h.triggerKey(405);
  assert.equal(h.elements["subs-menu"].style.display, "none");
  assert.equal(h.elements["diag-panel"].style.display, "none");
});

runTest("@sc-legacy-tv-web-client-10 Azul (406) e Info (457) alternan diag con SessionDto actualizado", () => {
  const h = createHarness({
    initialSession: makeReadySession({ session_id: "sess-old", mode: "Remux" }),
    xhrHandler(rec) {
      if (rec.body && rec.body.type === "CAPABILITY_PROBE") {
        rec.readyState = 4;
        rec.status = 200;
        rec.responseText = JSON.stringify({
          ok: true,
          session: makeReadySession({
            session_id: "sess-updated-42",
            mode: "DirectPlay",
            warnings: [{ code: "WARN_MEDIA_HIGH_PROFILE_OR_FPS", detail: "L5.1" }]
          })
        });
        if (rec.onreadystatechange) rec.onreadystatechange();
      }
    }
  });
  h.fireLoad();

  for (const key of [406, 457]) {
    h.triggerKey(key);
    assert.equal(h.elements["diag-panel"].style.display, "block");
    const body = h.elements["diag-body"].textContent;
    assert.match(body, /session_id: sess-updated-42/);
    assert.match(body, /mode: DirectPlay/);
    assert.match(body, /WARN_MEDIA_HIGH_PROFILE_OR_FPS/);
    h.triggerKey(key);
    assert.equal(h.elements["diag-panel"].style.display, "none");
  }
});

runTest("@sc-legacy-tv-web-client-11 AbortError en video.play() se ignora", () => {
  let rejectFn = null;
  const h = createHarness({
    initialSession: makeReadySession(),
    videoPlayImpl() {
      return {
        then(_onOk, onErr) {
          rejectFn = onErr;
        }
      };
    }
  });
  h.fireLoad();
  h.startPlaybackViaOk();
  assert.ok(rejectFn, "Debe encadenar p.then(null, handlePlayError)");
  rejectFn({ name: "AbortError", message: "The play() request was interrupted" });

  const mediaErrors = h.xhrRequests.filter((r) => r.body && r.body.code === "ERR_TV_MEDIA_ERROR");
  assert.equal(mediaErrors.length, 0);
  assert.equal(h.elements["diag-panel"].style.display, "none");
});

runTest("@sc-legacy-tv-web-client-12 rechazo distinto de AbortError en video.play() emite ERR_TV_MEDIA_ERROR", () => {
  let rejectFn = null;
  const h = createHarness({
    initialSession: makeReadySession(),
    videoPlayImpl() {
      return {
        then(_onOk, onErr) {
          rejectFn = onErr;
        }
      };
    }
  });
  h.fireLoad();
  h.startPlaybackViaOk();
  rejectFn({ name: "NotSupportedError", message: "No supported source" });

  const mediaErrors = h.xhrRequests.filter((r) => r.body && r.body.code === "ERR_TV_MEDIA_ERROR");
  assert.equal(mediaErrors.length, 1);
  assert.equal(h.elements["diag-panel"].style.display, "block");
  assert.match(h.elements["diag-error-code"].textContent, /ERR_TV_MEDIA_ERROR/);
});

runTest("@sc-legacy-tv-web-client-13 CAPABILITY_PROBE 10 claves canPlay, timeout protegido, 204 inocuo y 200 con error", () => {
  // Caso A: xhr.timeout lanza excepcion -> respaldo setTimeout/abort() + apis.xhrTimeout === false
  const hTimeout = createHarness({
    initialSession: makeReadySession(),
    xhrTimeoutThrows: true
  });
  hTimeout.fireLoad();

  const probe = hTimeout.xhrRequests.find((r) => r.body && r.body.type === "CAPABILITY_PROBE");
  assert.ok(probe, "Debe enviar CAPABILITY_PROBE en window.onload");
  assert.equal(probe.method, "POST");
  assert.equal(probe.url, "/api/telemetry");
  assert.deepEqual(Object.keys(probe.body.canPlay).sort(), EXPECTED_CANPLAY_KEYS);
  assert.equal(typeof probe.body.ua, "string");
  assert.deepEqual(probe.body.viewport, { w: 1280, h: 720 });
  assert.equal(probe.body.apis.fullscreen, true);
  assert.equal(probe.body.apis.textTracks, true);
  assert.equal(probe.body.apis.xhrTimeout, false);

  hTimeout.advanceTime(5000);
  assert.equal(probe.aborted, true, "Debe abortar por setTimeout de 5000ms si no responde");
  assert.equal(hTimeout.elements["diag-panel"].style.display, "none");

  // Caso B: 204 No Content inocuo (no llama JSON.parse ni abre diag)
  const h204 = createHarness({
    initialSession: makeReadySession(),
    xhrHandler(rec) {
      rec.readyState = 4;
      rec.status = 204;
      rec.responseText = "NOT_JSON{{{";
      if (rec.onreadystatechange) rec.onreadystatechange();
    }
  });
  h204.fireLoad();
  const probe204 = h204.xhrRequests.find((r) => r.body && r.body.type === "CAPABILITY_PROBE");
  assert.equal(probe204.timeoutSetValue, 5000);
  assert.equal(h204.elements["diag-panel"].style.display, "none");

  // Caso C: 200 OK con session.error != null abre diag sin reproducir
  const hErr = createHarness({
    initialSession: makeReadySession(),
    xhrHandler(rec) {
      if (rec.body && rec.body.type === "CAPABILITY_PROBE") {
        rec.readyState = 4;
        rec.status = 200;
        rec.responseText = JSON.stringify({
          ok: true,
          session: makeReadySession({
            error: { code: "ERR_MEDIA_UNSUPPORTED", detail: "Codec HEVC 10-bit" }
          })
        });
        if (rec.onreadystatechange) rec.onreadystatechange();
      }
    }
  });
  hErr.fireLoad();
  assert.equal(hErr.video.playCalls, 0);
  assert.equal(hErr.elements["diag-panel"].style.display, "block");
  assert.match(hErr.elements["diag-error-code"].textContent, /ERR_MEDIA_UNSUPPORTED/);
  assert.match(hErr.elements["diag-error-detail"].textContent, /Codec HEVC 10-bit/);
});

runTest("@sc-legacy-tv-web-client-14 window.onerror reporta ERR_TV_JS_RUNTIME con guarda anti-bucle", () => {
  const h = createHarness({
    initialSession: makeReadySession(),
    xhrHandler(rec) {
      // Simular fallo sincronico en el envio XHR
      if (rec.body && rec.body.code === "ERR_TV_JS_RUNTIME") {
        rec.readyState = 4;
        rec.status = 500;
        if (rec.onreadystatechange) rec.onreadystatechange();
      }
    }
  });
  h.fireLoad();

  for (let i = 0; i < 6; i += 1) {
    h.window.onerror(`boom-${i}`, "index.html", 10, 5, { stack: "s" });
  }

  const runtimeErrs = h.xhrRequests.filter((r) => r.body && r.body.code === "ERR_TV_JS_RUNTIME");
  assert.equal(runtimeErrs.length, 3, "Debe respetar tope anti-bucle _errCount < 3");
  assert.equal(h.elements["diag-panel"].style.display, "block");
  assert.match(h.elements["diag-error-code"].textContent, /ERR_TV_JS_RUNTIME/);
});

runTest("@sc-legacy-tv-web-client-15 video.onerror reporta ERR_TV_MEDIA_ERROR para MediaError 1..4", () => {
  for (const mediaCode of [1, 2, 3, 4]) {
    const h = createHarness({ initialSession: makeReadySession() });
    h.fireLoad();
    h.video.networkState = 3;
    h.video.readyState = 1;
    h.video.currentTime = 42.5;
    h.video.error = { code: mediaCode, message: `media-fail-${mediaCode}` };
    h.video.dispatchEvent("error");

    const errReq = h.xhrRequests.find((r) => r.body && r.body.code === "ERR_TV_MEDIA_ERROR");
    assert.ok(errReq, `Debe enviar ERR_TV_MEDIA_ERROR para code ${mediaCode}`);
    assert.equal(errReq.body.media.error_code, mediaCode);
    assert.equal(errReq.body.media.network_state, 3);
    assert.equal(errReq.body.media.ready_state, 1);
    assert.equal(errReq.body.media.current_time, 42.5);
    assert.equal(errReq.body.media.message, `media-fail-${mediaCode}`);
    assert.equal(h.elements["diag-panel"].style.display, "block");
    assert.match(h.elements["diag-error-code"].textContent, /ERR_TV_MEDIA_ERROR/);
  }
});

runTest("@sc-legacy-tv-web-client-16 watchdog 3000ms dispara ERR_TV_BLACK_SCREEN_NO_VIDEO si videoWidth === 0", () => {
  const h = createHarness({ initialSession: makeReadySession() });
  h.fireLoad();
  h.video.paused = false;
  h.video.videoWidth = 0;
  h.video.currentTime = 1.0;
  h.video.dispatchEvent("playing");

  h.advanceTime(2999);
  assert.equal(
    h.xhrRequests.filter((r) => r.body && r.body.code === "ERR_TV_BLACK_SCREEN_NO_VIDEO").length,
    0
  );

  h.video.currentTime = 2.5;
  h.advanceTime(1);

  const blackErrs = h.xhrRequests.filter((r) => r.body && r.body.code === "ERR_TV_BLACK_SCREEN_NO_VIDEO");
  assert.equal(blackErrs.length, 1);
  assert.equal(h.elements["diag-panel"].style.display, "block");
  assert.match(h.elements["diag-error-code"].textContent, /ERR_TV_BLACK_SCREEN_NO_VIDEO/);
});

runTest("@sc-legacy-tv-web-client-17 watchdog se cancela/reinicia en pause/ended/emptied/seeking/error/playing", () => {
  for (const evt of ["pause", "ended", "emptied", "seeking", "error"]) {
    const h = createHarness({ initialSession: makeReadySession() });
    h.fireLoad();
    h.video.paused = false;
    h.video.videoWidth = 0;
    h.video.currentTime = 1.0;
    h.video.dispatchEvent("playing");

    h.advanceTime(1500);
    h.video.dispatchEvent(evt);
    h.video.paused = false;
    h.video.currentTime = 3.0;
    h.advanceTime(3000);

    const blackErrs = h.xhrRequests.filter((r) => r.body && r.body.code === "ERR_TV_BLACK_SCREEN_NO_VIDEO");
    assert.equal(blackErrs.length, 0, `Evento ${evt} debe cancelar watchdog previo`);
  }

  // Reinicio en segundo 'playing' (handle unico)
  const hRestart = createHarness({ initialSession: makeReadySession() });
  hRestart.fireLoad();
  hRestart.video.paused = false;
  hRestart.video.videoWidth = 0;
  hRestart.video.currentTime = 1.0;
  hRestart.video.dispatchEvent("playing");
  hRestart.advanceTime(2000);
  hRestart.video.currentTime = 2.0;
  hRestart.video.dispatchEvent("playing");
  hRestart.advanceTime(2000); // Solo 2000ms desde el 2do playing
  assert.equal(
    hRestart.xhrRequests.filter((r) => r.body && r.body.code === "ERR_TV_BLACK_SCREEN_NO_VIDEO").length,
    0
  );
  hRestart.video.currentTime = 4.0;
  hRestart.advanceTime(1000); // 3000ms desde el 2do playing
  assert.equal(
    hRestart.xhrRequests.filter((r) => r.body && r.body.code === "ERR_TV_BLACK_SCREEN_NO_VIDEO").length,
    1
  );
});

runTest("@sc-legacy-tv-web-client-18 ERR_NET_THROUGHPUT_STALL por rafaga >= 3 en 30s con debounce 1000ms", () => {
  const h = createHarness({ initialSession: makeReadySession() });
  h.fireLoad();
  h.video.paused = false;

  h.video.dispatchEvent("waiting");
  h.advanceTime(500);
  h.video.dispatchEvent("stalled");
  h.advanceTime(500);
  h.video.dispatchEvent("waiting"); // 3er evento -> emite

  let stalls = h.xhrRequests.filter((r) => r.body && r.body.code === "ERR_NET_THROUGHPUT_STALL");
  assert.equal(stalls.length, 1);
  assert.equal(h.elements["toast-banner"].style.display, "block");
  assert.match(h.elements["toast-banner"].textContent, /ERR_NET_THROUGHPUT_STALL/);

  // 4to evento dentro de 1000ms -> debounced
  h.advanceTime(400);
  h.video.dispatchEvent("waiting");
  stalls = h.xhrRequests.filter((r) => r.body && r.body.code === "ERR_NET_THROUGHPUT_STALL");
  assert.equal(stalls.length, 1, "Debe respetar debounce de 1000ms");
});

runTest("@sc-legacy-tv-web-client-19 ERR_NET_THROUGHPUT_STALL por espera continua >= 2500ms y reset en playing", () => {
  const h = createHarness({ initialSession: makeReadySession() });
  h.fireLoad();
  h.video.paused = false;
  h.video.ended = false;

  h.video.dispatchEvent("waiting");
  h.advanceTime(2499);
  assert.equal(
    h.xhrRequests.filter((r) => r.body && r.body.code === "ERR_NET_THROUGHPUT_STALL").length,
    0
  );

  h.advanceTime(1);
  assert.equal(
    h.xhrRequests.filter((r) => r.body && r.body.code === "ERR_NET_THROUGHPUT_STALL").length,
    1
  );

  // Reproduccion estable reinicia la ventana deslizante de 30s
  h.advanceTime(1500);
  h.video.dispatchEvent("playing");
  h.video.dispatchEvent("waiting");
  h.video.dispatchEvent("stalled");
  assert.equal(
    h.xhrRequests.filter((r) => r.body && r.body.code === "ERR_NET_THROUGHPUT_STALL").length,
    1,
    "Tras playing estable, 2 eventos no deben alcanzar el umbral >= 3"
  );
});

// ---------------------------------------------------------------------------
// (c) Pipeline dual de subtitulos ES5 (@sc-subtitles-dual-pipeline-11..14)
// ---------------------------------------------------------------------------

function makeSubsText(overlayEl) {
  return overlayEl.childNodes
    .map((n) => (n.nodeType === 3 ? n.textContent : (n.tagName === "BR" ? "\n" : "")))
    .join("");
}

runTest("@sc-subtitles-dual-pipeline-11 anti-XSS en #sub-overlay sin innerHTML ni nodos <script>", () => {
  assert.equal(/\.innerHTML\b/.test(scripts[2].body), false, "<script> #3 no debe usar innerHTML");

  const payload = "<i>Hola</i><script>alert(1)</script>\nSegunda linea";
  const h = createHarness({
    initialSession: makeReadySession({
      subs_json_url: "/media/sess-001/subs.json",
      subs_vtt_url: "/media/sess-001/subs.vtt"
    }),
    xhrHandler(rec) {
      if (rec.method === "GET" && rec.url === "/media/sess-001/subs.json") {
        rec.readyState = 4;
        rec.status = 200;
        rec.responseText = JSON.stringify({
          cues: [[1000, 4000, payload]]
        });
        if (rec.onreadystatechange) rec.onreadystatechange();
      }
    }
  });
  h.fireLoad();
  h.startPlaybackViaOk();
  h.video.currentTime = 2.0;
  h.video.dispatchEvent("timeupdate");

  const overlay = h.elements["sub-overlay"];
  assert.equal(overlay.style.display, "block");
  assert.equal(
    overlay.childNodes.some((n) => n.nodeType === 1 && n.tagName === "SCRIPT"),
    false,
    "No debe crear nodos <script>"
  );
  assert.equal(
    overlay.childNodes.some((n) => n.nodeType === 1 && n.tagName === "I"),
    false,
    "No debe interpretar etiquetas <i> como elementos DOM"
  );
  assert.equal(
    overlay.childNodes.some((n) => n.nodeType === 1 && n.tagName === "BR"),
    true,
    "Debe representar saltos de linea con <br>"
  );
  assert.equal(makeSubsText(overlay), payload);
});

runTest("@sc-subtitles-dual-pipeline-12 busqueda binaria maxEndPrefix con cues largos solapados no contiguos en fullscreen #player-stage", () => {
  const h = createHarness({
    initialSession: makeReadySession({
      subs_json_url: "/media/sess-001/subs.json",
      subs_vtt_url: "/media/sess-001/subs.vtt"
    }),
    xhrHandler(rec) {
      if (rec.method === "GET" && rec.url === "/media/sess-001/subs.json") {
        rec.readyState = 4;
        rec.status = 200;
        rec.responseText = JSON.stringify({
          cues: [
            [1000, 10000, "Cue largo"],
            [4000, 4500, "Cue corto 1"],
            [5000, 6000, "Cue corto 2"]
          ]
        });
        if (rec.onreadystatechange) rec.onreadystatechange();
      }
    }
  });
  h.fireLoad();
  h.startPlaybackViaOk();
  assert.equal(h.fsCalls.length, 1, "Fullscreen debe solicitarse sobre #player-stage");
  h.document.fullscreenElement = h.stage;

  // En t=5.5s, [1-10s] y [5-6s] estan activos (aunque [4-4.5s] en el medio ya termino)
  h.video.currentTime = 5.5;
  h.advanceTime(100);
  const overlay = h.elements["sub-overlay"];
  assert.equal(overlay.style.display, "block");
  assert.equal(makeSubsText(overlay), "Cue largo\nCue corto 2");

  // En t=4.2s, [1-10s] y [4-4.5s] estan activos
  h.video.currentTime = 4.2;
  h.video.dispatchEvent("timeupdate");
  assert.equal(makeSubsText(overlay), "Cue largo\nCue corto 1");

  // En t=11.0s, ningun cue activo -> se oculta #sub-overlay
  h.video.currentTime = 11.0;
  h.advanceTime(100);
  assert.equal(overlay.style.display, "none");
});

runTest("@sc-subtitles-dual-pipeline-13 menu Amarilla 405 cambia tamano S-M-L, desfase +-0.5s y recarga VTT con offset_ms", () => {
  const trackObj = { mode: "disabled" };
  const h = createHarness({
    initialSession: makeReadySession({
      subs_json_url: "/media/sess-001/subs.json",
      subs_vtt_url: "/media/sess-001/subs.vtt"
    }),
    videoOverrides: {
      textTracks: [trackObj]
    },
    xhrHandler(rec) {
      if (rec.method === "GET" && rec.url === "/media/sess-001/subs.json") {
        rec.readyState = 4;
        rec.status = 200;
        rec.responseText = JSON.stringify({
          cues: [[2000, 3000, "Hola mundo"]]
        });
        if (rec.onreadystatechange) rec.onreadystatechange();
      }
    }
  });
  h.fireLoad();
  h.startPlaybackViaOk();
  h.video.currentTime = 2.5;
  h.video.dispatchEvent("timeupdate");
  assert.equal(makeSubsText(h.elements["sub-overlay"]), "Hola mundo");

  // Abrir menu D-Pad con Amarilla (405)
  h.triggerKey(405);
  assert.equal(h.elements["subs-menu"].style.display, "block");
  assert.equal(h.elements["diag-panel"].style.display, "none");

  // Navegar a Tamano (indice 1) y pulsar OK -> L -> S -> M
  h.triggerKey(39);
  h.triggerKey(13); // M -> L
  assert.match(h.elements["sub-overlay"].className, /sub-size-l/);
  assert.equal(h.elements["sub-overlay"].style.fontSize, "42px");
  h.triggerKey(13); // L -> S
  assert.match(h.elements["sub-overlay"].className, /sub-size-s/);
  assert.equal(h.elements["sub-overlay"].style.fontSize, "24px");

  // Ajustar desfase +0.5s (indice 3) -> en Overlay: nowMs = 2500 - 500 = 2000 (sigue visible)
  h.triggerKey(39); // indice 2 (-0.5 s)
  h.triggerKey(39); // indice 3 (+0.5 s)
  h.triggerKey(13); // subOffsetMs = +500
  assert.match(h.elements["subs-menu-status"].textContent, /\+0\.5 s/);
  assert.equal(makeSubsText(h.elements["sub-overlay"]), "Hola mundo");

  // Otro +0.5s -> subOffsetMs = +1000 -> nowMs = 1500 (fuera de [2000, 3000])
  h.triggerKey(13);
  assert.match(h.elements["subs-menu-status"].textContent, /\+1\.0 s/);
  assert.equal(h.elements["sub-overlay"].style.display, "none");

  // Volver a Modo (indice 0) y conmutar a <track>
  h.triggerKey(37);
  h.triggerKey(37);
  h.triggerKey(37);
  h.triggerKey(13);
  assert.equal(trackObj.mode, "showing");
  assert.equal(h.elements["sub-overlay"].style.display, "none");
  let trackEls = h.video.childNodes.filter((n) => n.tagName === "TRACK");
  assert.equal(trackEls.length, 1);
  assert.equal(trackEls[0].getAttribute("src"), "/media/sess-001/subs.vtt?offset_ms=1000");

  // Cambiar desfase -0.5s en modo <track> -> recarga <track> con ?offset_ms=500
  h.triggerKey(39);
  h.triggerKey(39);
  h.triggerKey(13);
  trackEls = h.video.childNodes.filter((n) => n.tagName === "TRACK");
  assert.equal(trackEls.length, 1);
  assert.equal(trackEls[0].getAttribute("src"), "/media/sess-001/subs.vtt?offset_ms=500");

  // Cerrar con Back (461) sin afectar diag-panel
  h.triggerKey(461);
  assert.equal(h.elements["subs-menu"].style.display, "none");
});

runTest("@sc-subtitles-dual-pipeline-14 conmutacion a <track> sin soporte revierte a #sub-overlay y emite ERR_SUB_TRACK_IGNORED_BY_TV", () => {
  // Caso A: video.textTracks vacio
  const hEmpty = createHarness({
    initialSession: makeReadySession({
      subs_json_url: "/media/sess-001/subs.json",
      subs_vtt_url: "/media/sess-001/subs.vtt"
    }),
    videoOverrides: { textTracks: [] },
    xhrHandler(rec) {
      if (rec.method === "GET" && rec.url === "/media/sess-001/subs.json") {
        rec.readyState = 4;
        rec.status = 200;
        rec.responseText = JSON.stringify({ cues: [[0, 5000, "Fallback visible"]] });
        if (rec.onreadystatechange) rec.onreadystatechange();
      }
    }
  });
  hEmpty.fireLoad();
  hEmpty.startPlaybackViaOk();
  hEmpty.video.currentTime = 1.0;
  hEmpty.video.dispatchEvent("timeupdate");

  hEmpty.triggerKey(405);
  hEmpty.triggerKey(13); // btn-sub-mode -> intentar <track>
  assert.equal(hEmpty.elements["sub-overlay"].style.display, "block");
  assert.equal(makeSubsText(hEmpty.elements["sub-overlay"]), "Fallback visible");
  const errsEmpty = hEmpty.xhrRequests.filter((r) => r.body && r.body.code === "ERR_SUB_TRACK_IGNORED_BY_TV");
  assert.equal(errsEmpty.length, 1);

  // Caso B: track.mode setter ignora "showing" y se queda en "disabled"
  const stubbornTrack = {
    get mode() { return "disabled"; },
    set mode(_v) {}
  };
  const hStubborn = createHarness({
    initialSession: makeReadySession({
      subs_json_url: "/media/sess-001/subs.json",
      subs_vtt_url: "/media/sess-001/subs.vtt"
    }),
    videoOverrides: { textTracks: [stubbornTrack] },
    xhrHandler(rec) {
      if (rec.method === "GET" && rec.url === "/media/sess-001/subs.json") {
        rec.readyState = 4;
        rec.status = 200;
        rec.responseText = JSON.stringify({ cues: [[0, 5000, "Sigue en overlay"]] });
        if (rec.onreadystatechange) rec.onreadystatechange();
      }
    }
  });
  hStubborn.fireLoad();
  hStubborn.startPlaybackViaOk();
  hStubborn.video.currentTime = 1.0;
  hStubborn.video.dispatchEvent("webkitbeginfullscreen");
  assert.equal(hStubborn.elements["sub-overlay"].style.display, "block");
  assert.equal(makeSubsText(hStubborn.elements["sub-overlay"]), "Sigue en overlay");
  const errsStubborn = hStubborn.xhrRequests.filter((r) => r.body && r.body.code === "ERR_SUB_TRACK_IGNORED_BY_TV");
  assert.equal(errsStubborn.length, 1);
});

// ---------------------------------------------------------------------------
// (d) MKV Virtual HLS v3 y fallbacks deterministas (T3)
// ---------------------------------------------------------------------------

runTest("T3 isSessionReady acepta hls_url, mkv_url y fmp4_url sin video_url", () => {
  const cases = [
    {
      name: "hls_url",
      session: {
        state: "Negotiated",
        active: true,
        session_id: "mkv-hls",
        video_url: null,
        hls_url: "/media/mkv-hls/master.m3u8",
        mkv_url: null,
        fmp4_url: null,
        has_cues: true,
        error: null
      },
      canPlayMime: (mime) => (mime.indexOf("mpegurl") !== -1 ? "probably" : ""),
      expectedSrc: "/media/mkv-hls/master.m3u8"
    },
    {
      name: "mkv_url",
      session: {
        state: "Negotiated",
        active: true,
        session_id: "mkv-direct",
        video_url: null,
        hls_url: null,
        mkv_url: "/media/mkv-direct/video.mkv",
        fmp4_url: null,
        has_cues: true,
        error: null
      },
      canPlayMime: (mime) => (mime.indexOf("x-matroska") !== -1 ? "maybe" : ""),
      expectedSrc: "/media/mkv-direct/video.mkv"
    },
    {
      name: "fmp4_url",
      session: {
        state: "Negotiated",
        active: true,
        session_id: "mkv-fmp4",
        video_url: null,
        hls_url: null,
        mkv_url: null,
        fmp4_url: "/media/mkv-fmp4/stream.mp4",
        has_cues: true,
        error: null
      },
      canPlayMime: () => "",
      expectedSrc: "/media/mkv-fmp4/stream.mp4"
    }
  ];

  for (const tc of cases) {
    const h = createHarness({
      initialSession: tc.session,
      videoOverrides: { canPlayType: tc.canPlayMime }
    });
    h.fireLoad();
    h.startPlaybackViaOk();
    assert.equal(h.video.src, tc.expectedSrc, `Debe iniciar con ${tc.name}`);
    assert.equal(h.video.playCalls, 1, `Debe invocar play() para ${tc.name}`);
    assert.equal(h.elements["initial-overlay"].style.display, "none");
  }
});

runTest("T3 cascada virtual_hls_v3 -> direct_mkv -> fmp4_progressive suprime diagPanel en fallbacks intermedios", () => {
  const mkvSession = {
    state: "Negotiated",
    active: true,
    session_id: "mkv-cascade-1",
    video_url: null,
    hls_url: "/media/mkv-cascade-1/master.m3u8",
    mkv_url: "/media/mkv-cascade-1/video.mkv",
    fmp4_url: "/media/mkv-cascade-1/stream.mp4",
    duration_ms: 600000,
    has_cues: true,
    mode: "virtual_hls_v3",
    warnings: [],
    error: null
  };

  const h = createHarness({
    initialSession: mkvSession,
    videoOverrides: {
      canPlayType(mime) {
        if (mime.indexOf("mpegurl") !== -1) return "probably";
        if (mime.indexOf("x-matroska") !== -1) return "maybe";
        return "probably";
      }
    }
  });
  h.fireLoad();
  h.startPlaybackViaOk();
  assert.equal(h.video.src, "/media/mkv-cascade-1/master.m3u8");

  // 1er error: virtual_hls_v3 -> direct_mkv (suprime diagPanel)
  h.video.error = { code: 4, message: "hls not supported" };
  h.video.dispatchEvent("error");
  assert.equal(h.video.src, "/media/mkv-cascade-1/video.mkv");
  assert.equal(h.elements["diag-panel"].style.display, "none");
  assert.equal(
    h.xhrRequests.filter((r) => r.body && r.body.code === "ERR_TV_MEDIA_ERROR").length,
    0,
    "No debe reportar ERR_TV_MEDIA_ERROR fatal en fallback intermedio"
  );
  assert.equal(
    h.xhrRequests.filter((r) => r.body && r.body.code === "fallback_mode_transition").length,
    1
  );

  // 2do error: direct_mkv -> fmp4_progressive (suprime diagPanel)
  h.video.error = { code: 3, message: "mkv decode fail" };
  h.video.dispatchEvent("error");
  assert.equal(h.video.src, "/media/mkv-cascade-1/stream.mp4");
  assert.equal(h.elements["diag-panel"].style.display, "none");
  assert.equal(
    h.xhrRequests.filter((r) => r.body && r.body.code === "fallback_mode_transition").length,
    2
  );

  // 3er error: sin mas modos en la cascada -> abre diagPanel con ERR_TV_MEDIA_ERROR (sin bucle infinito)
  h.video.error = { code: 2, message: "fmp4 network fail" };
  h.video.dispatchEvent("error");
  assert.equal(h.elements["diag-panel"].style.display, "block");
  assert.match(h.elements["diag-error-code"].textContent, /ERR_TV_MEDIA_ERROR/);
  assert.equal(
    h.xhrRequests.filter((r) => r.body && r.body.code === "ERR_TV_MEDIA_ERROR").length,
    1
  );
});

runTest("T3 seekProgressive envia HEAD, lee X-Vid2Local-Base-Offset-Ms, actualiza progreso y VTT offset_ms", () => {
  const trackObj = { mode: "disabled" };
  const h = createHarness({
    initialSession: {
      state: "Negotiated",
      active: true,
      session_id: "mkv-prog-1",
      video_url: null,
      hls_url: "/media/mkv-prog-1/master.m3u8",
      mkv_url: null,
      fmp4_url: "/media/mkv-prog-1/stream.mp4",
      subs_vtt_url: "/media/mkv-prog-1/subs.vtt",
      duration_ms: 600000,
      has_cues: true,
      mode: "fmp4_progressive",
      warnings: [],
      error: null
    },
    videoOverrides: {
      duration: Infinity,
      textTracks: [trackObj],
      canPlayType: () => ""
    },
    xhrHandler(rec) {
      if (rec.method === "HEAD" && rec.url === "/media/mkv-prog-1/stream.mp4?t=30") {
        rec.readyState = 4;
        rec.status = 200;
        rec.responseHeaders = { "X-Vid2Local-Base-Offset-Ms": "28500" };
        if (rec.onreadystatechange) rec.onreadystatechange();
      } else if (rec.method === "HEAD" && rec.url === "/media/mkv-prog-1/stream.mp4?t=60") {
        // Sin header -> fallback Math.round(targetSec * 1000)
        rec.readyState = 4;
        rec.status = 200;
        rec.responseHeaders = {};
        if (rec.onreadystatechange) rec.onreadystatechange();
      }
    }
  });

  h.fireLoad();
  h.startPlaybackViaOk();
  assert.equal(h.video.src, "/media/mkv-prog-1/stream.mp4");

  // Activar <track> antes del seek para comprobar recarga con offset_ms ajustado
  h.triggerKey(405);
  h.triggerKey(13);
  h.triggerKey(461);
  assert.equal(trackObj.mode, "showing");

  // FF (+30s) -> HEAD previo con X-Vid2Local-Base-Offset-Ms: 28500
  h.video.currentTime = 0;
  h.triggerKey(417);
  const head1 = h.xhrRequests.find((r) => r.method === "HEAD" && r.url === "/media/mkv-prog-1/stream.mp4?t=30");
  assert.ok(head1, "Debe ejecutar HEAD previo antes de recargar video.src");
  assert.equal(h.video.src, "/media/mkv-prog-1/stream.mp4?t=30");
  assert.ok(h.video.loadCalls >= 1, "Debe llamar video.load() tras actualizar video.src");

  // updateProgressUI() suma baseTimeOffsetMs/1000 (28.5 + 1.5 = 30s) y usa duration_ms/1000 (600s = 10:00)
  h.video.currentTime = 1.5;
  h.video.dispatchEvent("timeupdate");
  assert.equal(h.elements["time-label"].textContent, "00:30 / 10:00");
  assert.equal(h.elements["progress-fill"].style.width, "5%");

  // <track> VTT debe restar baseTimeOffsetMs (0 - 28500 = -28500)
  let trackEls = h.video.childNodes.filter((n) => n.tagName === "TRACK");
  assert.equal(trackEls.length, 1);
  assert.equal(trackEls[0].getAttribute("src"), "/media/mkv-prog-1/subs.vtt?offset_ms=-28500");

  // Otro seek (+30s desde 30s -> t=60) sin header -> fallback baseTimeOffsetMs = 60000
  h.triggerKey(417);
  const head2 = h.xhrRequests.find((r) => r.method === "HEAD" && r.url === "/media/mkv-prog-1/stream.mp4?t=60");
  assert.ok(head2, "Debe ejecutar HEAD para t=60");
  h.video.currentTime = 0;
  h.video.dispatchEvent("timeupdate");
  assert.equal(h.elements["time-label"].textContent, "01:00 / 10:00");

  // Stop resetea baseTimeOffsetMs = 0
  h.triggerKey(413);
  assert.equal(h.elements["time-label"].textContent, "00:00 / 10:00");
});

runTest("T3 fmp4_progressive con has_cues===false deshabilita FF/RW con aviso visual sin recargar stream.mp4?t=", () => {
  const h = createHarness({
    initialSession: {
      state: "Negotiated",
      active: true,
      session_id: "mkv-nocues",
      video_url: null,
      hls_url: null,
      mkv_url: null,
      fmp4_url: "/media/mkv-nocues/stream.mp4",
      duration_ms: 300000,
      has_cues: false,
      mode: "fmp4_progressive",
      warnings: [{ code: "ERR_MEDIA_MKV_NO_CUES", detail: "Sin tabla Cues" }],
      error: null
    },
    videoOverrides: {
      duration: NaN,
      canPlayType: () => ""
    }
  });

  h.fireLoad();
  h.startPlaybackViaOk();
  assert.equal(h.video.src, "/media/mkv-nocues/stream.mp4");
  assert.equal(h.elements["btn-rw"].disabled, true);
  assert.equal(h.elements["btn-ff"].disabled, true);

  h.triggerKey(417); // FF
  h.triggerKey(412); // RW

  const headReqs = h.xhrRequests.filter((r) => r.method === "HEAD");
  assert.equal(headReqs.length, 0, "No debe emitir HEAD stream.mp4?t= cuando has_cues === false");
  assert.equal(h.video.src, "/media/mkv-nocues/stream.mp4");
  assert.equal(h.elements["toast-banner"].style.display, "block");
  assert.match(h.elements["toast-banner"].textContent, /Cues/i);
  assert.equal(h.elements["diag-panel"].style.display, "none");
});

console.log(`ALL ${passed} TESTS PASSED`);
