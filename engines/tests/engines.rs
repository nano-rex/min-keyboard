//! Runs the input engines against the real bundled assets.

use std::path::PathBuf;
use std::sync::OnceLock;

use engines::{japanese, korean, DirAssets, JapaneseEngine, KoreanEngine, LatinEngine, PinyinEngine, ScriptMode};

struct All {
    english: LatinEngine,
    malay: LatinEngine,
    pinyin: PinyinEngine,
    japanese: JapaneseEngine,
    korean: KoreanEngine,
}

fn all() -> &'static All {
    static ALL: OnceLock<All> = OnceLock::new();
    ALL.get_or_init(|| {
        let assets = DirAssets(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../assets"));
        All {
            english: LatinEngine::english(&assets).unwrap(),
            malay: LatinEngine::malay(&assets).unwrap(),
            pinyin: PinyinEngine::new(&assets).unwrap(),
            japanese: JapaneseEngine::new(&assets).unwrap(),
            korean: KoreanEngine::new(&assets).unwrap(),
        }
    })
}

fn assert_first(expected: &str, candidates: Vec<String>) {
    assert!(!candidates.is_empty(), "no candidates, expected {expected}");
    assert_eq!(candidates[0], expected, "{candidates:?}");
}

fn assert_contains(expected: &str, candidates: Vec<String>) {
    assert!(candidates.iter().any(|c| c == expected), "{expected} missing from {candidates:?}");
}

#[test]
fn english_completes_by_frequency() {
    let english = &all().english;
    assert_first("the", english.candidates("the"));
    assert_contains("there", english.candidates("the"));
    assert_contains("tomorrow", english.candidates("tomo"));
    assert_contains("definitely", english.candidates("defin"));
}

#[test]
fn english_corrects_typos() {
    let english = &all().english;
    assert_first("the", english.candidates("teh"));
    assert_contains("receive", english.candidates("recieve"));
    assert_eq!(english.auto_correction("teh").as_deref(), Some("the"));
    assert_eq!(english.auto_correction("recieve").as_deref(), Some("receive"));
    assert_eq!(english.auto_correction("definately").as_deref(), Some("definitely"));
}

#[test]
fn english_autocorrect_leaves_real_words_alone() {
    let english = &all().english;
    for word in ["were", "form", "hel", "cat"] {
        assert_eq!(english.auto_correction(word), None, "{word}");
    }
}

#[test]
fn english_fixes_contractions_and_capitals() {
    let english = &all().english;
    assert_eq!(english.auto_correction("dont").as_deref(), Some("don't"));
    assert_eq!(english.auto_correction("im").as_deref(), Some("I'm"));
    assert_eq!(english.auto_correction("i").as_deref(), Some("I"));
    assert_eq!(english.auto_correction("monday").as_deref(), Some("Monday"));
    assert_first("I'm", english.candidates("im"));
    assert!(english.is_known_word("wdym"));
}

#[test]
fn malay_words() {
    let malay = &all().malay;
    assert_first("saya", malay.candidates("saya"));
    assert_contains("terima", malay.candidates("teri"));
    assert_contains("bagaimana", malay.candidates("bagai"));
    assert_eq!(malay.auto_correction("bagaimna").as_deref(), Some("bagaimana"));
    assert_eq!(malay.auto_correction("makan"), None);
}

#[test]
fn pinyin_ranks_common_characters_first() {
    let pinyin = &all().pinyin;
    assert_first("我", pinyin.candidates("wo", ScriptMode::Simplified));
    assert_first("你", pinyin.candidates("ni", ScriptMode::Simplified));
    assert_first("试", pinyin.candidates("shi", ScriptMode::Simplified));
    assert_contains("是", pinyin.candidates("shi", ScriptMode::Simplified));
    assert_first("的", pinyin.candidates("de", ScriptMode::Simplified));
    assert_first("謝謝", pinyin.candidates("xiexie", ScriptMode::Traditional));
    assert_first("不知道", pinyin.candidates("bzd", ScriptMode::Simplified));
    // Variants that CC-CEDICT lists as Traditional only are offered in Simplified too.
    assert!(pinyin.candidates("ni", ScriptMode::Simplified)[..3].contains(&"妳".to_string()));
    assert_contains("妳们", pinyin.candidates("nimen", ScriptMode::Simplified));
    assert_contains("牠", pinyin.candidates("ta", ScriptMode::Simplified));
    assert_first("你的", pinyin.candidates("nide", ScriptMode::Simplified));
}

#[test]
fn pinyin_suggests_words_after_a_syllable() {
    let pinyin = &all().pinyin;
    let shi = pinyin.candidates("shi", ScriptMode::Simplified);
    assert_first("试", shi.clone());
    // Single characters come first, then the words that start with 试.
    assert_eq!(&shi[..5], ["试", "是", "事", "时", "使"], "{shi:?}");
    for word in ["试试", "试一下", "试图"] {
        assert!(shi.iter().position(|c| c == word).is_some_and(|at| at < 20), "{word} not up front in {shi:?}");
    }
    assert!(shi.iter().position(|c| c == "是").is_some_and(|at| at < 18), "{shi:?}");
    for word in ["时间", "时候", "事情", "是不是"] {
        assert!(shi.iter().position(|c| c == word).is_some_and(|at| at < 30), "{word} missing from {shi:?}");
    }
    assert_contains("世界", shi.clone());
    // The strip shows only the first few: words must not wait behind a screenful of characters.
    for word in ["时候", "事情", "时间"] {
        assert!(shi.iter().position(|c| c == word).is_some_and(|at| at < 24), "{word} too far in {shi:?}");
    }
    let shishi = pinyin.candidates("shishi", ScriptMode::Simplified);
    assert!(shishi.iter().position(|c| c == "试试看").is_some_and(|at| at < 12), "{shishi:?}");
}

#[test]
fn pinyin_picking_a_leading_piece_keeps_the_rest() {
    let pinyin = &all().pinyin;
    let simplified = ScriptMode::Simplified;
    let candidates = pinyin.candidates("changshi", simplified);
    assert_first("尝试", candidates.clone());
    assert_contains("尝", candidates);
    let resolve = |input, candidate| pinyin.resolve(input, candidate, simplified);
    assert_eq!(resolve("changshi", "尝"), ("尝".into(), "shi".into()));
    assert_eq!(resolve("changshi", "尝试"), ("尝试".into(), "".into()));
    assert_eq!(resolve("chang'shi", "尝"), ("尝".into(), "shi".into()));
    assert_eq!(resolve("shi", "时间"), ("时间".into(), "".into()));
    assert_eq!(resolve("woaini", "我爱你"), ("我爱你".into(), "".into()));
    assert_eq!(resolve("woaini", "我"), ("我".into(), "aini".into()));
    // The end of the input: "shi" suggestions are offered for "changshi" too.
    assert_contains("是", pinyin.candidates("changshi", simplified));
    assert_eq!(resolve("changshi", "是"), ("长是".into(), "".into()));
}

#[test]
fn pinyin_suggests_phrases_that_start_with_shi() {
    let pinyin = &all().pinyin;
    for (typed, expected) in [("shishi", "试试"), ("shishikan", "试试看"), ("shixia", "试下"), ("shiyixia", "试一下")] {
        assert_first(expected, pinyin.candidates(typed, ScriptMode::Simplified));
    }
    assert_contains("实施", pinyin.candidates("shishi", ScriptMode::Simplified));
    for (typed, expected) in [("kankan", "看看"), ("kanyixia", "看一下"), ("xiangyixiang", "想一想"), ("tingtingkan", "听听看"), ("xiexie", "谢谢"), ("hehe", "呵呵")] {
        assert_first(expected, pinyin.candidates(typed, ScriptMode::Simplified));
    }
    assert_first("試一下", pinyin.candidates("shiyixia", ScriptMode::Traditional));
}

#[test]
fn pinyin_chengyu_by_full_pinyin_and_first_letters() {
    let pinyin = &all().pinyin;
    let simplified = ScriptMode::Simplified;
    for (typed, expected) in [("yxyy", "一心一意"), ("yffs", "一帆风顺"), ("yifanfeng", "一帆风顺"), ("yifanfengshun", "一帆风顺")] {
        assert_first(expected, pinyin.candidates(typed, simplified));
    }
    assert_contains("發憤圖強", pinyin.candidates("fftq", ScriptMode::Traditional));
    assert_contains("一帆風順", pinyin.candidates("yffs", ScriptMode::Traditional));
    assert_contains("画蛇添足", pinyin.candidates("hstz", simplified));
    assert_contains("守株待兔", pinyin.candidates("szdt", simplified));
}

#[test]
fn pinyin_suggests_words_that_follow() {
    let pinyin = &all().pinyin;
    let simplified = ScriptMode::Simplified;
    let after_shi = pinyin.continuations("试", simplified);
    for word in ["试试", "试用", "试图", "试验", "试一下"] {
        assert!(after_shi.iter().any(|c| c == word), "{word} missing from {after_shi:?}");
    }
    assert!(!after_shi.iter().any(|c| c == "试"), "the word itself is not a continuation");
    let after_shishi = pinyin.continuations("试试", simplified);
    assert!(after_shishi.iter().any(|c| c == "试试看"), "{after_shishi:?}");
    assert!(pinyin.continuations("試", ScriptMode::Traditional).iter().any(|c| c == "試試"));
    assert!(pinyin.continuations("", simplified).is_empty());
}

#[test]
fn pinyin_words_with_a_final_particle() {
    let pinyin = &all().pinyin;
    let simplified = ScriptMode::Simplified;
    assert_first("对吗", pinyin.candidates("duima", simplified));
    assert_first("好吗", pinyin.candidates("haoma", simplified));
    assert_contains("行吗", pinyin.candidates("xingma", simplified));
    assert_contains("是吗", pinyin.candidates("shima", simplified));
    assert_contains("试吗", pinyin.candidates("shima", simplified));
    assert_first("對嗎", pinyin.candidates("duima", ScriptMode::Traditional));
    assert_contains("好吧", pinyin.candidates("haoba", simplified));
    assert_contains("行呢", pinyin.candidates("xingne", simplified));
    assert_first("可以吗", pinyin.candidates("keyima", simplified));
    // The particle alone and real words are untouched.
    assert_first("吗", pinyin.candidates("ma", simplified));
    assert_contains("号码", pinyin.candidates("haoma", simplified));
}

#[test]
fn pinyin_abbreviations_by_first_letters() {
    let pinyin = &all().pinyin;
    for (typed, expected) in [
        ("lj", "了解"),
        ("bd", "不懂"),
        ("zd", "知道"),
        ("nh", "你好"),
        ("mb", "明白"),
        ("hd", "好的"),
        ("xs", "先生"),
        ("sj", "时间"),
    ] {
        assert_first(expected, pinyin.candidates(typed, ScriptMode::Simplified));
    }
    assert_first("瞭解", pinyin.candidates("lj", ScriptMode::Traditional));
    // Words outside the hand-written list come from the lexicon's own syllables.
    assert_contains("手机", pinyin.candidates("sj", ScriptMode::Simplified));
    assert_contains("包括", pinyin.candidates("bk", ScriptMode::Simplified));
    assert_contains("时候", pinyin.candidates("sh", ScriptMode::Simplified));
}

#[test]
fn pinyin_fuzzy_matches_confusable_sounds() {
    let pinyin = &all().pinyin;
    // z/zh, c/ch, s/sh
    assert_contains("中国", pinyin.candidates("zongguo", ScriptMode::Simplified));
    assert_contains("吃饭", pinyin.candidates("cifan", ScriptMode::Simplified));
    assert_contains("时间", pinyin.candidates("sijian", ScriptMode::Simplified));
    // an/ang, en/eng, in/ing
    assert_contains("中文", pinyin.candidates("zhongwen", ScriptMode::Simplified));
    assert_contains("英文", pinyin.candidates("yinwen", ScriptMode::Simplified));
    assert_contains("真的", pinyin.candidates("zhengde", ScriptMode::Simplified));
    // l/n, f/h
    assert_contains("你好", pinyin.candidates("lihao", ScriptMode::Simplified));
    assert_contains("汉子", pinyin.candidates("fanzi", ScriptMode::Simplified));
    // Exact matches still win.
    assert_first("你好", pinyin.candidates("nihao", ScriptMode::Simplified));
}

#[test]
fn pinyin_segments_sentences() {
    let pinyin = &all().pinyin;
    assert_first("我爱你", pinyin.candidates("woaini", ScriptMode::Simplified));
    assert_first("今天天气很好", pinyin.candidates("jintiantianqihenhao", ScriptMode::Simplified));
    assert_first("我愛你", pinyin.candidates("woaini", ScriptMode::Traditional));
    assert_first("你好", pinyin.candidates("nihao", ScriptMode::Simplified));
    assert!(pinyin.candidates("'", ScriptMode::Simplified).iter().all(|c| !c.is_empty()));
}

#[test]
fn bopomofo() {
    use engines::pinyin::bopomofo_to_pinyin as p;
    assert_eq!(p("ㄋㄧˇㄏㄠˇ"), "ni'hao");
    assert_eq!(p("ㄓㄨㄥㄍㄨㄛˊ"), "zhong'guo");
    assert_eq!(p("ㄐㄩㄢ"), "juan");
    assert_eq!(p("ㄌㄩˋㄋㄩˇ"), "lv'nv");
    assert_eq!(p("ㄩㄝˋㄩㄣˊㄩㄥˇ"), "yue'yun'yong");
    assert_eq!(p("ㄒㄩㄥ"), "xiong");
    assert_eq!(p("ㄧㄡˇㄧˋㄧㄣ"), "you'yi'yin");
    assert_eq!(p("ㄌㄧㄡˊㄉㄨㄟˋㄏㄨㄣ"), "liu'dui'hun");
    assert_eq!(p("ㄨㄛˇㄨㄟˋ"), "wo'wei");
    assert_eq!(p("ㄓㄕˋㄗ˙"), "zhi'shi'zi");
    assert_eq!(p("ㄦˊ"), "er");
    assert_eq!(p("ㄨㄛˇㄞˋㄋㄧˇ"), "wo'ai'ni");
    assert_eq!(p("ㄋㄧˇㄏ"), "ni'h", "an unfinished syllable is completed by the lexicon");
    let pinyin = &all().pinyin;
    let words = |keys: &str, mode| pinyin.syllable_candidates(&engines::pinyin::bopomofo_syllables(keys), mode);
    assert_first("你好", words("ㄋㄧˇㄏㄠˇ", ScriptMode::Simplified));
    assert_first("中國", words("ㄓㄨㄥㄍㄨㄛˊ", ScriptMode::Traditional));
    assert_first("我爱你", words("ㄨㄛˇㄞˋㄋㄧˇ", ScriptMode::Simplified));
    assert_first("今天天气很好", words("ㄐㄧㄣㄊㄧㄢㄊㄧㄢㄑㄧˋㄏㄣˇㄏㄠˇ", ScriptMode::Simplified));
}

#[test]
fn romaji_to_kana() {
    assert_eq!(japanese::to_hiragana("konnichiha", true), "こんにちは");
    assert_eq!(japanese::to_hiragana("kitte", true), "きって");
    assert_eq!(japanese::to_hiragana("hon", true), "ほん");
    assert_eq!(japanese::to_hiragana("honn", true), "ほん");
    assert_eq!(japanese::to_hiragana("shin'you", true), "しんよう");
    assert_eq!(japanese::to_hiragana("kyaku", true), "きゃく");
    assert_eq!(japanese::to_hiragana("cha", true), "ちゃ");
    assert_eq!(japanese::to_hiragana("hon", false), "ほn");
    assert_eq!(japanese::to_katakana("かたかな"), "カタカナ");
}

#[test]
fn japanese_converts_to_kanji() {
    let japanese = &all().japanese;
    assert_first("私", japanese.candidates("watashi"));
    assert_first("日本", japanese.candidates("nihon"));
    assert_contains("にほん", japanese.candidates("nihon"));
    assert_contains("ニホン", japanese.candidates("nihon"));
    assert_contains("記者", japanese.candidates("kisha"));
}

#[test]
fn korean_words_and_syllables() {
    let korean = &all().korean;
    assert_first("안녕하세요", korean.candidates("annyeonghaseyo"));
    assert_first("감사합니다", korean.candidates("gamsahamnida"));
    assert_contains("사랑해", korean.candidates("saranghae"));
    assert_eq!(korean::compose("hanguk").as_deref(), Some("한국"));
    assert_eq!(korean::compose("saranghae").as_deref(), Some("사랑해"));
    assert_contains("한국어", korean.candidates("hangug"));
}

#[test]
fn romanizes_selected_text() {
    use engines::readings::{self, ReadingTable, Script};
    let assets = DirAssets(std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../assets"));
    let pinyin = ReadingTable::load(&assets, readings::PINYIN_READINGS).unwrap();
    assert_eq!(readings::chinese(&pinyin, "我爱你。"), "wǒ ài nǐ.");
    assert_eq!(readings::chinese(&pinyin, "我在银行工作，他是行人"), "wǒ zài yínháng gōngzuò, tā shì xíngrén");
    assert_eq!(readings::chinese(&pinyin, "我用iPhone 2个"), "wǒ yòng iPhone 2 gè");
    assert_eq!(readings::chinese(&pinyin, "時間"), "shíjiān", "Traditional characters too");

    let kana = ReadingTable::load(&assets, readings::JAPANESE_READINGS).unwrap();
    assert_eq!(readings::japanese(&kana, "日本語を話します。"), "nihongo o hanashimasu.");
    assert_eq!(readings::japanese(&kana, "私は学校に行った"), "watashi wa gakkou ni itta");
    assert_eq!(readings::japanese(&kana, "ラーメンを食べる"), "raamen o taberu");
    assert_eq!(japanese::to_romaji("きょうはしんぶんをよんだ"), "kyouhashinbunwoyonda");
    assert_eq!(japanese::to_romaji("ちょっと"), "chotto");
    assert_eq!(japanese::to_romaji("きんえん"), "kin'en");
    assert_eq!(japanese::to_romaji("フィルム"), "firumu");

    assert_eq!(readings::korean("한국어를 공부해요!"), "hangugeoreul gongbuhaeyo!");
    assert_eq!(korean::romanize("감사합니다"), "gamsahamnida");
    assert_eq!(korean::romanize("신라"), "silla");

    assert_eq!(readings::detect("你好", false), Some(Script::Chinese));
    assert_eq!(readings::detect("日本", true), Some(Script::Japanese));
    assert_eq!(readings::detect("すし", false), Some(Script::Japanese));
    assert_eq!(readings::detect("안녕", false), Some(Script::Korean));
    assert_eq!(readings::detect("hello", false), None);
}

#[test]
fn hangul_keys() {
    let korean = &all().korean;
    assert_eq!(korean::compose_keys("ㅎㅏㄴㄱㅜㄱ"), "한국");
    assert_eq!(korean::compose_keys("ㄱㅏㄱㅏ"), "가가", "the final moves to the next syllable");
    assert_eq!(korean::compose_keys("ㄷㅏㄹㄱ"), "닭");
    assert_eq!(korean::compose_keys("ㄷㅏㄹㄱㅏ"), "달가", "only the second key of ㄺ moves");
    assert_eq!(korean::compose_keys("ㄱㅗㅏ"), "과");
    assert_eq!(korean::compose_keys("ㅃㅏㄸ"), "빠ㄸ", "ㄸ cannot end a syllable");
    assert_eq!(korean::compose_keys("ㅏㅋ"), "ㅏㅋ");
    for word in ["안녕하세요", "감사합니다", "왜", "닭고기", "읽었어요", "괜찮아"] {
        let keys = korean::decompose_keys(word).unwrap();
        assert_eq!(korean::compose_keys(&keys), word, "keys {keys}");
    }
    assert_first("감사", korean.key_candidates("ㄱㅏㅁㅅㅏ"));
    assert_contains("감사합니다", korean.key_candidates("ㄱㅏㅁㅅㅏㅎㅏ"));
    assert_contains("안녕하세요", korean.key_candidates("ㅇㅏㄴㄴㅕㅇ"));
    let candidates = korean.key_candidates("ㅎㅏㄴㄱㅜ");
    assert_first("한구", candidates.clone());
    assert!(candidates.iter().skip(1).all(|w| korean::decompose_keys(w).unwrap().starts_with("ㅎㅏㄴㄱㅜ")), "{candidates:?}");
}

#[test]
fn edit_distance_prefers_neighbouring_keys() {
    assert_eq!(engines::latin::distance("teh", "the", 2.0), 0.8);
    assert_eq!(engines::latin::distance("cat", "cap", 2.0), 1.0);
    assert!((engines::latin::distance("cat", "cst", 2.0) - 0.6).abs() < 1e-9);
    assert_eq!(engines::latin::distance("a", "abcd", 1.0), 2.0);
}
