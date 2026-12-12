//! Shared text metrics for streamed and settled conversation rows.
use crate::document::Run;
use cpui::{FontKind, FontWeight};

pub(crate) const BODY: f32 = 14.;
pub(crate) const LATIN_LEADING: f32 = 1.625;
pub(crate) const INLINE_SCALE: f32 = 0.92;

pub(crate) fn heading_size(level: u8) -> f32 {
    BODY * match level {
        1 => 1.36,
        2 => 1.21,
        3 => 1.1,
        _ => 1.,
    }
}

pub(crate) fn weight(run: &Run, header: bool) -> FontWeight {
    if header || run.heading || run.bold {
        FontWeight::SEMIBOLD
    } else {
        FontWeight::NORMAL
    }
}

pub(crate) fn line(size: f32, font: FontKind, runs: &[Run]) -> f32 {
    if runs.iter().any(|run| run.heading) {
        return size * 1.4;
    }
    prose(size, font, runs.iter().map(|run| run.text.as_str()))
}

pub(crate) fn prose<'a>(size: f32, font: FontKind, texts: impl Iterator<Item = &'a str>) -> f32 {
    let cjk = !matches!(font, FontKind::Mono) && mostly_cjk(texts);
    size * if cjk { 1.75 } else { LATIN_LEADING }
}

pub(crate) fn bubble(size: f32, text: &str) -> f32 {
    size * if mostly_cjk(std::iter::once(text)) {
        1.65
    } else {
        1.55
    }
}

/// Whether a paragraph is mostly CJK, judged from its first 128 characters so a long one costs
/// no more: a CJK character counts as two Latin letters, as it is about two wide.
fn mostly_cjk<'a>(texts: impl Iterator<Item = &'a str>) -> bool {
    let (mut cjk, mut latin) = (0u32, 0u32);
    for c in texts.flat_map(str::chars).take(128) {
        if matches!(c as u32,
            0x1100..=0x11FF | 0x2E80..=0x9FFF | 0xA960..=0xA97F | 0xAC00..=0xD7AF
                | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFFEF | 0x20000..=0x3FFFF)
        {
            cjk += 2;
        } else if c.is_alphanumeric() {
            latin += 1;
        }
    }
    cjk > latin
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_detection_is_bounded_and_body_metrics_survive_stream_completion() {
        let mut inspected = 0;
        let chunks = std::iter::repeat_n("字", 4096).inspect(|_| inspected += 1);
        assert!(mostly_cjk(chunks));
        assert_eq!(inspected, 128);
        for text in ["The same wrap", "中文排版", "저장된 파일", "文字 ABC"] {
            let run = Run {
                text: text.into(),
                ..Default::default()
            };
            for size in [11., 14., 15.5, 24.] {
                assert_eq!(
                    prose(size, FontKind::Ui, std::iter::once(text)),
                    line(size, FontKind::Ui, std::slice::from_ref(&run))
                );
                assert_eq!(
                    line(size, FontKind::Mono, std::slice::from_ref(&run)),
                    size * LATIN_LEADING
                );
                assert!(bubble(size, text) >= size * 1.55);
            }
        }
    }
}
