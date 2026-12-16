#!/usr/bin/env node
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(__dirname, "../..");

const ARCHETYPES = [
  "gentle_warm",
  "cheerful_energetic",
  "cool_stoic",
  "veteran_mature",
  "fiery_hotheaded",
  "scholar_tactician",
  "shy_reserved",
  "boss_imposing",
  "mechanical_unit",
];

const EVENTS = [
  "greetSelect",
  "clickIdle",
  "clickCombo",
  "grabbed",
  "falling",
  "landedHard",
  "thinking",
  "editing",
  "running",
  "done",
  "error",
  "ambientIdle",
];

const REGISTERS = [
  "youth_f",
  "youth_m",
  "mature_m",
  "mature_f",
  "blunt_rebel",
  "overlord",
  "automaton",
];

const PARTICLES = [
  "heart",
  "sparkle",
  "music_note",
  "ellipsis",
  "sweat_drop",
  "anger_mark",
  "exclaim",
  "tech_pulse",
  "dark_sigil",
];

const LOCALES = ["vi", "en", "zh"];

const ROBOT_HINTS = [
  "lancet",
  "castle",
  "thrm",
  "thermal",
  "friston",
  "justice knight",
  "phonor",
  "confess",
  "robot",
];

function readJson(filePath) {
  const raw = fs.readFileSync(filePath, "utf8");
  return JSON.parse(raw);
}

function isRobotHeuristic(key, entry) {
  const tags = entry.sortTags || [];
  const text = `${key} ${entry.name || ""} ${entry.appellation || ""}`.toLowerCase();
  if (tags.includes("Rarity_1") && ROBOT_HINTS.some((h) => text.includes(h))) {
    return true;
  }
  return false;
}

function main() {
  const exportTodo = process.argv.includes("--export-todo");
  const errors = [];

  const modelsPath = path.join(ROOT, "rig-data/ark-models/models_data.json");
  const personasPath = path.join(ROOT, "rig-data/ark-models/personas.json");
  const modelsDoc = readJson(modelsPath);
  const modelsData = modelsDoc.data || {};
  const personasDoc = readJson(personasPath);

  // 1. Validate i18n persona files
  for (const lang of LOCALES) {
    const filePath = path.join(ROOT, `app/i18n/personas/${lang}.json`);
    const doc = readJson(filePath);
    for (const arch of ARCHETYPES) {
      if (!doc[arch] || typeof doc[arch] !== "object") {
        errors.push(`[${lang}.json] Missing archetype: ${arch}`);
        continue;
      }
      for (const ev of EVENTS) {
        const list = doc[arch][ev];
        if (!Array.isArray(list) || list.length < 3 || list.length > 5) {
          errors.push(`[${lang}.json] ${arch}.${ev} must have 3-5 quotes (got ${Array.isArray(list) ? list.length : typeof list})`);
          continue;
        }
        for (let i = 0; i < list.length; i++) {
          if (typeof list[i] !== "string" || list[i].trim().length === 0) {
            errors.push(`[${lang}.json] ${arch}.${ev}[${i}] is empty`);
          }
        }
        if (ev === "clickCombo" && !list.some((q) => q.includes("{combo}"))) {
          errors.push(`[${lang}.json] ${arch}.clickCombo missing {combo} placeholder`);
        }
      }
    }
  }

  // 2. Validate personas.json
  if (personasDoc.version !== 1) {
    errors.push(`[personas.json] Expected version: 1, got ${personasDoc.version}`);
  }
  const characters = personasDoc.characters || {};
  for (const [key, cfg] of Object.entries(characters)) {
    if (!modelsData[key]) {
      errors.push(`[personas.json] characters.${key} not found in models_data.json`);
    }
    if (!ARCHETYPES.includes(cfg.archetype)) {
      errors.push(`[personas.json] characters.${key} invalid archetype: ${cfg.archetype}`);
    }
    if (!REGISTERS.includes(cfg.register)) {
      errors.push(`[personas.json] characters.${key} invalid register: ${cfg.register}`);
    }
    if (cfg.particle !== undefined && !PARTICLES.includes(cfg.particle)) {
      errors.push(`[personas.json] characters.${key} invalid particle: ${cfg.particle}`);
    }
  }

  const overrides = personasDoc.hero_overrides || {};
  for (const [key, evMap] of Object.entries(overrides)) {
    if (!modelsData[key]) {
      errors.push(`[personas.json] hero_overrides.${key} not found in models_data.json`);
    }
    if (!characters[key]) {
      errors.push(`[personas.json] hero_overrides.${key} should also be curated in characters`);
    }
    for (const [ev, langMap] of Object.entries(evMap)) {
      if (!EVENTS.includes(ev)) {
        errors.push(`[personas.json] hero_overrides.${key} invalid event: ${ev}`);
      }
      for (const lang of LOCALES) {
        const arr = langMap?.[lang];
        if (!Array.isArray(arr) || arr.length === 0) {
          errors.push(`[personas.json] hero_overrides.${key}.${ev}.${lang} missing or empty`);
        }
      }
    }
  }

  // 3. Coverage across base Operators & Bosses
  let totalBaseOps = 0;
  let totalBosses = 0;
  let tier1 = 0;
  let tier2 = 0;
  let tier3 = 0;
  const todo = [];

  for (const [key, entry] of Object.entries(modelsData)) {
    const tags = entry.sortTags || [];
    const isBaseOp = entry.type === "Operator" && !tags.includes("Skinned");
    const isBoss = entry.type === "Enemy" && tags.includes("EnemyBoss");
    if (!isBaseOp && !isBoss) continue;

    if (isBaseOp) totalBaseOps++;
    if (isBoss) totalBosses++;

    if (characters[key]) {
      tier1++;
    } else if (isBoss || isRobotHeuristic(key, entry)) {
      tier2++;
      todo.push({
        key,
        type: isBoss ? "EnemyBoss" : "Operator",
        name: entry.name,
        appellation: entry.appellation,
        heuristic: isBoss ? "boss_imposing" : "mechanical_unit",
      });
    } else {
      tier3++;
      todo.push({
        key,
        type: "Operator",
        name: entry.name,
        appellation: entry.appellation,
        heuristic: null,
      });
    }
  }

  const total = totalBaseOps + totalBosses;
  console.log("=== Persona Coverage Report ===");
  console.log(`Base Operators: ${totalBaseOps} | EnemyBosses: ${totalBosses} | Total: ${total}`);
  console.log(`Curated characters: ${Object.keys(characters).length} | Hero overrides: ${Object.keys(overrides).length}`);
  console.log(`Tier 1 (Curated):   ${tier1} (${((tier1 / total) * 100).toFixed(1)}%)`);
  console.log(`Tier 2 (Heuristic): ${tier2} (${((tier2 / total) * 100).toFixed(1)}%)`);
  console.log(`Tier 3 (Fallback):  ${tier3} (${((tier3 / total) * 100).toFixed(1)}%)`);

  if (exportTodo) {
    const outDir = path.join(ROOT, "scratch");
    fs.mkdirSync(outDir, { recursive: true });
    const outPath = path.join(outDir, "unclassified_personas_todo.json");
    fs.writeFileSync(outPath, JSON.stringify({ totalTodo: todo.length, items: todo }, null, 2), "utf8");
    console.log(`Exported ${todo.length} unclassified entries to ${path.relative(ROOT, outPath)}`);
  }

  if (errors.length > 0) {
    console.error(`\nValidation FAILED with ${errors.length} error(s):`);
    for (const err of errors) console.error(" -", err);
    process.exit(1);
  }

  console.log("\nValidation PASSED: All JSON files, archetypes, triggers, and character keys are valid.");
}

main();
