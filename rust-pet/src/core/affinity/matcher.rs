use super::*;

impl AffinityStore {
    pub fn canonical_key(&self, pet_id: &str) -> String {
        let exact = strip_pet_prefix(pet_id);
        if let Some(aliased) = self.aliases.get(&exact) {
            return aliased.clone();
        }
        if self.known_keys.contains(&exact) {
            return exact;
        }
        let base = PersonaStore::extract_base_char_key(pet_id);
        self.aliases.get(&base).cloned().unwrap_or(base)
    }

    pub fn find_pair(&self, id_a: &str, id_b: &str) -> Option<&AffinityPairSummary> {
        let ca = self.canonical_key(id_a);
        let cb = self.canonical_key(id_b);
        if ca.is_empty() || cb.is_empty() || ca == cb {
            return None;
        }
        let key = ordered_key(&ca, &cb);
        self.pair_index.get(&key).map(|&idx| &self.pairs[idx])
    }

    pub fn pick_pair_script_avoiding(
        &self,
        id_a: &str,
        id_b: &str,
        lang: &str,
        seed: u64,
        avoid_idx: Option<usize>,
    ) -> Option<(PairEncounterScript, usize)> {
        let pair = self.find_pair(id_a, id_b)?;
        let norm_lang = I18nStore::normalize_lang(lang);
        let has_any = |l: &&AffinityLangLines| !l.a.is_empty() || !l.b.is_empty();
        let lang_lines = pair
            .lines
            .get(norm_lang)
            .filter(has_any)
            .or_else(|| pair.lines.get("en").filter(has_any))
            .or_else(|| pair.lines.get("vi").filter(has_any))
            .or_else(|| pair.lines.get("zh").filter(has_any))
            .or_else(|| pair.lines.values().find(has_any))?;

        let count = lang_lines.a.len().max(lang_lines.b.len());
        if count == 0 {
            return None;
        }
        let mut idx = (seed as usize) % count;
        if count >= 2 && avoid_idx == Some(idx) {
            idx = (idx + 1) % count;
        }
        let pick_line = |v: &[String]| -> String {
            v.get(idx)
                .or_else(|| v.first())
                .cloned()
                .unwrap_or_default()
        };
        let ca = self.canonical_key(id_a);
        let a_is_first = ca == pair.a;

        let (line_a, line_b, particle_a, particle_b) = if a_is_first {
            (
                pick_line(&lang_lines.a),
                pick_line(&lang_lines.b),
                parse_particle_kind(&pair.a_particle, ParticleKind::Sparkle),
                parse_particle_kind(&pair.b_particle, ParticleKind::Ellipsis),
            )
        } else {
            (
                pick_line(&lang_lines.b),
                pick_line(&lang_lines.a),
                parse_particle_kind(&pair.b_particle, ParticleKind::Sparkle),
                parse_particle_kind(&pair.a_particle, ParticleKind::Ellipsis),
            )
        };

        Some((
            PairEncounterScript {
                pair_id: pair.pair_id.clone(),
                line_a,
                line_b,
                particle_a,
                particle_b,
                ending: EncounterEnding::from_str_lossy(&pair.ending),
            },
            idx,
        ))
    }

    pub fn pick_pair_script(
        &self,
        id_a: &str,
        id_b: &str,
        lang: &str,
        seed: u64,
    ) -> Option<PairEncounterScript> {
        self.pick_pair_script_avoiding(id_a, id_b, lang, seed, None)
            .map(|(script, _)| script)
    }

    pub fn squad_chemistry(&self, main_id: &str, companions: &[String]) -> Vec<SquadBond> {
        let mut bonds = Vec::new();
        let mut seen_pairs = HashSet::new();

        let mut push_bond = |left_id: &str, right_id: &str, is_main_link: bool| {
            let Some(pair) = self.find_pair(left_id, right_id) else {
                return;
            };
            if !seen_pairs.insert(ordered_key(&pair.a, &pair.b)) {
                return;
            }
            let left_canon = self.canonical_key(left_id);
            let (a_particle, b_particle) = if left_canon == pair.a {
                (pair.a_particle.clone(), pair.b_particle.clone())
            } else {
                (pair.b_particle.clone(), pair.a_particle.clone())
            };
            bonds.push(SquadBond {
                pair_id: pair.pair_id.clone(),
                left_id: left_id.to_string(),
                right_id: right_id.to_string(),
                category: pair.category.clone(),
                tone: pair.tone.clone(),
                a_particle,
                b_particle,
                is_main_link,
            });
        };

        for comp in companions {
            push_bond(main_id, comp, true);
        }
        for i in 0..companions.len() {
            for j in (i + 1)..companions.len() {
                push_bond(&companions[i], &companions[j], false);
            }
        }

        bonds
    }

    pub fn squad_circles(&self, main_id: &str, companions: &[String]) -> Vec<SquadCircle> {
        let mut members: Vec<(String, bool)> = Vec::new();
        let mut seen_canon = HashSet::new();
        for (raw, is_main) in std::iter::once((main_id, true))
            .chain(companions.iter().map(|c| (c.as_str(), false)))
        {
            let canon = self.canonical_key(raw);
            if canon.is_empty() || !seen_canon.insert(canon) {
                continue;
            }
            members.push((raw.to_string(), is_main));
        }
        let n = members.len();
        let mut adj = vec![false; n * n];
        for i in 0..n {
            for j in (i + 1)..n {
                if self.find_pair(&members[i].0, &members[j].0).is_some() {
                    adj[i * n + j] = true;
                    adj[j * n + i] = true;
                }
            }
        }
        let mut circles = Vec::new();
        for i in 0..n {
            for j in (i + 1)..n {
                let ij = adj[i * n + j];
                for k in (j + 1)..n {
                    let ik = adj[i * n + k];
                    let jk = adj[j * n + k];
                    let bond_count = usize::from(ij) + usize::from(ik) + usize::from(jk);
                    if bond_count < 2 {
                        continue;
                    }
                    let (a, b, c) = if ij {
                        (&members[i].0, &members[j].0, &members[k].0)
                    } else if ik {
                        (&members[i].0, &members[k].0, &members[j].0)
                    } else {
                        (&members[j].0, &members[k].0, &members[i].0)
                    };
                    circles.push(SquadCircle {
                        ids: [a.clone(), b.clone(), c.clone()],
                        bond_count,
                        includes_main: members[i].1,
                    });
                }
            }
        }
        circles.sort_by(|x, y| {
            y.bond_count
                .cmp(&x.bond_count)
                .then_with(|| y.includes_main.cmp(&x.includes_main))
        });
        circles
    }
}

pub fn bond_badge_label(category: &str, tone: &str, lang: &str) -> String {
    let norm_lang = I18nStore::normalize_lang(lang);
    let cat_label = match (norm_lang, category) {
        ("en", "faction_bond") => "Faction Bond",
        ("en", "cross_alignment") => "Cross-Faction",
        ("en", "rivals_tension") => "Rivals",
        ("en", "boss_bonds") => "Adversaries",
        ("en", "collab_bond") => "Collab Bond",
        ("zh", "faction_bond") => "阵营羁绊",
        ("zh", "cross_alignment") => "跨阵营",
        ("zh", "rivals_tension") => "宿敌交锋",
        ("zh", "boss_bonds") => "首领宿缘",
        ("zh", "collab_bond") => "联动羁绊",
        (_, "faction_bond") => "Đồng đội",
        (_, "cross_alignment") => "Giao thoa",
        (_, "rivals_tension") => "Kỳ phùng",
        (_, "boss_bonds") => "Túc địch",
        (_, "collab_bond") => "Cộng tác",
        _ => category,
    };

    let tone_label = tone_badge_label(tone, norm_lang);
    if tone_label.is_empty() {
        cat_label.to_string()
    } else if cat_label.is_empty() {
        tone_label
    } else {
        format!("{cat_label} · {tone_label}")
    }
}

fn tone_badge_label(tone: &str, norm_lang: &str) -> String {
    if tone.is_empty() {
        return String::new();
    }
    let mapped = match (norm_lang, tone) {
        ("en", "mentor_ward") => Some("Mentor & Ward"),
        ("en", "warm_sisters") => Some("Warm Sisters"),
        ("en", "bickering_rivals") => Some("Bickering Rivals"),
        ("en", "bitter_hatred") => Some("Bitter Hatred"),
        ("en", "trusted_partners") => Some("Trusted Partners"),
        ("en", "sworn_partners") => Some("Sworn Partners"),
        ("en", "old_comrades") => Some("Old Comrades"),
        ("en", "old_colleagues") => Some("Old Colleagues"),
        ("en", "ancient_enemies") => Some("Ancient Enemies"),
        ("en", "deep_sea_bond") => Some("Deep Sea Bond"),
        ("en", "inseparable_bond") => Some("Inseparable"),
        ("en", "mutual_respect") => Some("Mutual Respect"),
        ("en", "mediator_tease") => Some("Mediator Tease"),
        ("zh", "mentor_ward") => Some("师徒"),
        ("zh", "warm_sisters") => Some("姐妹情深"),
        ("zh", "bickering_rivals") => Some("欢喜冤家"),
        ("zh", "bitter_hatred") => Some("深仇大恨"),
        ("zh", "trusted_partners") => Some("信赖搭档"),
        ("zh", "sworn_partners") => Some("生死之交"),
        ("zh", "old_comrades") => Some("昔日战友"),
        ("zh", "old_colleagues") => Some("旧日同僚"),
        ("zh", "ancient_enemies") => Some("宿世之敌"),
        ("zh", "deep_sea_bond") => Some("深海羁绊"),
        ("zh", "inseparable_bond") => Some("形影不离"),
        ("zh", "mutual_respect") => Some("惺惺相惜"),
        ("zh", "mediator_tease") => Some("打圆场"),
        (_, "mentor_ward") => Some("Sư đồ"),
        (_, "warm_sisters") => Some("Chị em"),
        (_, "bickering_rivals") => Some("Khắc khẩu"),
        (_, "bitter_hatred") => Some("Thù sâu"),
        (_, "trusted_partners") => Some("Tin cậy"),
        (_, "sworn_partners") => Some("Sinh tử"),
        (_, "old_comrades") => Some("Chiến hữu cũ"),
        (_, "old_colleagues") => Some("Đồng nghiệp cũ"),
        (_, "ancient_enemies") => Some("Thù truyền kiếp"),
        (_, "deep_sea_bond") => Some("Biển sâu"),
        (_, "inseparable_bond") => Some("Gắn bó"),
        (_, "mutual_respect") => Some("Tương kính"),
        (_, "mediator_tease") => Some("Hòa giải nhẹ"),
        _ => None,
    };
    if let Some(s) = mapped {
        return s.to_string();
    }
    tone.split('_')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut chars = w.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}