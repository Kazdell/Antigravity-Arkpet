/**
 * isHarryh/Ark-Models Catalog, Skin/Variant Grouping & On-Demand Fetch/Bake Manager.
 * - Loads ~/.gemini/antigravity-pet-monitor/ark-models/models_data.json (Operators + EnemyBoss only).
 * - Groups Operator skins & multi-form Bosses under 1 character entry with clean variant switcher.
 * - Downloads only the 3 tiny files (.skel/.atlas/.png ~200 KB) on first select and spawns
 *   background WebP baking for Desktop Pet without blocking Sidebar Spine 3.8 WebGL rendering.
 */
import { spawn } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, readdirSync, statSync, writeFileSync } from 'node:fs';
import { basename, join, resolve } from 'node:path';
import { DATA_DIR, PLUGIN_ROOT, readJsonSafe, writeJsonAtomic } from './paths.mjs';

export const ARK_DIR = join(DATA_DIR, 'ark-models');
export const ARK_INDEX_PATH = join(ARK_DIR, 'models_data.json');
export const ARK_CUSTOM_PATH = join(ARK_DIR, 'custom_models.json');
export const ARK_I18N_EN_PATH = join(ARK_DIR, 'ark_i18n_en.json');
export const ARK_OVERRIDES_PATH = join(PLUGIN_ROOT, 'i18n', 'ark-overrides.json');
export const ARK_CACHE_DIR = join(ARK_DIR, 'cache');
export const ARK_BAKED_DIR = join(ARK_DIR, 'baked');
export const ARK_THUMB_DIR = join(ARK_DIR, 'thumbs');
const RAW_BASE = 'https://raw.githubusercontent.com/isHarryh/Ark-Models/main';

function resolveSkinLabels(key, entry, isDefault, arkI18n, overrides) {
  const brands = overrides?.skinBrands || {};
  const rawName = String(entry.skinGroupName || '').trim();
  if (isDefault || !rawName || rawName === '默认服装') {
    return { en: 'Default', vi: 'Mặc định', zh: '默认服装' };
  }
  const officialEn = arkI18n?.skinNames?.[key] || '';
  let brandEn = rawName;
  let brandVi = rawName;
  // Sort brand keys longest-first so "0011/飙系列" matches before "0011"
  const sortedBrands = Object.keys(brands).sort((a, b) => b.length - a.length);
  for (const zh of sortedBrands) {
    if (rawName === zh) {
      brandEn = brands[zh].en || rawName;
      brandVi = brands[zh].vi || brandEn;
      break;
    }
    if (rawName.startsWith(`${zh}/`)) {
      const rest = rawName.slice(zh.length + 1);
      brandEn = `${brands[zh].en || zh}/${rest}`;
      brandVi = `${brands[zh].vi || brands[zh].en || zh}/${rest}`;
      break;
    }
  }
  const en = officialEn || brandEn;
  const vi = officialEn || brandVi;
  return { en, vi, zh: rawName };
}

export function safeArkKey(key) {
  return String(key || '').replace(/[^a-zA-Z0-9._-]/g, '_');
}

function parseRarity(sortTags) {
  if (!Array.isArray(sortTags)) return 0;
  for (const tag of sortTags) {
    const m = /^Rarity_(\d+)$/.exec(String(tag));
    if (m) return Number(m[1]);
  }
  return 0;
}

function resolvePythonExe() {
  if (process.platform !== 'win32') return 'python3';
  for (const c of ['C:\\Python313\\python.exe', 'C:\\Python312\\python.exe', 'C:\\Python311\\python.exe']) {
    if (existsSync(c)) return c;
  }
  return 'python';
}

export function loadArkModelsCatalog() {
  const raw = readJsonSafe(ARK_INDEX_PATH, null);
  if (!raw || !raw.data || typeof raw.data !== 'object') {
    return {
      available: false,
      storageDirectory: { Operator: 'models', Enemy: 'models_enemies' },
      byId: new Map(),
      operatorGroups: [],
      bossGroups: [],
      totalOperators: 0,
      totalBosses: 0,
    };
  }

  const storageDirectory = raw.storageDirectory || { Operator: 'models', Enemy: 'models_enemies' };
  const arkI18n = readJsonSafe(ARK_I18N_EN_PATH, {});
  const arkOverrides = readJsonSafe(ARK_OVERRIDES_PATH, {});
  const byId = new Map();
  const opGroupMap = new Map();
  const bossGroupMap = new Map();

  for (const [key, entry] of Object.entries(raw.data)) {
    if (!entry || typeof entry !== 'object') continue;
    const type = entry.type;
    const sortTags = Array.isArray(entry.sortTags) ? entry.sortTags : [];
    const isOperator = type === 'Operator';
    const isBoss = type === 'Enemy' && sortTags.includes('EnemyBoss');
    if (!isOperator && !isBoss) continue;

    const id = `ark:${key}`;
    const skey = safeArkKey(key);
    const nameZh = String(entry.name || key).trim();
    let nameEn;
    let nameVi;
    if (isOperator) {
      // Official Arknights Global EN codename (fallback to appellation)
      nameEn = String(arkI18n?.operators?.[key] || entry.appellation || nameZh).trim();
      nameVi = nameEn;
    } else {
      const ov = arkOverrides?.bosses?.[nameZh];
      const globalBoss = arkI18n?.bosses?.[key];
      nameEn = String(globalBoss || ov?.en || entry.appellation || nameZh).trim();
      nameVi = String(ov?.vi || globalBoss || ov?.en || nameZh).trim();
    }
    const isDefault = entry.style === 'BuildingDefault' || entry.skinGroupId === 'DEFAULT' || !key.includes('#');
    const skinLabels = isOperator
      ? resolveSkinLabels(key, entry, isDefault, arkI18n, arkOverrides)
      : (() => {
          const code = key.replace(/^\d+_/, '').replace(/_/g, ' ');
          return { en: code, vi: code, zh: code };
        })();
    const skinLabel = skinLabels.en;
    const rarity = parseRarity(sortTags);
    const folder = storageDirectory[type] || (isOperator ? 'models' : 'models_enemies');
    const assetList = entry.assetList || {};
    const atlasFile = Array.isArray(assetList['.atlas']) ? assetList['.atlas'][0] : assetList['.atlas'] || '';
    const skelFile = Array.isArray(assetList['.skel'])
      ? assetList['.skel'][0]
      : assetList['.skel'] || assetList['.json'] || '';
    const pngFiles = Array.isArray(assetList['.png']) ? assetList['.png'] : assetList['.png'] ? [assetList['.png']] : [];

    const bakedDir = join(ARK_BAKED_DIR, skey);
    const cacheDir = join(ARK_CACHE_DIR, skey);
    const isBaked = existsSync(join(bakedDir, 'idle.webp'));
    const avatarUrl = `/api/ark/thumb?key=${encodeURIComponent(key)}`;

    const pet = {
      id,
      slug: key.toLowerCase(),
      arkKey: key,
      safeKey: skey,
      kind: 'spine',
      arkType: isOperator ? 'operator' : 'boss',
      series: isOperator ? 'ark-op' : 'ark-boss',
      nameEn,
      nameVi,
      nameZh,
      displayName: nameEn,
      names: { en: nameEn, vi: nameVi, zh: nameZh },
      rarity,
      skinLabel,
      skinLabels,
      skinGroupName: String(entry.skinGroupName || ''),
      isDefault,
      style: String(entry.style || ''),
      folder,
      assetId: String(entry.assetId || key),
      atlasFile,
      skelFile,
      pngFiles,
      cacheDir,
      bakedDir,
      desktopWebpDir: isBaked ? bakedDir : '',
      avatarUrl,
      spineBaseUrl: `/api/ark/asset?key=${encodeURIComponent(skey)}&file=`,
      featured: isOperator && rarity === 6 && isDefault,
    };

    byId.set(id, pet);

    const groupBucket = isOperator ? opGroupMap : bossGroupMap;
    const gKey = nameEn.toLowerCase();
    if (!groupBucket.has(gKey)) {
      groupBucket.set(gKey, {
        groupId: `${pet.series}:${gKey}`,
        arkType: pet.arkType,
        series: pet.series,
        nameEn,
        nameVi,
        nameZh,
        names: { en: nameEn, vi: nameVi, zh: nameZh },
        rarity,
        variants: [],
      });
    }
    const g = groupBucket.get(gKey);
    if (rarity > g.rarity) g.rarity = rarity;
    g.variants.push(pet);
  }

  // Merge user-imported custom Spine 3.8 models (from Ark-Pets / community packs)
  const customList = readJsonSafe(ARK_CUSTOM_PATH, []);
  if (Array.isArray(customList)) {
    for (const cm of customList) {
      if (!cm || !cm.arkKey || !cm.atlasFile || !cm.skelFile) continue;
      const key = String(cm.arkKey);
      const skey = safeArkKey(key);
      const id = `ark:${key}`;
      const cacheDir = join(ARK_CACHE_DIR, skey);
      const bakedDir = join(ARK_BAKED_DIR, skey);
      const name = String(cm.name || key).trim();
      const pet = {
        id,
        slug: skey,
        arkKey: key,
        safeKey: skey,
        kind: 'spine',
        arkType: 'operator',
        series: 'custom',
        folder: 'custom',
        nameEn: name,
        nameVi: name,
        nameZh: name,
        names: { en: name, vi: name, zh: name },
        rarity: 6,
        skinGroupId: 'custom',
        skinGroupName: 'Custom',
        skinLabel: 'Custom',
        skinLabels: { en: 'Custom', vi: 'Tùy chỉnh', zh: '自定义' },
        isDefault: true,
        isCustom: true,
        atlasFile: cm.atlasFile,
        skelFile: cm.skelFile,
        pngFiles: Array.isArray(cm.pngFiles) ? cm.pngFiles : [],
        cacheDir,
        bakedDir,
        desktopWebpDir: existsSync(join(bakedDir, 'idle.webp')) ? bakedDir : '',
        spineBaseUrl: `/api/ark/asset?key=${encodeURIComponent(key)}&file=`,
        avatarUrl: existsSync(join(bakedDir, 'avatar.png'))
          ? `/api/ark/baked?key=${encodeURIComponent(skey)}&file=avatar.png`
          : '',
        featured: true,
      };
      byId.set(id, pet);
      opGroupMap.set(`custom:${skey}`, {
        groupId: `custom:${skey}`,
        arkType: 'operator',
        series: 'custom',
        nameEn: `★ ${name}`,
        nameVi: `★ ${name}`,
        nameZh: `★ ${name}`,
        names: { en: `★ ${name}`, vi: `★ ${name}`, zh: `★ ${name}` },
        rarity: 7,
        variants: [pet],
      });
    }
  }

  const finalizeGroups = (map) => {
    const arr = [];
    for (const g of map.values()) {
      g.variants.sort((a, b) => {
        if (a.isDefault !== b.isDefault) return a.isDefault ? -1 : 1;
        return a.skinLabel.localeCompare(b.skinLabel);
      });
      const primary = g.variants[0];
      g.defaultId = primary.id;
      g.avatarUrl = g.variants.find((v) => v.avatarUrl)?.avatarUrl || '';
      arr.push(g);
    }
    arr.sort((a, b) => {
      if (b.rarity !== a.rarity) return b.rarity - a.rarity;
      return a.nameEn.localeCompare(b.nameEn);
    });
    return arr;
  };

  const operatorGroups = finalizeGroups(opGroupMap);
  const bossGroups = finalizeGroups(bossGroupMap);

  return {
    available: true,
    storageDirectory,
    byId,
    operatorGroups,
    bossGroups,
    totalOperators: [...byId.values()].filter((p) => p.arkType === 'operator').length,
    totalBosses: [...byId.values()].filter((p) => p.arkType === 'boss').length,
  };
}

const inFlightDownloads = new Map();
const inFlightBakes = new Map();

export function getArkThumbPath(pet) {
  if (!pet || pet.kind !== 'spine') return '';
  const bakedAvatar = join(pet.bakedDir, 'avatar.png');
  if (existsSync(bakedAvatar)) return bakedAvatar;
  const cachedThumb = join(ARK_THUMB_DIR, `${pet.safeKey}.png`);
  if (existsSync(cachedThumb)) return cachedThumb;
  return '';
}

export function saveArkThumb(pet, pngBuf) {
  if (!pet || pet.kind !== 'spine' || !Buffer.isBuffer(pngBuf)) return false;
  // Validate PNG signature & reasonable thumbnail size (<= 256 KB)
  if (pngBuf.length < 64 || pngBuf.length > 262_144) return false;
  if (pngBuf[0] !== 0x89 || pngBuf[1] !== 0x50 || pngBuf[2] !== 0x4e || pngBuf[3] !== 0x47) return false;
  mkdirSync(ARK_THUMB_DIR, { recursive: true });
  writeFileSync(join(ARK_THUMB_DIR, `${pet.safeKey}.png`), pngBuf);
  return true;
}

export async function ensureArkAssetsDownloaded(pet) {
  if (!pet || pet.kind !== 'spine') return { ok: false, error: 'Not an Ark Spine pet' };
  const allFiles = [pet.atlasFile, pet.skelFile, ...pet.pngFiles].filter(Boolean);
  const alreadyHave = allFiles.every((f) => existsSync(join(pet.cacheDir, f)));
  if (alreadyHave) return { ok: true, cached: true };

  if (inFlightDownloads.has(pet.id)) return inFlightDownloads.get(pet.id);

  const task = (async () => {
    try {
      mkdirSync(pet.cacheDir, { recursive: true });
      for (const fname of allFiles) {
        const dest = join(pet.cacheDir, fname);
        if (existsSync(dest)) continue;
        const encodedRel = `${pet.folder}/${pet.arkKey}/${fname}`
          .split('/')
          .map((seg) => encodeURIComponent(seg))
          .join('/');
        const url = `${RAW_BASE}/${encodedRel}`;
        const res = await fetch(url, {
          headers: { 'User-Agent': 'antigravity-pet-monitor' },
          signal: AbortSignal.timeout(20_000),
        });
        if (!res.ok) throw new Error(`HTTP ${res.status} fetching ${fname}`);
        const buf = Buffer.from(await res.arrayBuffer());
        writeFileSync(dest, buf);
      }
      return { ok: true, cached: false };
    } catch (err) {
      return { ok: false, error: String(err?.message || err) };
    } finally {
      inFlightDownloads.delete(pet.id);
    }
  })();

  inFlightDownloads.set(pet.id, task);
  return task;
}

export function triggerArkDesktopBake(_pet, _onBaked = null) {
  // No-op: rust-pet renders Spine 3.8 rigs natively at 60 FPS without WebP baking.
}

function findSpineTriple(dirPath, depth = 0) {
  if (!dirPath || !existsSync(dirPath) || depth > 2) return null;
  let entries;
  try {
    entries = readdirSync(dirPath);
  } catch {
    return null;
  }
  const files = entries.filter((f) => {
    try {
      return statSync(join(dirPath, f)).isFile();
    } catch {
      return false;
    }
  });
  const atlasFile = files.find((f) => f.toLowerCase().endsWith('.atlas'));
  const skelFile =
    files.find((f) => f.toLowerCase().endsWith('.skel')) ||
    files.find((f) => f.toLowerCase().endsWith('.json') && f.toLowerCase() !== 'meta.json');
  const pngFiles = files.filter((f) => f.toLowerCase().endsWith('.png'));
  if (atlasFile && skelFile && pngFiles.length > 0) {
    return { dir: dirPath, atlasFile, skelFile, pngFiles };
  }
  for (const name of entries) {
    const sub = join(dirPath, name);
    try {
      if (statSync(sub).isDirectory()) {
        const hit = findSpineTriple(sub, depth + 1);
        if (hit) return hit;
      }
    } catch {
      // Skip unreadable subdirectory
    }
  }
  return null;
}

export function importCustomSpineFolder(rawFolderPath, customName = '') {
  const folder = resolve(String(rawFolderPath || '').trim());
  if (!folder || !existsSync(folder)) {
    return { ok: false, error: 'Folder does not exist' };
  }
  const found = findSpineTriple(folder, 0);
  if (!found) {
    return {
      ok: false,
      error: 'No valid Spine 3.8 model found (.atlas + .skel/.json + .png)',
    };
  }
  const rawName = String(customName || basename(found.dir) || basename(folder)).trim();
  const cleanName = rawName.replace(/[_-]+/g, ' ').trim() || 'Custom Spine';
  const slug = safeArkKey(rawName.toLowerCase()).replace(/^_+|_+$/g, '') || `model_${Date.now()}`;
  const arkKey = `custom_${slug}`;
  const skey = safeArkKey(arkKey);
  const destDir = join(ARK_CACHE_DIR, skey);
  mkdirSync(destDir, { recursive: true });

  const allFiles = [found.atlasFile, found.skelFile, ...found.pngFiles];
  for (const fname of allFiles) {
    copyFileSync(join(found.dir, fname), join(destDir, fname));
  }

  const list = readJsonSafe(ARK_CUSTOM_PATH, []);
  const next = Array.isArray(list) ? list.filter((x) => x && x.arkKey !== arkKey) : [];
  next.unshift({
    arkKey,
    name: cleanName,
    atlasFile: found.atlasFile,
    skelFile: found.skelFile,
    pngFiles: found.pngFiles,
    importedAt: Date.now(),
  });
  writeJsonAtomic(ARK_CUSTOM_PATH, next);
  return { ok: true, arkKey, petId: `ark:${arkKey}`, name: cleanName };
}

export function toPublicArkGroup(group, lang = 'vi') {
  const displayName = group.names?.[lang] || group.nameEn || group.nameZh;
  const isBoss = group.arkType === 'boss';
  return {
    groupId: group.groupId,
    arkType: group.arkType,
    series: group.series,
    nameEn: group.nameEn,
    nameVi: group.nameVi,
    nameZh: group.nameZh,
    names: group.names || { en: group.nameEn, vi: group.nameVi || group.nameEn, zh: group.nameZh },
    displayName,
    rarity: group.rarity,
    defaultId: group.defaultId,
    avatarUrl: group.avatarUrl || '',
    variants: group.variants.map((v, idx) => {
      const skinLabels = isBoss && group.variants.length > 1
        ? { en: `Form ${idx + 1}`, vi: `Dạng ${idx + 1}`, zh: `形态 ${idx + 1}` }
        : v.skinLabels || { en: v.skinLabel, vi: v.skinLabel, zh: v.skinGroupName || v.skinLabel };
      return {
        id: v.id,
        arkKey: v.arkKey,
        safeKey: v.safeKey,
        skinLabel: skinLabels[lang] || skinLabels.en,
        skinLabels,
        isDefault: v.isDefault,
        hasThumb: Boolean(getArkThumbPath(v)),
        thumbUrl: `/api/ark/thumb?key=${encodeURIComponent(v.arkKey)}`,
        spineBaseUrl: v.spineBaseUrl,
        atlasFile: v.atlasFile,
        skelFile: v.skelFile,
        pngFiles: v.pngFiles,
        baked: existsSync(join(v.bakedDir, 'idle.webp')),
      };
    }),
  };
}

export function toPublicArkPet(pet, lang = 'vi') {
  if (!pet) return null;
  const baseName = pet.names?.[lang] || pet.nameEn || pet.nameZh;
  const locSkin = pet.skinLabels?.[lang] || pet.skinLabel || '';
  const displayName = pet.isDefault || !locSkin || pet.arkType === 'boss' ? baseName : `${baseName} · ${locSkin}`;
  const baked = existsSync(join(pet.bakedDir, 'idle.webp'));
  const names = {
    en: pet.isDefault || !pet.skinLabels?.en || pet.arkType === 'boss' ? pet.nameEn : `${pet.nameEn} · ${pet.skinLabels.en}`,
    vi: pet.isDefault || !pet.skinLabels?.vi || pet.arkType === 'boss' ? (pet.nameVi || pet.nameEn) : `${pet.nameVi || pet.nameEn} · ${pet.skinLabels.vi}`,
    zh: pet.isDefault || !pet.skinLabels?.zh || pet.arkType === 'boss' ? pet.nameZh : `${pet.nameZh} · ${pet.skinLabels.zh}`,
  };
  return {
    id: pet.id,
    slug: pet.slug,
    arkKey: pet.arkKey,
    safeKey: pet.safeKey,
    kind: 'spine',
    arkType: pet.arkType,
    series: pet.series,
    nameEn: pet.nameEn,
    displayName,
    names,
    rarity: pet.rarity,
    skinLabel: locSkin,
    skinLabels: pet.skinLabels,
    isDefault: pet.isDefault,
    spineBaseUrl: pet.spineBaseUrl,
    atlasFile: pet.atlasFile,
    skelFile: pet.skelFile,
    pngFiles: pet.pngFiles,
    bakedClipBaseUrl: baked ? `/api/ark/baked?key=${encodeURIComponent(pet.safeKey)}&file=` : '',
    avatarUrl: getArkThumbPath(pet) ? `/api/ark/thumb?key=${encodeURIComponent(pet.arkKey)}` : '',
    baked,
    featured: pet.featured,
  };
}
