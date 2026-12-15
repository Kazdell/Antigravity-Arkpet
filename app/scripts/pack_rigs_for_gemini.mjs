#!/usr/bin/env node
/**
 * Repomix-style Spine 3.8 Rig Packer for Gemini Chatbox.
 * Extracts compact bone hierarchies, world positions, parent coordinate axes,
 * IK constraints, and Transform constraints from Arknights .skel binaries,
 * bundles them with schema + Amiya gold reference examples + lore-driven
 * personality pose instructions into ONE clean Markdown file ready to upload
 * to Gemini Chatbox (0 Antigravity tokens for bulk pose authoring).
 *
 * Usage:
 *   node pack_rigs_for_gemini.mjs --keys 010_chen,103_angel,... --out pack.md
 *   node pack_rigs_for_gemini.mjs --cached --limit 10 --out pack.md
 *   node pack_rigs_for_gemini.mjs --rarity 6 --fetch --limit 30 --out pack_6star.md
 */

import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import vm from 'node:vm';
import { fileURLToPath } from 'node:url';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const PLUGIN_ROOT = path.resolve(__dirname, '..');
const DESKTOP_PET_ROOT = path.resolve(PLUGIN_ROOT, '..');
const RIG_DATA_ROOT = path.join(DESKTOP_PET_ROOT, 'rig-data');
const SPINE_JS_PATH = fs.existsSync(path.join(RIG_DATA_ROOT, 'spine', 'spine-webgl.js'))
  ? path.join(RIG_DATA_ROOT, 'spine', 'spine-webgl.js')
  : path.join(PLUGIN_ROOT, 'assets', 'spine', 'spine-webgl.js');
const CUSTOM_POSES_PATH = fs.existsSync(path.join(RIG_DATA_ROOT, 'spine', 'custom_poses.json'))
  ? path.join(RIG_DATA_ROOT, 'spine', 'custom_poses.json')
  : path.join(PLUGIN_ROOT, 'assets', 'spine', 'custom_poses.json');
const ARK_DIR = fs.existsSync(path.join(RIG_DATA_ROOT, 'ark-models'))
  ? path.join(RIG_DATA_ROOT, 'ark-models')
  : path.join(os.homedir(), '.gemini', 'antigravity-pet-monitor', 'ark-models');
const INDEX_PATH = path.join(ARK_DIR, 'models_data.json');
const I18N_EN_PATH = path.join(ARK_DIR, 'ark_i18n_en.json');
const CACHE_DIR = path.join(ARK_DIR, 'cache');
const DEFAULT_PACK_DIR = fs.existsSync(RIG_DATA_ROOT)
  ? path.join(RIG_DATA_ROOT, 'spine', 'gemini_rig_packs')
  : path.join(os.homedir(), '.gemini', 'antigravity-pet-monitor');
const RAW_BASE = 'https://raw.githubusercontent.com/isHarryh/Ark-Models/main';

function safeKey(key) {
  return String(key || '').replace(/[^a-zA-Z0-9._-]+/g, '_');
}

function loadSpineRuntime() {
  const code = fs.readFileSync(SPINE_JS_PATH, 'utf8');
  const ctx = {
    console,
    Math,
    Float32Array,
    Uint8Array,
    Int32Array,
    Int16Array,
    Uint16Array,
    DataView,
    ArrayBuffer,
    TextDecoder,
    window: {},
    self: {},
  };
  ctx.window = ctx;
  ctx.self = ctx;
  vm.createContext(ctx);
  vm.runInContext(code, ctx);
  return ctx.spine;
}

function parseSkeletonRig(spine, atlasText, skelBytes, isJson) {
  const stubTex = {
    getImage: () => ({ width: 1024, height: 1024 }),
    setFilters: () => {},
    setWraps: () => {},
    dispose: () => {},
  };
  const atlas = new spine.TextureAtlas(atlasText, () => stubTex);
  const origFindRegion = atlas.findRegion.bind(atlas);
  atlas.findRegion = (name) => origFindRegion(name) || (name && origFindRegion(name.trim())) || atlas.regions[0];
  const atlasLoader = new spine.AtlasAttachmentLoader(atlas);
  const loader = isJson
    ? new spine.SkeletonJson(atlasLoader)
    : new spine.SkeletonBinary(atlasLoader);
  const payload = isJson ? skelBytes.toString('utf8') : new Uint8Array(skelBytes);
  const skeletonData = loader.readSkeletonData(payload);
  const skeleton = new spine.Skeleton(skeletonData);
  skeleton.setToSetupPose();
  skeleton.updateWorldTransform();

  const rawAnimNames = skeletonData.animations.map((a) => a.name);
  const animations = skeletonData.animations.map((a) => `${a.name}(${a.duration.toFixed(2)}s)`);
  const recommendedBaseAnim =
    rawAnimNames.find((n) => /^relax$/i.test(n)) ||
    rawAnimNames.find((n) => /^idle$/i.test(n)) ||
    rawAnimNames.find((n) => /idle/i.test(n)) ||
    rawAnimNames.find((n) => /^default$/i.test(n)) ||
    rawAnimNames.find((n) => /stand/i.test(n)) ||
    rawAnimNames[0] ||
    'Relax';

  // Compute world rotation of each bone's parent so LLM knows exact dx/dy directions
  const boneWorldRot = (b) => {
    if (!b) return 0;
    const rad = Math.atan2(b.c, b.a);
    let deg = (rad * 180) / Math.PI;
    while (deg > 180) deg -= 360;
    while (deg <= -180) deg += 360;
    return Math.round(deg);
  };

  const describeAxis = (parentDeg) => {
    const norm = ((parentDeg % 360) + 360) % 360;
    if (norm >= 70 && norm <= 110) return '+dx=UP, +dy=LEFT';
    if (norm >= 250 && norm <= 290) return '+dx=DOWN, +dy=RIGHT';
    if (norm >= 160 && norm <= 200) return '+dx=LEFT, +dy=DOWN';
    if (norm <= 20 || norm >= 340) return '+dx=RIGHT, +dy=UP';
    return `parentRot=${parentDeg}deg`;
  };

  const bones = [];
  let hipAxis = 'unknown';
  let rootFrontRot = 0;

  for (const b of skeleton.bones) {
    const name = b.data.name;
    const parentName = b.parent ? b.parent.data.name : null;
    const pRot = b.parent ? boneWorldRot(b.parent) : 0;
    const wx = Math.round(b.worldX);
    const wy = Math.round(b.worldY);
    const rot = Math.round(b.data.rotation);
    const len = Math.round(b.data.length);

    if (/^(front|bone)$/i.test(name)) {
      rootFrontRot = boneWorldRot(b);
    }
    if (/hip|body|waist/i.test(name) && hipAxis === 'unknown') {
      hipAxis = `${name}: ${describeAxis(pRot)} (parent=${parentName || 'none'}, parentWorldRot=${pRot}deg)`;
    }

    bones.push({
      name,
      parent: parentName || '-',
      rot,
      pRot,
      len,
      wx,
      wy,
    });
  }

  // Filter out pure Back-facing bones (B_*) when Front-facing bones (F_*) exist,
  // because Desktop Pet always renders the Front-facing Relax pose.
  const hasFrontPrefix = bones.some((b) => /^F_/i.test(b.name));
  const filteredBones = hasFrontPrefix
    ? bones.filter((b) => !/^B_/i.test(b.name) && !/^Back$/i.test(b.name))
    : bones;

  const iks = skeleton.ikConstraints.map((ik) => ({
    name: ik.data.name,
    bones: ik.bones.map((b) => b.data.name),
    target: ik.target ? ik.target.data.name : '',
    targetAxis: ik.target && ik.target.parent ? describeAxis(boneWorldRot(ik.target.parent)) : '+dx=RIGHT, +dy=UP',
    mix: Number(ik.mix.toFixed(2)),
  })).filter((ik) => !hasFrontPrefix || !/^B_/i.test(ik.name));

  const transforms = skeleton.transformConstraints.map((tc) => ({
    name: tc.data.name,
    bones: tc.bones.map((b) => b.data.name),
    target: tc.target ? tc.target.data.name : '',
    rotMix: Number(tc.rotateMix.toFixed(2)),
    trMix: Number(tc.translateMix.toFixed(2)),
  })).filter((tc) => !hasFrontPrefix || !/^B_/i.test(tc.name));

  return {
    animations,
    recommendedBaseAnim,
    rootFrontRot,
    hipAxis,
    totalBones: bones.length,
    bones: filteredBones,
    iks,
    transforms,
  };
}

async function fetchModelMetaFiles(idx, key) {
  const entry = (idx.data || {})[key];
  if (!entry) throw new Error(`Unknown key in models_data.json: ${key}`);
  const folder = (idx.storageDirectory || {})[entry.type] || 'models';
  const outDir = path.join(CACHE_DIR, safeKey(key));
  fs.mkdirSync(outDir, { recursive: true });

  const assetList = entry.assetList || {};
  let atlasName = '';
  let skelName = '';
  for (const [ext, val] of Object.entries(assetList)) {
    const items = Array.isArray(val) ? val : [val];
    for (const fname of items) {
      if (!fname) continue;
      if (ext === '.atlas' && !atlasName) atlasName = fname;
      if ((ext === '.skel' || ext === '.json') && !skelName) skelName = fname;
    }
  }
  if (!atlasName || !skelName) throw new Error(`Missing .atlas/.skel in index for ${key}`);

  for (const fname of [atlasName, skelName]) {
    const dest = path.join(outDir, fname);
    if (fs.existsSync(dest) && fs.statSync(dest).size > 0) continue;
    const rel = `${folder}/${key}/${fname}`;
    const url = `${RAW_BASE}/${rel.split('/').map(encodeURIComponent).join('/')}`;
    const res = await fetch(url, { headers: { 'User-Agent': 'antigravity-pet-monitor' } });
    if (!res.ok) throw new Error(`HTTP ${res.status} fetching ${url}`);
    const buf = Buffer.from(await res.arrayBuffer());
    fs.writeFileSync(dest, buf);
  }
  return { dir: outDir, atlasName, skelName };
}

function findCachedFiles(key) {
  const dir = path.join(CACHE_DIR, safeKey(key));
  if (!fs.existsSync(dir)) return null;
  const files = fs.readdirSync(dir);
  const atlasName = files.find((f) => f.toLowerCase().endsWith('.atlas'));
  const skelName =
    files.find((f) => f.toLowerCase().endsWith('.skel')) ||
    files.find((f) => f.toLowerCase().endsWith('.json') && f.toLowerCase() !== 'meta.json') ||
    files.find((f) => !/\.(atlas|png|json|skel|txt|md)$/i.test(f));
  if (!atlasName || !skelName) return null;
  return { dir, atlasName, skelName };
}

function classifySkinTheme(skinGroupId, skinLabel) {
  const s = `${skinGroupId || ''} ${skinLabel || ''}`.toLowerCase();
  if (!skinGroupId || skinGroupId === 'DEFAULT') return 'Default Operator Outfit (lore baseline)';
  if (/summer|coral|beach|swim/.test(s)) return 'Swimwear / Coral Coast (carefree, breezy, beach/splash energy — lighter, playful, NO heavy armor stiffness)';
  if (/epoque|ambience|symphony|ball|party|gown|dress|ceremon|wedding|witch/.test(s)) return 'Formal / Evening Gown / Stage Dress (graceful, poised, flowing skirt/dress billow, elegant hands — NEVER goofy flailing)';
  if (/boc|bloodline|combat|iteration/.test(s)) return 'Bloodline of Combat (battle-hardened, dramatic, resolute, cape/coat sweeping sharply)';
  if (/winter|icefield|snow|christmas/.test(s)) return 'Winter / Cozy Outfit (bundled, warm, slightly snug/tucked, scarf/hood trailing)';
  if (/whirlwind|0011|stride|marthe|sport|street|vitafield|cambrian/.test(s)) return 'Casual / Streetwear / Sporty (relaxed swagger, agile, confident everyday motion)';
  return `Special Skin (${skinLabel || skinGroupId}) — adapt pose to outfit silhouette & props`;
}

function buildCompactModelBlock(key, meta, rig, indexNum) {
  const lines = [];
  const title = `${meta.enName}${meta.skinLabel && meta.skinLabel !== 'Default' ? ` (${meta.skinLabel})` : ' (Default)'}`;
  lines.push(`### ${indexNum}. \`${key}\` — ${title} [${meta.rarity || meta.type}]`);
  lines.push(`- **Outfit / Skin Theme**: ${classifySkinTheme(meta.skinGroupId, meta.skinLabel)}`);
  lines.push(`- **Recommended baseAnim**: \`${rig.recommendedBaseAnim}\` (Animations: ${rig.animations.slice(0, 12).join(', ')})`);
  lines.push(`- **Coord Axis**: rootFrontRot=${rig.rootFrontRot}deg | ${rig.hipAxis}`);
  if (rig.iks.length) {
    lines.push(
      `- **IK Constraints** (move target bone, not thighs): ` +
        rig.iks.map((ik) => `${ik.name}[target=${ik.target} (${ik.targetAxis}), bones=${ik.bones.join('>')}]`).join(' ; ')
    );
  }
  if (rig.transforms.length) {
    lines.push(
      `- **Transform Constraints**: ` +
        rig.transforms
          .map((tc) => `${tc.name}[target=${tc.target}, bones=${tc.bones.join(',')}, rot=${tc.rotMix}, tr=${tc.trMix}]`)
          .join(' ; ')
    );
  }
  lines.push(`- **Front Bones (${rig.bones.length})** \`name(parent)@wx,wy[rot/pRot]\`:`);
  const boneTokens = rig.bones.map((b) => `${b.name}(${b.parent})@${b.wx},${b.wy}[${b.rot}/${b.pRot}]`);
  // Wrap ~6 bones per line for clean readability & minimal token waste
  for (let i = 0; i < boneTokens.length; i += 6) {
    lines.push(`  ${boneTokens.slice(i, i + 6).join(' | ')}`);
  }
  return lines.join('\n');
}

function formatCompactProfileJson(obj) {
  // Keep each bone/constraint entry on 1 crisp line so gold examples stay compact (~6 KB instead of 60 KB)
  return JSON.stringify(obj, null, 2)
    .replace(/\[\n\s+(-?\d+(?:\.\d+)?),\n\s+(-?\d+(?:\.\d+)?),\n\s+(-?\d+(?:\.\d+)?)\n\s+\]/g, '[$1, $2, $3]')
    .replace(/\{\n\s+("(?:mode|dx|dy|drot|sx|sy|setSx|setSy|oscX|oscY|oscRot|rot|tr)":[\s\S]*?)\n\s+\}/g, (m) => {
      if (m.includes('"bones"') || m.includes('"clips"')) return m;
      return '{ ' + m.slice(1, -1).replace(/\s*\n\s*/g, ' ').trim() + ' }';
    });
}

function loadGoldExamples() {
  const raw = JSON.parse(fs.readFileSync(CUSTOM_POSES_PATH, 'utf8'));
  const p = raw.profiles || {};
  const picked = {};
  for (const k of ['002_amiya', '1001_amiya2_sale#16', '1037_amiya3']) {
    if (p[k]) picked[k] = p[k];
  }
  return formatCompactProfileJson({ profiles: picked });
}

function parseArgs(argv) {
  const opts = {
    keys: [],
    cached: false,
    rarity: null,
    limit: 10,
    offset: 0,
    fetch: false,
    includeExisting: false,
    includeSkins: false,
    out: '',
    splitDir: '',
    batchSize: 12,
    startBatch: 2,
    prefix: 'gemini_rig_pack',
  };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === '--keys' && argv[i + 1]) {
      opts.keys = argv[++i].split(',').map((s) => s.trim()).filter(Boolean);
    } else if (a === '--cached') {
      opts.cached = true;
    } else if (a === '--rarity' && argv[i + 1]) {
      opts.rarity = Number(argv[++i]);
    } else if (a === '--limit' && argv[i + 1]) {
      opts.limit = Number(argv[++i]);
    } else if (a === '--offset' && argv[i + 1]) {
      opts.offset = Number(argv[++i]);
    } else if (a === '--fetch') {
      opts.fetch = true;
    } else if (a === '--include-existing') {
      opts.includeExisting = true;
    } else if (a === '--include-skins') {
      opts.includeSkins = true;
    } else if (a === '--out' && argv[i + 1]) {
      opts.out = argv[++i];
    } else if (a === '--split-dir' && argv[i + 1]) {
      opts.splitDir = argv[++i];
    } else if (a === '--batch-size' && argv[i + 1]) {
      opts.batchSize = Math.max(1, Number(argv[++i]) || 12);
    } else if (a === '--start-batch' && argv[i + 1]) {
      opts.startBatch = Math.max(1, Number(argv[++i]) || 1);
    } else if (a === '--prefix' && argv[i + 1]) {
      opts.prefix = argv[++i];
    }
  }
  return opts;
}

function renderPackDocument(blocks, goldExamples) {
  return `# Arknights Spine 3.8 Custom Pose Pack (for Gemini)

## Your Role & Goal
You are an expert 2D Spine 3.8 technical animator & Arknights lore specialist.
Design **distinct, personality-driven** \`grab\` (picked up by collar/scruff with mouse) and \`fall\` (mid-air descent when released) procedural animations for each character listed below.

## CRITICAL PERSONALITY & SKIN-OUTFIT DIVERSITY RULE
- **NEVER copy-paste the same pose across different characters OR across different skins of the same character!**
- **DO NOT use \`"extends"\`** to clone poses between different skins — every skin MUST have its own independent \`grab\` and \`fall\` bone choreography!
- All skins of the same character are grouped **right next to each other** below so you can deliberately contrast them:
  - **Same character, different skin = visibly different pose!** Example: a **Swimwear / Coral Coast** skin should feel breezy, playful, carefree (like splashing/floating at the beach), whereas a **Formal / EPOQUE Gown** skin must feel graceful, delicate, poised with billowing skirt/hair, and a **Bloodline of Combat (BoC)** skin should feel dramatic, battle-hardened, and composed!
  - **Stoic / Cold / Deadly** (e.g., Ascalon, Ines, Ch'en): composed, crossed/tucked arms, annoyed glare or unbothered minimal sway in \`grab\`; controlled, cape-billowing, poised descent in \`fall\`.
  - **Energetic / Playful / Hyper** (e.g., Exusiai, Ceobe, Bagpipe): lively kicking feet, animated waving/flailing arms, bouncy ears/tail/hair, excited or startled expression.
  - **Anti-Gravity / Floaty / Caster** (e.g., Angelina): serene weightless levitation in \`fall\`, light carefree dangle in \`grab\` (adapted to Default vs BoC vs Swimsuit!).
  - **Shy / Gentle / Delicate** (e.g., Eyjafjalla): timid tucked hands, bashful head tilt, soft graceful float in \`fall\`.
  - **Bold / Cool / Streetwear** (e.g., Hoshiguma, Blaze): fearless swagger, relaxed confident swing in \`grab\`, steady heroic drop in \`fall\`.

## STRICT TECHNICAL RULES (DO NOT VIOLATE)
1. **EXACT BONE NAMES & \`baseAnim\`**: Only reference bone names, IK names, and Transform constraint names explicitly listed in that character's rig block. Always set \`baseAnim\` to that model's **Recommended baseAnim** (Operators use \`"Relax"\`; Enemy Bosses typically use \`"Idle"\`, \`"A_Idle"\`, \`"Default"\`, etc.). For non-humanoid Enemy Bosses without standard \`F_Hip\`/limbs, lift the root body bone (checking \`Coord Axis\`/\`pRot\`) and lift all ground leg/wheel IK targets cleanly.
2. **RESPECT EACH RIG'S COORDINATE AXES** (\`Coord Axis\` & \`[rot/pRot]\`):
   - In Spine 3.8, \`dx\`/\`dy\` are in the **bone's parent local space**.
   - If \`pRot = 90\` (common in older Arknights rigs like \`002_amiya\`): \`+dx\` moves **UP**, \`-dx\` moves **DOWN**, \`+dy\` moves **LEFT**, \`-dy\` moves **RIGHT**.
   - If \`pRot = 0\` (common in newer rigs like \`1001_amiya2_sale#16\`): \`+dy\` moves **UP**, \`-dy\` moves **DOWN**, \`+dx\` moves **RIGHT**, \`-dx\` moves **LEFT**.
   - Always check \`Coord Axis\` and \`pRot\` on \`Hip\`, \`IK targets\`, and \`Cloak/Skirt\` before setting \`dx\`/\`dy\`!
3. **USE IK TARGETS FOR LEGS/FEET**: If \`IK Constraints\` exist on legs/feet (e.g., \`F_L_Heel\`, \`F_L_Leg_IK\`, \`IK_F_Leg_L\`, \`F_L_foot\`), animate the **IK target bone** (\`dx\`/\`dy\`/\`oscX\`/\`oscY\`) instead of rotating thighs directly.
4. **HIDE SHADOW**: If a \`Shadow\` bone exists in the rig, ALWAYS add \`"Shadow": { "mode": "set", "sx": 0.0, "sy": 0.0 }\` in both \`grab\` and \`fall\`.
5. **NO GOOFY SQUATTING IN \`fall\`**: Never tuck/bend knees up awkwardly while falling. Keep legs graceful/trailing/staggered, straighter, or playfully floating depending on personality.
6. **NO WEAPON/PROP COVERING FACE**: Be conservative with upper-arm/forearm angles on any arm holding a weapon, shield, staff, or prop so it never clips across the face.
7. **SEAMLESS LOOPING**: Every \`oscX\`, \`oscY\`, \`oscRot\` tuple is \`[amplitude, cycles, phaseDeg]\`. \`cycles\` MUST be a positive integer (\`1\`, \`2\`, or \`3\`) so the WebP loops 100% seamlessly.
8. **SECONDARY MOTION**: Always add gentle trailing sway/billow on hair, braids, ears, tails, scarves, cloaks, coats, and skirts (\`phaseDeg\` delayed behind body sway by \`-40\` to \`-120\` deg).

## Schema Reference (supported fields per clip)
\`\`\`json
{
  "profiles": {
    "<exact_profile_key>": {
      "label": "Operator Name (Skin)",
      "personality": "Brief 1-line pose concept for grab & fall",
      "clips": {
        "grab": {
          "baseAnim": "Relax",
          "baseTimeStart": 0.35,
          "baseTimeSpeed": 0.2,
          "duration": 1.5,
          "fps": 28,
          "ikMix": { "<optional_ik_name>": 1.0 },
          "transformMix": { "<optional_tr_name>": { "rot": 1.0, "tr": 1.0 } },
          "bones": {
            "<exact_bone_name>": {
              "mode": "add_or_set (omit for add)",
              "dx": 0.0, "dy": 0.0, "drot": 0.0,
              "sx": 0.0, "sy": 0.0, "setSx": 1.0, "setSy": 1.0,
              "oscX": [amp, intCycles, phaseDeg],
              "oscY": [amp, intCycles, phaseDeg],
              "oscRot": [amp, intCycles, phaseDeg]
            }
          }
        },
        "fall": { "...same structure..." }
      }
    }
  }
}
\`\`\`

## Gold Reference Examples (Verified Visually in Spine 3.8)
Notice how \`002_amiya\` (\`pRot=90\`) uses \`dx\` for vertical lift on \`F_Hip\`, while \`1001_amiya2_sale#16\` & \`1037_amiya3\` (\`pRot=0\`) use \`dy\` for vertical lift:

\`\`\`json
${goldExamples}
\`\`\`

## Output Format Instructions
- When I ask you to generate a batch (e.g., "Xuất batch 1: nhân vật 1–5" or "Xuất tất cả 10 nhân vật"), output **ONE clean \`\`\`json ... \`\`\` code block** containing \`{ "profiles": { ... } }\` with NO trailing commas and NO comments inside the JSON.
- Keep it well-crafted: 12–28 carefully chosen bones per clip is ideal.

---

## Target Characters (${blocks.length} Models)

${blocks.join('\n\n')}
`;
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  const idx = fs.existsSync(INDEX_PATH) ? JSON.parse(fs.readFileSync(INDEX_PATH, 'utf8')) : { data: {} };
  const i18n = fs.existsSync(I18N_EN_PATH) ? JSON.parse(fs.readFileSync(I18N_EN_PATH, 'utf8')) : {};
  const existingPoses = fs.existsSync(CUSTOM_POSES_PATH)
    ? Object.keys((JSON.parse(fs.readFileSync(CUSTOM_POSES_PATH, 'utf8')).profiles) || {})
    : [];
  const existingSet = new Set(existingPoses);

  let targetKeys = [...opts.keys];

  if (!targetKeys.length && opts.cached) {
    const dirs = fs.existsSync(CACHE_DIR) ? fs.readdirSync(CACHE_DIR).sort((a, b) => a.localeCompare(b)) : [];
    const safeToReal = new Map();
    for (const realKey of Object.keys(idx.data || {})) {
      safeToReal.set(safeKey(realKey), realKey);
    }
    const existingSafeSet = new Set(existingPoses.map((k) => safeKey(k)));
    const rarityTag = opts.rarity ? `Rarity_${opts.rarity}` : '';
    for (const d of dirs) {
      const realKey = safeToReal.get(d) || d;
      if (!opts.includeExisting && (existingSet.has(realKey) || existingSet.has(d) || existingSafeSet.has(safeKey(realKey)))) continue;
      if (rarityTag) {
        const entry = (idx.data || {})[realKey];
        if (!entry || entry.type !== 'Operator' || !(entry.sortTags || []).includes(rarityTag)) continue;
      }
      if (findCachedFiles(realKey)) targetKeys.push(realKey);
    }
  } else if (!targetKeys.length && opts.rarity) {
    const tag = `Rarity_${opts.rarity}`;
    for (const [k, v] of Object.entries(idx.data || {})) {
      if (v.type !== 'Operator') continue;
      if (!opts.includeSkins && v.skinGroupId !== 'DEFAULT') continue;
      if (!(v.sortTags || []).includes(tag)) continue;
      if (!opts.includeExisting && existingSet.has(k)) continue;
      targetKeys.push(k);
    }
  }

  // Group candidate keys by operator family BEFORE applying --offset/--limit so a character's skins stay together
  if (targetKeys.length > 1) {
    const getBase = (k) => {
      const e = (idx.data || {})[k] || {};
      const en = (i18n.chars && i18n.chars[k]) || e.appellation || e.name || k;
      return String(en).split(/\s+the\s+/i)[0].trim().toLowerCase();
    };
    const groupedKeys = new Map();
    for (const k of targetKeys) {
      const bg = getBase(k);
      if (!groupedKeys.has(bg)) groupedKeys.set(bg, []);
      groupedKeys.get(bg).push(k);
    }
    const groupedOrdered = [];
    for (const list of groupedKeys.values()) {
      list.sort((a, b) => {
        const ad = ((idx.data || {})[a]?.skinGroupId || 'DEFAULT') === 'DEFAULT' ? 0 : 1;
        const bd = ((idx.data || {})[b]?.skinGroupId || 'DEFAULT') === 'DEFAULT' ? 0 : 1;
        return ad !== bd ? ad - bd : a.localeCompare(b);
      });
      groupedOrdered.push(...list);
    }
    const start = Math.max(0, opts.offset || 0);
    targetKeys = opts.limit > 0 ? groupedOrdered.slice(start, start + opts.limit) : groupedOrdered.slice(start);
  }
  if (!targetKeys.length) {
    console.error('No target models selected. Use --keys, --cached, or --rarity <N>.');
    process.exit(1);
  }

  const spine = loadSpineRuntime();
  const rawRecords = [];
  const skipped = [];

  for (const key of targetKeys) {
    let files = findCachedFiles(key);
    if (!files && opts.fetch) {
      try {
        files = await fetchModelMetaFiles(idx, key);
      } catch (err) {
        skipped.push(`${key}: ${err.message}`);
        continue;
      }
    }
    if (!files) {
      skipped.push(`${key}: not cached (pass --fetch to download .skel/.atlas)`);
      continue;
    }

    try {
      const atlasText = fs.readFileSync(path.join(files.dir, files.atlasName), 'utf8');
      const skelBytes = fs.readFileSync(path.join(files.dir, files.skelName));
      const isJson =
        files.skelName.toLowerCase().endsWith('.json') ||
        skelBytes.toString('utf8', 0, 32).trimStart().startsWith('{');
      const rig = parseSkeletonRig(spine, atlasText, skelBytes, isJson);

      const entry = (idx.data || {})[key] || {};
      const enName = (i18n.chars && i18n.chars[key]) || entry.appellation || entry.name || key;
      const skinGroupId = entry.skinGroupId || 'DEFAULT';
      const skinLabel =
        skinGroupId === 'DEFAULT'
          ? 'Default'
          : (i18n.skins && i18n.skins[skinGroupId]) || entry.skinGroupName || skinGroupId || '';
      const rarityTag = (entry.sortTags || []).find((t) => /^Rarity_\d$/.test(t));
      const rarity = rarityTag ? `${rarityTag.replace('Rarity_', '')}★` : entry.type || 'Model';
      // Base character group key: collapse same operator + skins together (keep Alter/base family adjacent via enName)
      const baseGroup = String(enName).split(/\s+the\s+/i)[0].trim().toLowerCase();

      rawRecords.push({
        key,
        enName,
        baseGroup,
        skinGroupId,
        skinLabel,
        rarity,
        type: entry.type,
        rig,
      });
    } catch (err) {
      skipped.push(`${key}: parse error (${err.message})`);
    }
  }

  // Group all skins of the same character adjacent to each other (Default first, then skins sorted)
  const groupOrder = [];
  const grouped = new Map();
  for (const rec of rawRecords) {
    if (!grouped.has(rec.baseGroup)) {
      grouped.set(rec.baseGroup, []);
      groupOrder.push(rec.baseGroup);
    }
    grouped.get(rec.baseGroup).push(rec);
  }
  const orderedRecords = [];
  for (const gKey of groupOrder) {
    const list = grouped.get(gKey);
    list.sort((a, b) => {
      const aDef = a.skinGroupId === 'DEFAULT' ? 0 : 1;
      const bDef = b.skinGroupId === 'DEFAULT' ? 0 : 1;
      if (aDef !== bDef) return aDef - bDef;
      return a.key.localeCompare(b.key);
    });
    for (const item of list) {
      orderedRecords.push({ ...item, groupSize: list.length });
    }
  }

  const blocks = [];
  const blockRecords = [];
  const includedKeys = [];
  let prevGroup = '';
  for (const rec of orderedRecords) {
    const label = `${rec.key} (${rec.enName} - ${rec.skinLabel})`;
    includedKeys.push(label);
    const block = buildCompactModelBlock(
      rec.key,
      { enName: rec.enName, skinLabel: rec.skinLabel, skinGroupId: rec.skinGroupId, rarity: rec.rarity, type: rec.type },
      rec.rig,
      blocks.length + 1
    );
    if (rec.groupSize > 1 && rec.baseGroup !== prevGroup) {
      const banner = `> **[MULTI-SKIN GROUP: ${rec.enName} — ${rec.groupSize} outfits below]** Design visibly contrasting \`grab\` and \`fall\` poses for each outfit (DO NOT reuse or \`extends\` the same pose across skins!).\n\n`;
      blocks.push(banner + block);
      blockRecords.push({ ...rec, label, text: banner + block });
    } else {
      blocks.push(block);
      blockRecords.push({ ...rec, label, text: block });
    }
    prevGroup = rec.baseGroup;
  }

  const goldExamples = loadGoldExamples();

  if (opts.splitDir) {
    const outDir = path.resolve(opts.splitDir);
    fs.mkdirSync(outDir, { recursive: true });
    // Group blockRecords by family so multi-skin groups stay together inside one batch file
    const families = [];
    let curFam = [];
    let curBase = null;
    for (const r of blockRecords) {
      if (r.baseGroup !== curBase && curFam.length) {
        families.push(curFam);
        curFam = [];
      }
      curFam.push(r);
      curBase = r.baseGroup;
    }
    if (curFam.length) families.push(curFam);

    const batches = [];
    let curBatch = [];
    for (const fam of families) {
      if (curBatch.length && curBatch.length + fam.length > opts.batchSize) {
        batches.push(curBatch);
        curBatch = [];
      }
      curBatch.push(...fam);
    }
    if (curBatch.length) batches.push(curBatch);

    const manifest = [];
    const indexLines = ['# Gemini Rig Packs Index', '', `Total models: ${blockRecords.length} across ${batches.length} batches`, ''];
    for (let idxB = 0; idxB < batches.length; idxB++) {
      const bNum = String(opts.startBatch + idxB).padStart(2, '0');
      const fname = `${opts.prefix}_batch${bNum}.md`;
      const fpath = path.join(outDir, fname);
      // Renumber models 1..K inside each standalone batch markdown
      const batchTexts = batches[idxB].map((r, i) => r.text.replace(/^### \d+\./m, `### ${i + 1}.`));
      const doc = renderPackDocument(batchTexts, goldExamples);
      fs.writeFileSync(fpath, doc, 'utf8');
      const kb = Number((Buffer.byteLength(doc, 'utf8') / 1024).toFixed(1));
      const keysList = batches[idxB].map((r) => r.label);
      manifest.push({ file: fname, count: batches[idxB].length, sizeKb: kb, models: keysList });
      indexLines.push(`## ${fname} (${batches[idxB].length} models, ${kb} KB)`);
      for (const lbl of keysList) indexLines.push(`- ${lbl}`);
      indexLines.push('');
    }
    const indexPath = path.join(outDir, `${opts.prefix}_INDEX.md`);
    fs.writeFileSync(indexPath, indexLines.join('\n'), 'utf8');
    console.log(JSON.stringify({ ok: true, splitDir: outDir, indexPath, totalModels: blockRecords.length, batchCount: batches.length, batches: manifest, skipped }, null, 2));
    return;
  }

  const header = renderPackDocument(blocks, goldExamples);
  const outPath = opts.out
    ? path.resolve(opts.out)
    : path.join(DEFAULT_PACK_DIR, 'gemini_rig_pack.md');
  fs.mkdirSync(path.dirname(outPath), { recursive: true });
  fs.writeFileSync(outPath, header, 'utf8');

  const sizeKb = (Buffer.byteLength(header, 'utf8') / 1024).toFixed(1);
  const estTokens = Math.round(header.length / 3.8);
  console.log(
    JSON.stringify(
      {
        ok: true,
        outPath,
        count: blocks.length,
        sizeKb: Number(sizeKb),
        estTokens,
        models: includedKeys,
        skipped,
      },
      null,
      2
    )
  );
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
