#!/usr/bin/env node
/**
 * Validates and merges Gemini-generated custom Spine 3.8 pose JSON into
 * assets/spine/custom_poses.json.
 * - Reads from --in <file.json> OR --clipboard (Windows Get-Clipboard)
 * - Extracts JSON even if wrapped in Markdown ```json ... ``` fences
 * - Cross-checks EVERY bone / IK / Transform name against the real cached .skel
 *   and drops hallucinated names cleanly with warnings
 * - Enforces positive integer oscillation cycles so loops are 100% seamless
 * - Protects existing profiles unless --overwrite is passed
 *
 * Usage:
 *   node merge_gemini_poses.mjs --clipboard --overwrite
 *   node merge_gemini_poses.mjs --in poses_batch1.json --overwrite
 */

import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import vm from 'node:vm';
import { execFileSync } from 'node:child_process';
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
const CACHE_DIR = path.join(ARK_DIR, 'cache');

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

function inspectValidRigSymbols(spine, key) {
  const dir = path.join(CACHE_DIR, safeKey(key));
  if (!fs.existsSync(dir)) return null;
  const files = fs.readdirSync(dir);
  const atlasName = files.find((f) => f.toLowerCase().endsWith('.atlas'));
  const skelName =
    files.find((f) => f.toLowerCase().endsWith('.skel')) ||
    files.find((f) => f.toLowerCase().endsWith('.json') && f.toLowerCase() !== 'meta.json') ||
    files.find((f) => !/\.(atlas|png|json|skel|txt|md)$/i.test(f));
  if (!atlasName || !skelName) return null;

  const atlasText = fs.readFileSync(path.join(dir, atlasName), 'utf8');
  const skelBytes = fs.readFileSync(path.join(dir, skelName));
  const isJson =
    skelName.toLowerCase().endsWith('.json') ||
    skelBytes.toString('utf8', 0, 32).trimStart().startsWith('{');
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
  const skeletonData = loader.readSkeletonData(isJson ? skelBytes.toString('utf8') : new Uint8Array(skelBytes));
  return {
    bones: new Set(skeletonData.bones.map((b) => b.name)),
    iks: new Set(skeletonData.ikConstraints.map((ik) => ik.name)),
    transforms: new Set(skeletonData.transformConstraints.map((tc) => tc.name)),
    animations: new Set(skeletonData.animations.map((a) => a.name)),
  };
}

function extractJsonPayload(rawText) {
  const trimmed = String(rawText || '').trim();
  if (!trimmed) throw new Error('Input is empty');
  // Try ```json ... ``` fenced blocks first (combine multiple blocks if user pasted several batches)
  const fenceRegex = /```(?:json)?\s*([\s\S]*?)```/gi;
  const blocks = [];
  let m;
  while ((m = fenceRegex.exec(trimmed)) !== null) {
    blocks.push(m[1].trim());
  }
  const candidates = blocks.length ? blocks : [trimmed];
  const combinedProfiles = {};
  let parsedAny = false;

  for (const cand of candidates) {
    const start = cand.indexOf('{');
    const end = cand.lastIndexOf('}');
    if (start < 0 || end <= start) continue;
    const obj = JSON.parse(cand.slice(start, end + 1));
    parsedAny = true;
    const profs = obj.profiles && typeof obj.profiles === 'object' ? obj.profiles : obj;
    for (const [k, v] of Object.entries(profs)) {
      if (v && typeof v === 'object' && v.clips) {
        combinedProfiles[k] = v;
      }
    }
  }
  if (!parsedAny) throw new Error('No valid JSON object found in input');
  return combinedProfiles;
}

function sanitizeOsc(tuple) {
  if (!Array.isArray(tuple) || tuple.length < 2) return null;
  const amp = Number(tuple[0]);
  const cyc = Math.max(1, Math.round(Math.abs(Number(tuple[1]) || 1)));
  const ph = Number.isFinite(Number(tuple[2])) ? Number(tuple[2]) : 0;
  if (!Number.isFinite(amp)) return null;
  return [Number(amp.toFixed(2)), cyc, Number(ph.toFixed(1))];
}

function sanitizeClip(clipName, clip, validSymbols, warnings) {
  if (!clip || typeof clip !== 'object') return null;
  const out = {
    baseAnim: typeof clip.baseAnim === 'string' ? clip.baseAnim : 'Relax',
    baseTimeStart: Number.isFinite(Number(clip.baseTimeStart)) ? Number(clip.baseTimeStart) : 0.35,
    baseTimeSpeed: Number.isFinite(Number(clip.baseTimeSpeed)) ? Number(clip.baseTimeSpeed) : 0.2,
    duration: Math.max(0.8, Math.min(2.6, Number(clip.duration) || 1.45)),
    fps: Math.max(20, Math.min(30, Math.round(Number(clip.fps) || 28))),
    bones: {},
  };
  if (validSymbols && !validSymbols.animations.has(out.baseAnim)) {
    const arr = Array.from(validSymbols.animations);
    const fallback = arr.find((a) => /relax|idle/i.test(a)) || arr.find((a) => /default|stand/i.test(a)) || arr[0] || 'Relax';
    warnings.push(`${clipName}: baseAnim "${out.baseAnim}" -> fallback "${fallback}"`);
    out.baseAnim = fallback;
  }
  if (clip.ikMix && typeof clip.ikMix === 'object') {
    const cleanIk = {};
    for (const [k, v] of Object.entries(clip.ikMix)) {
      if (validSymbols && !validSymbols.iks.has(k)) {
        warnings.push(`${clipName}: dropped unknown IK "${k}"`);
        continue;
      }
      if (Number.isFinite(Number(v))) cleanIk[k] = Math.max(0, Math.min(1, Number(v)));
    }
    if (Object.keys(cleanIk).length) out.ikMix = cleanIk;
  }
  if (clip.transformMix && typeof clip.transformMix === 'object') {
    const cleanTr = {};
    for (const [k, v] of Object.entries(clip.transformMix)) {
      if (validSymbols && !validSymbols.transforms.has(k)) {
        warnings.push(`${clipName}: dropped unknown Transform "${k}"`);
        continue;
      }
      if (v && typeof v === 'object') {
        const entry = {};
        if (Number.isFinite(Number(v.rot))) entry.rot = Math.max(0, Math.min(1, Number(v.rot)));
        if (Number.isFinite(Number(v.tr))) entry.tr = Math.max(0, Math.min(1, Number(v.tr)));
        if (Object.keys(entry).length) cleanTr[k] = entry;
      }
    }
    if (Object.keys(cleanTr).length) out.transformMix = cleanTr;
  }

  const numKeys = ['x', 'y', 'rot', 'sx', 'sy', 'dx', 'dy', 'drot', 'dsx', 'dsy', 'setSx', 'setSy'];
  for (const [bName, bCfg] of Object.entries(clip.bones || {})) {
    if (!bCfg || typeof bCfg !== 'object') continue;
    if (validSymbols && !validSymbols.bones.has(bName)) {
      warnings.push(`${clipName}: dropped unknown bone "${bName}"`);
      continue;
    }
    const cleanBone = {};
    if (bCfg.mode === 'set') cleanBone.mode = 'set';
    for (const nk of numKeys) {
      if (typeof bCfg[nk] === 'number' && Number.isFinite(bCfg[nk])) {
        cleanBone[nk] = Number(bCfg[nk].toFixed(2));
      }
    }
    for (const ok of ['oscX', 'oscY', 'oscRot']) {
      if (bCfg[ok]) {
        const sc = sanitizeOsc(bCfg[ok]);
        if (sc) cleanBone[ok] = sc;
      }
    }
    if (Object.keys(cleanBone).length) out.bones[bName] = cleanBone;
  }
  return Object.keys(out.bones).length ? out : null;
}

function parseArgs(argv) {
  const opts = { inFile: '', clipboard: false, overwrite: false, dryRun: false };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if ((a === '--in' || a === '-i') && argv[i + 1]) opts.inFile = argv[++i];
    else if (a === '--clipboard' || a === '-c') opts.clipboard = true;
    else if (a === '--overwrite') opts.overwrite = true;
    else if (a === '--dry-run') opts.dryRun = true;
  }
  return opts;
}

function readClipboardText() {
  return execFileSync('powershell', ['-NoProfile', '-Command', 'Get-Clipboard -Raw'], {
    encoding: 'utf8',
    maxBuffer: 16 * 1024 * 1024,
  });
}

function main() {
  const opts = parseArgs(process.argv.slice(2));
  let rawText = '';
  if (opts.inFile) {
    rawText = fs.readFileSync(path.resolve(opts.inFile), 'utf8');
  } else if (opts.clipboard) {
    rawText = readClipboardText();
  } else {
    console.error('Provide --in <file.json> or --clipboard');
    process.exit(2);
  }

  const incoming = extractJsonPayload(rawText);
  const store = fs.existsSync(CUSTOM_POSES_PATH)
    ? JSON.parse(fs.readFileSync(CUSTOM_POSES_PATH, 'utf8'))
    : { version: 1, description: '', profiles: {} };
  if (!store.profiles) store.profiles = {};

  const spine = loadSpineRuntime();
  const report = { merged: [], skippedExisting: [], warnings: {} };

  for (const [key, prof] of Object.entries(incoming)) {
    if (store.profiles[key] && !opts.overwrite) {
      report.skippedExisting.push(key);
      continue;
    }
    const warns = [];
    let validSymbols = null;
    try {
      validSymbols = inspectValidRigSymbols(spine, key);
    } catch (err) {
      warns.push(`rig inspect skipped: ${err.message}`);
    }

    const cleanClips = {};
    for (const clipName of ['grab', 'fall']) {
      if (prof.clips && prof.clips[clipName]) {
        const c = sanitizeClip(clipName, prof.clips[clipName], validSymbols, warns);
        if (c) cleanClips[clipName] = c;
      }
    }
    if (!Object.keys(cleanClips).length) {
      warns.push('no valid grab/fall clips remained after validation');
      report.warnings[key] = warns;
      continue;
    }

    const cleanProfile = {
      label: typeof prof.label === 'string' && prof.label.trim() ? prof.label.trim() : key,
    };
    if (typeof prof.personality === 'string' && prof.personality.trim()) {
      cleanProfile.personality = prof.personality.trim();
    }
    cleanProfile.clips = cleanClips;

    store.profiles[key] = cleanProfile;
    report.merged.push(key);
    if (warns.length) report.warnings[key] = warns;
  }

  if (!opts.dryRun && report.merged.length > 0) {
    fs.writeFileSync(CUSTOM_POSES_PATH, JSON.stringify(store, null, 2) + '\n', 'utf8');
  }

  console.log(JSON.stringify(report, null, 2));
}

main();
