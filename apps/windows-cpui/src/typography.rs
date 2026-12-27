//! Shared text metrics for streamed and settled conversation rows.
use crate::document::Run;
use cpui::{FontKind, FontWeight};

pub(crate) const BODY: f32 = 14.;
pub(crate) const LATIN_LEADING: f32 = 1.625;
pub(crate) const INLINE_SCALE: f32 = 0.92;
/// The room between two blocks of a reply, and between two items of a list.
pub(crate) const GAP: f32 = 12.;
pub(crate) const ITEM_GAP: f32 = 5.;

#[derive(Clone, Copy)]
pub struct ParagraphMetrics {
    heading: bool,
    cjk: bool,
    pub(crate) links: bool,
    pub(crate) math: bool,
}

impl ParagraphMetrics {
    pub(crate) fn new(runs: &[Run]) -> Self {
        let heading = runs.iter().any(|run| run.heading);
        Self {
            heading,
            cjk: !heading && mostly_cjk(runs.iter().map(|run| run.text.as_str())),
            links: runs.iter().any(|run| run.link.is_some()),
            math: runs.iter().any(|run| run.math),
        }
    }

    pub(crate) fn heading(self) -> bool {
        self.heading
    }

    pub(crate) fn line(self, size: f32, font: FontKind) -> f32 {
        size * if self.heading {
            HEADING_LEADING
        } else if self.cjk && font != FontKind::Mono {
            1.75
        } else {
            LATIN_LEADING
        }
    }
}

const HEADING_LEADING: f32 = 1.38;

pub(crate) fn heading_size(level: u8) -> f32 {
    match level {
        1 => 20.,
        2 => 17.,
        3 => 15.,
        _ => BODY,
    }
}

/// The room above and below a heading of `size`. It belongs to what follows it.
pub(crate) fn heading_room(size: f32) -> (f32, f32) {
    if size >= heading_size(1) {
        (28., 10.)
    } else if size >= heading_size(2) {
        (24., 8.)
    } else if size > BODY {
        (20., 6.)
    } else {
        (16., 4.)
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
        return size * HEADING_LEADING;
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
fn mostly_cjk<'a>(mut texts: impl Iterator<Item = &'a str>) -> bool {
    const SAMPLE: usize = 128;
    let mut left = SAMPLE;
    let mut score = 0isize;
    while let Some(text) = texts.next() {
        let last = texts.size_hint().1 == Some(0);
        if left == SAMPLE
            && (last || text.len() >= SAMPLE)
            && text.as_bytes()[..text.len().min(SAMPLE)].is_ascii()
        {
            return false;
        }
        let mut chars = text.chars();
        while let Some(c) = chars.next() {
            left -= 1;
            if matches!(c as u32,
                0x1100..=0x11FF | 0x2E80..=0x9FFF | 0xA960..=0xA97F | 0xAC00..=0xD7AF
                    | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFFEF | 0x20000..=0x3FFFF)
            {
                score += 2;
                // Even an all-ASCII suffix can subtract at most one per remaining byte.
                if score > left as isize || (last && score > chars.as_str().len() as isize) {
                    return true;
                }
            } else if c.is_alphanumeric() {
                score -= 1;
            }
            if left == 0 {
                return score > 0;
            }
        }
    }
    score > 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paragraph_metrics_ignore_geometry_and_refresh_on_stream_edits() {
        for count in [2, 1024] {
            let mut runs = crate::document::ParagraphRuns::from(vec![Run {
                text: "语".repeat(count),
                ..Default::default()
            }]);
            for font in [FontKind::Ui, FontKind::Mono] {
                assert_eq!(runs.metrics().line(13., font), line(13., font, &runs));
            }
            let run = runs.first_mut().unwrap();
            run.text = "edited".into();
            run.link = Some("a.rs".into());
            run.math = true;
            assert!(runs.metrics().links && runs.metrics().math);
            assert_eq!(runs.metrics().line(19., FontKind::Ui), 19. * LATIN_LEADING);
        }
    }

    #[test]
    fn script_detection_keeps_ties_late_headings_and_the_character_limit() {
        assert!(!mostly_cjk(["字ab"].into_iter()));
        assert!(!mostly_cjk(["字", "ab"].into_iter()));
        assert!(mostly_cjk(["字", "a"].into_iter()));
        let prefix = "🙂".repeat(127);
        assert!(mostly_cjk([prefix.as_str(), "語a"].into_iter()));
        assert!(!mostly_cjk([prefix.as_str(), "a語"].into_iter()));

        let mut runs = [Run::default(), Run::default()];
        runs[0].text = "한".repeat(43);
        runs[1].text = "a".repeat(86);
        assert_eq!(line(14., FontKind::Ui, &runs), 14. * 1.75);
        assert_eq!(line(14., FontKind::Mono, &runs), 14. * LATIN_LEADING);
        runs[0].text.pop();
        assert_eq!(line(14., FontKind::Ui, &runs), 14. * LATIN_LEADING);
        runs[1].heading = true;
        assert_eq!(line(14., FontKind::Mono, &runs), 14. * HEADING_LEADING);
    }

    #[test]
    fn script_detection_is_bounded_and_body_metrics_survive_stream_completion() {
        let mut inspected = 0;
        let chunks = std::iter::repeat_n("字", 4096).inspect(|_| inspected += 1);
        assert!(mostly_cjk(chunks));
        assert_eq!(inspected, 43);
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
