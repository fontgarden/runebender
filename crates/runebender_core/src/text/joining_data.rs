// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Joining type, character classification, and joining group of Arabic characters.
//!
//! Both [`super::joining`] (the shaping path) and [`super::contexts`] (the joining-context
//! generator) read `Joining_Type` and `General_Category` from this module through
//! `icu_properties`, so shaping and context generation share one authoritative Unicode
//! property source.
//! Joining groups follow `ArabicShaping.txt` of the Unicode Character Database where the
//! kashida rules name them, because `icu_properties` does not expose `Joining_Group`.

use icu_properties::CodePointMapData;
use icu_properties::props::{GeneralCategory, JoiningType};

use super::joining::{ArabicJoiningType, is_arabic};

/// The Arabic script blocks whose letters participate in cursive joining contexts:
/// Arabic, Arabic Supplement, Arabic Extended-B, and Arabic Extended-A.
const ARABIC_LETTER_BLOCKS: [std::ops::RangeInclusive<u32>; 4] = [
    0x0600..=0x06FF,
    0x0750..=0x077F,
    0x0870..=0x089F,
    0x08A0..=0x08FF,
];

/// The joining groups of `ArabicShaping.txt` that the kashida rules name, and the others of
/// the Arabic letters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the kashida rules of plan item 6.9 will read the joining groups"
    )
)]
pub(crate) enum JoiningGroup {
    Ain,
    Alef,
    Beh,
    BurushaskiYehBarree,
    Dal,
    FarsiYeh,
    Feh,
    Gaf,
    Hah,
    Heh,
    HehGoal,
    Kaf,
    KnottedHeh,
    Lam,
    Meem,
    Noon,
    Nya,
    Qaf,
    Reh,
    Sad,
    Seen,
    SwashKaf,
    Tah,
    TehMarbuta,
    TehMarbutaGoal,
    Waw,
    Yeh,
    YehBarree,
    YehWithTail,
}

use JoiningGroup as G;

/// Sorted, non-overlapping code point ranges for the joining groups named by kashida rules.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the kashida rules of plan item 6.9 will read the joining groups"
    )
)]
const JOINING_GROUPS: &[(u32, u32, JoiningGroup)] = &[
    (0x0620, 0x0620, G::Yeh),
    (0x0622, 0x0623, G::Alef),
    (0x0624, 0x0624, G::Waw),
    (0x0625, 0x0625, G::Alef),
    (0x0626, 0x0626, G::Yeh),
    (0x0627, 0x0627, G::Alef),
    (0x0628, 0x0628, G::Beh),
    (0x0629, 0x0629, G::TehMarbuta),
    (0x062A, 0x062B, G::Beh),
    (0x062C, 0x062E, G::Hah),
    (0x062F, 0x0630, G::Dal),
    (0x0631, 0x0632, G::Reh),
    (0x0633, 0x0634, G::Seen),
    (0x0635, 0x0636, G::Sad),
    (0x0637, 0x0638, G::Tah),
    (0x0639, 0x063A, G::Ain),
    (0x063B, 0x063C, G::Gaf),
    (0x063D, 0x063F, G::FarsiYeh),
    (0x0641, 0x0641, G::Feh),
    (0x0642, 0x0642, G::Qaf),
    (0x0643, 0x0643, G::Kaf),
    (0x0644, 0x0644, G::Lam),
    (0x0645, 0x0645, G::Meem),
    (0x0646, 0x0646, G::Noon),
    (0x0647, 0x0647, G::Heh),
    (0x0648, 0x0648, G::Waw),
    (0x0649, 0x064A, G::Yeh),
    (0x066E, 0x066E, G::Beh),
    (0x066F, 0x066F, G::Qaf),
    (0x0671, 0x0673, G::Alef),
    (0x0675, 0x0675, G::Alef),
    (0x0676, 0x0677, G::Waw),
    (0x0678, 0x0678, G::Yeh),
    (0x0679, 0x0680, G::Beh),
    (0x0681, 0x0687, G::Hah),
    (0x0688, 0x0690, G::Dal),
    (0x0691, 0x0699, G::Reh),
    (0x069A, 0x069C, G::Seen),
    (0x069D, 0x069E, G::Sad),
    (0x069F, 0x069F, G::Tah),
    (0x06A0, 0x06A0, G::Ain),
    (0x06A1, 0x06A6, G::Feh),
    (0x06A7, 0x06A8, G::Qaf),
    (0x06A9, 0x06A9, G::Gaf),
    (0x06AA, 0x06AA, G::SwashKaf),
    (0x06AB, 0x06AB, G::Gaf),
    (0x06AC, 0x06AE, G::Kaf),
    (0x06AF, 0x06B4, G::Gaf),
    (0x06B5, 0x06B8, G::Lam),
    (0x06B9, 0x06BC, G::Noon),
    (0x06BD, 0x06BD, G::Nya),
    (0x06BE, 0x06BE, G::KnottedHeh),
    (0x06BF, 0x06BF, G::Hah),
    (0x06C0, 0x06C0, G::TehMarbuta),
    (0x06C1, 0x06C2, G::HehGoal),
    (0x06C3, 0x06C3, G::TehMarbutaGoal),
    (0x06C4, 0x06CB, G::Waw),
    (0x06CC, 0x06CC, G::FarsiYeh),
    (0x06CD, 0x06CD, G::YehWithTail),
    (0x06CE, 0x06CE, G::FarsiYeh),
    (0x06CF, 0x06CF, G::Waw),
    (0x06D0, 0x06D1, G::Yeh),
    (0x06D2, 0x06D3, G::YehBarree),
    (0x06D5, 0x06D5, G::TehMarbuta),
    (0x06EE, 0x06EE, G::Dal),
    (0x06EF, 0x06EF, G::Reh),
    (0x06FA, 0x06FA, G::Seen),
    (0x06FB, 0x06FB, G::Sad),
    (0x06FC, 0x06FC, G::Ain),
    (0x06FF, 0x06FF, G::KnottedHeh),
    (0x0750, 0x0756, G::Beh),
    (0x0757, 0x0758, G::Hah),
    (0x0759, 0x075A, G::Dal),
    (0x075B, 0x075B, G::Reh),
    (0x075C, 0x075C, G::Seen),
    (0x075D, 0x075F, G::Ain),
    (0x0760, 0x0761, G::Feh),
    (0x0762, 0x0764, G::Gaf),
    (0x0765, 0x0766, G::Meem),
    (0x0767, 0x0769, G::Noon),
    (0x076A, 0x076A, G::Lam),
    (0x076B, 0x076C, G::Reh),
    (0x076D, 0x076D, G::Seen),
    (0x076E, 0x076F, G::Hah),
    (0x0770, 0x0770, G::Seen),
    (0x0771, 0x0771, G::Reh),
    (0x0772, 0x0772, G::Hah),
    (0x0773, 0x0774, G::Alef),
    (0x0775, 0x0776, G::FarsiYeh),
    (0x0777, 0x0777, G::Yeh),
    (0x0778, 0x0779, G::Waw),
    (0x077A, 0x077B, G::BurushaskiYehBarree),
    (0x077C, 0x077C, G::Hah),
    (0x077D, 0x077E, G::Seen),
    (0x077F, 0x077F, G::Kaf),
];

/// Whether `c` is an Arabic nonspacing mark.
pub(crate) fn is_mark(c: char) -> bool {
    is_arabic(c)
        && CodePointMapData::<GeneralCategory>::new().get(c) == GeneralCategory::NonspacingMark
}

/// Whether `c` is an Arabic letter in the Arabic script letter blocks, the tatweel included.
pub(crate) fn is_letter(c: char) -> bool {
    let cp = u32::from(c);
    if !ARABIC_LETTER_BLOCKS.iter().any(|block| block.contains(&cp)) {
        return false;
    }
    CodePointMapData::<GeneralCategory>::new().get(c) == GeneralCategory::OtherLetter
        || c == '\u{0640}'
}

/// The Unicode `Joining_Type` of `c`, read from `icu_properties`.
pub(crate) fn joining_type(c: char) -> ArabicJoiningType {
    match CodePointMapData::<JoiningType>::new().get(c) {
        JoiningType::DualJoining => ArabicJoiningType::Dual,
        JoiningType::RightJoining => ArabicJoiningType::Right,
        JoiningType::LeftJoining => ArabicJoiningType::Left,
        JoiningType::JoinCausing => ArabicJoiningType::JoinCausing,
        JoiningType::Transparent => ArabicJoiningType::Transparent,
        _ => ArabicJoiningType::NonJoining,
    }
}

/// The joining group of a letter, when the table gives one.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the kashida rules of plan item 6.9 will read the joining groups"
    )
)]
pub(crate) fn joining_group(c: char) -> Option<JoiningGroup> {
    let cp = u32::from(c);
    JOINING_GROUPS
        .iter()
        .find(|(first, last, _)| (*first..=*last).contains(&cp))
        .map(|(_, _, group)| *group)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ArabicJoiningType::{
        Dual as D, JoinCausing as C, NonJoining as U, Right as R, Transparent as T,
    };

    #[test]
    fn joining_groups_have_no_overlap_and_joining_types_match_shaping() {
        for pair in JOINING_GROUPS.windows(2) {
            assert!(pair[0].1 < pair[1].0, "{:04X}", pair[1].0);
        }
        for range in [
            0x0600..=0x06FF,
            0x0750..=0x077F,
            0x0870..=0x089F,
            0x08A0..=0x08FF,
        ] {
            for cp in range {
                let c = char::from_u32(cp).unwrap();
                assert_eq!(
                    joining_type(c),
                    super::super::joining::arabic_joining_type(c),
                    "U+{cp:04X}"
                );
            }
        }
    }

    #[test]
    fn persian_urdu_and_kurdish_letters_have_their_joining_types() {
        for (c, joining) in [
            ('\u{067E}', D),
            ('\u{0686}', D),
            ('\u{0698}', R),
            ('\u{06AF}', D),
            ('\u{06A9}', D),
            ('\u{06CC}', D),
            ('\u{0679}', D),
            ('\u{0688}', R),
            ('\u{0691}', R),
            ('\u{06BA}', D),
            ('\u{06BE}', D),
            ('\u{06C1}', D),
            ('\u{06C2}', D),
            ('\u{06D2}', R),
            ('\u{06D3}', R),
            ('\u{06D5}', R),
            ('\u{06C6}', R),
            ('\u{0695}', R),
            ('\u{06B5}', D),
            ('\u{0870}', R),
        ] {
            assert!(is_letter(c), "U+{:04X} should be a letter", u32::from(c));
            assert_eq!(joining_type(c), joining, "U+{:04X}", u32::from(c));
        }
        assert_eq!(joining_group('\u{06A9}'), Some(G::Gaf));
        assert_eq!(joining_type('\u{0640}'), C);
        assert!(is_letter('\u{0640}'));
        assert_eq!(joining_type('\u{200D}'), C);
        assert_eq!(joining_type('\u{200C}'), U);
        assert_eq!(joining_type('\u{06DD}'), U);
        assert!(!is_letter('\u{0660}'));
        assert!(!is_mark('\u{06DD}'));
        assert!(!is_mark('\u{0300}'));
        for mark in ['\u{064E}', '\u{0651}', '\u{0670}', '\u{0897}', '\u{08F0}'] {
            assert!(is_mark(mark), "U+{:04X} should be a mark", u32::from(mark));
            assert_eq!(joining_type(mark), T, "U+{:04X}", u32::from(mark));
        }
    }
}
