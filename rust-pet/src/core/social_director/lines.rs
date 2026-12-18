use super::*;

pub(super) fn opening_line(arch: PersonaArchetype, lang: &str, variant: usize) -> &'static str {
    use PersonaArchetype::*;
    let list: [&'static str; 4] = match (arch, lang) {
        (GentleWarm, "en") => [
            "Short break? Feel free to sit here.",
            "Everything good on your patrol route?",
            "Don't overwork yourself today, alright?",
            "I brought spare water from the canteen.",
        ],
        (CheerfulEnergetic, "en") => [
            "Hey! Just wrapped up my patrol!",
            "Yo! Quiet shift on your end too?",
            "Snacks are stocked in the break room!",
            "Tag, you're up next for perimeter watch!",
        ],
        (CoolStoic, "en") => [
            "Sector clear. Stay sharp.",
            "Passing through. Status nominal?",
            "Keep an eye on the perimeter.",
            "Off duty in ten. Hold the line.",
        ],
        (VeteranMature, "en") => [
            "Steady pace. How's the shift?",
            "Good to see reliable backup around.",
            "Pace yourself—still a long shift ahead.",
            "Check your gear before heading back out.",
        ],
        (FieryHotheaded, "en") => [
            "Hey! Don't slack off on patrol!",
            "Out of the way or pick up the pace!",
            "Need backup over here or what?",
            "Move it—base perimeter won't guard itself!",
        ],
        (ScholarTactician, "en") => [
            "Interesting—our patrol intervals just synced.",
            "Cross-squad logistics look smoother today.",
            "Got a minute to compare field notes?",
            "Tracking ambient data. Anything unusual?",
        ],
        (ShyReserved, "en") => [
            "Um, hello... Hope I'm not blocking the way.",
            "Oh, good shift... Everything going smoothly?",
            "Er, nice seeing someone else on duty here.",
            "Excuse me... is this spot taken?",
        ],
        (BossImposing, "en") => [
            "Watch your step.",
            "Keep your distance from my flank.",
            "Hmph. Maintain order here.",
            "Speak only if it's worth my time.",
        ],
        (MechanicalUnit, "en") => [
            "BEEP! Proximity within nominal bounds.",
            "Unit online. Any maintenance requests?",
            "Patrol log updated. Path clear!",
            "Telemetry synced. Carrying on!",
        ],

        (GentleWarm, "zh") => [
            "休息一下吗？这边正好有空位。",
            "你那边巡逻还顺利吗？",
            "今天可别太拼过头了。",
            "我从食堂多带了瓶水过来。",
        ],
        (CheerfulEnergetic, "zh") => [
            "嗨！我刚巡逻完回来！",
            "哟！你那边值班也挺清闲吧？",
            "休息室刚补了一批零食哦！",
            "换岗啦，接下来交给你盯着咯！",
        ],
        (CoolStoic, "zh") => [
            "区域正常，保持警戒。",
            "例行路过。情况稳定？",
            "留意周边动静。",
            "还有十分钟换班，稳住。",
        ],
        (VeteranMature, "zh") => [
            "节奏不错，今天值班还顺利吗？",
            "有靠谱的人在旁边守着确实省心。",
            "别急着冲太快，班还长着呢。",
            "出门前记得再检查一遍装备。",
        ],
        (FieryHotheaded, "zh") => [
            "喂，执勤别偷懒啊！",
            "让道，要不就跟上速度！",
            "需不需要帮忙？快说！",
            "麻利点，防线可不会自己巡逻！",
        ],
        (ScholarTactician, "zh") => [
            "有意思，我们的巡逻周期刚好交汇了。",
            "今天跨队调度效率比昨天高。",
            "方便对一下外勤笔记吗？",
            "例行采集数据，你这边有异常吗？",
        ],
        (ShyReserved, "zh") => [
            "那个、你好……没挡到你路吧？",
            "啊，执勤辛苦了……一切顺利吗？",
            "原、原来你也在这一带值班呀。",
            "请问……这里有人坐吗？",
        ],
        (BossImposing, "zh") => [
            "走路看清脚下。",
            "离我侧翼远点。",
            "哼，守好规矩。",
            "没事别来搭话。",
        ],
        (MechanicalUnit, "zh") => [
            "嘀！距离处于安全阈值内。",
            "单元在线，需要支援请呼叫！",
            "巡逻日志已更新，道路畅通！",
            "遥测同步完成，继续作业！",
        ],

        (GentleWarm, _) => [
            "Nghỉ chân chút không? Góc này khá thoáng đấy.",
            "Tuyến tuần tra bên cậu ổn cả chứ?",
            "Hôm nay đừng làm quá sức đấy nhé.",
            "Mình có cầm dư chai nước từ căng-tin này.",
        ],
        (CheerfulEnergetic, _) => [
            "Chào! Mình vừa đi hết vòng tuần tra xong!",
            "Ê! Bên cậu trực ca cũng êm ả chứ?",
            "Phòng nghỉ mới tiếp tế đồ ăn vặt đó!",
            "Đổi ca nhé, tới lượt cậu canh góc này đấy!",
        ],
        (CoolStoic, _) => [
            "Khu vực an toàn. Giữ cảnh giác.",
            "Đi ngang thôi. Mọi thứ ổn định chứ?",
            "Để ý xung quanh đi.",
            "Còn mười phút đổi ca. Giữ vị trí.",
        ],
        (VeteranMature, _) => [
            "Giữ nhịp ổn đấy. Ca trực thế nào?",
            "Có đồng đội cứng tay đứng cạnh cũng đỡ mệt.",
            "Chia sức hợp lý đi, ca trực còn dài.",
            "Kiểm tra lại trang bị trước khi đi tiếp nhé.",
        ],
        (FieryHotheaded, _) => [
            "Này, trực ca đừng có lơ là đấy!",
            "Tránh đường hoặc tăng tốc lên coi!",
            "Có cần phụ một tay không thì bảo?",
            "Nhanh chân lên — vành đai đâu tự canh được!",
        ],
        (ScholarTactician, _) => [
            "Trùng hợp thật, nhịp tuần tra vừa khớp lịch.",
            "Hôm nay luồng phối hợp liên đội khá mượt.",
            "Rảnh một phút đối chiếu ghi chép thực địa không?",
            "Đang đo dữ liệu môi trường. Có gì bất thường không?",
        ],
        (ShyReserved, _) => [
            "Ưm, chào cậu... Mong là không chắn đường.",
            "Ơ, trực ca vất vả rồi... Bên cậu ổn chứ?",
            "À, hóa ra cậu cũng trực ở khu này ạ.",
            "Xin lỗi... chỗ này có ai ngồi chưa ạ?",
        ],
        (BossImposing, _) => [
            "Bước đi cẩn trọng.",
            "Tránh xa mạn sườn của ta ra.",
            "Hừ. Giữ kỷ luật ở đây.",
            "Không có việc cần thì đừng bắt chuyện.",
        ],
        (MechanicalUnit, _) => [
            "BÍP! Khoảng cách nằm trong ngưỡng an toàn.",
            "Đơn vị trực tuyến! Cần hỗ trợ gì không?",
            "Đã cập nhật nhật ký tuần tra. Đường thông thoáng!",
            "Đồng bộ xong! Tiếp tục nhiệm vụ!",
        ],
    };
    list[variant % list.len()]
}

pub(super) fn reply_line(arch: PersonaArchetype, lang: &str, variant: usize) -> &'static str {
    use PersonaArchetype::*;
    let list: [&'static str; 4] = match (arch, lang) {
        (GentleWarm, "en") => [
            "Thanks. A short break sounds good.",
            "All clear here too. Take it easy.",
            "Sure—let's catch our breath for a minute.",
            "Oh, thank you! Right on time.",
        ],
        (CheerfulEnergetic, "en") => [
            "Count me in! Shift's a breeze together!",
            "Roger that! Let's keep moving!",
            "Oh nice! Save one for me!",
            "Haha, you've got a deal!",
        ],
        (CoolStoic, "en") => [
            "Understood. Back to post.",
            "All clear. Moving on.",
            "Got it.",
            "Acknowledged. Stay alert.",
        ],
        (VeteranMature, "en") => [
            "Good. Catch your breath while it's quiet.",
            "Same here. Keep your guard up.",
            "Appreciate it. Watch your six.",
            "Fair enough. Let's wrap this shift cleanly.",
        ],
        (FieryHotheaded, "en") => [
            "Tch, fine! Just don't slow me down!",
            "Got it, got it—keep moving!",
            "Hah, try keeping up with me!",
            "Alright then! Back to work!",
        ],
        (ScholarTactician, "en") => [
            "Noted. Logging that observation.",
            "Interesting. Cross-team data is useful.",
            "Agreed. Let's sync schedules next shift.",
            "All nominal on my instruments.",
        ],
        (ShyReserved, "en") => [
            "Y-yes... Thank you!",
            "Ah, everything's clear on my side too.",
            "N-no, it's open—go right ahead!",
            "Okay... I'll keep watch carefully.",
        ],
        (BossImposing, "en") => [
            "Hm. Keep it that way.",
            "Adequate.",
            "Do not test my patience.",
            "See that you remember it.",
        ],
        (MechanicalUnit, "en") => [
            "Acknowledged! Telemetry synced!",
            "Confirmed! Ready for dispatch!",
            "Roger! Efficiency up 12%!",
            "Logged! Have a productive patrol!",
        ],

        (GentleWarm, "zh") => [
            "谢谢，刚好歇一会儿。",
            "我这边也一切正常，别太累啦。",
            "好呀，稍微喘口气吧。",
            "哎呀，谢谢你！来得真及时。",
        ],
        (CheerfulEnergetic, "zh") => [
            "好啊！一起值班轻松多了！",
            "收到！继续前进咯！",
            "太棒了！帮我留一份！",
            "哈哈，一言为定！",
        ],
        (CoolStoic, "zh") => [
            "明白，回岗位了。",
            "一切正常，继续巡逻。",
            "知道了。",
            "收到，保持警戒。",
        ],
        (VeteranMature, "zh") => [
            "不错，趁安静多歇会儿。",
            "我这边也一样，注意安全。",
            "谢了，留神背后。",
            "行，稳稳把这班值完吧。",
        ],
        (FieryHotheaded, "zh") => [
            "切，行吧！别拖后腿！",
            "知道了知道了——继续走！",
            "哈，跟得上我再说吧！",
            "行！回去干活了！",
        ],
        (ScholarTactician, "zh") => [
            "收到，已记入观察日志。",
            "有意思，跨组数据挺有参考价值。",
            "赞同，下班后再核对排期。",
            "仪器读数一切正常。",
        ],
        (ShyReserved, "zh") => [
            "是、是的……谢谢！",
            "啊，我这边也都正常。",
            "没、没人坐，请便！",
            "好的……我会认真站岗的。",
        ],
        (BossImposing, "zh") => [
            "哼，保持下去。",
            "尚可。",
            "别试探我的底线。",
            "记住你自己说的话。",
        ],
        (MechanicalUnit, "zh") => [
            "已确认，遥测同步完成！",
            "收到！随时准备出动！",
            "明白！效率提升 12%！",
            "已归档！祝巡逻顺利！",
        ],

        (GentleWarm, _) => [
            "Cảm ơn nhé, nghỉ vài phút cũng tốt.",
            "Bên mình cũng ổn cả. Cậu đừng cố quá.",
            "Ừm, ngồi thở xíu rồi đi tiếp.",
            "Ôi cảm ơn! Đúng lúc đang khát luôn.",
        ],
        (CheerfulEnergetic, _) => [
            "Chốt luôn! Có đồng đội trực chung nhanh hẳn!",
            "Rõ rồi! Đi tiếp thôi!",
            "Ngon lành! Chừa cho mình một phần nha!",
            "Haha, giao kèo thế nhé!",
        ],
        (CoolStoic, _) => [
            "Rõ. Quay lại vị trí.",
            "Mọi thứ ổn. Đi tiếp.",
            "Đã rõ.",
            "Tiếp nhận. Giữ cảnh giác.",
        ],
        (VeteranMature, _) => [
            "Tốt. Tranh thủ nghỉ lúc khu này còn yên.",
            "Bên tôi cũng vậy. Giữ chừng mực nhé.",
            "Cảm ơn. Để ý phía sau đấy.",
            "Được thôi, làm gọn ca trực hôm nay nào.",
        ],
        (FieryHotheaded, _) => [
            "Chậc, được thôi! Đừng làm vướng chân!",
            "Biết rồi, biết rồi — đi tiếp đi!",
            "Hừ, theo kịp tốc độ tôi đã rồi nói!",
            "Chốt! Quay lại việc thôi!",
        ],
        (ScholarTactician, _) => [
            "Đã ghi nhận vào nhật ký quan sát.",
            "Thú vị đấy, dữ liệu liên đội rất hữu ích.",
            "Nhất trí. Ca sau đối chiếu tiếp.",
            "Thiết bị đo của tôi báo bình thường.",
        ],
        (ShyReserved, _) => [
            "V-vâng... Cảm ơn cậu!",
            "À, bên tôi mọi thứ cũng ổn ạ.",
            "K-không có ai đâu ạ, cậu cứ ngồi!",
            "Dạ... Tôi sẽ canh gác cẩn thận ạ.",
        ],
        (BossImposing, _) => [
            "Hừ. Giữ nguyên như vậy.",
            "Tạm được.",
            "Đừng thử sự kiên nhẫn của ta.",
            "Nhớ kỹ lời ngươi vừa nói.",
        ],
        (MechanicalUnit, _) => [
            "Đã tiếp nhận! Đồng bộ hoàn tất!",
            "Xác nhận! Sẵn sàng xuất kích!",
            "Rõ! Hiệu suất tăng 12%!",
            "Đã lưu! Chúc tuần tra suôn sẻ!",
        ],
    };
    list[variant % list.len()]
}
