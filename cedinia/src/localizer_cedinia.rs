use i18n_embed::fluent::{FluentLanguageLoader, fluent_language_loader};
use i18n_embed::{DefaultLocalizer, LanguageLoader, Localizer};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "i18n/"]
struct Localizations;

pub static LANGUAGE_LOADER_CEDINIA: std::sync::LazyLock<FluentLanguageLoader> = std::sync::LazyLock::new(|| {
    let loader: FluentLanguageLoader = fluent_language_loader!();
    loader.load_fallback_language(&Localizations).expect("Error while loading fallback language for cedinia");
    loader
});

#[macro_export]
macro_rules! flc {
    ( $($tt:tt)* ) => {{
        i18n_embed_fl::fl!($crate::localizer_cedinia::LANGUAGE_LOADER_CEDINIA, $($tt)*)
    }};
}

pub(crate) fn localizer_cedinia() -> Box<dyn Localizer> {
    Box::from(DefaultLocalizer::new(&*LANGUAGE_LOADER_CEDINIA, &Localizations))
}

// Embedded Cedinia CJK font covers Simplified Chinese (GB2312 + UI chars),
// so zh-CN can safely participate in auto-detection. Keep other CJK locales
// manual to avoid tofu glyphs on ROMs lacking those system fonts.
const EXCLUDED_AUTO_CJK_CODES: &[&str] = &["ko", "ja", "zh-TW"];

fn resolve_os_language_idx(tag: &str) -> i32 {
    // Normalize POSIX underscore tags (e.g. zh_CN) to BCP 47 hyphens before matching.
    let normalized = tag.replace('_', "-");
    let idx = czkawka_core::localizer_core::find_language_idx(&normalized);
    let code = czkawka_core::localizer_core::LANGUAGE_LIST.get(idx).map_or("en", |l| l.short_name);
    if EXCLUDED_AUTO_CJK_CODES.contains(&code) {
        log::debug!("resolve_os_language_idx: locale '{code}' excluded from auto-detection, falling back to English");
        return 0;
    }
    log::debug!("resolve_os_language_idx: matched '{code}' at index {idx}");
    idx as i32
}

pub(crate) fn detect_os_language_idx() -> i32 {
    #[cfg(not(target_os = "android"))]
    {
        let requested = i18n_embed::DesktopLanguageRequester::requested_languages();
        if let Some(lang) = requested.first() {
            let tag = lang.to_string();
            log::debug!("detect_os_language_idx: OS language tag={tag}");
            return resolve_os_language_idx(&tag);
        }
    }
    #[cfg(target_os = "android")]
    {
        if let Some(tag) = crate::file_picker_android::get_android_language_tag() {
            log::debug!("detect_os_language_idx: Android language tag={tag}");
            return resolve_os_language_idx(&tag);
        }
        log::debug!("detect_os_language_idx: could not get Android language, falling back to English");
    }
    0
}

pub(crate) fn apply_language_preference(lang: &str) {
    let localizer = localizer_cedinia();
    let core_localizer = czkawka_core::localizer_core::localizer_core();
    if czkawka_core::localizer_core::LANGUAGE_LIST.iter().any(|l| l.short_name == lang) {
        log::debug!("apply_language_preference: applying saved language '{lang}'");
        if let Ok(lang_id) = lang.parse::<i18n_embed::unic_langid::LanguageIdentifier>() {
            let _ = localizer.select(std::slice::from_ref(&lang_id));
            let _ = core_localizer.select(&[lang_id]);
        }
    } else {
        log::debug!("apply_language_preference: '{lang}' not in list, detecting OS language");
        let idx = detect_os_language_idx() as usize;
        let lang_code = czkawka_core::localizer_core::LANGUAGE_LIST.get(idx).map_or("en", |l| l.short_name);
        log::debug!("apply_language_preference: auto-resolved language '{lang_code}' (idx={idx})");
        if let Ok(lang_id) = lang_code.parse::<i18n_embed::unic_langid::LanguageIdentifier>() {
            let _ = localizer.select(std::slice::from_ref(&lang_id));
            let _ = core_localizer.select(&[lang_id]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zh_cn_participates_in_auto_detection() {
        let zh_idx = czkawka_core::localizer_core::LANGUAGE_LIST
            .iter()
            .position(|l| l.short_name == "zh-CN")
            .expect("zh-CN must be in LANGUAGE_LIST");
        assert_eq!(resolve_os_language_idx("zh-CN"), zh_idx as i32);
        assert_eq!(resolve_os_language_idx("zh_CN"), zh_idx as i32);
        assert_eq!(resolve_os_language_idx("zh-Hans-CN"), zh_idx as i32);
        assert_eq!(resolve_os_language_idx("en-US"), 0);
        // Other CJK locales without embedded full fonts stay manual.
        assert_eq!(resolve_os_language_idx("ja-JP"), 0);
        assert_eq!(resolve_os_language_idx("ko-KR"), 0);
    }
}
