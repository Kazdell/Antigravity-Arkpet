use super::*;

pub(super) fn pick_variant_idx(seed: u64, count: usize, avoid_idx: Option<usize>) -> usize {
    if count <= 1 {
        return 0;
    }
    let mut idx = (seed as usize) % count;
    if avoid_idx == Some(idx) {
        idx = (idx + 1) % count;
    }
    idx
}

pub(super) fn clips_for_tone_ending(
    tone: &str,
    ending: EncounterEnding,
) -> (&'static str, &'static str, &'static str) {
    let t = tone.trim().to_ascii_lowercase();
    if t.contains("rival") || t.contains("tense") || t.contains("clash") {
        return ("special", "interact", "interact");
    }
    if t.contains("warm") || t.contains("playful") || t.contains("cheer") {
        return ("interact", "special", "interact");
    }
    if t.contains("sleep") || t.contains("rest") {
        return ("sleep", "sit", "sit");
    }
    if t.contains("calm") || t.contains("quiet") {
        return ("sit", "interact", "sit");
    }
    match ending {
        EncounterEnding::SitTogether => ("interact", "sit", "interact"),
        EncounterEnding::TurnAndPart | EncounterEnding::FlinchRetreat => {
            ("special", "interact", "interact")
        }
        EncounterEnding::SilentNod => ("interact", "interact", "interact"),
    }
}

pub(super) fn resolve_chemistry(
    a: &SocialActorSnapshot,
    b: &SocialActorSnapshot,
    affinity: &AffinityStore,
    lang: &str,
    seed: u64,
    avoid_idx: Option<usize>,
) -> (EncounterScript, usize) {
    let norm_lang = I18nStore::normalize_lang(lang);

    // Priority 1: Lore Affinity Pairs
    if let Some((pair, idx)) =
        affinity.pick_pair_script_avoiding(&a.pet_id, &b.pet_id, norm_lang, seed, avoid_idx)
    {
        let flinch_a = matches!(a.persona.archetype, PersonaArchetype::ShyReserved);
        let tone = affinity
            .find_pair(&a.pet_id, &b.pet_id)
            .map_or("", |p| p.tone.as_str());
        let (clip_a, clip_b, clip_c) = clips_for_tone_ending(tone, pair.ending);
        return (
            EncounterScript {
                line_a: pair.line_a,
                line_b: pair.line_b,
                line_c: None,
                clip_a,
                clip_b,
                clip_c,
                sig_a: pair.particle_a,
                sig_b: pair.particle_b,
                sig_c: None,
                particle_a: pair.particle_a,
                particle_b: pair.particle_b,
                particle_c: None,
                ending: pair.ending,
                flinch_a,
            },
            idx,
        );
    }

    // Priority 2: Asymmetric Role Clash (Operator x Boss & Human x Mechanical)
    let a_boss = SocialDirector::is_boss(a);
    let b_boss = SocialDirector::is_boss(b);
    if a_boss != b_boss {
        return resolve_boss_clash(a, b, a_boss, norm_lang, seed, avoid_idx);
    }

    let a_mech = SocialDirector::is_mech(a);
    let b_mech = SocialDirector::is_mech(b);
    if a_mech != b_mech {
        return resolve_mech_encounter(a, b, a_mech, norm_lang, seed, avoid_idx);
    }

    // Priority 3: 9x9 PersonaArchetype Matrix
    resolve_archetype_matrix(a.persona.archetype, b.persona.archetype, norm_lang, seed, avoid_idx)
}

pub(super) fn resolve_boss_clash(
    a: &SocialActorSnapshot,
    b: &SocialActorSnapshot,
    a_is_boss: bool,
    lang: &str,
    seed: u64,
    avoid_idx: Option<usize>,
) -> (EncounterScript, usize) {
    let op = if a_is_boss { b } else { a };
    let op_arch = op.persona.archetype;

    let (pool, ending, is_shy): (&[(&str, &str)], EncounterEnding, bool) = match (op_arch, lang) {
        (PersonaArchetype::ShyReserved, "en") => (
            &[
                ("Out of the way.", "S-sorry! Moving right now...!"),
                ("You're blocking the line of sight.", "Ah, pardon me! I'll step aside!"),
                ("Hold your nerve, or step back.", "Y-yes! Stepping back...!"),
            ],
            EncounterEnding::FlinchRetreat,
            true,
        ),
        (PersonaArchetype::ShyReserved, "zh") => (
            &[
                ("让开。", "对、对不起！我马上让开……！"),
                ("你挡住视线了。", "啊，抱歉！我这就退到一边！"),
                ("站不稳就退下。", "是、是……我马上走！"),
            ],
            EncounterEnding::FlinchRetreat,
            true,
        ),
        (PersonaArchetype::ShyReserved, _) => (
            &[
                ("Tránh đường.", "X-xin lỗi! Tôi tránh ngay đây...!"),
                ("Ngươi chắn tầm nhìn rồi.", "A, xin lỗi! Tôi lùi sang bên ngay!"),
                ("Không giữ nổi bình tĩnh thì lùi lại.", "V-vâng! Tôi lùi ngay ạ...!"),
            ],
            EncounterEnding::FlinchRetreat,
            true,
        ),

        (PersonaArchetype::FieryHotheaded | PersonaArchetype::CoolStoic | PersonaArchetype::VeteranMature, "en") => (
            &[
                ("Sheathe that weapon. Not here.", "Keep your distance and we're fine."),
                ("Hmph. Still carrying Rhodes Island steel?", "You're one to talk. Watch your step."),
                ("Don't block the corridor.", "Speak for yourself. Move along."),
                ("A truce doesn't make us allies.", "Good. Easier that way."),
            ],
            EncounterEnding::TurnAndPart,
            false,
        ),
        (PersonaArchetype::FieryHotheaded | PersonaArchetype::CoolStoic | PersonaArchetype::VeteranMature, "zh") => (
            &[
                ("收起武器，这里不交手。", "只要你别惹事，大家相安无事。"),
                ("哼，还带着罗德岛的铁器？", "彼此彼此，管好你自己就行。"),
                ("别挡着路。", "这话留给你自己吧，走开。"),
                ("停战不代表我们是同伴。", "正合我意，省事。"),
            ],
            EncounterEnding::TurnAndPart,
            false,
        ),
        (PersonaArchetype::FieryHotheaded | PersonaArchetype::CoolStoic | PersonaArchetype::VeteranMature, _) => (
            &[
                ("Thu vũ khí lại. Ở đây không giao chiến.", "Giữ đúng khoảng cách là được."),
                ("Hừ, vẫn kè kè vũ khí Rhodes Island à?", "Ngươi cũng vậy thôi. Coi chừng bước đi đấy."),
                ("Đừng chắn lối.", "Tự lo phần ngươi đi. Tránh ra."),
                ("Đình chiến không có nghĩa là đồng đội.", "Tốt. Đỡ phiền."),
            ],
            EncounterEnding::TurnAndPart,
            false,
        ),

        (PersonaArchetype::ScholarTactician, "en") => (
            &[
                ("Stop staring like you're reading a dossier.", "Merely checking Originium output. Carry on."),
                ("Taking notes again, Rhodes tactician?", "Habit. Unusual Arts signatures are hard to ignore."),
                ("Keep your theories to yourself.", "Fair. Today's record stays blank."),
            ],
            EncounterEnding::SilentNod,
            false,
        ),
        (PersonaArchetype::ScholarTactician, "zh") => (
            &[
                ("别用看档案的眼神盯着我。", "只是确认一下源石出力罢了，请便。"),
                ("又在记笔记了，罗德岛的战术官？", "职业习惯，罕见的源石技艺确实值得记录。"),
                ("少拿我做推演。", "明白，今天的记录就留白吧。"),
            ],
            EncounterEnding::SilentNod,
            false,
        ),
        (PersonaArchetype::ScholarTactician, _) => (
            &[
                ("Đừng nhìn ta như đang đọc hồ sơ thế.", "Chỉ đo qua chỉ số Originium thôi. Cứ tự nhiên."),
                ("Lại ghi chép nữa à, quân sư Rhodes?", "Thói quen thôi. Chỉ số Arts cỡ này hiếm gặp lắm."),
                ("Giữ mấy giả thuyết đó cho riêng mình đi.", "Được. Hôm nay không ghi gì cả."),
            ],
            EncounterEnding::SilentNod,
            false,
        ),

        (_, "en") => (
            &[
                ("Keep your distance, Rhodes operator.", "Relax, I'm off duty right now."),
                ("Aren't you straying too close?", "Doctor said no fighting in the base zone."),
                ("Hmph. Quiet sector today.", "Beats getting caught in a sandstorm."),
                ("Move along unless you want trouble.", "Heading back to the dorms anyway—see ya."),
            ],
            EncounterEnding::FlinchRetreat,
            false,
        ),
        (_, "zh") => (
            &[
                ("离远点，罗德岛干员。", "放轻松，我现在可没在执勤。"),
                ("靠得太近了吧？", "博士规定基地内禁止动武嘛。"),
                ("哼，今天这片区倒是安静。", "总比在风沙里赶路强多啦。"),
                ("不想惹麻烦就走开。", "正好回宿舍休息，拜拜。"),
            ],
            EncounterEnding::FlinchRetreat,
            false,
        ),
        (_, _) => (
            &[
                ("Giữ khoảng cách đi, đặc vụ Rhodes.", "Bình tĩnh nào, tôi đang hết ca trực rồi."),
                ("Đứng gần hơi quá rồi đấy.", "Doctor cấm đánh nhau trong khu sinh hoạt mà."),
                ("Hừ. Hôm nay khu này yên tĩnh phết.", "Đỡ hơn chui đầu vào bão cát nhiều."),
                ("Không muốn phiền phức thì tránh ra.", "Tôi cũng đang về ký túc xá đây, chào nhé."),
            ],
            EncounterEnding::FlinchRetreat,
            false,
        ),
    };

    let idx = pick_variant_idx(seed, pool.len(), avoid_idx);
    let (boss_line, op_line) = pool[idx];
    let final_ending = if is_shy {
        EncounterEnding::FlinchRetreat
    } else if matches!(op_arch, PersonaArchetype::GentleWarm | PersonaArchetype::CheerfulEnergetic)
        && idx >= 2
    {
        EncounterEnding::SilentNod
    } else {
        ending
    };

    let script = if a_is_boss {
        EncounterScript {
            line_a: boss_line.into(),
            line_b: op_line.into(),
            line_c: None,
            clip_a: "special",
            clip_b: "interact",
            clip_c: "interact",
            sig_a: ParticleKind::DarkSigil,
            sig_b: ParticleKind::Exclaim,
            sig_c: None,
            particle_a: ParticleKind::DarkSigil,
            particle_b: if is_shy { ParticleKind::SweatDrop } else { ParticleKind::AngerMark },
            particle_c: None,
            ending: final_ending,
            flinch_a: false,
        }
    } else {
        EncounterScript {
            line_a: op_line.into(),
            line_b: boss_line.into(),
            line_c: None,
            clip_a: "interact",
            clip_b: "special",
            clip_c: "interact",
            sig_a: ParticleKind::Exclaim,
            sig_b: ParticleKind::DarkSigil,
            sig_c: None,
            particle_a: if is_shy { ParticleKind::SweatDrop } else { ParticleKind::AngerMark },
            particle_b: ParticleKind::DarkSigil,
            particle_c: None,
            ending: final_ending,
            flinch_a: is_shy || final_ending == EncounterEnding::FlinchRetreat,
        }
    };
    (script, idx)
}

pub(super) fn resolve_mech_encounter(
    a: &SocialActorSnapshot,
    b: &SocialActorSnapshot,
    a_is_mech: bool,
    lang: &str,
    seed: u64,
    avoid_idx: Option<usize>,
) -> (EncounterScript, usize) {
    let human = if a_is_mech { b } else { a };
    let human_arch = human.persona.archetype;
    let is_scholar = human_arch == PersonaArchetype::ScholarTactician;
    let is_warm = matches!(
        human_arch,
        PersonaArchetype::GentleWarm | PersonaArchetype::CheerfulEnergetic
    );

    let (pool, ending): (&[(&str, &str)], EncounterEnding) = match (is_scholar, is_warm, lang) {
        (true, _, "en") => (
            &[
                ("Diagnostics nominal! Ready for routine maintenance check.", "Good. Hold still while I inspect your thermal sensors."),
                ("Battery efficiency at 97.4%! Awaiting Calibration.", "Impressive. Let me log that voltage curve real quick."),
                ("Core fan RPM stable. Dust accumulation: minimal.", "Closure will be thrilled—your armor seals held up cleanly."),
            ],
            EncounterEnding::SilentNod,
        ),
        (true, _, "zh") => (
            &[
                ("自检正常！随时准备接受例行维护检查。", "很好，别动，我检查一下你的热感模块。"),
                ("电量效率 97.4%！等待校准指令！", "不错，我顺手把这段电压曲线记录下来。"),
                ("核心散热转速稳定，灰尘附着极少。", "看来可露希尔的防尘涂装发挥作用了。"),
            ],
            EncounterEnding::SilentNod,
        ),
        (true, _, _) => (
            &[
                ("Thông số ổn định! Sẵn sàng kiểm tra bảo trì định kỳ.", "Tốt lắm, đứng yên để tôi kiểm tra cảm biến nhiệt."),
                ("Hiệu suất pin đạt 97.4%! Đang chờ hiệu chuẩn!", "Ấn tượng đấy, để tôi ghi nhanh đường cong điện áp lại."),
                ("Quạt tản nhiệt chạy êm, lượng bụi bám ở mức tối thiểu.", "Closure chắc vui lắm — lớp phớt chống bụi giữ rất tốt."),
            ],
            EncounterEnding::SilentNod,
        ),
        (false, true, "en") => (
            &[
                ("BEEP! Friendly unit detected—boosting cheer subroutine!", "Haha, look how shiny your chassis is today!"),
                ("Sensors detect high morale! Shall I play victory chimes?", "Go right ahead! Having you around makes the shift fly by!"),
                ("Rolling smoothly! Zero obstacles on this desktop!", "Careful near the window edge—let's take a breather here!"),
            ],
            EncounterEnding::SitTogether,
        ),
        (false, true, "zh") => (
            &[
                ("嘀！检测到友好单位——启动鼓舞子程序！", "哈哈，今天你的外壳擦得真亮呀！"),
                ("传感器显示士气高涨！要播放胜利提示音吗？", "好呀！有你在旁边执勤，气氛都热闹多啦！"),
                ("履带运转顺滑！桌面路径一切畅通！", "小心别滑出窗口边缘，先在这儿歇口气吧！"),
            ],
            EncounterEnding::SitTogether,
        ),
        (false, true, _) => (
            &[
                ("BÍP! Phát hiện đồng đội thân thiện — bật chế độ cổ vũ!", "Haha, hôm nay lớp vỏ của cậu sáng bóng ghê luôn đó!"),
                ("Cảm biến báo tinh thần đang cao! Phát nhạc chiến thắng nhé?", "Triển luôn đi! Có cậu chạy quanh đây thấy vui hẳn!"),
                ("Bánh xích vận hành trơn tru! Đường băng thông thoáng!", "Cẩn thận mép cửa sổ đấy, nghỉ chân chút với mình nào!"),
            ],
            EncounterEnding::SitTogether,
        ),
        (_, _, "en") => (
            &[
                ("BEEP! Thermal output rising—full speed ahead!", "Whoa, easy with those sparks right next to me!"),
                ("Target: clear desktop sector! Out of the lane!", "Hey! Watch where you're steering those treads!"),
                ("Patrol log updated. No slacking permitted!", "Got it, got it—just don't ram my boots again!"),
            ],
            EncounterEnding::TurnAndPart,
        ),
        (_, _, "zh") => (
            &[
                ("嘀！核心出力上升——全速前进！", "喂，别在我旁边乱冒火花啊！"),
                ("目标：清理桌面扇区！前方请让道！", "喂！看着点你的履带往哪儿压呢！"),
                ("巡逻日志已更新，禁止偷懒！", "知道了知道了——别再撞我脚背就行！"),
            ],
            EncounterEnding::TurnAndPart,
        ),
        (_, _, _) => (
            &[
                ("BÍP! Công suất nhiệt tăng cao — tiến lên hết tốc lực!", "Khoan đã, đừng phóng tia lửa sát bên tôi chứ!"),
                ("Mục tiêu: dọn trống hành lang desktop! Xin nhường đường!", "Này! Ngó chừng bánh xích cậu cán vào chân tôi bây giờ!"),
                ("Đã cập nhật nhật ký tuần tra. Nghiêm cấm lơ là!", "Biết rồi, biết rồi — miễn đừng húc vào gót giày tôi nữa!"),
            ],
            EncounterEnding::TurnAndPart,
        ),
    };

    let idx = pick_variant_idx(seed, pool.len(), avoid_idx);
    let (mech_line, human_line) = pool[idx];

    let script = if a_is_mech {
        EncounterScript {
            line_a: mech_line.into(),
            line_b: human_line.into(),
            line_c: None,
            clip_a: "special",
            clip_b: "interact",
            clip_c: "interact",
            sig_a: ParticleKind::TechPulse,
            sig_b: ParticleKind::Exclaim,
            sig_c: None,
            particle_a: ParticleKind::TechPulse,
            particle_b: if is_scholar || is_warm {
                ParticleKind::Sparkle
            } else {
                ParticleKind::SweatDrop
            },
            particle_c: None,
            ending,
            flinch_a: false,
        }
    } else {
        EncounterScript {
            line_a: human_line.into(),
            line_b: mech_line.into(),
            line_c: None,
            clip_a: "interact",
            clip_b: "special",
            clip_c: "interact",
            sig_a: ParticleKind::Exclaim,
            sig_b: ParticleKind::TechPulse,
            sig_c: None,
            particle_a: if is_scholar || is_warm {
                ParticleKind::Sparkle
            } else {
                ParticleKind::SweatDrop
            },
            particle_b: ParticleKind::TechPulse,
            particle_c: None,
            ending,
            flinch_a: false,
        }
    };
    (script, idx)
}

pub(super) fn resolve_archetype_matrix(
    a: PersonaArchetype,
    b: PersonaArchetype,
    lang: &str,
    seed: u64,
    avoid_idx: Option<usize>,
) -> (EncounterScript, usize) {
    use PersonaArchetype::*;

    let (ending, flinch_a) = match (a, b) {
        (GentleWarm, GentleWarm | CheerfulEnergetic | VeteranMature | ShyReserved | ScholarTactician)
        | (CheerfulEnergetic | VeteranMature | ShyReserved | ScholarTactician, GentleWarm)
        | (CheerfulEnergetic, CheerfulEnergetic)
        | (ShyReserved, ShyReserved) => (EncounterEnding::SitTogether, false),

        (FieryHotheaded, FieryHotheaded | CoolStoic | CheerfulEnergetic)
        | (CheerfulEnergetic | CoolStoic, FieryHotheaded) => (EncounterEnding::TurnAndPart, false),

        (ShyReserved, FieryHotheaded | BossImposing) => (EncounterEnding::FlinchRetreat, true),
        (FieryHotheaded | BossImposing, ShyReserved) => (EncounterEnding::FlinchRetreat, false),

        _ => (EncounterEnding::SilentNod, false),
    };

    let (sig_a, pa) = matrix_particles(a, b);
    let (sig_b, pb) = matrix_particles(b, a);
    let (line_a, line_b, picked_idx) = matrix_dialogue(a, b, lang, seed, avoid_idx);

    let (clip_a, clip_b, clip_c) = clips_for_tone_ending("", ending);
    (
        EncounterScript {
            line_a,
            line_b,
            line_c: None,
            clip_a,
            clip_b,
            clip_c,
            sig_a,
            sig_b,
            sig_c: None,
            particle_a: pa,
            particle_b: pb,
            particle_c: None,
            ending,
            flinch_a,
        },
        picked_idx,
    )
}

pub(super) fn matrix_particles(self_arch: PersonaArchetype, other: PersonaArchetype) -> (ParticleKind, ParticleKind) {
    use PersonaArchetype::*;
    match (self_arch, other) {
        (GentleWarm, _) => (ParticleKind::Sparkle, ParticleKind::Heart),
        (CheerfulEnergetic, _) => (ParticleKind::MusicNote, ParticleKind::Sparkle),
        (FieryHotheaded, CheerfulEnergetic | FieryHotheaded | CoolStoic) => {
            (ParticleKind::AngerMark, ParticleKind::AngerMark)
        }
        (FieryHotheaded, _) => (ParticleKind::Exclaim, ParticleKind::AngerMark),
        (ShyReserved, FieryHotheaded | BossImposing) => (ParticleKind::Exclaim, ParticleKind::SweatDrop),
        (ShyReserved, _) => (ParticleKind::Ellipsis, ParticleKind::SweatDrop),
        (ScholarTactician, _) => (ParticleKind::Exclaim, ParticleKind::Sparkle),
        (BossImposing, _) => (ParticleKind::DarkSigil, ParticleKind::DarkSigil),
        (MechanicalUnit, _) => (ParticleKind::TechPulse, ParticleKind::TechPulse),
        (CoolStoic | VeteranMature, _) => (ParticleKind::Ellipsis, ParticleKind::Ellipsis),
    }
}

pub(super) fn matrix_dialogue(
    a: PersonaArchetype,
    b: PersonaArchetype,
    lang: &str,
    seed: u64,
    avoid_idx: Option<usize>,
) -> (String, String, usize) {
    use PersonaArchetype::*;
    let pair_pool: Option<&[(&str, &str)]> = match (a, b, lang) {
        (FieryHotheaded, FieryHotheaded, "en") => Some(&[
            ("Out of my way! You're blocking the lane!", "Watch where you're walking yourself!"),
            ("Bet I finish patrol faster than you!", "Dream on. Let's race!"),
            ("Tch, move it already.", "You move first!"),
        ]),
        (FieryHotheaded, FieryHotheaded, "zh") => Some(&[
            ("让开，你挡道了！", "明明是你自己不看路！"),
            ("我肯定比你先巡完这圈！", "做梦，有本事比比看！"),
            ("切，快点让开。", "要让也是你先让！"),
        ]),
        (FieryHotheaded, FieryHotheaded, _) => Some(&[
            ("Tránh ra coi, cậu chắn hết lối rồi!", "Cậu tự đi không nhìn đường thì có!"),
            ("Cá là tôi tuần tra xong trước cậu!", "Đừng mơ. Đua thử xem!"),
            ("Chậc, nhường đường coi.", "Cậu tránh trước đi!"),
        ]),

        (CheerfulEnergetic, FieryHotheaded, "en") => Some(&[
            ("Hey! Wanna race to the other edge?", "Too noisy! Keep your voice down!"),
            ("Break time! Grab a snack from the canteen?", "Only if you quit shouting in my ear."),
            ("Yo, why the scowl? Shift's almost over!", "Tch... quit grinning right at me."),
        ]),
        (CheerfulEnergetic, FieryHotheaded, "zh") => Some(&[
            ("嘿，要不要赛跑到屏幕那头？", "吵死了！小声点！"),
            ("休息时间到！去食堂买点零食不？", "别在我耳边大喊大叫我就去。"),
            ("干嘛板着脸呀，快换班了！", "切……少冲我傻笑。"),
        ]),
        (CheerfulEnergetic, FieryHotheaded, _) => Some(&[
            ("Này! Chạy đua sang mép bên kia không?", "Ồn quá đấy! Nói nhỏ thôi!"),
            ("Đến giờ nghỉ rồi, xuống căng-tin ăn vặt không?", "Miễn cậu đừng hét sát tai tôi nữa."),
            ("Ơ kìa, sao mặt nhăn thế? Sắp hết ca rồi!", "Chậc... đừng có cười ngay trước mặt tôi."),
        ]),

        (ShyReserved, FieryHotheaded, "en") => Some(&[
            ("Eek—! I-I'll step aside right away!", "Uh... Didn't mean to scare you."),
            ("S-sorry! Did I bump into you?", "No, you're fine. Keep walking."),
            ("P-please go ahead first...!", "Stop shrinking back—I'm not mad."),
        ]),
        (ShyReserved, FieryHotheaded, "zh") => Some(&[
            ("呀——！我、我马上让开！", "呃……我也没打算吓你。"),
            ("抱、抱歉！我撞到你了吗？", "没有，没事，走你的吧。"),
            ("请、请您先走……！", "别老往后缩，我又没生气。"),
        ]),
        (ShyReserved, FieryHotheaded, _) => Some(&[
            ("Á—! T-tôi tránh đường ngay đây!", "Ơ... Tôi đâu có định dọa cậu."),
            ("X-xin lỗi! Tôi có đụng trúng cậu không?", "Không sao. Đi tiếp đi."),
            ("X-xin mời đi trước ạ...!", "Đừng co rúm lại nữa — tôi có cáu đâu."),
        ]),

        (GentleWarm, CoolStoic, "en") => Some(&[
            ("Long shift today. Care for some hot tea?", "I'm fine. ...Actually, one cup works."),
            ("Don't skip break time again.", "Noted. Just finishing this patrol."),
            ("Need a bandage or spare supplies?", "No injuries. Thanks for checking."),
        ]),
        (GentleWarm, CoolStoic, "zh") => Some(&[
            ("今天值班辛苦了，来杯热茶吗？", "没事……不过一杯倒也行。"),
            ("别又跳过休息时间了。", "明白，巡完这趟就歇。"),
            ("需要绷带或备用补给吗？", "没有受伤，谢了。"),
        ]),
        (GentleWarm, CoolStoic, _) => Some(&[
            ("Hôm nay trực hơi lâu rồi, uống tách trà nóng không?", "Không sao... Mà thôi, một tách cũng được."),
            ("Đừng có bỏ bữa nghỉ giữa ca nữa đấy.", "Rõ. Hết vòng này tôi nghỉ."),
            ("Có cần băng gạc hay tiếp tế thêm không?", "Không bị thương. Cảm ơn đã hỏi."),
        ]),

        (CheerfulEnergetic, CoolStoic, "en") => Some(&[
            ("Bet I can make you laugh before noon!", "Save your breath. Focus on the route."),
            ("Want an Originium-free candy?", "...Fine. Leave it on the desk."),
            ("Whoa, so serious! Take five already!", "I'll rest when the shift ends."),
        ]),
        (CheerfulEnergetic, CoolStoic, "zh") => Some(&[
            ("打赌中午前我能把你逗笑！", "省省力气，专心看路。"),
            ("要不要尝一颗无源石糖果？", "……放这儿吧，谢了。"),
            ("哇，别这么严肃嘛，歇五分钟！", "值完这班再说。"),
        ]),
        (CheerfulEnergetic, CoolStoic, _) => Some(&[
            ("Cá là trước trưa mình chọc cậu cười được!", "Đỡ tốn hơi đi. Lo đường tuần tra kìa."),
            ("Ăn kẹo không? Mới mua ở căng-tin đó!", "...Được rồi. Để đấy đi."),
            ("Ui, nghiêm túc quá vậy! Nghỉ năm phút đi!", "Hết ca tôi tự nghỉ."),
        ]),

        (VeteranMature, CheerfulEnergetic, "en") => Some(&[
            ("Slow down, rookie. Save stamina for later.", "Aye-aye, senior! Watch my pace!"),
            ("Good energy—just don't trip over a taskbar.", "Haha, my footing's rock solid!"),
            ("Break bell's about to ring. Grab a seat.", "Sweet! Got any old field stories?"),
        ]),
        (VeteranMature, CheerfulEnergetic, "zh") => Some(&[
            ("慢点跑，新人，留着体力后面用。", "遵命前辈！看我步子稳得很！"),
            ("精神不错，别被任务栏绊倒就行。", "哈哈，我脚下功夫稳着呢！"),
            ("快到休息时间了，坐下喘口气。", "太好啦！前辈讲讲以前的事呗？"),
        ]),
        (VeteranMature, CheerfulEnergetic, _) => Some(&[
            ("Chậm lại chút, lính mới. Để dành sức cho hiệp sau.", "Rõ thưa tiền bối! Nhịp của em chuẩn lắm!"),
            ("Năng lượng tốt đấy, đừng vấp taskbar là được.", "Haha, chân em vững cực kỳ luôn!"),
            ("Sắp tới giờ nghỉ rồi, ngồi xuống thở chút đi.", "Tuyệt! Tiền bối kể chuyện chiến trường cũ đi!"),
        ]),

        (BossImposing, BossImposing, "en") => Some(&[
            ("Two commanders on one sector. Stay on your side.", "Hmph. Mind your own territory."),
            ("Still haven't lost that edge, I see.", "Neither have you. Keep walking."),
            ("No point clashing here.", "Agreed. Don't cross the line."),
        ]),
        (BossImposing, BossImposing, "zh") => Some(&[
            ("同一片区容不下两位统御者，守好你自己那半边。", "哼，管好你自己的领地吧。"),
            ("你的锋芒倒是一点没减。", "彼此彼此，继续走你的路。"),
            ("在这里交手毫无意义。", "赞同，别越界就行。"),
        ]),
        (BossImposing, BossImposing, _) => Some(&[
            ("Hai kẻ đứng đầu chung một khu vực. Giữ đúng phần sân của ngươi.", "Hừ. Lo phần đất của ngươi trước đi."),
            ("Khí thế của ngươi vẫn chưa sứt mẻ chút nào nhỉ.", "Ngươi cũng thế thôi. Đi tiếp đi."),
            ("Giao chiến ở đây chẳng ích gì.", "Phải. Đừng bước qua ranh giới."),
        ]),

        (MechanicalUnit, MechanicalUnit, "en") => Some(&[
            ("BEEP! Firmware checksum match: 100%.", "BEEP! Sync complete. Patrol optimal!"),
            ("Battery at 88%. Need a recharge port?", "Negative. Ready for next shift!"),
            ("Obstacle scan: zero bugs on taskbar.", "Acknowledged! Reporting to Closure!"),
        ]),
        (MechanicalUnit, MechanicalUnit, "zh") => Some(&[
            ("嘀！固件校验一致：100%。", "嘀！同步完成，巡逻效率最佳！"),
            ("电量 88%，需要充电接口吗？", "不需要，随时可以执行下一班！"),
            ("障碍扫描：任务栏无异常。", "收到！正在向可露希尔汇报！"),
        ]),
        (MechanicalUnit, MechanicalUnit, _) => Some(&[
            ("BÍP! Kiểm tra firmware trùng khớp: 100%.", "BÍP! Đồng bộ hoàn tất. Tối ưu tuần tra!"),
            ("Pin còn 88%. Có cần sạc dự phòng không?", "Không cần. Sẵn sàng cho ca tiếp theo!"),
            ("Quét vật cản: taskbar sạch bóng.", "Đã rõ! Đang báo cáo về cho Closure!"),
        ]),

        _ => None,
    };

    if let Some(pool) = pair_pool {
        let idx = pick_variant_idx(seed, pool.len(), avoid_idx);
        return (pool[idx].0.to_string(), pool[idx].1.to_string(), idx);
    }

    let va = pick_variant_idx(seed, 4, avoid_idx);
    let vb = ((seed >> 8) as usize) % 4;
    (
        opening_line(a, lang, va).to_string(),
        reply_line(b, lang, vb).to_string(),
        va,
    )
}
