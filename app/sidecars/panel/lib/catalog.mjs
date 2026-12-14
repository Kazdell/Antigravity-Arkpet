import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { extname, join } from 'node:path';
import { inferSeries, localizePetNames, normalizeLang } from './i18n.mjs';
import { PLUGIN_ROOT, readJsonSafe } from './paths.mjs';

const EXCLUDED_SLUGS = new Set(
  (readJsonSafe(join(PLUGIN_ROOT, 'i18n', 'excluded-pets.json'), {})?.excludedSlugs || []).map((s) =>
    String(s).toLowerCase()
  )
);

const FEATURED_SLUGS = [
  'gemini-chan',
  'frieren',
  'bocchi',
  'zero-two',
  'miyabi',
  'feibi',
  'phoebe',
  'zani',
  'vertin',
  'sonetto',
  'regulus-star-antimony',
  'reimu',
  'miku',
  'asuka',
  'diana',
  'chud-codex',
  'doraemon',
];

function loadGeminiChanPet(geminiChanDir) {
  if (!geminiChanDir) return null;
  const videosDir = join(geminiChanDir, 'videos');
  if (!existsSync(join(videosDir, 'idle.webm'))) return null;

  const videoFiles = {};
  const clips = {};
  try {
    for (const entry of readdirSync(videosDir, { withFileTypes: true })) {
      if (!entry.isFile() || !entry.name.toLowerCase().endsWith('.webm')) continue;
      const clipName = entry.name.slice(0, -5);
      const url = `/assets/gemini-chan/videos/${entry.name}`;
      videoFiles[url] = join(videosDir, entry.name);
      clips[clipName] = url;
    }
  } catch {
    return null;
  }

  const avatarPath = join(geminiChanDir, 'avatar.png');
  const avatarUrl = existsSync(avatarPath) ? '/assets/gemini-chan/avatar.png' : '';
  const desktopWebpDir = join(geminiChanDir, 'desktop-webp');
  const names = localizePetNames('gemini-chan', 'Gemini-chan', 'Gemini-chan');

  return {
    id: 'gemini-chan',
    slug: 'gemini-chan',
    kind: 'webm',
    nameEn: names.en,
    displayName: names.vi,
    names,
    series: inferSeries('gemini-chan', ''),
    description: '29 VP9 WebM animations with rich agent & quota reactions',
    spritePath: avatarPath,
    spriteExt: '.png',
    spriteUrl: avatarUrl,
    avatarPath,
    avatarUrl,
    desktopWebpDir: existsSync(desktopWebpDir) ? desktopWebpDir : '',
    clips,
    videoFiles,
    featured: true,
    featuredRank: 0,
  };
}

function humanizeSlug(slug) {
  return String(slug || '')
    .split('-')
    .filter(Boolean)
    .map((part) => part.charAt(0).toUpperCase() + part.slice(1))
    .join(' ');
}

export function loadPetCatalog(petsDir, geminiChanDir = '') {
  const items = [];
  const byId = new Map();

  const geminiPet = loadGeminiChanPet(geminiChanDir);
  if (geminiPet) {
    items.push(geminiPet);
    byId.set(geminiPet.id, geminiPet);
  }

  if (!petsDir || !existsSync(petsDir)) {
    return { items, byId, petsDir };
  }

  let entries = [];
  try {
    entries = readdirSync(petsDir, { withFileTypes: true });
  } catch {
    return { items, byId, petsDir };
  }

  for (const entry of entries) {
    if (!entry.isDirectory()) continue;
    const id = entry.name;
    const slug = id.split('--')[0].toLowerCase();
    if (EXCLUDED_SLUGS.has(slug)) continue;
    const dir = join(petsDir, id);
    const metaPath = join(dir, 'pet.json');
    let meta = {};
    if (existsSync(metaPath)) {
      try {
        meta = JSON.parse(readFileSync(metaPath, 'utf8'));
      } catch {
        meta = {};
      }
    }

    const spriteRel = String(meta.spritesheetPath || 'spritesheet.webp');
    let spritePath = join(dir, spriteRel);
    if (!existsSync(spritePath)) {
      const alt = ['spritesheet.webp', 'spritesheet.png']
        .map((f) => join(dir, f))
        .find((p) => existsSync(p));
      if (!alt) continue;
      spritePath = alt;
    }

    const fallbackEn = humanizeSlug(slug);
    const rawDisplayName = String(meta.displayName || fallbackEn);
    const names = localizePetNames(slug, fallbackEn, rawDisplayName);
    const rawDesc = String(meta.description || '');
    const series = inferSeries(slug, rawDesc);
    const featuredIdx = FEATURED_SLUGS.indexOf(slug);
    const ext = extname(spritePath).toLowerCase() || '.webp';

    const pet = {
      id,
      slug,
      kind: 'spritesheet',
      nameEn: names.en,
      displayName: names.vi,
      names,
      series,
      description: rawDesc,
      spritePath,
      spriteExt: ext,
      spriteUrl: `/assets/pets/${id}/sprite${ext}`,
      featured: featuredIdx >= 0,
      featuredRank: featuredIdx >= 0 ? featuredIdx : 9999,
    };

    items.push(pet);
    byId.set(id, pet);
  }

  items.sort((a, b) => {
    if (a.featuredRank !== b.featuredRank) return a.featuredRank - b.featuredRank;
    return a.nameEn.localeCompare(b.nameEn);
  });

  return { items, byId, petsDir };
}

export function getPetLocalizedName(pet, lang = 'vi') {
  if (!pet) return 'Pet';
  const lc = normalizeLang(lang);
  return pet.names?.[lc] || pet.names?.en || pet.displayName || pet.nameEn || 'Pet';
}

export function toPublicPet(pet, lang = 'vi') {
  if (!pet) return null;
  return {
    id: pet.id,
    slug: pet.slug,
    kind: pet.kind || 'spritesheet',
    nameEn: pet.nameEn,
    displayName: getPetLocalizedName(pet, lang),
    names: pet.names || { en: pet.nameEn, vi: pet.displayName, zh: pet.displayName },
    series: pet.series || 'original',
    description: pet.description,
    spriteUrl: pet.spriteUrl,
    avatarUrl: pet.avatarUrl || '',
    clips: pet.kind === 'webm' ? pet.clips : undefined,
    featured: pet.featured,
  };
}
