/**
 * Shared i18n loader & formatter (vi / en / zh) backed by i18n/keys.json,
 * i18n/locales/*.json, and i18n/pets-l10n.json.
 */
import { join } from 'node:path';
import { PLUGIN_ROOT, readJsonSafe } from './paths.mjs';

const I18N_DIR = join(PLUGIN_ROOT, 'i18n');
const SUPPORTED_LANGS = ['vi', 'en', 'zh'];

export const I18N_KEYS = Object.freeze(readJsonSafe(join(I18N_DIR, 'keys.json'), {}));
const PET_L10N = Object.freeze(readJsonSafe(join(I18N_DIR, 'pets-l10n.json'), {}));

const LOCALES = Object.freeze(
  Object.fromEntries(
    SUPPORTED_LANGS.map((lang) => [lang, readJsonSafe(join(I18N_DIR, 'locales', `${lang}.json`), {})])
  )
);

export function normalizeLang(lang) {
  const s = String(lang || '').toLowerCase();
  if (s.startsWith('zh')) return 'zh';
  if (s.startsWith('en')) return 'en';
  return 'vi';
}

function getByPath(obj, dotPath) {
  if (!obj || !dotPath) return undefined;
  const parts = String(dotPath).split('.');
  let cur = obj;
  for (const p of parts) {
    if (cur == null || typeof cur !== 'object') return undefined;
    cur = cur[p];
  }
  return cur;
}

function interpolate(template, vars = null) {
  if (!vars || typeof template !== 'string') return String(template ?? '');
  return template.replace(/\{([a-zA-Z0-9_]+)\}/g, (_, k) =>
    vars[k] !== undefined && vars[k] !== null ? String(vars[k]) : `{${k}}`
  );
}

export function t(lang, key, vars = null) {
  const lc = normalizeLang(lang);
  const raw =
    getByPath(LOCALES[lc], key) ??
    getByPath(LOCALES.en, key) ??
    getByPath(LOCALES.vi, key) ??
    key;
  if (Array.isArray(raw)) {
    return interpolate(raw[0] || key, vars);
  }
  return interpolate(raw, vars);
}

const RECENT_QUOTES = new Map();

export function pickLocalizedQuote(lang, key, vars = null, seedIndex = null) {
  const lc = normalizeLang(lang);
  const raw =
    getByPath(LOCALES[lc], key) ??
    getByPath(LOCALES.en, key) ??
    getByPath(LOCALES.vi, key);
  if (Array.isArray(raw) && raw.length > 0) {
    if (typeof seedIndex === 'number' && Number.isFinite(seedIndex)) {
      const idx = Math.abs(Math.floor(seedIndex)) % raw.length;
      return interpolate(raw[idx], vars);
    }
    const bucket = `${lc}:${key}`;
    const keep = Math.min(Math.max(1, raw.length - 1), 5);
    const recent = (RECENT_QUOTES.get(bucket) || []).slice(-keep);
    const pool = raw.filter((item) => !recent.includes(item));
    const source = pool.length > 0 ? pool : raw;
    const chosen = source[Math.floor(Math.random() * source.length)];
    recent.push(chosen);
    RECENT_QUOTES.set(bucket, recent.slice(-keep));
    return interpolate(chosen, vars);
  }
  if (typeof raw === 'string') return interpolate(raw, vars);
  return '';
}

export function getAllLocales() {
  return LOCALES;
}

export function inferSeries(slug, rawDesc = '') {
  const entry = PET_L10N[slug];
  if (entry?.series) return entry.series;
  const hay = `${slug} ${rawDesc}`.toLowerCase();
  if (/arknights|明日方舟|exusiai|lappland|\bchen\b/.test(hay)) {
    return 'arknights';
  }
  if (/^(miyabi|kuro-chibi|hajimi|saki|night-neko|isaac|phoebe|vertin|zani|gintoki-pixel|conan|jolyne-cujoh|mahiro|shinchan|togawa-sakiko|roxy-pixel)$/.test(slug)) {
    return 'anime';
  }
  if (/^(codenono|claude|tiny-crt|spellbook|hamo|longying|goblin|lulu)$/.test(slug)) {
    return 'original';
  }
  if (/star rail|星穹铁道|\bhsr\b|honkai|kafka|jingliu|dan-heng|march-7th|sunday|aventurine|boothill|topaz|blade|bronya|seele/.test(hay)) {
    return 'hsr';
  }
  if (/genshin|原神|zhongli|venti|ganyu|\bxiao\b|keqing|neuvillette|kazuha|tartaglia|nilou|yelan|clorinde|mavuika|paimon/.test(hay)) {
    return 'genshin';
  }
  if (/\b(cat|dog|bear|fox|panda|capybara|penguin|rabbit|bunny|duck|frog|otter|cow|pig|shiba|corgi|hamster|kitten|puppy|wolf|owl|seal)\b/.test(hay)) {
    return 'animal';
  }
  if (/meme|pepe|doge|wojak|chad|troll|nailong|woniu|farmer/.test(hay)) {
    return 'meme';
  }
  if (/anime|manga|chibi|demon slayer|spy|chainsaw|fate|re:zero|touhou|vocaloid|miku|frieren|bocchi|doraemon|pokemon|pikachu|naruto|luffy|goku|gojo|sukuna|anya|yor|power|denji|wuthering waves|zenless|reverse: 1999/.test(hay)) {
    return 'anime';
  }
  return 'original';
}

export function localizePetNames(slug, fallbackEn, rawDisplayName = '') {
  const entry = PET_L10N[slug];
  const hasZh = /[\u4e00-\u9fff]/.test(rawDisplayName);
  const en = entry?.en || (hasZh ? fallbackEn : rawDisplayName || fallbackEn);
  const vi = entry?.vi || en;
  const zh = entry?.zh || (hasZh ? rawDisplayName : en);
  return { en, vi, zh };
}
