//! Finds installed fonts for the PDF export, which embeds its own font for Latin and Hebrew only.

use crate::error::CommandResult;
use fontdb::{Database, FaceInfo, Source, Style, ID};
use std::cmp::Reverse;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use unicode_script::{Script, UnicodeScript};

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemFont {
    path: PathBuf,
    postscript_name: String,
    /// The file is a collection (`.ttc`), so the face has to be picked out of it by name.
    collection: bool,
    /// The writing system it was picked for, as the characters asked about.
    chars: String,
}

/// Han characters are shared between languages but drawn differently in each, so the order matters.
const JAPANESE: &[&str] = &[
    "Hiragino Sans",
    "Yu Gothic",
    "Meiryo",
    "MS Gothic",
    "Noto Sans CJK JP",
    "Noto Sans JP",
    "Source Han Sans JP",
    "IPAexGothic",
    "IPAGothic",
    "TakaoPGothic",
    "VL Gothic",
];
const KOREAN: &[&str] = &[
    "Apple SD Gothic Neo",
    "Malgun Gothic",
    "Noto Sans CJK KR",
    "Noto Sans KR",
    "Source Han Sans KR",
    "NanumGothic",
    "UnDotum",
];
const CHINESE: &[&str] = &[
    "Hiragino Sans GB",
    "Microsoft YaHei",
    "Noto Sans CJK SC",
    "Noto Sans SC",
    "Source Han Sans SC",
    "WenQuanYi Micro Hei",
    "WenQuanYi Zen Hei",
    "Microsoft JhengHei",
    "Noto Sans CJK TC",
    "Noto Sans TC",
];
/// Everything else. A font only counts for the scripts it covers, so one list serves them all.
const OTHER: &[&str] = &[
    "Arial",
    "Segoe UI",
    "Nirmala UI",
    "Leelawadee UI",
    "Thonburi",
    "Kohinoor Devanagari",
    "Bangla Sangam MN",
    "Kohinoor Telugu",
    "Gujarati Sangam MN",
    "Gurmukhi Sangam MN",
    "Tamil Sangam MN",
    "Malayalam Sangam MN",
    "Sinhala Sangam MN",
    "Lao Sangam MN",
    "Khmer Sangam MN",
    "Myanmar Sangam MN",
    "Kailasa",
    "Microsoft Himalaya",
    "Helvetica Neue",
    "Noto Sans",
    "DejaVu Sans",
    "Tahoma",
    "Liberation Sans",
];

/// The best installed font for the first writing system in `text` that has one. The caller asks
/// again with whatever that font leaves uncovered, until nothing more is found, and names in `skip`
/// the files it could not use.
#[tauri::command]
pub async fn find_system_font(text: String, bold: bool, skip: Vec<PathBuf>) -> CommandResult<Option<SystemFont>> {
    Ok(tauri::async_runtime::spawn_blocking(move || FONTS.find(&text, bold, &skip)).await?)
}

static FONTS: InstalledFonts = InstalledFonts(Mutex::new(None));

/// Scanning reads the header of every installed font, and one export asks several times.
struct InstalledFonts(Mutex<Option<(Instant, Arc<Database>)>>);

impl InstalledFonts {
    fn find(&self, text: &str, bold: bool, skip: &[PathBuf]) -> Option<SystemFont> {
        let asked = Instant::now();
        find(&self.scanned_since(None), text, bold, skip).or_else(|| {
            // It may have been installed since, as the export tells people to do.
            let since = asked.checked_sub(Duration::from_secs(5))?;
            find(&self.scanned_since(Some(since)), text, bold, skip)
        })
    }

    /// The fonts as of the last scan, or of a new one if that was before `since`.
    fn scanned_since(&self, since: Option<Instant>) -> Arc<Database> {
        let mut cached = self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((at, db)) = cached.as_ref() {
            if since.is_none_or(|since| *at >= since) {
                return db.clone();
            }
        }
        let at = Instant::now();
        let mut db = Database::new();
        db.load_system_fonts();
        tracing::debug!("scanned {} font faces in {:?}", db.len(), at.elapsed());
        let db = Arc::new(db);
        *cached = Some((at, db.clone()));
        db
    }
}

fn find(db: &Database, text: &str, bold: bool, skip: &[PathBuf]) -> Option<SystemFont> {
    let (id, chars) = pick(db, text, bold, skip)?;
    let face = db.face(id)?;
    Some(SystemFont {
        path: path_of(face)?.to_path_buf(),
        postscript_name: face.post_script_name.clone(),
        collection: db.with_face_data(id, |data, _| data.starts_with(b"ttcf"))?,
        chars,
    })
}

fn path_of(face: &FaceInfo) -> Option<&Path> {
    match &face.source {
        Source::File(path) | Source::SharedFile(path, _) => Some(path),
        Source::Binary(_) => None,
    }
}

/// Characters one font should cover together, and the families to try first.
fn writing_systems(text: &str) -> Vec<(Vec<char>, &'static [&'static str])> {
    let has_kana = text
        .chars()
        .any(|c| matches!(c.script(), Script::Hiragana | Script::Katakana));
    let system_of = |c: char| match c.script() {
        Script::Hiragana | Script::Katakana => Script::Hiragana,
        Script::Han if has_kana => Script::Hiragana,
        Script::Inherited | Script::Unknown => Script::Common,
        script => script,
    };
    let mut systems: Vec<(Script, Vec<char>)> = Vec::new();
    for c in text.chars() {
        let script = system_of(c);
        match systems.iter_mut().find(|(known, _)| *known == script) {
            Some((_, chars)) => chars.push(c),
            None => systems.push((script, vec![c])),
        }
    }
    systems.sort_by_key(|(script, _)| match script {
        // Punctuation and symbols: whatever the letters' fonts left over.
        Script::Common => 2,
        // These fonts also carry Cyrillic and Greek, spaced as wide as their own characters.
        Script::Hiragana | Script::Han | Script::Hangul | Script::Bopomofo => 1,
        _ => 0,
    });
    systems
        .into_iter()
        .map(|(script, chars)| {
            let families = match script {
                Script::Hiragana => JAPANESE,
                Script::Hangul => KOREAN,
                Script::Han | Script::Bopomofo => CHINESE,
                _ => OTHER,
            };
            (chars, families)
        })
        .collect()
}

fn pick(db: &Database, text: &str, bold: bool, skip: &[PathBuf]) -> Option<(ID, String)> {
    let weight = if bold { 700 } else { 400 };
    writing_systems(text).into_iter().find_map(|(chars, families)| {
        let arabic = chars.iter().any(|c| c.script() == Script::Arabic);
        db.faces()
            .filter(|face| is_plain(face) && path_of(face).is_some_and(|path| !skip.iter().any(|skipped| skipped == path)))
            .filter_map(|face| {
                let (covered, variable) = inspect(db, face.id, &chars, arabic)?;
                let rank = families
                    .iter()
                    .position(|family| face.families.iter().any(|(name, _)| name == family))
                    .unwrap_or(families.len());
                // A familiar family wins once it covers nearly everything; a rare character it
                // lacks is no reason to switch the whole text to an odd font.
                let enough = covered * 10 >= chars.len() * 9;
                let score = (
                    enough,
                    Reverse(if enough { rank } else { 0 }),
                    covered,
                    // A variable font is embedded at its default weight, which may be Thin.
                    !variable,
                    Reverse(weight_of(face).abs_diff(weight)),
                    Reverse(rank),
                );
                Some((score, face.id))
            })
            .max_by_key(|(score, _)| *score)
            .map(|(_, id)| (id, chars.iter().collect()))
    })
}

/// Some older macOS fonts call their bold face regular everywhere but in its name.
fn weight_of(face: &FaceInfo) -> u16 {
    match face.weight.0 {
        400 if face.post_script_name.ends_with("-Bold") => 700,
        weight => weight,
    }
}

/// Upright, and meant for documents: macOS hides its interface fonts behind a leading dot, and
/// Last Resort "covers" every character with a placeholder box.
fn is_plain(face: &FaceInfo) -> bool {
    face.style == Style::Normal && !face.post_script_name.starts_with('.') && face.post_script_name != "LastResort"
}

/// How many of `chars` the face can draw, and whether it is variable. `None` when it has none of
/// them or the PDF writer cannot use it.
fn inspect(db: &Database, id: ID, chars: &[char], arabic: bool) -> Option<(usize, bool)> {
    use ttf_parser::{Face, Permissions, Tag};
    db.with_face_data(id, |data, index| {
        let face = Face::parse(data, index).ok()?;
        let has = |tag: &[u8; 4]| face.raw_face().table(Tag::from_bytes(tag)).is_some();
        // The font's own licence bits: some may not be embedded in a document, or not in part.
        if face.permissions() == Some(Permissions::Restricted) || !face.is_subsetting_allowed() {
            return None;
        }
        // Only these outlines can be embedded: no CFF2, and no bitmap emoji, whose outlines are empty.
        if !(has(b"glyf") || has(b"CFF ")) || has(b"sbix") || has(b"CBDT") {
            return None;
        }
        // Without it the letters join through Apple's own tables, which the PDF writer gets wrong.
        if arabic && !has(b"GSUB") {
            return None;
        }
        let covered = chars.iter().filter(|c| face.glyph_index(**c).is_some()).count();
        (covered > 0).then_some((covered, has(b"fvar")))
    })?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn systems(text: &str) -> Vec<(String, &'static str)> {
        writing_systems(text)
            .into_iter()
            .map(|(chars, families)| (chars.into_iter().collect(), families[0]))
            .collect()
    }

    #[test]
    fn han_follows_the_language_it_appears_in() {
        assert_eq!(systems("日本の"), [("日本の".to_string(), JAPANESE[0])]);
        assert_eq!(systems("中国"), [("中国".to_string(), CHINESE[0])]);
        assert_eq!(systems("한국"), [("한국".to_string(), KOREAN[0])]);
    }

    #[test]
    fn each_script_is_looked_up_alone_and_symbols_last() {
        assert_eq!(systems("日я"), [("я".to_string(), OTHER[0]), ("日".to_string(), CHINESE[0])]);
        assert_eq!(
            systems("♪яعж"),
            [
                ("яж".to_string(), OTHER[0]),
                ("ع".to_string(), OTHER[0]),
                ("♪".to_string(), OTHER[0]),
            ]
        );
    }

    #[test]
    fn nothing_is_found_without_fonts() {
        assert!(pick(&Database::new(), "日本", false, &[]).is_none());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn picks_the_expected_installed_fonts() {
        let mut db = Database::new();
        db.load_system_fonts();
        let name = |text: &str, bold: bool| {
            db.face(pick(&db, text, bold, &[]).unwrap().0)
                .unwrap()
                .post_script_name
                .clone()
        };
        assert_eq!(name("привет", false), "ArialMT");
        assert_eq!(name("привет", true), "Arial-BoldMT");
        // Geeza Pro joins through Apple's tables only.
        assert_eq!(name("مرحبا", false), "ArialMT");
        assert!(name("こんにちは世界", false).starts_with("HiraginoSans-W"));
        assert!(name("这是", false).starts_with("HiraginoSansGB-W"));
        assert!(name("안녕", false).starts_with("AppleSDGothicNeo-"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_skipped_file_gives_way_to_the_next_font() {
        let first = FONTS.find("привет", false, &[]).unwrap();
        let second = FONTS.find("привет", false, std::slice::from_ref(&first.path)).unwrap();
        assert_ne!(first.path, second.path);
        assert_eq!(second.chars, "привет");
    }

    #[test]
    fn fonts_are_scanned_once_until_a_newer_scan_is_needed() {
        let fonts = InstalledFonts(Mutex::new(None));
        let first = fonts.scanned_since(None);
        assert!(Arc::ptr_eq(&first, &fonts.scanned_since(None)));
        assert!(!Arc::ptr_eq(&first, &fonts.scanned_since(Some(Instant::now()))));
    }

    #[test]
    fn a_font_installed_after_the_scan_is_found() {
        let Some(old) = Instant::now().checked_sub(Duration::from_secs(60)) else {
            return;
        };
        let fonts = InstalledFonts(Mutex::new(Some((old, Arc::new(Database::new())))));
        fonts.find("a", false, &[]);
        assert!(fonts.0.lock().unwrap().as_ref().unwrap().0 > old);
    }
}
