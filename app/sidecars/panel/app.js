(() => {
  'use strict';

  const CELL_W = 192;
  const CELL_H = 208;
  const RING_CIRC = 2 * Math.PI * 25;
  const VND_RATE = 25500;

  // Matches awesome-antigravity-pet spritesheet.py row & frame timing specs
  const ACTION_SPECS = {
    IDLE: { row: 0, durations: [280, 110, 110, 140, 140, 320] },
    RUNNING_RIGHT: { row: 1, durations: [120, 120, 120, 120, 120, 120, 120, 220] },
    RUNNING_LEFT: { row: 2, durations: [120, 120, 120, 120, 120, 120, 120, 220] },
    WAVING: { row: 3, durations: [140, 140, 140, 280] },
    JUMPING: { row: 4, durations: [140, 140, 140, 140, 280] },
    FAILED: { row: 5, durations: [140, 140, 140, 140, 140, 140, 140, 240] },
    WAITING: { row: 6, durations: [150, 150, 150, 150, 150, 260] },
    RUNNING: { row: 7, durations: [120, 120, 120, 120, 120, 220] },
    REVIEW: { row: 8, durations: [150, 150, 150, 150, 150, 280] },
  };

  // Shared i18n keys & 3-language bundles loaded from /api/i18n
  let KEYS = {
    UI: {
      PICKER_TITLE: 'ui.pickerTitle',
      PICKER_SEARCH_PLACEHOLDER: 'ui.pickerSearchPlaceholder',
      COLLECTION_EMPTY: 'ui.collectionEmpty',
      CHECKING_QUOTA: 'ui.checkingQuota',
      NO_MODELS: 'ui.noModels',
      DISABLED: 'ui.disabled',
      REMAINING: 'ui.remaining',
      FAV_ADD: 'ui.favAdd',
      FAV_REMOVE: 'ui.favRemove',
      TIER_GREEN: 'ui.tierGreen',
      TIER_YELLOW: 'ui.tierYellow',
      TIER_RED: 'ui.tierRed',
      CACHE_HOT: 'ui.cacheHot',
      CACHE_MID: 'ui.cacheMid',
      CACHE_COLD: 'ui.cacheCold',
      JUST_NOW: 'ui.justNow',
      SECONDS_AGO: 'ui.secondsAgo',
      MODE_AUTO: 'ui.modeAuto',
      MODE_PIN: 'ui.modePin',
    },
  };
  let LOCALES = {};

  let state = null;
  let allPets = [];
  let arkOpGroups = [];
  let arkBossGroups = [];
  let activeRange = 'session';
  let pickerFilter = 'ark-op';
  let rarityFilter = 0;
  let seriesFilter = 'all';
  let pickerLimit = 60;
  let isHovered = false;
  let appliedLang = '';
  let lastQuotaSig = '';
  let lastUsageSig = '';
  let lastConvSig = '';
  let rafId = 0;
  let pollTimer = 0;

  // Canvas, WebM & Spine 3.8 WebGL animation state
  const canvas = document.getElementById('pet-canvas');
  const ctx = canvas.getContext('2d');
  const petVideo = document.getElementById('pet-video');
  const petSpine = document.getElementById('pet-spine');
  const petArkImg = document.getElementById('pet-ark-img');
  let spriteImg = null;
  let loadedSpriteUrl = '';
  let loadedVideoUrl = '';
  let loadedArkImgUrl = '';
  let activePetKind = 'spritesheet';
  let currentAction = 'IDLE';
  let frameIndex = 0;
  let elapsedMs = 0;
  let lastFrameTs = performance.now();

  // Lightweight Spine 3.8 WebGL player for Arknights Operators & Bosses
  // Uses fetch() + Blob ObjectURL (never XHR) so it works inside SafeContentFrame blob: iframes
  const spineState = {
    gl: null,
    mvp: null,
    shader: null,
    batcher: null,
    renderer: null,
    skeleton: null,
    animState: null,
    textures: [],
    animNames: [],
    currentAnim: '',
    loadedKey: '',
    loadingKey: '',
    failedKey: '',
    raf: 0,
    lastTs: 0,
    paused: false,
  };

  function actionToArkClip(action) {
    const map = {
      IDLE: 'idle',
      RUNNING: 'move',
      RUNNING_LEFT: 'move',
      RUNNING_RIGHT: 'move',
      WAITING: 'work',
      REVIEW: 'work',
      HOLO_DESK: 'work',
      COFFEE: 'work',
      WAVING: 'interact',
      JUMPING: 'special',
      PROUD: 'special',
      MUSIC: 'special',
      FAILED: 'sleep',
      SLEEPING: 'sleep',
    };
    return map[action] || 'idle';
  }

  function showArkWebpFallback(pet, actionOrClip) {
    if (!petArkImg) return;
    const clip = ['idle', 'move', 'work', 'interact', 'special', 'sleep'].includes(actionOrClip)
      ? actionOrClip
      : actionToArkClip(actionOrClip);
    const url = pet?.bakedClipBaseUrl
      ? `${pet.bakedClipBaseUrl}${clip}.webp`
      : pet?.avatarUrl || '';
    if (!url) return;
    petSpine.hidden = true;
    petArkImg.hidden = false;
    if (loadedArkImgUrl !== url) {
      loadedArkImgUrl = url;
      petArkImg.src = url;
    }
  }

  async function fetchBlobImage(url) {
    const res = await fetch(url, { cache: 'force-cache' });
    if (!res.ok) throw new Error(`HTTP ${res.status} loading texture`);
    const blob = await res.blob();
    const objUrl = URL.createObjectURL(blob);
    try {
      const img = new Image();
      img.decoding = 'async';
      await new Promise((resolve, reject) => {
        img.onload = () => resolve();
        img.onerror = () => reject(new Error('Image decode failed'));
        img.src = objUrl;
      });
      return img;
    } finally {
      URL.revokeObjectURL(objUrl);
    }
  }

  function disposeSpineTextures() {
    for (const tex of spineState.textures) {
      try {
        if (tex && typeof tex.dispose === 'function') tex.dispose();
      } catch {
        // Ignore WebGL cleanup errors
      }
    }
    spineState.textures = [];
  }

  function pickSpineAnim(names, actionOrClip) {
    if (!names.length) return '';
    const clip = ['idle', 'move', 'work', 'interact', 'special', 'sleep'].includes(actionOrClip)
      ? actionOrClip
      : actionToArkClip(actionOrClip);
    const pref = {
      idle: ['relax', 'idle', 'default', 'stand'],
      move: ['move_01', 'move', 'run', 'walk', 'relax', 'idle'],
      work: ['sit', 'combat', 'skill', 'attack', 'relax', 'idle'],
      interact: ['interact', 'combat_end', 'victory', 'special', 'relax', 'idle'],
      special: ['special', 'attack', 'skill', 'victory', 'interact', 'relax', 'idle'],
      sleep: ['sleep', 'die', 'sit', 'relax', 'idle'],
    }[clip] || ['relax', 'idle', 'default'];
    for (const p of pref) {
      const exact = names.find((n) => n.toLowerCase() === p);
      if (exact) return exact;
    }
    for (const p of pref) {
      const sub = names.find((n) => n.toLowerCase().includes(p));
      if (sub) return sub;
    }
    return names[0];
  }

  function stopSpineLoop() {
    if (spineState.raf) {
      cancelAnimationFrame(spineState.raf);
      spineState.raf = 0;
    }
  }

  function tickSpine(now) {
    spineState.raf = 0;
    if (activePetKind !== 'spine' || document.hidden || !spineState.skeleton || !spineState.gl) return;
    const dt = Math.min(0.08, Math.max(0.001, (now - spineState.lastTs) / 1000));
    spineState.lastTs = now;
    if (!spineState.paused) {
      spineState.animState.update(dt);
      spineState.animState.apply(spineState.skeleton);
      spineState.skeleton.updateWorldTransform();
    }
    const gl = spineState.gl;
    gl.viewport(0, 0, petSpine.width, petSpine.height);
    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT);
    spineState.shader.bind();
    spineState.shader.setUniformi(window.spine.webgl.Shader.SAMPLER, 0);
    spineState.shader.setUniform4x4f(window.spine.webgl.Shader.MVP_MATRIX, spineState.mvp.values);
    spineState.batcher.begin(spineState.shader);
    spineState.renderer.draw(spineState.batcher, spineState.skeleton);
    spineState.batcher.end();
    spineState.shader.unbind();
    if (!spineState.paused) {
      spineState.raf = requestAnimationFrame(tickSpine);
    }
  }

  async function syncSpinePlayer(pet, action, staticIdle) {
    if (!pet || !pet.spineBaseUrl || !pet.atlasFile || !pet.skelFile) return;
    const key = `${pet.id}`;
    spineState.paused = Boolean(staticIdle && !isHovered && (action === 'IDLE' || action === 'idle'));

    if (!window.spine?.webgl || spineState.failedKey === key) {
      showArkWebpFallback(pet, action);
      return;
    }

    if (spineState.loadedKey === key && spineState.skeleton) {
      if (petArkImg) petArkImg.hidden = true;
      petSpine.hidden = false;
      const wantAnim = pickSpineAnim(spineState.animNames, action);
      if (wantAnim && wantAnim !== spineState.currentAnim) {
        spineState.currentAnim = wantAnim;
        spineState.animState.setAnimation(0, wantAnim, true);
      }
      if (!spineState.raf) {
        spineState.lastTs = performance.now();
        spineState.raf = requestAnimationFrame(tickSpine);
      }
      return;
    }

    // Show baked WebP / avatar immediately while Spine WebGL assets stream in
    if (pet.bakedClipBaseUrl || pet.avatarUrl) {
      showArkWebpFallback(pet, action);
    }

    if (spineState.loadingKey === key) return;
    spineState.loadingKey = key;

    try {
      if (!spineState.gl) {
        const gl = petSpine.getContext('webgl', { alpha: true, premultipliedAlpha: true });
        if (!gl) {
          spineState.failedKey = key;
          showArkWebpFallback(pet, action);
          return;
        }
        spineState.gl = gl;
        spineState.mvp = new window.spine.webgl.Matrix4();
        spineState.shader = window.spine.webgl.Shader.newTwoColoredTextured(gl);
        spineState.batcher = new window.spine.webgl.PolygonBatcher(gl);
        spineState.renderer = new window.spine.webgl.SkeletonRenderer(gl);
        spineState.renderer.premultipliedAlpha = true;
      }

      const isJson = pet.skelFile.toLowerCase().endsWith('.json');
      const atlasUrl = `${pet.spineBaseUrl}${encodeURIComponent(pet.atlasFile)}`;
      const skelUrl = `${pet.spineBaseUrl}${encodeURIComponent(pet.skelFile)}`;

      const [atlasRes, skelRes] = await Promise.all([
        fetch(atlasUrl, { cache: 'force-cache' }),
        fetch(skelUrl, { cache: 'force-cache' }),
      ]);
      if (!atlasRes.ok || !skelRes.ok) throw new Error('Failed to fetch Spine files');

      const atlasText = await atlasRes.text();
      const skelPayload = isJson ? await skelRes.text() : new Uint8Array(await skelRes.arrayBuffer());
      if (spineState.loadingKey !== key) return;

      // Discover PNG texture pages declared in .atlas (usually 1 file)
      const pageNames = new Set(Array.isArray(pet.pngFiles) ? pet.pngFiles : []);
      for (const line of atlasText.split(/\r?\n/)) {
        const trimmed = line.trim();
        if (trimmed && /\.png$/i.test(trimmed) && !trimmed.includes(':')) {
          pageNames.add(trimmed);
        }
      }

      const loadedImgs = new Map();
      await Promise.all(
        Array.from(pageNames).map(async (fname) => {
          const img = await fetchBlobImage(`${pet.spineBaseUrl}${encodeURIComponent(fname)}`);
          loadedImgs.set(fname, img);
        })
      );
      if (spineState.loadingKey !== key) return;

      disposeSpineTextures();
      const newTextures = [];
      const atlas = new window.spine.TextureAtlas(atlasText, (pageName) => {
        const img = loadedImgs.get(pageName) || loadedImgs.values().next().value;
        const tex = new window.spine.webgl.GLTexture(spineState.gl, img);
        newTextures.push(tex);
        return tex;
      });

      const atlasLoader = new window.spine.AtlasAttachmentLoader(atlas);
      const loader = isJson ? new window.spine.SkeletonJson(atlasLoader) : new window.spine.SkeletonBinary(atlasLoader);
      const skelData = loader.readSkeletonData(skelPayload);
      const skeleton = new window.spine.Skeleton(skelData);
      skeleton.setToSetupPose();
      skeleton.updateWorldTransform();

      const names = skelData.animations.map((a) => a.name);
      const stData = new window.spine.AnimationStateData(skelData);
      const animState = new window.spine.AnimationState(stData);
      const initAnim = pickSpineAnim(names, action);
      if (initAnim) {
        animState.setAnimation(0, initAnim, true);
        animState.update(0.15);
        animState.apply(skeleton);
        skeleton.updateWorldTransform();
      }

      const off = new window.spine.Vector2();
      const sz = new window.spine.Vector2();
      skeleton.getBounds(off, sz, []);
      const bw = Math.max(80, sz.x || 220);
      const bh = Math.max(80, sz.y || 220);
      const pad = Math.max(bw, bh) * 0.22;
      const view = Math.max(bw + pad * 2, bh + pad * 2);
      spineState.mvp.ortho2d(off.x + bw / 2 - view / 2, off.y + bh / 2 - view / 2, view, view);

      spineState.textures = newTextures;
      spineState.skeleton = skeleton;
      spineState.animState = animState;
      spineState.animNames = names;
      spineState.currentAnim = initAnim;
      spineState.loadedKey = key;
      spineState.failedKey = '';
      spineState.lastTs = performance.now();

      if (activePetKind === 'spine' && state?.pet?.id === key) {
        if (petArkImg) petArkImg.hidden = true;
        petSpine.hidden = false;
        if (!spineState.raf) spineState.raf = requestAnimationFrame(tickSpine);
      }
    } catch {
      spineState.failedKey = key;
      if (activePetKind === 'spine' && state?.pet?.id === key) {
        showArkWebpFallback(pet, action);
      }
    } finally {
      if (spineState.loadingKey === key) spineState.loadingKey = '';
    }
  }

  const $ = (id) => document.getElementById(id);

  function escapeHtml(raw) {
    return String(raw ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#39;');
  }

  function getByPath(obj, dotPath) {
    if (!obj || !dotPath) return undefined;
    let cur = obj;
    for (const part of String(dotPath).split('.')) {
      if (cur == null || typeof cur !== 'object') return undefined;
      cur = cur[part];
    }
    return cur;
  }

  function t(key, vars = null) {
    const lang = state?.settings?.language || 'vi';
    const raw =
      getByPath(LOCALES[lang], key) ??
      getByPath(LOCALES.en, key) ??
      getByPath(LOCALES.vi, key) ??
      key;
    const str = Array.isArray(raw) ? String(raw[0] || key) : String(raw);
    if (!vars) return str;
    return str.replace(/\{([a-zA-Z0-9_]+)\}/g, (_, k) => (vars[k] !== undefined ? String(vars[k]) : `{${k}}`));
  }

  function getPetName(pet) {
    if (!pet) return 'Pet';
    const lang = state?.settings?.language || 'vi';
    return pet.names?.[lang] || pet.displayName || pet.nameEn || 'Pet';
  }

  function applyI18n(force = false) {
    const lang = state?.settings?.language || 'vi';
    if (!force && lang === appliedLang) return;
    appliedLang = lang;
    document.documentElement.lang = lang;
    document.querySelectorAll('[data-i18n]').forEach((el) => {
      const key = el.getAttribute('data-i18n');
      if (key === KEYS.UI.PICKER_TITLE) {
        el.textContent = t(key, { total: state?.totalPets || allPets.length || 194 });
      } else {
        el.textContent = t(key);
      }
    });
    const searchEl = $('picker-search');
    if (searchEl) searchEl.placeholder = t(KEYS.UI.PICKER_SEARCH_PLACEHOLDER);
    if ($('picker-dialog')?.open) renderPickerGrid();
  }

  function fmtTokens(n) {
    const num = Number(n || 0);
    if (num >= 1_000_000) return `${(num / 1_000_000).toFixed(2)}M`;
    if (num >= 1_000) return `${(num / 1_000).toFixed(1)}k`;
    return String(Math.round(num));
  }

  function fmtCost(usd) {
    const val = Number(usd || 0);
    const cur = state?.settings?.currency || 'USD';
    if (cur === 'VND') {
      const vnd = Math.round(val * VND_RATE);
      return `${vnd.toLocaleString('vi-VN')}₫`;
    }
    if (val >= 10) return `$${val.toFixed(2)}`;
    if (val >= 0.01) return `$${val.toFixed(3)}`;
    return `$${val.toFixed(4)}`;
  }

  async function apiGet(path) {
    const res = await fetch(path, { cache: 'no-store' });
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    return res.json();
  }

  async function apiPost(path, body = {}) {
    const res = await fetch(path, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(body),
    });
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    return res.json();
  }

  function ensureSprite(url) {
    if (!url || url === loadedSpriteUrl) return;
    loadedSpriteUrl = url;
    const img = new Image();
    img.onload = () => {
      if (loadedSpriteUrl !== url) return;
      spriteImg = img;
      drawCurrentFrame();
    };
    img.src = url;
  }

  function drawCurrentFrame() {
    ctx.clearRect(0, 0, CELL_W, CELL_H);
    if (!spriteImg) return;
    const spec = ACTION_SPECS[currentAction] || ACTION_SPECS.IDLE;
    const col = frameIndex % spec.durations.length;
    const sx = col * CELL_W;
    const sy = spec.row * CELL_H;
    ctx.drawImage(spriteImg, sx, sy, CELL_W, CELL_H, 0, 0, CELL_W, CELL_H);
  }

  function syncWebmPlayer(pet, clipName, staticIdle) {
    const clips = pet?.clips || {};
    const nextUrl = clips[clipName] || clips.idle || Object.values(clips)[0] || '';
    const posterUrl = pet?.avatarUrl || pet?.spriteUrl || '';
    if (posterUrl && petVideo.poster !== posterUrl) {
      petVideo.poster = posterUrl;
    }
    if (nextUrl && nextUrl !== loadedVideoUrl) {
      loadedVideoUrl = nextUrl;
      petVideo.src = nextUrl;
      petVideo.load();
    }
    const shouldPause = Boolean(staticIdle && !isHovered && clipName === 'idle');
    if (shouldPause) {
      if (!petVideo.paused) petVideo.pause();
    } else if (petVideo.paused && loadedVideoUrl) {
      petVideo.play().catch(() => {});
    }
  }

  function shouldAnimateCanvas() {
    if (document.hidden || activePetKind !== 'spritesheet') return false;
    const staticIdle = Boolean(state?.settings?.staticIdle);
    return !(currentAction === 'IDLE' && staticIdle && !isHovered);
  }

  function stopAnimLoop() {
    if (rafId) {
      cancelAnimationFrame(rafId);
      rafId = 0;
    }
  }

  function ensureAnimLoop() {
    if (!shouldAnimateCanvas()) {
      stopAnimLoop();
      if (activePetKind !== 'webm' && frameIndex !== 0) {
        frameIndex = 0;
        drawCurrentFrame();
      }
      return;
    }
    if (!rafId) {
      lastFrameTs = performance.now();
      rafId = requestAnimationFrame(tickAnimation);
    }
  }

  function tickAnimation(now) {
    rafId = 0;
    if (!shouldAnimateCanvas()) return;

    const dt = Math.min(120, now - lastFrameTs);
    lastFrameTs = now;
    const spec = ACTION_SPECS[currentAction] || ACTION_SPECS.IDLE;
    elapsedMs += dt;
    const dur = spec.durations[frameIndex % spec.durations.length] || 150;
    if (elapsedMs >= dur) {
      elapsedMs -= dur;
      frameIndex = (frameIndex + 1) % spec.durations.length;
      drawCurrentFrame();
    }
    rafId = requestAnimationFrame(tickAnimation);
  }

  function spawnHearts() {
    const layer = $('hearts-layer');
    for (let i = 0; i < 4; i++) {
      const span = document.createElement('span');
      span.className = 'heart-pop';
      span.textContent = i % 2 === 0 ? '♡' : '✦';
      span.style.left = `${35 + Math.random() * 80}px`;
      span.style.top = `${30 + Math.random() * 45}px`;
      layer.appendChild(span);
      setTimeout(() => span.remove(), 920);
    }
  }

  function setRing(arcEl, fraction, mode = 'quota') {
    const clamped = typeof fraction === 'number' && Number.isFinite(fraction) ? Math.max(0, Math.min(1, fraction)) : 0;
    arcEl.style.strokeDashoffset = String(RING_CIRC * (1 - clamped));
    arcEl.classList.remove('warn', 'low', 'tier-green', 'tier-yellow', 'tier-red');
    if (mode === 'tier-green' || mode === 'tier-yellow' || mode === 'tier-red') {
      arcEl.classList.add(mode);
    } else if (mode === 'cache') {
      if (clamped >= 0.7) arcEl.classList.add('tier-green');
      else if (clamped >= 0.35) arcEl.classList.add('warn');
      else if (clamped > 0) arcEl.classList.add('low');
    } else if (typeof fraction === 'number') {
      if (clamped < 0.25) arcEl.classList.add('low');
      else if (clamped < 0.5) arcEl.classList.add('warn');
    }
  }

  function renderState(next) {
    state = next;
    applyI18n();

    const pet = state.pet;
    $('header-pet-name').textContent = pet ? getPetName(pet) : 'Pet & Usage';
    $('pet-total-badge').textContent = state.totalPets > 0 ? String(state.totalPets) : '194';

    activePetKind = pet?.kind === 'webm' ? 'webm' : pet?.kind === 'spine' ? 'spine' : 'spritesheet';
    const nextAct = state.activity?.action || 'IDLE';
    const nextWebmClip = state.activity?.webmClip || 'idle';

    document.querySelectorAll('.webm-only').forEach((el) => {
      el.hidden = activePetKind !== 'webm';
    });
    document.querySelectorAll('.ark-only').forEach((el) => {
      el.hidden = activePetKind !== 'spine';
    });
    document.querySelectorAll('.rich-only').forEach((el) => {
      el.hidden = activePetKind !== 'webm' && activePetKind !== 'spine';
    });
    petBtn.classList.toggle('is-webm', activePetKind === 'webm' || activePetKind === 'spine');

    if (activePetKind === 'webm') {
      stopSpineLoop();
      if (spineState.textures.length) {
        disposeSpineTextures();
        spineState.loadedKey = '';
      }
      canvas.hidden = true;
      petSpine.hidden = true;
      if (petArkImg) petArkImg.hidden = true;
      petVideo.hidden = false;
      currentAction = ACTION_SPECS[nextAct] ? nextAct : 'IDLE';
      syncWebmPlayer(pet, nextWebmClip, Boolean(state.settings?.staticIdle));
    } else if (activePetKind === 'spine') {
      canvas.hidden = true;
      petVideo.hidden = true;
      if (!petVideo.paused) petVideo.pause();
      currentAction = nextAct || 'IDLE';
      const nextArkClip = state.activity?.arkClip || actionToArkClip(currentAction);
      void syncSpinePlayer(pet, nextArkClip, Boolean(state.settings?.staticIdle));
    } else {
      stopSpineLoop();
      if (spineState.textures.length) {
        disposeSpineTextures();
        spineState.loadedKey = '';
      }
      petVideo.hidden = true;
      petSpine.hidden = true;
      if (petArkImg) petArkImg.hidden = true;
      if (!petVideo.paused) petVideo.pause();
      canvas.hidden = false;
      if (pet?.spriteUrl) ensureSprite(pet.spriteUrl);
      if (nextAct !== currentAction) {
        currentAction = ACTION_SPECS[nextAct] ? nextAct : 'IDLE';
        frameIndex = 0;
        elapsedMs = 0;
        drawCurrentFrame();
      }
    }
    ensureAnimLoop();

    const desktopOn = Boolean(state.desktop?.running);
    $('btn-desktop').setAttribute('aria-pressed', String(desktopOn));

    const bubbleEl = $('quote-bubble');
    if (state.bubble) {
      $('quote-text').textContent = state.bubble;
      bubbleEl.hidden = false;
    } else {
      bubbleEl.hidden = true;
    }

    const modePrefix = state.settings?.autoMode ? t(KEYS.UI.MODE_AUTO) : t(KEYS.UI.MODE_PIN);
    $('activity-label').textContent = `${modePrefix} · ${state.activity?.label || currentAction}`;
    const dot = $('mode-dot');
    dot.classList.remove('working', 'done', 'error');
    const phase = state.activity?.phase || '';
    if (currentAction === 'FAILED' || phase === 'error') dot.classList.add('error');
    else if (currentAction === 'JUMPING' || phase === 'done') dot.classList.add('done');
    else if (currentAction === 'WAITING' || currentAction === 'REVIEW' || currentAction === 'RUNNING') dot.classList.add('working');
    $('btn-resume-auto').hidden = Boolean(state.settings?.autoMode);
    $('pet-hearts-count').textContent = `♡ ${state.petCount || 0}`;

    // Favorite / Collection toggle sync
    const favs = Array.isArray(state.settings?.favoritePets) ? state.settings.favoritePets : [];
    const isCurFav = Boolean(pet?.id && favs.includes(pet.id));
    const favBtn = $('btn-fav-pet');
    if (favBtn) {
      favBtn.setAttribute('aria-pressed', String(isCurFav));
      favBtn.title = t(isCurFav ? KEYS.UI.FAV_REMOVE : KEYS.UI.FAV_ADD);
    }
    const colCount = $('collection-count');
    if (colCount) colCount.textContent = String(favs.length);

    // Triple Rings: 1) Quota
    const pinned = state.pinnedQuota;
    if (pinned && !pinned.disabled && pinned.fraction !== null) {
      $('ring-quota-pct').textContent = `${pinned.percent}%`;
      $('ring-quota-name').textContent = `${pinned.groupName.split(' ')[0]} ${pinned.window}`;
      $('ring-quota-sub').textContent = pinned.countdown ? `↺ ${pinned.countdown}` : pinned.name;
      setRing($('ring-quota-arc'), pinned.fraction, 'quota');
    } else {
      $('ring-quota-pct').textContent = '—';
      $('ring-quota-name').textContent = 'Quota';
      $('ring-quota-sub').textContent = state.quota?.error || '—';
      setRing($('ring-quota-arc'), 0, 'quota');
    }

    // Triple Rings: 2) Tiered CTX
    const c = state.context || {};
    const tier = c.tier || {
      index: 1,
      cap: 200_000,
      capLabel: '200k',
      color: 'green',
      fraction: Math.min(1, (c.used || 0) / 200_000),
      percent: Math.round(Math.min(1, (c.used || 0) / 200_000) * 1000) / 10,
      compactHint: false,
      thresholds: [
        { index: 1, capLabel: '200k', color: 'green' },
        { index: 2, capLabel: '512k', color: 'yellow' },
        { index: 3, capLabel: '1M', color: 'red' },
      ],
    };
    const tierClass = `tier-${tier.color}`;
    const colorName =
      tier.color === 'red'
        ? t(KEYS.UI.TIER_RED)
        : tier.color === 'yellow'
          ? t(KEYS.UI.TIER_YELLOW)
          : t(KEYS.UI.TIER_GREEN);

    $('ring-ctx-pct').textContent = `${Math.round(tier.percent || 0)}%`;
    $('ring-ctx-tier-lbl').textContent = tier.capLabel;
    $('ring-ctx-tokens').textContent = `${fmtTokens(c.used)}/${tier.capLabel}`;
    $('ring-ctx-tier-sub').textContent = `T${tier.index} · ${colorName}`;
    setRing($('ring-ctx-arc'), tier.fraction, tierClass);

    // Triple Rings: 3) Cache Hit %
    const cachePctVal = Number(c.cacheHitRate || 0);
    const cacheFrac = Math.max(0, Math.min(1, cachePctVal / 100));
    $('ring-cache-pct').textContent = `${Math.round(cachePctVal)}%`;
    $('ring-cache-val').textContent = `${fmtTokens(c.cacheReadTokens)} hit`;
    $('ring-cache-sub').textContent =
      cachePctVal >= 70 ? t(KEYS.UI.CACHE_HOT) : cachePctVal >= 35 ? t(KEYS.UI.CACHE_MID) : t(KEYS.UI.CACHE_COLD);
    setRing($('ring-cache-arc'), cacheFrac, 'cache');

    // Live Speed & Latency
    const sp = state.speed || {};
    $('active-model-badge').textContent = c.modelShort || c.model || '—';
    $('metric-tps').textContent = sp.tokPerSec ? `${sp.tokPerSec} t/s` : '—';
    $('metric-tps-avg').textContent = sp.avgTokPerSec ? `avg ${sp.avgTokPerSec} t/s` : 'avg —';
    $('metric-ttft').textContent = sp.ttftSec !== null && sp.ttftSec !== undefined ? `${sp.ttftSec}s` : '—';
    $('metric-turn-sec').textContent = sp.turnDurationSec ? `turn ${sp.turnDurationSec}s` : 'turn —';
    $('metric-last-out').textContent = sp.lastOutputTokens ? `${fmtTokens(sp.lastOutputTokens)} tok` : '—';
    $('metric-steps').textContent = `${c.stepCount || 0} steps`;

    // Context Detail Card
    const badgeEl = $('ctx-tier-badge');
    badgeEl.textContent = `T${tier.index} · ${tier.capLabel}`;
    badgeEl.className = `tier-badge ${tierClass}`;
    $('ctx-compact-pill').hidden = !tier.compactHint;
    $('ctx-percent-text').textContent = `${(tier.percent || 0).toFixed(1)}%`;
    $('ctx-tokens-text').textContent = `${fmtTokens(c.used)} / ${tier.capLabel}`;
    const barFill = $('ctx-bar-fill');
    barFill.className = `ctx-seg ${tierClass}`;
    barFill.style.setProperty('--p', String(Math.min(1, Math.max(0, (tier.percent || 0) / 100))));

    (tier.thresholds || []).forEach((th, idx) => {
      const pill = $(`tier-pill-${idx + 1}`);
      if (!pill) return;
      pill.textContent = th.capLabel;
      pill.className = `tier-step${th.index === tier.index ? ` active-${th.color}` : ''}`;
    });

    $('ctx-cache-detail').textContent = `Cache hit: ${(c.cacheHitRate || 0).toFixed(1)}% (${fmtTokens(c.cacheReadTokens)})`;
    $('ctx-remaining-detail').textContent = `${t(KEYS.UI.REMAINING)} (${tier.capLabel}): ${fmtTokens(Math.max(0, tier.cap - (c.used || 0)))}`;

    // Deep Telemetry: Burn-Rate ETA, Prompt Cache Warmth & 10-turn Context Sparkline
    const analytics = state.analytics || {};
    const burn = analytics.burnRate || {};
    const burnEl = $('ctx-burn-eta');
    if (burnEl) {
      if (burn.avgDeltaPerTurn > 0) {
        const etaPart = burn.etaMinutes ? ` · ~${burn.etaMinutes}m` : '';
        const turnPart = burn.turnsToCap ? ` · ~${burn.turnsToCap}t → ${burn.capLabel}` : '';
        burnEl.textContent = `+${fmtTokens(burn.avgDeltaPerTurn)}/t${turnPart}${etaPart}`;
      } else {
        burnEl.textContent = 'Burn: —';
      }
    }
    const warmth = analytics.cacheWarmth || {};
    const wFill = $('ctx-warmth-fill');
    const wLbl = $('ctx-warmth-lbl');
    if (wFill && wLbl) {
      const wPct = Math.max(0, Math.min(100, Number(warmth.percent || 0)));
      const wStat = warmth.status || 'cold';
      const mins = Math.floor((warmth.leftSec || 0) / 60);
      const secs = (warmth.leftSec || 0) % 60;
      wLbl.textContent = warmth.leftSec > 0 ? `Cache ${mins}:${String(secs).padStart(2, '0')}` : 'Cache cold';
      wFill.className = `warmth-fill ${wStat}`;
      wFill.style.setProperty('--w', String(wPct / 100));
    }
    const sparkSvg = $('ctx-sparkline');
    const sparkLine = $('ctx-spark-line');
    const pts = Array.isArray(analytics.sparkline) ? analytics.sparkline : [];
    if (sparkSvg && sparkLine) {
      sparkSvg.setAttribute('class', `ctx-sparkline ${tierClass}`);
      if (pts.length >= 2) {
        const vals = pts.map((p) => Number(p.used || 0));
        const minV = Math.min(...vals);
        const maxV = Math.max(...vals, minV + 1);
        const poly = vals
          .map((v, i) => {
            const x = 3 + (i / (vals.length - 1)) * 106;
            const y = 24 - ((v - minV) / (maxV - minV)) * 20;
            return `${x.toFixed(1)},${y.toFixed(1)}`;
          })
          .join(' ');
        sparkLine.setAttribute('points', poly);
      } else {
        sparkLine.setAttribute('points', '3,22 109,22');
      }
    }

    // Active Chat selector
    const convSel = $('ctx-conv-select');
    if (convSel) {
      const pinnedConv = state.settings?.pinnedConversationId || '';
      const recent = Array.isArray(state.recentConversations) ? state.recentConversations : [];
      const convSig = JSON.stringify([pinnedConv, state.activeConversationId, state.activeConversationTitle, state.settings?.language, recent]);
      if (convSig !== lastConvSig) {
        lastConvSig = convSig;
        convSel.innerHTML = '';
        const autoOpt = document.createElement('option');
        autoOpt.value = '';
        const activeTitle = state.activeConversationTitle || (state.activeConversationId || '').slice(0, 8) || '—';
        autoOpt.textContent = `${t(KEYS.UI.MODE_AUTO)} · ${activeTitle}`;
        convSel.appendChild(autoOpt);
        for (const item of recent) {
          const opt = document.createElement('option');
          opt.value = item.id;
          opt.textContent = `${item.title} (${fmtTokens(item.used)})`;
          convSel.appendChild(opt);
        }
        convSel.value = pinnedConv;
      }
    }

    renderQuotas(state.quota, state.settings?.pinnedQuotaId);
    renderUsage(state.usage);

    // Sync Settings form values
    $('set-language').value = state.settings?.language || 'vi';
    $('set-currency').value = state.settings?.currency || 'USD';
    $('set-auto-start').checked = state.settings?.autoStartDesktop !== false;
    $('set-windows-startup').checked = Boolean(state.settings?.windowsStartup);
    $('set-wake-app').checked = state.settings?.wakeAntigravityOnChat !== false;
    if ($('set-global-hotkey')) $('set-global-hotkey').value = state.settings?.globalHotkey || 'Alt+Space';
    if ($('set-auto-hide-fs')) $('set-auto-hide-fs').checked = state.settings?.autoHideFullscreen !== false;
    if ($('set-ghost-mode')) $('set-ghost-mode').checked = Boolean(state.settings?.ghostMode);
    if ($('set-snap-taskbar')) $('set-snap-taskbar').checked = Boolean(state.settings?.snapToTaskbar);
    if ($('set-free-roam')) $('set-free-roam').checked = state.settings?.freeRoam !== false;
    if ($('set-window-physics')) $('set-window-physics').checked = state.settings?.windowPhysics !== false;
    if ($('set-multi-monitor')) $('set-multi-monitor').checked = state.settings?.multiMonitor !== false;
    if ($('set-auto-dim')) $('set-auto-dim').checked = Boolean(state.settings?.autoDim);
    if ($('set-show-shadow')) $('set-show-shadow').checked = state.settings?.showShadow !== false;
    if ($('set-show-status-glow')) $('set-show-status-glow').checked = state.settings?.showStatusGlow !== false;
    if ($('set-swarm-companions')) $('set-swarm-companions').checked = state.settings?.swarmCompanions !== false;
    if ($('set-hide-metrics-offline')) $('set-hide-metrics-offline').checked = state.settings?.hideMetricsOffline !== false;
    if ($('set-sound-alert')) $('set-sound-alert').checked = state.settings?.soundAlert !== false;
    if ($('set-hover-dock')) $('set-hover-dock').checked = state.settings?.showHoverDock !== false;
    if ($('set-swarm-radar')) $('set-swarm-radar').checked = state.settings?.showSwarmRadar !== false;
    $('set-always-top').checked = state.settings?.alwaysOnTop !== false;
    $('set-living-idle').checked = state.settings?.livingIdle !== false;
    $('set-pet-approval-mode').value = state.settings?.petApprovalMode || 'auto';
    $('set-pet-waiting-alert').checked = state.settings?.petWaitingAlert !== false;
    $('set-bubble').checked = Boolean(state.settings?.showBubble);
    $('set-static-idle').checked = Boolean(state.settings?.staticIdle);
    $('set-desktop-quota').checked = Boolean(state.settings?.showDesktopQuotaRing);
    $('set-desktop-ctx').checked = Boolean(state.settings?.showDesktopCtxRing);
    $('set-desktop-cache').checked = state.settings?.showDesktopCacheRing !== false;
    $('set-desktop-hud').checked = state.settings?.showDesktopHudBar !== false;
  }

  function renderQuotas(quota, pinnedId) {
    const container = $('quota-groups');
    const msg = $('quota-status-msg');
    if (quota?.updatedAt) {
      const sec = Math.max(0, Math.round((Date.now() - quota.updatedAt) / 1000));
      $('quota-updated').textContent = sec < 5 ? t(KEYS.UI.JUST_NOW) : t(KEYS.UI.SECONDS_AGO, { sec });
    }

    if (!quota || !quota.available) {
      msg.textContent = quota?.error || t(KEYS.UI.CHECKING_QUOTA);
      msg.hidden = false;
      if (lastQuotaSig !== 'unavailable') {
        lastQuotaSig = 'unavailable';
        container.innerHTML = '';
      }
      return;
    }
    msg.hidden = true;

    const sig = JSON.stringify([pinnedId, state?.settings?.language, quota.groups]);
    if (sig === lastQuotaSig) return;
    lastQuotaSig = sig;
    container.innerHTML = '';

    for (const group of quota.groups) {
      const wrap = document.createElement('div');
      const title = document.createElement('div');
      title.className = 'quota-group-title';
      title.textContent = group.name;
      wrap.appendChild(title);

      for (const b of group.buckets) {
        const btn = document.createElement('button');
        btn.type = 'button';
        btn.className = `pool-btn${b.id === pinnedId ? ' pinned' : ''}`;
        btn.title = b.description || b.name;

        const pctText = b.disabled ? t(KEYS.UI.DISABLED) : b.percent !== null ? `${b.percent}%` : '—';
        const fillRatio = b.disabled || b.fraction === null ? 0 : Math.max(0, Math.min(1, b.fraction));
        const fillCls = b.disabled
          ? 'disabled'
          : b.fraction < 0.25
            ? 'low'
            : b.fraction < 0.5
              ? 'warn'
              : '';
        const windowLabel = b.window === '5h' ? '5-Hour' : b.window === '7d' ? 'Weekly (7d)' : escapeHtml(b.name);
        const countdownHtml = b.countdown ? `↺ ${escapeHtml(b.countdown)}` : '';

        btn.innerHTML = `
          <div class="pool-top">
            <span class="pool-label">
              ${b.id === pinnedId ? '<span class="pool-pin" aria-label="Pinned"><svg class="ui-ico" viewBox="0 0 24 24"><path d="M12 17v5"/><path d="M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"/></svg></span>' : ''}
              <span>${windowLabel}</span>
            </span>
            <span class="pool-right">
              <span class="pool-countdown">${countdownHtml}</span>
              <span class="pool-pct">${escapeHtml(pctText)}</span>
            </span>
          </div>
          <div class="pool-track"><div class="pool-fill ${fillCls}" style="--p:${fillRatio}"></div></div>
        `;
        btn.addEventListener('click', async () => {
          const updated = await apiPost('/api/settings', { pinnedQuotaId: b.id });
          renderState(updated);
        });
        wrap.appendChild(btn);
      }
      container.appendChild(wrap);
    }
  }

  function renderUsage(usage) {
    const bucket = usage?.[activeRange];
    if (!bucket) return;
    $('usage-total-tok').textContent = fmtTokens(bucket.totalTokens);
    $('usage-cost').textContent = fmtCost(bucket.costUsd);
    $('usage-turns').textContent = String(bucket.turns || 0);
    $('usage-cache').textContent = `${Math.round((bucket.cacheHitRate || 0) * 100)}%`;

    const models = bucket.models || [];
    const usageSig = JSON.stringify([activeRange, state?.settings?.currency, state?.settings?.language, models]);
    if (usageSig === lastUsageSig) return;
    lastUsageSig = usageSig;

    const list = $('usage-models');
    list.innerHTML = '';
    if (models.length === 0) {
      const empty = document.createElement('p');
      empty.className = 'muted-msg';
      empty.textContent = t(KEYS.UI.NO_MODELS);
      list.appendChild(empty);
      return;
    }

    for (const m of models.slice(0, 6)) {
      const row = document.createElement('div');
      row.className = 'model-row';
      row.innerHTML = `
        <div class="model-row-top">
          <span>${escapeHtml(m.short)}</span>
          <span>${escapeHtml(fmtCost(m.costUsd))}</span>
        </div>
        <div class="model-row-sub">
          <span>In ${fmtTokens(m.inputTokens)} · Cache ${fmtTokens(m.cacheReadTokens)} · Out ${fmtTokens(m.outputTokens)}</span>
          <span>${Number(m.turns || 0)}t</span>
        </div>
      `;
      list.appendChild(row);
    }
  }

  function getFavoriteSet() {
    const favs = state?.settings?.favoritePets;
    return new Set(Array.isArray(favs) ? favs : []);
  }

  function updatePickerCounters() {
    const opEl = $('ark-op-count');
    const bossEl = $('ark-boss-count');
    const clEl = $('classic-count');
    if (opEl) opEl.textContent = String(arkOpGroups.length || state?.arkOperatorGroupsCount || 0);
    if (bossEl) bossEl.textContent = String(arkBossGroups.length || state?.arkBossGroupsCount || 0);
    if (clEl) clEl.textContent = String(allPets.length || state?.classicCount || 0);
  }

  function buildClassicCard(pet, activeId, favSet) {
    const card = document.createElement('div');
    card.setAttribute('role', 'button');
    card.tabIndex = 0;
    card.className = `pet-card${pet.id === activeId ? ' selected' : ''}`;
    const locName = getPetName(pet);
    card.title = `${locName}${pet.names?.zh && pet.names.zh !== locName ? ` (${pet.names.zh})` : ''}`;

    const favBtn = document.createElement('button');
    favBtn.type = 'button';
    const isFav = favSet.has(pet.id);
    favBtn.className = `pet-fav-btn${isFav ? ' is-fav' : ''}`;
    favBtn.title = t(isFav ? KEYS.UI.FAV_REMOVE : KEYS.UI.FAV_ADD);
    favBtn.setAttribute('aria-pressed', String(isFav));
    favBtn.innerHTML = '<svg class="ui-ico" viewBox="0 0 24 24" aria-hidden="true"><path d="M19 21l-7-5-7 5V5a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2z"/></svg>';
    favBtn.addEventListener('click', async (ev) => {
      ev.stopPropagation();
      const next = await apiPost('/api/pet/favorite', { petId: pet.id });
      renderState(next);
      renderPickerGrid();
    });

    const thumb = document.createElement('div');
    thumb.className = `pet-thumb${pet.kind === 'webm' ? ' avatar-thumb' : ''}`;
    thumb.style.backgroundImage = `url("${pet.kind === 'webm' ? (pet.avatarUrl || pet.spriteUrl) : pet.spriteUrl}")`;

    const name = document.createElement('span');
    name.className = 'pet-card-name';
    name.textContent = locName;

    if (pet.kind === 'webm') {
      const tag = document.createElement('span');
      tag.className = 'pet-hd-tag';
      tag.textContent = 'WebM · 29 clips';
      card.append(favBtn, thumb, name, tag);
    } else {
      card.append(favBtn, thumb, name);
    }
    const selectThis = async () => {
      const next = await apiPost('/api/pet/select', { petId: pet.id });
      renderState(next);
      $('picker-dialog').close();
    };
    card.addEventListener('click', () => void selectThis());
    card.addEventListener('keydown', (ev) => {
      if (ev.key === 'Enter' || ev.key === ' ') {
        ev.preventDefault();
        void selectThis();
      }
    });
    return card;
  }

  // Shared single-context offscreen Spine 3.8 WebGL chibi thumbnail renderer for Picker cards
  const arkThumbMem = new Map();
  const arkThumbJobs = new Map();
  const arkThumbQueue = [];
  let arkThumbActive = 0;
  let arkThumbObserver = null;
  let thumbRenderEpoch = 0;
  const thumbGl = { canvas: null, gl: null, mvp: null, shader: null, batcher: null, renderer: null, failed: false };

  function ensureThumbWebGL() {
    if (thumbGl.gl) return true;
    if (thumbGl.failed || !window.spine?.webgl) return false;
    try {
      const c = document.createElement('canvas');
      c.width = 160;
      c.height = 160;
      const gl = c.getContext('webgl', { alpha: true, premultipliedAlpha: true, preserveDrawingBuffer: true });
      if (!gl) {
        thumbGl.failed = true;
        return false;
      }
      thumbGl.canvas = c;
      thumbGl.gl = gl;
      thumbGl.mvp = new window.spine.webgl.Matrix4();
      thumbGl.shader = window.spine.webgl.Shader.newTwoColoredTextured(gl);
      thumbGl.batcher = new window.spine.webgl.PolygonBatcher(gl);
      thumbGl.renderer = new window.spine.webgl.SkeletonRenderer(gl);
      thumbGl.renderer.premultipliedAlpha = true;
      return true;
    } catch {
      thumbGl.failed = true;
      return false;
    }
  }

  async function renderSpineChibiThumb(variant) {
    if (!variant?.id) return '';
    if (arkThumbMem.has(variant.id)) return arkThumbMem.get(variant.id);
    if (arkThumbJobs.has(variant.id)) return arkThumbJobs.get(variant.id);

    const job = (async () => {
      try {
        if (!ensureThumbWebGL()) return '';
        const prep = await apiPost('/api/ark/prepare', { petId: variant.id });
        const base = prep.spineBaseUrl || variant.spineBaseUrl;
        const atlasFile = prep.atlasFile || variant.atlasFile;
        const skelFile = prep.skelFile || variant.skelFile;
        if (!base || !atlasFile || !skelFile) return '';

        const isJson = skelFile.toLowerCase().endsWith('.json');
        const [atlasRes, skelRes] = await Promise.all([
          fetch(`${base}${encodeURIComponent(atlasFile)}`, { cache: 'force-cache' }),
          fetch(`${base}${encodeURIComponent(skelFile)}`, { cache: 'force-cache' }),
        ]);
        if (!atlasRes.ok || !skelRes.ok) return '';
        const atlasText = await atlasRes.text();
        const skelPayload = isJson ? await skelRes.text() : new Uint8Array(await skelRes.arrayBuffer());

        const pageNames = new Set(Array.isArray(prep.pngFiles) ? prep.pngFiles : variant.pngFiles || []);
        for (const line of atlasText.split(/\r?\n/)) {
          const trimmed = line.trim();
          if (trimmed && /\.png$/i.test(trimmed) && !trimmed.includes(':')) pageNames.add(trimmed);
        }
        const loadedImgs = new Map();
        await Promise.all(
          Array.from(pageNames).map(async (fname) => {
            const img = await fetchBlobImage(`${base}${encodeURIComponent(fname)}`);
            loadedImgs.set(fname, img);
          })
        );

        // Draw 1 crisp idle frame on the single shared offscreen WebGL canvas
        const gl = thumbGl.gl;
        const tempTextures = [];
        try {
          const atlas = new window.spine.TextureAtlas(atlasText, (pageName) => {
            const img = loadedImgs.get(pageName) || loadedImgs.values().next().value;
            const tex = new window.spine.webgl.GLTexture(gl, img);
            tempTextures.push(tex);
            return tex;
          });
          const loader = isJson
            ? new window.spine.SkeletonJson(new window.spine.AtlasAttachmentLoader(atlas))
            : new window.spine.SkeletonBinary(new window.spine.AtlasAttachmentLoader(atlas));
          const skelData = loader.readSkeletonData(skelPayload);
          const skeleton = new window.spine.Skeleton(skelData);
          skeleton.setToSetupPose();
          skeleton.updateWorldTransform();

          const names = skelData.animations.map((a) => a.name);
          const idleAnim = pickSpineAnim(names, 'IDLE');
          if (idleAnim) {
            const animState = new window.spine.AnimationState(new window.spine.AnimationStateData(skelData));
            animState.setAnimation(0, idleAnim, true);
            animState.update(0.18);
            animState.apply(skeleton);
            skeleton.updateWorldTransform();
          }

          const off = new window.spine.Vector2();
          const sz = new window.spine.Vector2();
          skeleton.getBounds(off, sz, []);
          const bw = Math.max(80, sz.x || 220);
          const bh = Math.max(80, sz.y || 220);
          const pad = Math.max(bw, bh) * 0.14;
          const view = Math.max(bw + pad * 2, bh + pad * 2);
          thumbGl.mvp.ortho2d(off.x + bw / 2 - view / 2, off.y + bh / 2 - view / 2, view, view);

          gl.viewport(0, 0, thumbGl.canvas.width, thumbGl.canvas.height);
          gl.clearColor(0, 0, 0, 0);
          gl.clear(gl.COLOR_BUFFER_BIT);
          thumbGl.shader.bind();
          thumbGl.shader.setUniformi(window.spine.webgl.Shader.SAMPLER, 0);
          thumbGl.shader.setUniform4x4f(window.spine.webgl.Shader.MVP_MATRIX, thumbGl.mvp.values);
          thumbGl.batcher.begin(thumbGl.shader);
          thumbGl.renderer.draw(thumbGl.batcher, skeleton);
          thumbGl.batcher.end();
          thumbGl.shader.unbind();

          const dataUrl = thumbGl.canvas.toDataURL('image/png');
          if (dataUrl && dataUrl.startsWith('data:image/png;base64,')) {
            if (arkThumbMem.size >= 60) {
              const oldest = arkThumbMem.keys().next().value;
              if (oldest !== undefined) arkThumbMem.delete(oldest);
            }
            arkThumbMem.set(variant.id, dataUrl);
            variant.hasThumb = true;
            void apiPost('/api/ark/thumb', { key: variant.arkKey, dataUrl }).catch(() => {});
            return dataUrl;
          }
          return '';
        } finally {
          for (const tex of tempTextures) {
            try {
              if (tex && typeof tex.dispose === 'function') tex.dispose();
            } catch {
              // Ignore cleanup errors
            }
          }
        }
      } catch {
        return '';
      } finally {
        arkThumbJobs.delete(variant.id);
      }
    })();

    arkThumbJobs.set(variant.id, job);
    return job;
  }

  function pumpArkThumbQueue() {
    if (!$('picker-dialog')?.open) {
      arkThumbQueue.length = 0;
      return;
    }
    while (arkThumbActive < 3 && arkThumbQueue.length > 0) {
      const task = arkThumbQueue.shift();
      if (!task || task.epoch !== thumbRenderEpoch || !task.imgEl.isConnected) continue;
      arkThumbActive++;
      void renderSpineChibiThumb(task.variant)
        .then((dataUrl) => {
          if (dataUrl && task.epoch === thumbRenderEpoch && task.imgEl.isConnected && task.imgEl.dataset.varId === task.variant.id) {
            task.imgEl.src = dataUrl;
          }
        })
        .finally(() => {
          arkThumbActive--;
          pumpArkThumbQueue();
        });
    }
  }

  function enqueueArkThumb(variant, imgEl) {
    if (!variant?.id || !imgEl) return;
    arkThumbQueue.push({ variant, imgEl, epoch: thumbRenderEpoch });
    pumpArkThumbQueue();
  }

  function resetArkThumbObserver() {
    thumbRenderEpoch++;
    arkThumbQueue.length = 0;
    if (arkThumbObserver) arkThumbObserver.disconnect();
    const grid = $('picker-grid');
    if (!grid || typeof IntersectionObserver === 'undefined') {
      arkThumbObserver = null;
      return;
    }
    arkThumbObserver = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          if (!entry.isIntersecting) continue;
          const el = entry.target;
          arkThumbObserver?.unobserve(el);
          const fn = el._loadArkThumb;
          if (typeof fn === 'function') fn();
        }
      },
      { root: grid, rootMargin: '140px 0px', threshold: 0.01 }
    );
  }

  function buildArkGroupCard(group, activeId, favSet, fixedVariantId = '') {
    const variants = group.variants || [];
    let selectedVar =
      (fixedVariantId && variants.find((v) => v.id === fixedVariantId)) ||
      variants.find((v) => v.id === activeId) ||
      variants[0];
    if (!selectedVar) return null;

    const lang = state?.settings?.language || 'vi';
    const groupLocName = group.names?.[lang] || group.displayName || group.nameEn || group.nameZh;
    const getVarSkin = (v) => v?.skinLabels?.[lang] || v?.skinLabel || '';

    const card = document.createElement('div');
    card.setAttribute('role', 'button');
    card.tabIndex = 0;
    const isSel = variants.some((v) => v.id === activeId);
    card.className = `pet-card${isSel ? ' selected' : ''}`;
    card.title = `${groupLocName}${group.nameZh && group.nameZh !== groupLocName ? ` (${group.nameZh})` : ''}`;

    const favBtn = document.createElement('button');
    favBtn.type = 'button';
    const syncFavBtn = () => {
      const isFav = favSet.has(selectedVar.id);
      favBtn.className = `pet-fav-btn${isFav ? ' is-fav' : ''}`;
      favBtn.title = t(isFav ? KEYS.UI.FAV_REMOVE : KEYS.UI.FAV_ADD);
      favBtn.setAttribute('aria-pressed', String(isFav));
    };
    favBtn.innerHTML = '<svg class="ui-ico" viewBox="0 0 24 24" aria-hidden="true"><path d="M19 21l-7-5-7 5V5a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2z"/></svg>';
    syncFavBtn();
    favBtn.addEventListener('click', async (ev) => {
      ev.stopPropagation();
      const next = await apiPost('/api/pet/favorite', { petId: selectedVar.id });
      renderState(next);
      renderPickerGrid();
    });

    const visual = document.createElement('div');
    visual.className = 'ark-avatar-wrap';
    const crest = document.createElement('div');
    crest.className = `ark-crest${group.arkType === 'boss' ? ' is-boss' : ''}`;
    const initials = String(group.nameEn || group.nameZh || 'AK').replace(/[^A-Za-z0-9\u4e00-\u9fff]/g, '').slice(0, 2).toUpperCase() || 'AK';
    crest.textContent = initials;
    visual.appendChild(crest);

    const imgEl = document.createElement('img');
    imgEl.className = 'ark-avatar-img';
    imgEl.decoding = 'async';
    imgEl.alt = group.displayName;
    imgEl.addEventListener('load', () => {
      imgEl.classList.add('loaded');
      visual.classList.add('has-model');
    });
    imgEl.addEventListener('error', () => {
      imgEl.classList.remove('loaded');
      visual.classList.remove('has-model');
    });

    const loadVariantModelThumb = (v, immediate = false) => {
      if (!v) return;
      imgEl.dataset.varId = v.id;
      imgEl.classList.remove('loaded');
      visual.classList.remove('has-model');
      const mem = arkThumbMem.get(v.id);
      if (mem) {
        imgEl.src = mem;
        return;
      }
      if (v.hasThumb && v.thumbUrl) {
        imgEl.src = v.thumbUrl;
        return;
      }
      if (immediate) {
        enqueueArkThumb(v, imgEl);
      } else if (arkThumbObserver) {
        card._loadArkThumb = () => enqueueArkThumb(v, imgEl);
        arkThumbObserver.observe(card);
      } else {
        enqueueArkThumb(v, imgEl);
      }
    };
    loadVariantModelThumb(selectedVar, false);
    visual.appendChild(imgEl);

    const name = document.createElement('span');
    name.className = 'pet-card-name';
    const fixedSkin = getVarSkin(selectedVar);
    name.textContent = fixedVariantId && !selectedVar.isDefault && fixedSkin ? `${groupLocName} · ${fixedSkin}` : groupLocName;

    const badge = document.createElement('span');
    badge.className = `ark-rarity${group.arkType === 'boss' ? ' is-boss' : ''}`;
    const skinsWord = lang === 'zh' ? '时装' : 'skins';
    badge.textContent =
      group.arkType === 'boss'
        ? variants.length > 1 ? `BOSS · ${variants.length}` : 'BOSS'
        : `${group.rarity || 5}★${variants.length > 1 ? ` · ${variants.length} ${skinsWord}` : ''}`;

    card.append(favBtn, visual, name, badge);

    if (!fixedVariantId && variants.length > 1) {
      const sel = document.createElement('select');
      sel.className = 'ark-skin-select';
      sel.title = 'Skin / Variant';
      for (const v of variants) {
        const opt = document.createElement('option');
        opt.value = v.id;
        opt.textContent = getVarSkin(v);
        if (v.id === selectedVar.id) opt.selected = true;
        sel.appendChild(opt);
      }
      sel.addEventListener('click', (ev) => ev.stopPropagation());
      sel.addEventListener('change', (ev) => {
        ev.stopPropagation();
        selectedVar = variants.find((v) => v.id === sel.value) || selectedVar;
        syncFavBtn();
        loadVariantModelThumb(selectedVar, true);
      });
      card.appendChild(sel);
    }

    const selectThis = async () => {
      card.style.opacity = '0.6';
      try {
        const next = await apiPost('/api/pet/select', { petId: selectedVar.id });
        $('notice-bar').hidden = true;
        renderState(next);
        $('picker-dialog').close();
      } catch (err) {
        card.style.opacity = '1';
        $('notice-bar').textContent = String(err?.message || 'Download failed');
        $('notice-bar').hidden = false;
      }
    };
    card.addEventListener('click', () => void selectThis());
    card.addEventListener('keydown', (ev) => {
      if (ev.key === 'Enter' || ev.key === ' ') {
        ev.preventDefault();
        void selectThis();
      }
    });
    return card;
  }

  function renderPickerGrid() {
    updatePickerCounters();
    resetArkThumbObserver();
    const grid = $('picker-grid');
    const q = $('picker-search').value.trim().toLowerCase();
    const favSet = getFavoriteSet();
    const activeId = state?.pet?.id;
    grid.innerHTML = '';

    const frag = document.createDocumentFragment();
    let totalMatches = 0;

    if (pickerFilter === 'ark-op' || pickerFilter === 'ark-boss') {
      const src = pickerFilter === 'ark-op' ? arkOpGroups : arkBossGroups;
      const filtered = src.filter((g) => {
        if (pickerFilter === 'ark-op' && rarityFilter > 0) {
          if (rarityFilter === 3 && g.rarity > 3) return false;
          if (rarityFilter >= 4 && g.rarity !== rarityFilter) return false;
        }
        if (!q) return true;
        const n = g.names || {};
        const varText = g.variants
          .map((v) => `${v.arkKey} ${v.skinLabel || ''} ${v.skinLabels?.en || ''} ${v.skinLabels?.vi || ''} ${v.skinLabels?.zh || ''}`)
          .join(' ');
        const hay = `${g.nameEn} ${g.nameVi || ''} ${g.nameZh} ${n.en || ''} ${n.vi || ''} ${n.zh || ''} ${varText}`.toLowerCase();
        return hay.includes(q);
      });
      totalMatches = filtered.length;
      const slice = filtered.slice(0, pickerLimit);
      for (const g of slice) {
        const c = buildArkGroupCard(g, activeId, favSet);
        if (c) frag.appendChild(c);
      }
      if (filtered.length > slice.length) {
        const more = document.createElement('button');
        more.type = 'button';
        more.className = 'ark-load-more';
        more.textContent = t('ui.loadMore', { count: filtered.length - slice.length });
        more.addEventListener('click', () => {
          pickerLimit += 60;
          renderPickerGrid();
        });
        frag.appendChild(more);
      }
    } else if (pickerFilter === 'collection') {
      // Mixed collection: favorite Ark variants + favorite Classic pets
      const arkIndex = new Map();
      for (const g of [...arkOpGroups, ...arkBossGroups]) {
        for (const v of g.variants) arkIndex.set(v.id, g);
      }
      for (const fid of favSet) {
        const ag = arkIndex.get(fid);
        if (ag) {
          if (q && !`${ag.nameEn} ${ag.nameVi || ''} ${ag.nameZh} ${fid}`.toLowerCase().includes(q)) continue;
          const c = buildArkGroupCard(ag, activeId, favSet, fid);
          if (c) {
            frag.appendChild(c);
            totalMatches++;
          }
        }
      }
      for (const pet of allPets) {
        if (!favSet.has(pet.id)) continue;
        if (q && !`${pet.id} ${pet.nameEn} ${pet.displayName}`.toLowerCase().includes(q)) continue;
        frag.appendChild(buildClassicCard(pet, activeId, favSet));
        totalMatches++;
      }
    } else {
      // Separate Classic tab (Anime & Original)
      const filtered = allPets.filter((p) => {
        if (seriesFilter !== 'all' && (p.series || 'original') !== seriesFilter) return false;
        if (!q) return true;
        const names = p.names || {};
        const hay = `${p.id} ${p.slug} ${p.series || ''} ${p.nameEn} ${p.displayName} ${names.en || ''} ${names.vi || ''} ${names.zh || ''}`.toLowerCase();
        return hay.includes(q);
      });
      totalMatches = filtered.length;
      for (const pet of filtered) {
        frag.appendChild(buildClassicCard(pet, activeId, favSet));
      }
    }

    if (totalMatches === 0) {
      const empty = document.createElement('p');
      empty.className = 'picker-empty';
      empty.textContent = pickerFilter === 'collection' && !q ? t(KEYS.UI.COLLECTION_EMPTY) : '—';
      grid.appendChild(empty);
      return;
    }
    grid.appendChild(frag);
  }

  async function cycleFeatured(delta) {
    const favs = Array.isArray(state?.settings?.favoritePets) ? state.settings.favoritePets : [];
    const byId = new Map(allPets.map((p) => [p.id, p.id]));
    for (const g of [...arkOpGroups, ...arkBossGroups]) {
      for (const v of g.variants) byId.set(v.id, v.id);
    }
    const favPool = favs.filter((id) => byId.has(id));
    const fallbackPool = allPets.filter((p) => p.featured).map((p) => p.id);
    const list = favPool.length >= 2 ? favPool : fallbackPool.length ? fallbackPool : allPets.map((p) => p.id);
    if (!list.length) return;
    const curId = state?.pet?.id;
    const idx = Math.max(0, list.indexOf(curId));
    const nextId = list[(idx + delta + list.length) % list.length];
    if (nextId) {
      const next = await apiPost('/api/pet/select', { petId: nextId });
      $('notice-bar').hidden = true;
      renderState(next);
    }
  }

  // Event bindings
  const petBtn = $('pet-stage-btn');
  petBtn.addEventListener('mouseenter', () => {
    isHovered = true;
    if (activePetKind === 'webm' && state?.pet) {
      syncWebmPlayer(state.pet, state.activity?.webmClip || 'idle', false);
    } else if (activePetKind === 'spine' && state?.pet) {
      void syncSpinePlayer(state.pet, state.activity?.arkClip || actionToArkClip(currentAction), false);
    }
    ensureAnimLoop();
  });
  petBtn.addEventListener('mouseleave', () => {
    isHovered = false;
    if (activePetKind === 'webm' && state?.pet) {
      syncWebmPlayer(state.pet, state.activity?.webmClip || 'idle', Boolean(state.settings?.staticIdle));
    } else if (activePetKind === 'spine' && state?.pet) {
      void syncSpinePlayer(state.pet, state.activity?.arkClip || actionToArkClip(currentAction), Boolean(state.settings?.staticIdle));
    }
    ensureAnimLoop();
  });
  petBtn.addEventListener('click', async () => {
    spawnHearts();
    const next = await apiPost('/api/pet/interact', { kind: 'pet' });
    renderState(next);
  });

  $('quote-bubble').addEventListener('click', async () => {
    $('quote-bubble').hidden = true;
    await apiPost('/api/pet/interact', { kind: 'pop-bubble' });
  });

  $('btn-prev-pet').addEventListener('click', () => void cycleFeatured(-1));
  $('btn-next-pet').addEventListener('click', () => void cycleFeatured(1));
  $('btn-fav-pet').addEventListener('click', async () => {
    if (!state?.pet?.id) return;
    const next = await apiPost('/api/pet/favorite', { petId: state.pet.id });
    renderState(next);
  });

  $('btn-action-menu').addEventListener('click', () => {
    $('action-strip').hidden = !$('action-strip').hidden;
  });
  $('btn-resume-auto').addEventListener('click', async () => {
    const next = await apiPost('/api/pet/interact', { kind: 'auto' });
    renderState(next);
  });
  $('action-strip').addEventListener('click', async (e) => {
    const btn = e.target.closest('[data-act]');
    if (!btn) return;
    const next = await apiPost('/api/pet/interact', { kind: btn.dataset.act });
    renderState(next);
    $('action-strip').hidden = true;
  });

  $('btn-desktop').addEventListener('click', async () => {
    const wantOn = !state?.desktop?.running;
    const next = await apiPost('/api/desktop/toggle', { enabled: wantOn });
    if (next?.desktopAction?.error) {
      $('notice-bar').textContent = next.desktopAction.error;
      $('notice-bar').hidden = false;
    } else {
      $('notice-bar').hidden = true;
    }
    renderState(next);
  });

  $('btn-refresh-quota').addEventListener('click', async () => {
    const btn = $('btn-refresh-quota');
    btn.disabled = true;
    try {
      const next = await apiPost('/api/quota/refresh');
      renderState(next);
    } finally {
      btn.disabled = false;
    }
  });

  document.querySelectorAll('.tab-btn').forEach((btn) => {
    btn.addEventListener('click', () => {
      document.querySelectorAll('.tab-btn').forEach((b) => b.classList.remove('active'));
      btn.classList.add('active');
      activeRange = btn.dataset.range;
      renderUsage(state?.usage);
    });
  });

  function setPickerFilter(mode) {
    pickerFilter = mode;
    pickerLimit = 60;
    $('filter-ark-op')?.classList.toggle('active', mode === 'ark-op');
    $('filter-ark-boss')?.classList.toggle('active', mode === 'ark-boss');
    $('filter-classic')?.classList.toggle('active', mode === 'classic');
    $('filter-collection')?.classList.toggle('active', mode === 'collection');
    if ($('rarity-pills')) $('rarity-pills').hidden = mode !== 'ark-op';
    if ($('series-pills')) $('series-pills').hidden = mode !== 'classic';
    renderPickerGrid();
  }

  $('rarity-pills')?.addEventListener('click', (e) => {
    const btn = e.target.closest('[data-rarity]');
    if (!btn) return;
    rarityFilter = Number(btn.dataset.rarity || 0);
    pickerLimit = 60;
    document.querySelectorAll('#rarity-pills [data-rarity]').forEach((b) => {
      b.classList.toggle('active', b === btn);
    });
    renderPickerGrid();
  });

  $('series-pills')?.addEventListener('click', (e) => {
    const btn = e.target.closest('[data-series]');
    if (!btn) return;
    seriesFilter = btn.dataset.series || 'all';
    document.querySelectorAll('#series-pills [data-series]').forEach((b) => {
      b.classList.toggle('active', b === btn);
    });
    renderPickerGrid();
  });

  $('ctx-conv-select')?.addEventListener('change', async (e) => {
    const next = await apiPost('/api/settings', { pinnedConversationId: e.target.value || '' });
    renderState(next);
  });

  function syncSeriesPills() {
    const counts = new Map();
    for (const p of allPets) {
      const s = p.series || 'original';
      counts.set(s, (counts.get(s) || 0) + 1);
    }
    document.querySelectorAll('#series-pills [data-series]').forEach((btn) => {
      const s = btn.dataset.series || 'all';
      const show = s === 'all' || (counts.get(s) || 0) > 0;
      btn.hidden = !show;
      if (!show && seriesFilter === s) seriesFilter = 'all';
    });
    document.querySelectorAll('#series-pills [data-series]').forEach((b) => {
      b.classList.toggle('active', (b.dataset.series || 'all') === seriesFilter);
    });
  }

  // Picker modal
  $('btn-picker').addEventListener('click', async () => {
    const loads = [];
    if (!allPets.length) {
      loads.push(apiGet('/api/pets').then((c) => { allPets = c.pets || []; }).catch(() => {}));
    }
    if (!arkOpGroups.length) {
      loads.push(apiGet('/api/ark/catalog').then((c) => {
        arkOpGroups = c.operatorGroups || [];
        arkBossGroups = c.bossGroups || [];
      }).catch(() => {}));
    }
    if (loads.length) await Promise.all(loads);
    syncSeriesPills();
    $('picker-dialog').showModal();
    renderPickerGrid();
    $('picker-search').focus();
  });
  $('btn-close-picker').addEventListener('click', () => {
    thumbRenderEpoch++;
    arkThumbQueue.length = 0;
    $('picker-dialog').close();
  });
  $('picker-search').addEventListener('input', () => { pickerLimit = 60; renderPickerGrid(); });
  $('filter-ark-op')?.addEventListener('click', () => setPickerFilter('ark-op'));
  $('filter-ark-boss')?.addEventListener('click', () => setPickerFilter('ark-boss'));
  $('filter-classic')?.addEventListener('click', () => setPickerFilter('classic'));
  $('filter-collection')?.addEventListener('click', () => setPickerFilter('collection'));
  $('btn-import-spine')?.addEventListener('click', async () => {
    const btn = $('btn-import-spine');
    if (!btn || btn.disabled) return;
    const prevTxt = btn.textContent;
    btn.disabled = true;
    btn.textContent = '...';
    try {
      const res = await apiPost('/api/ark/import', {});
      if (res?.ok) {
        if (res.catalog) {
          arkOpGroups = res.catalog.operatorGroups || arkOpGroups;
          arkBossGroups = res.catalog.bossGroups || arkBossGroups;
          updatePickerCounters();
        }
        if (res.state) renderState(res.state);
        setPickerFilter('ark-op');
        $('picker-dialog').close();
      } else if (res?.error && !res?.cancelled) {
        alert(res.error);
      }
    } catch (err) {
      alert(String(err?.message || err));
    } finally {
      btn.disabled = false;
      btn.textContent = prevTxt;
    }
  });

  // Settings modal
  $('btn-settings').addEventListener('click', () => $('settings-dialog').showModal());
  $('btn-close-settings').addEventListener('click', () => $('settings-dialog').close());

  async function saveSettingFromUI() {
    const next = await apiPost('/api/settings', {
      language: $('set-language').value,
      currency: $('set-currency').value,
      autoStartDesktop: $('set-auto-start').checked,
      windowsStartup: $('set-windows-startup').checked,
      wakeAntigravityOnChat: $('set-wake-app').checked,
      globalHotkey: $('set-global-hotkey')?.value || 'Alt+Space',
      autoHideFullscreen: $('set-auto-hide-fs')?.checked !== false,
      ghostMode: Boolean($('set-ghost-mode')?.checked),
      snapToTaskbar: Boolean($('set-snap-taskbar')?.checked),
      freeRoam: $('set-free-roam')?.checked !== false,
      windowPhysics: $('set-window-physics')?.checked !== false,
      multiMonitor: $('set-multi-monitor')?.checked !== false,
      autoDim: Boolean($('set-auto-dim')?.checked),
      showShadow: $('set-show-shadow')?.checked !== false,
      showStatusGlow: $('set-show-status-glow')?.checked !== false,
      swarmCompanions: $('set-swarm-companions')?.checked !== false,
      hideMetricsOffline: $('set-hide-metrics-offline')?.checked !== false,
      soundAlert: $('set-sound-alert')?.checked !== false,
      showHoverDock: $('set-hover-dock')?.checked !== false,
      showSwarmRadar: $('set-swarm-radar')?.checked !== false,
      alwaysOnTop: $('set-always-top').checked,
      livingIdle: $('set-living-idle').checked,
      petApprovalMode: $('set-pet-approval-mode').value,
      petWaitingAlert: $('set-pet-waiting-alert').checked,
      showBubble: $('set-bubble').checked,
      staticIdle: $('set-static-idle').checked,
      showDesktopQuotaRing: $('set-desktop-quota').checked,
      showDesktopCtxRing: $('set-desktop-ctx').checked,
      showDesktopCacheRing: $('set-desktop-cache').checked,
      showDesktopHudBar: $('set-desktop-hud').checked,
    });
    renderState(next);
  }
  [
    'set-language',
    'set-currency',
    'set-auto-start',
    'set-windows-startup',
    'set-wake-app',
    'set-global-hotkey',
    'set-auto-hide-fs',
    'set-ghost-mode',
    'set-snap-taskbar',
    'set-free-roam',
    'set-window-physics',
    'set-multi-monitor',
    'set-auto-dim',
    'set-show-shadow',
    'set-show-status-glow',
    'set-swarm-companions',
    'set-hide-metrics-offline',
    'set-sound-alert',
    'set-hover-dock',
    'set-swarm-radar',
    'set-always-top',
    'set-living-idle',
    'set-pet-approval-mode',
    'set-pet-waiting-alert',
    'set-bubble',
    'set-static-idle',
    'set-desktop-quota',
    'set-desktop-ctx',
    'set-desktop-cache',
    'set-desktop-hud',
  ].forEach((id) => {
    $(id).addEventListener('change', () => void saveSettingFromUI());
  });

  // Visibility-aware polling (1s visible / 4s hidden)
  async function poll() {
    try {
      const next = await apiGet('/api/state');
      renderState(next);
    } catch {
      // Transient sidecar reload
    }
  }

  function schedulePoll() {
    if (pollTimer) clearTimeout(pollTimer);
    const delay = document.hidden ? 4000 : 1000;
    pollTimer = setTimeout(async () => {
      await poll();
      schedulePoll();
    }, delay);
  }

  document.addEventListener('visibilitychange', () => {
    ensureAnimLoop();
    if (!document.hidden) void poll();
    schedulePoll();
  });

  async function boot() {
    // Load shared i18n bundles + live state in parallel; 194-pet catalog loads in background
    const catalogPromise = Promise.all([
      apiGet('/api/pets')
        .then((petCatalog) => {
          allPets = petCatalog.pets || [];
          syncSeriesPills();
          updatePickerCounters();
        })
        .catch(() => {}),
      apiGet('/api/ark/catalog')
        .then((ark) => {
          arkOpGroups = ark.operatorGroups || [];
          arkBossGroups = ark.bossGroups || [];
          updatePickerCounters();
        })
        .catch(() => {}),
    ]);

    try {
      const [i18nRes, initialState] = await Promise.all([
        apiGet('/api/i18n').catch(() => null),
        apiGet('/api/state'),
      ]);
      if (i18nRes?.locales) LOCALES = i18nRes.locales;
      if (i18nRes?.keys) KEYS = i18nRes.keys;
      renderState(initialState);
      applyI18n(true);
    } catch {
      // Retry on next poll
    }
    ensureAnimLoop();
    schedulePoll();
    void catalogPromise;
  }

  void boot();
})();
