use super::*;

impl SocialDirector {
    pub fn compute_idle_spacing_targets(actors: &[SocialActorSnapshot]) -> HashMap<String, f32> {
        let mut targets = HashMap::new();
        let eligible: Vec<&SocialActorSnapshot> = actors
            .iter()
            .filter(|a| Self::is_eligible(a))
            .collect();
        if eligible.len() < 2 {
            return targets;
        }

        // Partition into same-floor groups, then sort left-to-right to keep neighbor order invariant.
        let mut used = vec![false; eligible.len()];
        for start_i in 0..eligible.len() {
            if used[start_i] {
                continue;
            }
            used[start_i] = true;
            let mut floor_group = vec![eligible[start_i]];
            let ref_y = eligible[start_i].foot_y;
            for j in (start_i + 1)..eligible.len() {
                if !used[j] && (eligible[j].foot_y - ref_y).abs() < 32.0 {
                    used[j] = true;
                    floor_group.push(eligible[j]);
                }
            }
            if floor_group.len() < 2 {
                continue;
            }
            floor_group.sort_by(|a, b| {
                a.center_x
                    .partial_cmp(&b.center_x)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| a.actor_id.cmp(&b.actor_id))
            });

            // Split into contiguous crowded clusters (< 72px link, triggered only when min gap < 58px).
            let mut c_start = 0usize;
            while c_start < floor_group.len() {
                let mut c_end = c_start + 1;
                let mut min_gap = f32::MAX;
                while c_end < floor_group.len() {
                    let gap = floor_group[c_end].center_x - floor_group[c_end - 1].center_x;
                    if gap < 72.0 {
                        min_gap = min_gap.min(gap);
                        c_end += 1;
                    } else {
                        break;
                    }
                }
                let cluster = &floor_group[c_start..c_end];
                c_start = c_end;
                if cluster.len() < 2 || min_gap >= 58.0 {
                    continue;
                }
                let lo = cluster
                    .iter()
                    .map(|c| c.work_left + 44)
                    .max()
                    .unwrap_or(44);
                let hi = cluster
                    .iter()
                    .map(|c| c.work_right - 44)
                    .min()
                    .unwrap_or(lo)
                    .max(lo);
                let count = cluster.len() as f32;
                let ideal_gap = (((hi - lo) as f32) / (count - 1.0)).clamp(28.0, 76.0);
                let span = ideal_gap * (count - 1.0);
                let mid = (cluster[0].center_x + cluster[cluster.len() - 1].center_x) * 0.5;
                let start_x = (mid - span * 0.5).clamp(lo as f32, (hi as f32 - span).max(lo as f32));
                for (k, actor) in cluster.iter().enumerate() {
                    let tx = Self::clamp_cx(start_x + (k as f32) * ideal_gap, actor);
                    if (tx - actor.center_x).abs() > 4.0 {
                        targets.insert(actor.actor_id.clone(), tx);
                    }
                }
            }
        }
        targets
    }

    pub(super) fn spontaneous_cadence_range(freq: &str) -> Option<(f32, f32)> {
        match freq.trim().to_ascii_lowercase().as_str() {
            "manual" => None,
            "lively" => Some((18.0, 32.0)),
            "calm" => Some((80.0, 125.0)),
            _ => Some((36.0, 58.0)),
        }
    }

    pub(super) fn compute_locked_pair_targets(
        a: &SocialActorSnapshot,
        b: &SocialActorSnapshot,
        a_is_left: bool,
    ) -> (Option<f32>, Option<f32>) {
        let dist = (a.center_x - b.center_x).abs();
        if (86.0..=140.0).contains(&dist) {
            return (None, None);
        }
        let lo = a.work_left.max(b.work_left) + 48;
        let hi = (a.work_right.min(b.work_right) - 48).max(lo + 96);
        let mid = ((a.center_x + b.center_x) * 0.5).clamp((lo + 48) as f32, (hi - 48) as f32);
        let sign = if a_is_left { -1.0 } else { 1.0 };
        let tx_a = Self::clamp_cx(mid + sign * 48.0, a);
        let tx_b = Self::clamp_cx(mid - sign * 48.0, b);
        (
            ((tx_a - a.center_x).abs() > 4.5).then_some(tx_a),
            ((tx_b - b.center_x).abs() > 4.5).then_some(tx_b),
        )
    }

    pub(super) fn start_encounter(
        &mut self,
        a: &SocialActorSnapshot,
        b: &SocialActorSnapshot,
        affinity: &AffinityStore,
        lang: &str,
    ) {
        let key = Self::pair_key(&a.actor_id, &b.actor_id);
        let avoid_idx = self.last_variant_by_pair.get(&key).copied();
        let seed = self.next_rand();
        let (script, picked_idx) = resolve_chemistry(a, b, affinity, lang, seed, avoid_idx);
        self.last_variant_by_pair.insert(key, picked_idx);
        let a_is_left = if (a.center_x - b.center_x).abs() < 2.0 {
            a.actor_id <= b.actor_id
        } else {
            a.center_x < b.center_x
        };
        let (sep_x_a, sep_x_b) = Self::compute_locked_pair_targets(a, b, a_is_left);
        self.sit_until.remove(&a.actor_id);
        self.sit_until.remove(&b.actor_id);
        self.active = Some(ActiveEncounter {
            actor_a: a.actor_id.clone(),
            actor_b: b.actor_id.clone(),
            actor_c: None,
            initial_hwnd_a: a.standing_hwnd,
            initial_hwnd_b: b.standing_hwnd,
            initial_hwnd_c: None,
            initial_foot_y_a: a.foot_y,
            initial_foot_y_b: b.foot_y,
            initial_foot_y_c: None,
            a_is_left,
            c_is_left_of_pair: false,
            sep_x_a,
            sep_x_b,
            sep_x_c: None,
            approach_elapsed: 0.0,
            elapsed: 0.0,
            beat_stage: 0,
            script,
        });
    }

    pub(super) fn start_circle_encounter(
        &mut self,
        a: &SocialActorSnapshot,
        b: &SocialActorSnapshot,
        c: &SocialActorSnapshot,
        affinity: &AffinityStore,
        lang: &str,
    ) {
        let key = Self::pair_key(&a.actor_id, &b.actor_id);
        let avoid_idx = self.last_variant_by_pair.get(&key).copied();
        let seed = self.next_rand();
        let (mut script, picked_idx) = resolve_chemistry(a, b, affinity, lang, seed, avoid_idx);
        self.last_variant_by_pair.insert(key, picked_idx);

        // Pull authentic 3rd speaker reaction from B<->C or A<->C lore bond
        let norm_lang = I18nStore::normalize_lang(lang);
        let third_seed = self.next_rand();
        let c_script = affinity
            .pick_pair_script_avoiding(&c.pet_id, &b.pet_id, norm_lang, third_seed, None)
            .or_else(|| {
                affinity.pick_pair_script_avoiding(&c.pet_id, &a.pet_id, norm_lang, third_seed, None)
            });
        if let Some((cs, _)) = c_script {
            script.line_c = Some(cs.line_a);
            script.sig_c = Some(cs.particle_a);
            script.particle_c = Some(cs.particle_a);
        } else {
            let (fb, _) =
                resolve_chemistry(c, a, affinity, lang, third_seed, None);
            script.line_c = Some(fb.line_a);
            script.sig_c = Some(fb.sig_a);
            script.particle_c = Some(fb.particle_a);
        }

        // Order all 3 actors left-to-right into 3 cleanly spaced slots (94px apart)
        let mut sorted = [a, b, c];
        sorted.sort_by(|x, y| {
            x.center_x
                .total_cmp(&y.center_x)
                .then_with(|| x.actor_id.cmp(&y.actor_id))
        });
        let lo = sorted.iter().map(|s| s.work_left + 48).max().unwrap_or(48);
        let hi = sorted
            .iter()
            .map(|s| s.work_right - 48)
            .min()
            .unwrap_or(lo + 220)
            .max(lo + 188);
        let span = 188.0f32.min((hi - lo) as f32);
        let gap = span * 0.5;
        let mid = ((sorted[0].center_x + sorted[2].center_x) * 0.5)
            .clamp(lo as f32 + gap, hi as f32 - gap);
        let slots_x = [mid - gap, mid, mid + gap];
        let slot_for = |id: &str| -> (usize, f32) {
            let pos = sorted.iter().position(|s| s.actor_id == id).unwrap_or(0);
            (pos, slots_x[pos])
        };
        let (pos_a, raw_xa) = slot_for(&a.actor_id);
        let (pos_b, raw_xb) = slot_for(&b.actor_id);
        let (pos_c, raw_xc) = slot_for(&c.actor_id);

        let tx_a = Self::clamp_cx(raw_xa, a);
        let tx_b = Self::clamp_cx(raw_xb, b);
        let tx_c = Self::clamp_cx(raw_xc, c);

        let a_is_left = pos_a < pos_b;
        let mid_ab = (tx_a + tx_b) * 0.5;
        let c_is_left_of_pair = tx_c < mid_ab || pos_c == 0;

        self.sit_until.remove(&a.actor_id);
        self.sit_until.remove(&b.actor_id);
        self.sit_until.remove(&c.actor_id);
        self.recent_squad_pair = Some(Self::pair_key(&a.actor_id, &b.actor_id));
        self.active = Some(ActiveEncounter {
            actor_a: a.actor_id.clone(),
            actor_b: b.actor_id.clone(),
            actor_c: Some(c.actor_id.clone()),
            initial_hwnd_a: a.standing_hwnd,
            initial_hwnd_b: b.standing_hwnd,
            initial_hwnd_c: Some(c.standing_hwnd),
            initial_foot_y_a: a.foot_y,
            initial_foot_y_b: b.foot_y,
            initial_foot_y_c: Some(c.foot_y),
            a_is_left,
            c_is_left_of_pair,
            sep_x_a: ((tx_a - a.center_x).abs() > 4.5).then_some(tx_a),
            sep_x_b: ((tx_b - b.center_x).abs() > 4.5).then_some(tx_b),
            sep_x_c: ((tx_c - c.center_x).abs() > 4.5).then_some(tx_c),
            approach_elapsed: 0.0,
            elapsed: 0.0,
            beat_stage: 0,
            script,
        });
    }

    pub fn trigger_squad_encounter(
        &mut self,
        actors: &[SocialActorSnapshot],
        main_id: &str,
        affinity: &AffinityStore,
        lang: &str,
    ) -> bool {
        if let Some((ia, ib, ic)) = self.find_lore_circle_triplet(actors, affinity) {
            let circle_lead = Self::pair_key(&actors[ia].actor_id, &actors[ib].actor_id);
            if self.recent_squad_pair.as_ref() != Some(&circle_lead) {
                self.start_circle_encounter(&actors[ia], &actors[ib], &actors[ic], affinity, lang);
                return true;
            }
        }

        let mut main_lore: Vec<(&SocialActorSnapshot, &SocialActorSnapshot, f32)> = Vec::new();
        let mut comp_lore: Vec<(&SocialActorSnapshot, &SocialActorSnapshot, f32)> = Vec::new();
        let mut main_near: Vec<(&SocialActorSnapshot, &SocialActorSnapshot, f32)> = Vec::new();

        for i in 0..actors.len() {
            let a = &actors[i];
            if !Self::is_eligible(a) {
                continue;
            }
            for b in actors.iter().skip(i + 1) {
                if !Self::is_eligible(b) {
                    continue;
                }
                let dist = (a.center_x - b.center_x).abs() + (a.foot_y - b.foot_y).abs() * 2.0;
                let has_main = a.actor_id == main_id || b.actor_id == main_id;
                let has_lore = affinity.find_pair(&a.pet_id, &b.pet_id).is_some();
                let (first, second) = if b.actor_id == main_id { (b, a) } else { (a, b) };
                if has_main && has_lore {
                    main_lore.push((first, second, dist));
                } else if has_lore {
                    comp_lore.push((first, second, dist));
                } else if has_main {
                    main_near.push((first, second, dist));
                }
            }
        }

        let mut pool = if !main_lore.is_empty() {
            main_lore
        } else if !comp_lore.is_empty() {
            comp_lore
        } else {
            main_near
        };
        if pool.is_empty() {
            return false;
        }
        pool.sort_by(|x, y| x.2.total_cmp(&y.2));

        let chosen = if pool.len() > 1 {
            pool.iter()
                .find(|(a, b, _)| {
                    self.recent_squad_pair.as_ref() != Some(&Self::pair_key(&a.actor_id, &b.actor_id))
                })
                .copied()
                .unwrap_or(pool[0])
        } else {
            pool[0]
        };

        self.recent_squad_pair = Some(Self::pair_key(&chosen.0.actor_id, &chosen.1.actor_id));
        self.start_encounter(chosen.0, chosen.1, affinity, lang);
        true
    }

    pub(super) fn find_eligible_actor_idx(
        actors: &[SocialActorSnapshot],
        query_id: &str,
        affinity: &AffinityStore,
        exclude: &[usize],
    ) -> Option<usize> {
        let q_canon = affinity.canonical_key(query_id);
        actors.iter().enumerate().find_map(|(idx, a)| {
            if exclude.contains(&idx) || !Self::is_eligible(a) {
                return None;
            }
            let matched = a.actor_id == query_id
                || a.pet_id == query_id
                || (!q_canon.is_empty() && affinity.canonical_key(&a.pet_id) == q_canon);
            matched.then_some(idx)
        })
    }

    pub fn trigger_pair_encounter(
        &mut self,
        id_a: &str,
        id_b: &str,
        actors: &[SocialActorSnapshot],
        affinity: &AffinityStore,
        lang: &str,
    ) -> bool {
        if self.active.is_some() {
            return false;
        }
        let Some(ia) = Self::find_eligible_actor_idx(actors, id_a, affinity, &[]) else {
            return false;
        };
        let Some(ib) = Self::find_eligible_actor_idx(actors, id_b, affinity, &[ia]) else {
            return false;
        };
        let key = Self::pair_key(&actors[ia].actor_id, &actors[ib].actor_id);
        self.pair_cooldowns.remove(&key);
        self.spontaneous_cooldown = 0.0;
        self.recent_squad_pair = Some(key);
        self.start_encounter(&actors[ia], &actors[ib], affinity, lang);
        true
    }

    pub fn trigger_circle_encounter(
        &mut self,
        ids: [&str; 3],
        actors: &[SocialActorSnapshot],
        affinity: &AffinityStore,
        lang: &str,
    ) -> bool {
        let Some(ia) = Self::find_eligible_actor_idx(actors, ids[0], affinity, &[]) else {
            return false;
        };
        let Some(ib) = Self::find_eligible_actor_idx(actors, ids[1], affinity, &[ia]) else {
            return false;
        };
        let Some(ic) = Self::find_eligible_actor_idx(actors, ids[2], affinity, &[ia, ib]) else {
            return false;
        };
        self.pair_cooldowns.remove(&Self::pair_key(&actors[ia].actor_id, &actors[ib].actor_id));
        self.pair_cooldowns.remove(&Self::pair_key(&actors[ia].actor_id, &actors[ic].actor_id));
        self.pair_cooldowns.remove(&Self::pair_key(&actors[ib].actor_id, &actors[ic].actor_id));
        self.active = None;
        self.start_circle_encounter(&actors[ia], &actors[ib], &actors[ic], affinity, lang);
        true
    }

    pub(super) fn find_drop_near_pair(&self, actors: &[SocialActorSnapshot]) -> Option<(usize, usize)> {
        let mut best: Option<(usize, usize, f32)> = None;
        for (i, a) in actors.iter().enumerate() {
            if !a.just_landed || !Self::is_eligible(a) {
                continue;
            }
            for (j, b) in actors.iter().enumerate() {
                if i == j || !Self::is_eligible(b) {
                    continue;
                }
                let dx = (a.center_x - b.center_x).abs();
                let dy = (a.foot_y - b.foot_y).abs();
                if dx <= 95.0 && dy <= 48.0 {
                    if !self.pair_cooldowns.is_empty()
                        && self.pair_cooldowns.contains_key(&Self::pair_key(&a.actor_id, &b.actor_id))
                    {
                        continue;
                    }
                    if best.is_none_or(|(_, _, d)| dx < d) {
                        best = Some((i, j, dx));
                    }
                }
            }
        }
        best.map(|(i, j, _)| (i, j))
    }

    pub(super) fn same_floor_monitor(a: &SocialActorSnapshot, b: &SocialActorSnapshot) -> bool {
        a.work_left == b.work_left
            && a.work_right == b.work_right
            && (a.foot_y - b.foot_y).abs() <= 64.0
    }

    pub(super) fn find_lore_circle_triplet(
        &self,
        actors: &[SocialActorSnapshot],
        affinity: &AffinityStore,
    ) -> Option<(usize, usize, usize)> {
        let elig: Vec<usize> = actors
            .iter()
            .enumerate()
            .filter_map(|(idx, a)| Self::is_eligible(a).then_some(idx))
            .collect();
        let m = elig.len();
        if m < 3 {
            return None;
        }
        // Precompute transient per-tick pair tables (O(m^2)) so triplet scan does 0 string allocs
        // and 0 repeated affinity/cooldown lookups inside the k loop.
        let has_cds = !self.pair_cooldowns.is_empty();
        let mut same_floor = vec![false; m * m];
        let mut on_cd = vec![false; m * m];
        let mut has_bond = vec![false; m * m];
        for a in 0..m {
            let ia = elig[a];
            for b in (a + 1)..m {
                let ib = elig[b];
                let sf = Self::same_floor_monitor(&actors[ia], &actors[ib]);
                same_floor[a * m + b] = sf;
                if has_cds && sf {
                    let cd = self.pair_cooldowns.contains_key(&Self::pair_key(&actors[ia].actor_id, &actors[ib].actor_id));
                    on_cd[a * m + b] = cd;
                }
                if !on_cd[a * m + b] {
                    has_bond[a * m + b] = affinity.find_pair(&actors[ia].pet_id, &actors[ib].pet_id).is_some();
                }
            }
        }
        let mut best: Option<(usize, usize, usize, usize)> = None;
        for a in 0..m {
            for b in (a + 1)..m {
                let ab = a * m + b;
                if !same_floor[ab] || on_cd[ab] {
                    continue;
                }
                let ij = has_bond[ab];
                for c in (b + 1)..m {
                    let ac = a * m + c;
                    let bc = b * m + c;
                    if !same_floor[ac] || on_cd[ac] || on_cd[bc] {
                        continue;
                    }
                    let ik = has_bond[ac];
                    let jk = has_bond[bc];
                    let bond_count = usize::from(ij) + usize::from(ik) + usize::from(jk);
                    if bond_count < 2 {
                        continue;
                    }
                    let (ia, ib, ic) = (elig[a], elig[b], elig[c]);
                    let (a_idx, b_idx, c_idx) = if ij {
                        (ia, ib, ic)
                    } else if ik {
                        (ia, ic, ib)
                    } else {
                        (ib, ic, ia)
                    };
                    if best.is_none_or(|(_, _, _, best_bc)| bond_count > best_bc) {
                        best = Some((a_idx, b_idx, c_idx, bond_count));
                        if bond_count == 3 {
                            return Some((a_idx, b_idx, c_idx));
                        }
                    }
                }
            }
        }
        best.map(|(a, b, c, _)| (a, b, c))
    }

    pub(super) fn find_same_screen_lore_pair(
        &self,
        actors: &[SocialActorSnapshot],
        affinity: &AffinityStore,
    ) -> Option<(usize, usize)> {
        let mut cands: Vec<(usize, usize, f32)> = Vec::new();
        for i in 0..actors.len() {
            let a = &actors[i];
            if !Self::is_eligible(a) {
                continue;
            }
            for (j, b) in actors.iter().enumerate().skip(i + 1) {
                if !Self::is_eligible(b) || !Self::same_floor_monitor(a, b) {
                    continue;
                }
                if affinity.find_pair(&a.pet_id, &b.pet_id).is_none() {
                    continue;
                }
                if !self.pair_cooldowns.is_empty()
                    && self.pair_cooldowns.contains_key(&Self::pair_key(&a.actor_id, &b.actor_id))
                {
                    continue;
                }
                cands.push((i, j, (a.center_x - b.center_x).abs()));
            }
        }
        if cands.is_empty() {
            return None;
        }
        cands.sort_by(|x, y| x.2.total_cmp(&y.2));
        if cands.len() > 1 {
            if let Some(&(i, j, _)) = cands.iter().find(|&&(i, j, _)| {
                self.recent_squad_pair.as_ref()
                    != Some(&Self::pair_key(&actors[i].actor_id, &actors[j].actor_id))
            }) {
                return Some((i, j));
            }
        }
        Some((cands[0].0, cands[0].1))
    }

    pub(super) fn find_spontaneous_pair(&self, actors: &[SocialActorSnapshot]) -> Option<(usize, usize)> {
        let mut best: Option<(usize, usize, f32)> = None;
        for i in 0..actors.len() {
            let a = &actors[i];
            if !Self::is_eligible(a) {
                continue;
            }
            for (j, b) in actors.iter().enumerate().skip(i + 1) {
                if !Self::is_eligible(b) {
                    continue;
                }
                let dx = (a.center_x - b.center_x).abs();
                let dy = (a.foot_y - b.foot_y).abs();
                if dx < 140.0 && dy < 40.0 {
                    if !self.pair_cooldowns.is_empty()
                        && self.pair_cooldowns.contains_key(&Self::pair_key(&a.actor_id, &b.actor_id))
                    {
                        continue;
                    }
                    if best.is_none_or(|(_, _, d)| dx < d) {
                        best = Some((i, j, dx));
                    }
                }
            }
        }
        best.map(|(i, j, _)| (i, j))
    }
}