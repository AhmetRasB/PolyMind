//! Which key labels are the same name, for every program that saves or looks up a key.

use pm_types::KeyInfo;

/// How the precomposed Latin letters (Turkish and Vietnamese ones included) are put together: a combining mark, its
/// class (marks of a lower class come first), and pairs of a letter with that mark and the letter without it. From the
/// canonical decompositions of Unicode, U+00C0-U+024F and U+1E00-U+1EFF.
#[rustfmt::skip]
const COMPOSED: &[(char, u8, &str)] = &[
    ('\u{300}', 230, "ÀAÈEÌIÒOÙUàaèeìiòoùuǛÜǜüǸNǹnḔĒḕēṐŌṑōẀWẁwẦÂầâẰĂằăỀÊềêỒÔồôỜƠờơỪƯừưỲYỳy"),
    ('\u{301}', 230, "ÁAÉEÍIÓOÚUÝYáaéeíióoúuýyĆCćcĹLĺlŃNńnŔRŕrŚSśsŹZźzǗÜǘüǴGǵgǺÅǻåǼÆǽæǾØǿøḈÇḉçḖĒḗēḮÏḯïḰKḱkḾMḿmṌÕṍõṒŌṓōṔPṕpṸŨṹũẂWẃwẤÂấâẮĂắăẾÊếêỐÔốôỚƠớơỨƯứư"),
    ('\u{302}', 230, "ÂAÊEÎIÔOÛUâaêeîiôoûuĈCĉcĜGĝgĤHĥhĴJĵjŜSŝsŴWŵwŶYŷyẐZẑzẬẠậạỆẸệẹỘỌộọ"),
    ('\u{303}', 230, "ÃAÑNÕOãañnõoĨIĩiŨUũuṼVṽvẪÂẫâẴĂẵăẼEẽeỄÊễêỖÔỗôỠƠỡơỮƯữưỸYỹy"),
    ('\u{304}', 230, "ĀAāaĒEēeĪIīiŌOōoŪUūuǕÜǖüǞÄǟäǠȦǡȧǢÆǣæǬǪǭǫȪÖȫöȬÕȭõȰȮȱȯȲYȳyḠGḡgḸḶḹḷṜṚṝṛ"),
    ('\u{306}', 230, "ĂAăaĔEĕeĞGğgĬIĭiŎOŏoŬUŭuḜȨḝȩẶẠặạ"),
    ('\u{307}', 230, "ĊCċcĖEėeĠGġgİIŻZżzȦAȧaȮOȯoḂBḃbḊDḋdḞFḟfḢHḣhṀMṁmṄNṅnṖPṗpṘRṙrṠSṡsṤŚṥśṦŠṧšṨṢṩṣṪTṫtẆWẇwẊXẋxẎYẏyẛſ"),
    ('\u{308}', 230, "ÄAËEÏIÖOÜUäaëeïiöoüuÿyŸYḦHḧhṎÕṏõṺŪṻūẄWẅwẌXẍxẗt"),
    ('\u{309}', 230, "ẢAảaẨÂẩâẲĂẳăẺEẻeỂÊểêỈIỉiỎOỏoỔÔổôỞƠởơỦUủuỬƯửưỶYỷy"),
    ('\u{30A}', 230, "ÅAåaŮUůuẘwẙy"),
    ('\u{30B}', 230, "ŐOőoŰUűu"),
    ('\u{30C}', 230, "ČCčcĎDďdĚEěeĽLľlŇNňnŘRřrŠSšsŤTťtŽZžzǍAǎaǏIǐiǑOǒoǓUǔuǙÜǚüǦGǧgǨKǩkǮƷǯʒǰjȞHȟh"),
    ('\u{30F}', 230, "ȀAȁaȄEȅeȈIȉiȌOȍoȐRȑrȔUȕu"),
    ('\u{311}', 230, "ȂAȃaȆEȇeȊIȋiȎOȏoȒRȓrȖUȗu"),
    ('\u{31B}', 216, "ƠOơoƯUưu"),
    ('\u{323}', 220, "ḄBḅbḌDḍdḤHḥhḲKḳkḶLḷlṂMṃmṆNṇnṚRṛrṢSṣsṬTṭtṾVṿvẈWẉwẒZẓzẠAạaẸEẹeỊIịiỌOọoỢƠợơỤUụuỰƯựưỴYỵy"),
    ('\u{324}', 220, "ṲUṳu"),
    ('\u{325}', 220, "ḀAḁa"),
    ('\u{326}', 220, "ȘSșsȚTțt"),
    ('\u{327}', 202, "ÇCçcĢGģgĶKķkĻLļlŅNņnŖRŗrŞSşsŢTţtȨEȩeḐDḑdḨHḩh"),
    ('\u{328}', 202, "ĄAąaĘEęeĮIįiŲUųuǪOǫo"),
    ('\u{32D}', 220, "ḒDḓdḘEḙeḼLḽlṊNṋnṰTṱtṶUṷu"),
    ('\u{32E}', 220, "ḪHḫh"),
    ('\u{330}', 220, "ḚEḛeḬIḭiṴUṵu"),
    ('\u{331}', 220, "ḆBḇbḎDḏdḴKḵkḺLḻlṈNṉnṞRṟrṮTṯtẔZẕzẖh"),
];

/// Takes a precomposed letter apart: the plain letter, then its marks.
fn take_apart(c: char, out: &mut Vec<char>) {
    let found = COMPOSED.iter().find_map(|(mark, _, pairs)| {
        let mut pairs = pairs.chars();
        while let (Some(whole), Some(base)) = (pairs.next(), pairs.next()) {
            if whole == c {
                return Some((base, *mark));
            }
        }
        None
    });
    match found {
        Some((base, mark)) => {
            take_apart(base, out);
            out.push(mark);
        }
        None => out.push(c),
    }
}

/// The form two key labels are compared in: "ş" typed as one character or as "s" and a cedilla is the same letter. Only
/// for comparing, never saved. Covers the letters of [`COMPOSED`]; other scripts compare as they were typed. Spaces of
/// any kind and number are one space.
fn label_form(label: &str) -> Vec<char> {
    let class = |c: &char| COMPOSED.iter().find(|(mark, ..)| mark == c).map(|(_, class, _)| *class);
    let mut out = Vec::new();
    label.split_whitespace().collect::<Vec<_>>().join(" ").chars().for_each(|c| take_apart(c, &mut out));
    for marks in out.chunk_by_mut(|a, b| class(a).is_some() && class(b).is_some()) {
        marks.sort_by_key(|c| class(c));
    }
    // "i" with a dot above looks like "i": many programs write a lower-cased "İ" that way
    let mut i = 1;
    while i < out.len() {
        if out[i] == '\u{307}' && matches!(out[i - 1], 'i' | 'j') && out.get(i + 1).is_none_or(|c| class(c).is_none()) {
            out.remove(i);
        } else {
            i += 1;
        }
    }
    out
}

/// The label of the saved key that `label` names: the same text, or else one that looks the same (see [`label_form`]).
pub fn saved_label<'a>(keys: &'a [KeyInfo], label: &str) -> Option<&'a str> {
    let labels = || keys.iter().map(|k| k.label.as_str());
    labels().find(|l| *l == label).or_else(|| {
        let form = label_form(label);
        labels().find(|l| label_form(l) == form)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_that_look_the_same_have_one_form() {
        for (a, b) in [
            ("kişisel", "kis\u{327}isel"),
            ("ÇĞİÖŞÜ", "C\u{327}G\u{306}I\u{307}O\u{308}S\u{327}U\u{308}"),
            ("çğöşü", "c\u{327}g\u{306}o\u{308}s\u{327}u\u{308}"),
            ("iş", "i\u{307}s\u{327}"),
            // more than one mark, half composed, and in another order
            ("ế", "e\u{302}\u{301}"),
            ("ế", "ê\u{301}"),
            ("ệ", "ẹ\u{302}"),
            ("ệ", "e\u{302}\u{323}"),
            ("a\u{327}\u{301}", "á\u{327}"),
            // spaces of another kind or number
            ("work key", "work\u{A0}key"),
            ("work key", "work  key"),
            ("work key", "work\u{2009}key"),
            ("work key", "work\u{3000} key"),
        ] {
            assert_eq!(label_form(a), label_form(b), "{a:?} {b:?}");
        }
        for (a, b) in [("kişisel", "kisisel"), ("iş", "İŞ"), ("ı", "i"), ("ş", "ș"), ("i\u{307}\u{301}", "í"), ("e\u{302}\u{301}", "e\u{301}\u{302}"), ("work", "Work"), ("work key", "workkey")] {
            assert_ne!(label_form(a), label_form(b), "{a:?} {b:?}");
        }
        for (_, _, pairs) in COMPOSED {
            assert_eq!(pairs.chars().count() % 2, 0, "{pairs}");
        }
    }
}
