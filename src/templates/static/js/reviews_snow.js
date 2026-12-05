(function () {
  'use strict';

  const STORAGE_KEY = 'ankicollab_reviews_snow';
  const STATE_SHOWN = 'shown';
  const STATE_HIDDEN = 'hidden';

  const DRIFT_BINS = 120;
  const DRIFT_DEFAULT_HEIGHT = 18;

  const DEFAULT_PALETTE = {
    light: {
      primary: '#68a6e0',
      secondary: '#94c6f0',
      driftFill: 'rgba(212, 232, 250, 0.88)',
      driftRim: 'rgba(132, 184, 230, 0.72)',
    },
    dark: {
      primary: '#dceeff',
      secondary: '#a2d2f8',
      driftFill: 'rgba(232, 242, 252, 0.92)',
      driftRim: 'rgba(255, 255, 255, 0.96)',
    },
  };

  function readSavedPreference() {
    try {
      const value = window.localStorage.getItem(STORAGE_KEY);
      if (value === STATE_SHOWN || value === STATE_HIDDEN) {
        return value;
      }
    } catch (_err) {
      // Storage may be disabled in private or sandboxed browsing modes.
    }
    return null;
  }

  function writeSavedPreference(enabled) {
    try {
      window.localStorage.setItem(STORAGE_KEY, enabled ? STATE_SHOWN : STATE_HIDDEN);
    } catch (_err) {
      // Ignore storage write failures; the toggle still works for the current session.
    }
  }

  function addMediaListener(mql, handler) {
    if (!mql) return;
    if (typeof mql.addEventListener === 'function') {
      mql.addEventListener('change', handler);
    } else if (typeof mql.addListener === 'function') {
      mql.addListener(handler);
    }
  }

  function safeMatchMedia(query) {
    if (typeof window.matchMedia !== 'function') {
      return { matches: false };
    }
    return window.matchMedia(query) || { matches: false };
  }

  function pickTokenColor(styles, primaryName, fallbackName, fallbackHex) {
    if (!styles || typeof styles.getPropertyValue !== 'function') {
      return fallbackHex;
    }
    const direct = String(styles.getPropertyValue(primaryName) || '').trim();
    if (direct && !direct.includes('light-dark(') && !direct.includes('var(')) {
      return direct;
    }
    const themed = String(styles.getPropertyValue(fallbackName) || '').trim();
    if (themed && !themed.includes('light-dark(') && !themed.includes('var(')) {
      return themed;
    }
    return fallbackHex;
  }

  function createRng(seed) {
    let state = seed >>> 0;
    return function () {
      state = (state + 0x6d2b79f5) >>> 0;
      let t = Math.imul(state ^ (state >>> 15), 1 | state);
      t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
      return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
    };
  }

  function clearFrostCanvas(canvasEl) {
    if (!canvasEl || typeof canvasEl.getContext !== 'function') return;
    const frostCtx = canvasEl.getContext('2d');
    if (frostCtx && typeof frostCtx.clearRect === 'function') {
      frostCtx.clearRect(0, 0, canvasEl.width || 0, canvasEl.height || 0);
    }
  }

  function drawCrystalFilament(ctx, rand, x, y, angle, length, width, alpha, depth, baseRgb, maxW, maxH) {
    if (depth <= 0 || length < 1.8 || alpha < 0.015) return;

    const ex = x + Math.cos(angle) * length;
    const ey = y + Math.sin(angle) * length;

    ctx.strokeStyle = 'rgba(' + baseRgb + ', ' + alpha.toFixed(3) + ')';
    ctx.lineWidth = width;
    ctx.beginPath();
    ctx.moveTo(x, y);
    ctx.lineTo(ex, ey);
    ctx.stroke();

    if (depth > 1) {
      const side = rand() < 0.5 ? 1 : -1;
      const spread = 0.55 + rand() * 0.4;
      const midX = x + (ex - x) * (0.42 + rand() * 0.28);
      const midY = y + (ey - y) * (0.42 + rand() * 0.28);
      const branchLen = length * (0.42 + rand() * 0.24);
      const dist = Math.hypot(midX / Math.max(maxW, 1), midY / Math.max(maxH, 1));
      const fade = Math.max(0.1, 1 - dist * 0.85);
      drawCrystalFilament(
        ctx,
        rand,
        midX,
        midY,
        angle + side * spread,
        branchLen,
        Math.max(0.24, width * 0.72),
        alpha * 0.78 * fade,
        depth - 1,
        baseRgb,
        maxW,
        maxH
      );
      if (rand() < 0.55) {
        drawCrystalFilament(
          ctx,
          rand,
          ex,
          ey,
          angle - side * (0.38 + rand() * 0.32),
          branchLen * 0.78,
          Math.max(0.22, width * 0.65),
          alpha * 0.65 * fade,
          depth - 1,
          baseRgb,
          maxW,
          maxH
        );
      }
    }
  }

  function renderFrostCanvas(canvasEl, corner, isDark) {
    if (!canvasEl || typeof canvasEl.getContext !== 'function') return;
    const frostCtx = canvasEl.getContext('2d');
    if (!frostCtx) return;

    const defaults = corner === 'tr' ? { w: 176, h: 108 } : { w: 136, h: 84 };
    const rect = typeof canvasEl.getBoundingClientRect === 'function' ? canvasEl.getBoundingClientRect() : null;
    const w = (rect && rect.width > 0 ? rect.width : canvasEl.clientWidth) || defaults.w;
    const h = (rect && rect.height > 0 ? rect.height : canvasEl.clientHeight) || defaults.h;
    const dpr = Math.min(window.devicePixelRatio || 1, 2);

    const pixelW = Math.round(w * dpr);
    const pixelH = Math.round(h * dpr);
    if (canvasEl.width !== pixelW) canvasEl.width = pixelW;
    if (canvasEl.height !== pixelH) canvasEl.height = pixelH;
    if (typeof frostCtx.setTransform === 'function') {
      frostCtx.setTransform(dpr, 0, 0, dpr, 0, 0);
    }
    if (typeof frostCtx.clearRect === 'function') {
      frostCtx.clearRect(0, 0, w, h);
    }

    const theme = isDark
      ? {
          baseRgb: '220, 236, 252',
          highlightRgb: '242, 249, 255',
          mistCore: 0.2,
          mistMid: 0.075,
          scale: 1,
        }
      : {
          baseRgb: '110, 166, 222',
          highlightRgb: '148, 196, 238',
          mistCore: 0.24,
          mistMid: 0.09,
          scale: 0.85,
        };

    const rand = createRng(corner === 'tr' ? 0x9e3779b9 : 0x85ebca6b);

    if (typeof frostCtx.save === 'function') frostCtx.save();
    if (typeof frostCtx.translate === 'function' && typeof frostCtx.scale === 'function') {
      if (corner === 'tr') {
        frostCtx.translate(w, 0);
        frostCtx.scale(-1, 1);
      } else {
        frostCtx.translate(0, h);
        frostCtx.scale(1, -1);
      }
    }

    // 1. Soft elliptical radial frost haze + delicate edge condensation
    if (typeof frostCtx.createRadialGradient === 'function') {
      const rMax = Math.max(w, h);
      if (typeof frostCtx.save === 'function') frostCtx.save();
      if (typeof frostCtx.scale === 'function') {
        frostCtx.scale(w / rMax, h / rMax);
      }
      const grad = frostCtx.createRadialGradient(0, 0, 0, 0, 0, rMax);
      grad.addColorStop(0, 'rgba(' + theme.baseRgb + ', ' + theme.mistCore.toFixed(3) + ')');
      grad.addColorStop(0.32, 'rgba(' + theme.baseRgb + ', ' + theme.mistMid.toFixed(3) + ')');
      grad.addColorStop(0.72, 'rgba(' + theme.baseRgb + ', 0)');
      frostCtx.fillStyle = grad;
      frostCtx.fillRect(0, 0, rMax, rMax);
      if (typeof frostCtx.restore === 'function') frostCtx.restore();
    }

    // 2. Organic condensation blotches clustered tightly near the corner
    for (let i = 0; i < 45; i++) {
      const dist = Math.pow(rand(), 2.2);
      const theta = rand() * Math.PI * 0.5;
      const px = Math.cos(theta) * dist * w * 0.85;
      const py = Math.sin(theta) * dist * h * 0.85;
      const radius = 4 + rand() * 12;
      const alpha = (0.015 + rand() * 0.03) * (1 - dist * 0.75) * theme.scale;

      if (typeof frostCtx.createRadialGradient === 'function') {
        const puff = frostCtx.createRadialGradient(px, py, 0, px, py, radius);
        puff.addColorStop(0, 'rgba(' + theme.highlightRgb + ', ' + alpha.toFixed(3) + ')');
        puff.addColorStop(1, 'rgba(' + theme.baseRgb + ', 0)');
        frostCtx.fillStyle = puff;
        frostCtx.beginPath();
        frostCtx.arc(px, py, radius, 0, Math.PI * 2);
        frostCtx.fill();
      }
    }

    // 3. Whisper-thin hairline rime filaments along top and side frame edges
    frostCtx.lineCap = 'round';
    frostCtx.lineJoin = 'round';
    for (let i = 0; i < 14; i++) {
      const alongTop = i < 8;
      const t = (alongTop ? i / 8 : (i - 8) / 6) * 0.72 + rand() * 0.06;
      const ox = alongTop ? 2 + t * w : 0;
      const oy = alongTop ? 0 : 2 + t * h;
      const baseAngle = alongTop
        ? Math.PI * 0.5 + (rand() - 0.5) * 0.75
        : (rand() - 0.5) * 0.75;
      const falloff = Math.max(0.15, 1 - t * 1.15);
      const len = (10 + rand() * 18) * falloff;
      const alpha = (0.08 + rand() * 0.14) * falloff * theme.scale;
      drawCrystalFilament(
        frostCtx,
        rand,
        ox,
        oy,
        baseAngle,
        len,
        0.38 + rand() * 0.22,
        alpha,
        2,
        theme.baseRgb,
        w,
        h
      );
    }

    // 4. Powdery frosted-glass rime grain (fine ice dust concentrated at corner & edges)
    for (let i = 0; i < 850; i++) {
      let gx;
      let gy;
      let distFactor;
      if (i < 650) {
        const d = Math.pow(rand(), 2.1);
        const theta = rand() * Math.PI * 0.5;
        gx = Math.cos(theta) * d * w * 0.96;
        gy = Math.sin(theta) * d * h * 0.96;
        distFactor = Math.max(0, 1 - d * 1.05);
      } else if (i < 750) {
        const t = Math.pow(rand(), 1.5);
        gx = t * w * 0.92;
        gy = Math.pow(rand(), 2.1) * 9;
        distFactor = Math.max(0, 1 - t * 0.92);
      } else {
        const t = Math.pow(rand(), 1.5);
        gx = Math.pow(rand(), 2.1) * 9;
        gy = t * h * 0.92;
        distFactor = Math.max(0, 1 - t * 0.92);
      }

      const grainAlpha = (0.04 + rand() * 0.28) * distFactor * theme.scale;
      if (grainAlpha <= 0.01) continue;
      const size = 0.4 + rand() * 0.7;
      const rgb = rand() < 0.35 ? theme.highlightRgb : theme.baseRgb;
      frostCtx.fillStyle = 'rgba(' + rgb + ', ' + grainAlpha.toFixed(3) + ')';
      if (typeof frostCtx.fillRect === 'function') {
        frostCtx.fillRect(gx, gy, size, size);
      } else {
        frostCtx.beginPath();
        frostCtx.arc(gx, gy, size * 0.5, 0, Math.PI * 2);
        frostCtx.fill();
      }
    }

    if (typeof frostCtx.restore === 'function') frostCtx.restore();
  }

  function edgeTaper(u) {
    const t = Math.min(1, Math.min(u, 1 - u) / 0.025);
    return t <= 0 ? 0 : t * t * (3 - 2 * t);
  }

  function driftCapAt(u) {
    return (
      (11.5 + 2.2 * Math.sin(u * Math.PI * 5 + 0.5) + 1.1 * Math.cos(u * Math.PI * 11)) *
      edgeTaper(u)
    );
  }

  function createInitialDrift(settled) {
    const heights = new Float32Array(DRIFT_BINS + 1);
    const factor = settled ? 1.7 : 1;
    for (let i = 0; i <= DRIFT_BINS; i++) {
      const u = i / DRIFT_BINS;
      const base =
        (2.2 + 1.1 * Math.sin(u * Math.PI * 7 + 0.3) + 0.6 * Math.cos(u * Math.PI * 13)) *
        edgeTaper(u) *
        factor;
      heights[i] = Math.min(driftCapAt(u), base);
    }
    return heights;
  }

  function initReviewsSnow() {
    const page = document.getElementById('reviewsPage');
    const layer = document.getElementById('reviewsSnowLayer');
    const canvas = document.getElementById('reviewsSnowCanvas');
    const drift = document.getElementById('reviewsSnowDrift');
    const driftCanvas = document.getElementById('reviewsSnowDriftCanvas');
    const frostOverlay = document.getElementById('reviewsFrostOverlay');
    const frostTR = document.getElementById('reviewsFrostTR');
    const frostBL = document.getElementById('reviewsFrostBL');
    const toggleBtn = document.getElementById('reviewsSnowToggle');
    const toggleLabel = document.getElementById('reviewsSnowToggleLabel');

    if (!page || !layer || !canvas || !drift || !toggleBtn || !toggleLabel) {
      return;
    }

    const ctx = typeof canvas.getContext === 'function' ? canvas.getContext('2d') : null;
    if (!ctx) {
      return;
    }

    page.classList.add('has-reviews-snow');

    const reducedMotionQuery = safeMatchMedia('(prefers-reduced-motion: reduce)');
    const darkModeQuery = safeMatchMedia('(prefers-color-scheme: dark)');

    let width = 0;
    let height = 0;
    let flakes = [];
    let rafId = 0;
    let lastTime = 0;
    let elapsed = 0;
    let palette = readPalette();
    let driftHeights = createInitialDrift(reducedMotionQuery.matches);
    let driftDirty = false;

    const savedPref = readSavedPreference();
    let enabled =
      savedPref === STATE_HIDDEN
        ? false
        : savedPref === STATE_SHOWN
          ? true
          : !reducedMotionQuery.matches;

    function readPalette() {
      const isDark = Boolean(darkModeQuery.matches);
      const defaults = isDark ? DEFAULT_PALETTE.dark : DEFAULT_PALETTE.light;
      let styles = null;
      if (typeof window.getComputedStyle === 'function') {
        try {
          styles = window.getComputedStyle(page);
        } catch (_err) {
          styles = null;
        }
      }
      return {
        primary: pickTokenColor(
          styles,
          '--reviews-snow-flake-primary',
          isDark ? '--reviews-snow-flake-primary-dark' : '--reviews-snow-flake-primary-light',
          defaults.primary
        ),
        secondary: pickTokenColor(
          styles,
          '--reviews-snow-flake-secondary',
          isDark ? '--reviews-snow-flake-secondary-dark' : '--reviews-snow-flake-secondary-light',
          defaults.secondary
        ),
        driftFill: pickTokenColor(
          styles,
          '--reviews-snow-drift-fill',
          isDark ? '--reviews-snow-drift-fill-dark' : '--reviews-snow-drift-fill-light',
          defaults.driftFill
        ),
        driftRim: pickTokenColor(
          styles,
          '--reviews-snow-drift-rim',
          isDark ? '--reviews-snow-drift-rim-dark' : '--reviews-snow-drift-rim-light',
          defaults.driftRim
        ),
      };
    }

    function depositSnow(normX, flakeRadius) {
      const clampedX = Math.min(1, Math.max(0, normX));
      const center = Math.round(clampedX * DRIFT_BINS);
      const scale = 36 / Math.max(flakes.length || 36, 1);
      const peak = (0.22 + (flakeRadius / 2.4) * 0.14) * scale;
      const spread = 6;
      const sigmaSq2 = 2 * 2.6 * 2.6;
      const start = Math.max(0, center - spread);
      const end = Math.min(DRIFT_BINS, center + spread);
      let changed = false;

      for (let i = start; i <= end; i++) {
        const d = i - center;
        const delta = peak * Math.exp(-(d * d) / sigmaSq2) * edgeTaper(i / DRIFT_BINS);
        const cap = driftCapAt(i / DRIFT_BINS);
        const next = Math.min(cap, driftHeights[i] + delta);
        if (next - driftHeights[i] > 1e-4) {
          driftHeights[i] = next;
          changed = true;
        }
      }

      if (!changed) return false;

      const relaxStart = Math.max(1, start - 1);
      const relaxEnd = Math.min(DRIFT_BINS - 1, end + 1);
      const snapshot = [];
      for (let i = relaxStart - 1; i <= relaxEnd + 1; i++) {
        snapshot[i] = driftHeights[i];
      }
      for (let i = relaxStart; i <= relaxEnd; i++) {
        const avg = (snapshot[i - 1] + snapshot[i] * 2 + snapshot[i + 1]) * 0.25;
        const relaxed = snapshot[i] + (avg - snapshot[i]) * 0.12;
        driftHeights[i] = Math.min(driftCapAt(i / DRIFT_BINS), relaxed);
      }

      driftDirty = true;
      return true;
    }

    function renderDrift() {
      if (!driftCanvas || typeof driftCanvas.getContext !== 'function') return;
      const driftCtx = driftCanvas.getContext('2d');
      if (!driftCtx) return;

      const rect = typeof drift.getBoundingClientRect === 'function' ? drift.getBoundingClientRect() : null;
      const w = (rect && rect.width > 0 ? rect.width : drift.clientWidth) || width || 960;
      const h = (rect && rect.height > 0 ? rect.height : drift.clientHeight) || DRIFT_DEFAULT_HEIGHT;
      if (w <= 0 || h <= 0) return;

      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      const pixelW = Math.round(w * dpr);
      const pixelH = Math.round(h * dpr);
      if (driftCanvas.width !== pixelW) driftCanvas.width = pixelW;
      if (driftCanvas.height !== pixelH) driftCanvas.height = pixelH;
      if (typeof driftCtx.setTransform === 'function') {
        driftCtx.setTransform(dpr, 0, 0, dpr, 0, 0);
      }
      if (typeof driftCtx.clearRect === 'function') {
        driftCtx.clearRect(0, 0, w, h);
      }

      const step = w / DRIFT_BINS;

      function traceTopCurve() {
        driftCtx.moveTo(0, h - driftHeights[0]);
        for (let i = 1; i < DRIFT_BINS; i++) {
          const xc = (i + 0.5) * step;
          const yc = h - (driftHeights[i] + driftHeights[i + 1]) * 0.5;
          driftCtx.quadraticCurveTo(i * step, h - driftHeights[i], xc, yc);
        }
        driftCtx.lineTo(w, h - driftHeights[DRIFT_BINS]);
      }

      driftCtx.beginPath();
      traceTopCurve();
      driftCtx.lineTo(w, h);
      driftCtx.lineTo(0, h);
      driftCtx.closePath();
      driftCtx.fillStyle = palette.driftFill;
      driftCtx.fill();

      driftCtx.beginPath();
      traceTopCurve();
      driftCtx.strokeStyle = palette.driftRim;
      driftCtx.lineWidth = 1.5;
      driftCtx.lineCap = 'round';
      driftCtx.lineJoin = 'round';
      driftCtx.stroke();
    }

    function clearDrift() {
      if (!driftCanvas || typeof driftCanvas.getContext !== 'function') return;
      const driftCtx = driftCanvas.getContext('2d');
      if (driftCtx && typeof driftCtx.clearRect === 'function') {
        driftCtx.clearRect(0, 0, driftCanvas.width || 0, driftCanvas.height || 0);
      }
    }

    function renderFrost() {
      if (!enabled) return;
      const isDark = Boolean(darkModeQuery.matches);
      if (frostTR) renderFrostCanvas(frostTR, 'tr', isDark);
      if (frostBL) renderFrostCanvas(frostBL, 'bl', isDark);
    }

    function clearFrost() {
      if (frostTR) clearFrostCanvas(frostTR);
      if (frostBL) clearFrostCanvas(frostBL);
    }

    function createFlake(initialSpread) {
      const sparkle = Math.random() < 0.25;
      const r = sparkle ? 1.5 + Math.random() * 0.9 : 0.9 + Math.random() * 1.2;
      return {
        x: Math.random() * width,
        y: initialSpread ? Math.random() * height : -r * 2,
        r: r,
        speed: 10 + (r / 2.4) * 14 + Math.random() * 4,
        drift: (Math.random() - 0.5) * 6,
        swayAmp: 4 + Math.random() * 6,
        swayFreq: 0.7 + Math.random() * 0.9,
        phase: Math.random() * Math.PI * 2,
        alpha: 0.42 + Math.random() * 0.43,
        sparkle: sparkle,
        secondary: Math.random() < 0.4,
      };
    }

    function syncFlakeCount(prevWidth, prevHeight) {
      const targetCount = Math.min(48, Math.max(18, Math.round(width / 28)));
      if (!flakes.length) {
        for (let i = 0; i < targetCount; i++) {
          flakes.push(createFlake(true));
        }
        return;
      }

      if (prevWidth > 0 && prevHeight > 0 && (prevWidth !== width || prevHeight !== height)) {
        const scaleX = width / prevWidth;
        const scaleY = height / prevHeight;
        for (let i = 0; i < flakes.length; i++) {
          flakes[i].x *= scaleX;
          flakes[i].y *= scaleY;
        }
      }

      if (flakes.length < targetCount) {
        while (flakes.length < targetCount) {
          flakes.push(createFlake(true));
        }
      } else if (flakes.length > targetCount) {
        flakes.length = targetCount;
      }
    }

    function resize() {
      const rect = typeof layer.getBoundingClientRect === 'function' ? layer.getBoundingClientRect() : null;
      const nextWidth = rect && rect.width > 0 ? rect.width : layer.clientWidth || 0;
      const nextHeight = rect && rect.height > 0 ? rect.height : layer.clientHeight || 0;
      if (nextWidth <= 0 || nextHeight <= 0) {
        return false;
      }

      const prevWidth = width;
      const prevHeight = height;
      width = nextWidth;
      height = nextHeight;

      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      const pixelWidth = Math.round(width * dpr);
      const pixelHeight = Math.round(height * dpr);
      if (canvas.width !== pixelWidth) {
        canvas.width = pixelWidth;
      }
      if (canvas.height !== pixelHeight) {
        canvas.height = pixelHeight;
      }
      if (typeof ctx.setTransform === 'function') {
        ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      }

      syncFlakeCount(prevWidth, prevHeight);
      return true;
    }

    function clearCanvas() {
      if (typeof ctx.clearRect === 'function') {
        const clearW = width > 0 ? width : canvas.width || 0;
        const clearH = height > 0 ? height : canvas.height || 0;
        ctx.clearRect(0, 0, clearW, clearH);
      }
    }

    function drawFrame(dt, timeSec) {
      if (width <= 0 || height <= 0) {
        return;
      }
      clearCanvas();

      for (let i = 0; i < flakes.length; i++) {
        const flake = flakes[i];
        if (dt > 0) {
          flake.y += flake.speed * dt;
          flake.x += (flake.drift + Math.sin(timeSec * flake.swayFreq + flake.phase) * flake.swayAmp) * dt;

          if (flake.x < -flake.r * 2) {
            flake.x = width + flake.r * 2;
          } else if (flake.x > width + flake.r * 2) {
            flake.x = -flake.r * 2;
          }

          if (flake.y > height + flake.r * 2) {
            depositSnow(flake.x / width, flake.r);
            flake.y = -flake.r * 2;
            flake.x = Math.random() * width;
          }
        }

        let fade = 1;
        if (flake.y < 14) {
          fade = Math.max(0, flake.y / 14);
        } else if (flake.y > height - 6) {
          fade = Math.max(0, (height - flake.y) / 6);
        }

        const alpha = flake.alpha * fade;
        if (alpha <= 0.01) {
          continue;
        }

        const color = flake.secondary ? palette.secondary : palette.primary;
        ctx.globalAlpha = alpha;

        if (flake.sparkle) {
          const arm = flake.r;
          ctx.strokeStyle = color;
          ctx.lineWidth = 1;
          ctx.beginPath();
          ctx.moveTo(flake.x - arm, flake.y);
          ctx.lineTo(flake.x + arm, flake.y);
          ctx.moveTo(flake.x, flake.y - arm);
          ctx.lineTo(flake.x, flake.y + arm);
          ctx.stroke();
        } else {
          ctx.fillStyle = color;
          ctx.beginPath();
          ctx.arc(flake.x, flake.y, flake.r, 0, Math.PI * 2);
          ctx.fill();
        }
      }

      ctx.globalAlpha = 1;

      if (driftDirty) {
        renderDrift();
        driftDirty = false;
      }
    }

    function stopLoop() {
      if (rafId) {
        if (typeof window.cancelAnimationFrame === 'function') {
          window.cancelAnimationFrame(rafId);
        }
        rafId = 0;
      }
      lastTime = 0;
    }

    function tick(now) {
      rafId = 0;
      if (!enabled || reducedMotionQuery.matches || document.hidden) {
        return;
      }
      const ts = typeof now === 'number' ? now : Date.now();
      const dt = lastTime ? Math.min((ts - lastTime) / 1000, 0.05) : 0.016;
      lastTime = ts;
      elapsed += dt;
      drawFrame(dt, elapsed);
      if (typeof window.requestAnimationFrame === 'function') {
        rafId = window.requestAnimationFrame(tick);
      }
    }

    function startLoop() {
      if (rafId || !enabled || reducedMotionQuery.matches || document.hidden) {
        return;
      }
      lastTime = 0;
      if (typeof window.requestAnimationFrame === 'function') {
        rafId = window.requestAnimationFrame(tick);
      }
    }

    function applyState() {
      layer.hidden = !enabled;
      drift.hidden = !enabled;
      if (frostOverlay) {
        frostOverlay.hidden = !enabled;
      }
      toggleBtn.classList.toggle('is-snow-on', enabled);
      toggleLabel.textContent = enabled ? 'Hide snow' : 'Show snow';

      if (!enabled) {
        stopLoop();
        clearCanvas();
        clearDrift();
        clearFrost();
        return;
      }

      resize();
      renderDrift();
      renderFrost();
      if (reducedMotionQuery.matches) {
        stopLoop();
        drawFrame(0, elapsed);
      } else if (!document.hidden) {
        drawFrame(0, elapsed);
        startLoop();
      }
    }

    toggleBtn.addEventListener('click', function () {
      enabled = !enabled;
      writeSavedPreference(enabled);
      applyState();
    });

    document.addEventListener('visibilitychange', function () {
      if (document.hidden) {
        stopLoop();
      } else if (enabled) {
        if (reducedMotionQuery.matches) {
          drawFrame(0, elapsed);
        } else {
          startLoop();
        }
      }
    });

    window.addEventListener('pagehide', function () {
      stopLoop();
    });

    window.addEventListener('pageshow', function () {
      if (enabled && !reducedMotionQuery.matches && !document.hidden) {
        startLoop();
      }
    });

    if (typeof window.ResizeObserver === 'function') {
      const observer = new window.ResizeObserver(function () {
        if (enabled) {
          if (resize() && reducedMotionQuery.matches) {
            drawFrame(0, elapsed);
          }
          renderDrift();
          renderFrost();
        }
      });
      observer.observe(layer);
    } else {
      window.addEventListener('resize', function () {
        if (enabled) {
          if (resize() && reducedMotionQuery.matches) {
            drawFrame(0, elapsed);
          }
          renderDrift();
          renderFrost();
        }
      });
    }

    addMediaListener(reducedMotionQuery, function () {
      if (!enabled) return;
      if (reducedMotionQuery.matches) {
        stopLoop();
        drawFrame(0, elapsed);
      } else if (!document.hidden) {
        startLoop();
      }
    });

    addMediaListener(darkModeQuery, function () {
      palette = readPalette();
      if (enabled) {
        renderDrift();
        renderFrost();
        if (reducedMotionQuery.matches) {
          drawFrame(0, elapsed);
        }
      }
    });

    applyState();
    toggleBtn.hidden = false;
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', initReviewsSnow);
  } else {
    initReviewsSnow();
  }
})();
