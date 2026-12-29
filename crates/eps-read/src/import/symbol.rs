//! The built-in encodings of the two standard fonts that aren't Latin, Symbol (PLRM 3rd ed., Appendix
//! E) and ITC Zapf Dingbats (PDF Reference 1.7, Appendix D), and the characters their glyph names
//! stand for.

use std::collections::HashMap;
use std::sync::LazyLock;

use vectorcraft_text::{FontDb, FontFace, FontMatch};

use super::obj::{Dict, Key, Obj};
use super::text::{bare_name, document_font_kept, font_name, split_name};

/// Symbol's codes from 32 on, each a glyph name and its character, or `-` for a code without a glyph.
/// The characters are those of the Adobe Glyph List, but for Omega, the Greek letter as
/// [`super::text::named_char`] has it, and the pieces of tall brackets and the serif and sans marks:
/// the list gives them private characters, and here they are the ones Unicode has.
const SYMBOL: &str = "space= exclam=! universal=∀ numbersign=# existential=∃ percent=% ampersand=& suchthat=∋ parenleft=( parenright=) asteriskmath=∗ \
    plus=+ comma=, minus=− period=. slash=/ zero=0 one=1 two=2 three=3 four=4 five=5 six=6 seven=7 eight=8 nine=9 colon=: semicolon=; \
    less=< equal== greater=> question=? congruent=≅ Alpha=Α Beta=Β Chi=Χ Delta=∆ Epsilon=Ε Phi=Φ Gamma=Γ Eta=Η Iota=Ι theta1=ϑ Kappa=Κ \
    Lambda=Λ Mu=Μ Nu=Ν Omicron=Ο Pi=Π Theta=Θ Rho=Ρ Sigma=Σ Tau=Τ Upsilon=Υ sigma1=ς Omega=Ω Xi=Ξ Psi=Ψ Zeta=Ζ bracketleft=[ \
    therefore=∴ bracketright=] perpendicular=⊥ underscore=_ radicalex=‾ alpha=α beta=β chi=χ delta=δ epsilon=ε phi=φ gamma=γ eta=η \
    iota=ι phi1=ϕ kappa=κ lambda=λ mu=µ nu=ν omicron=ο pi=π theta=θ rho=ρ sigma=σ tau=τ upsilon=υ omega1=ϖ omega=ω xi=ξ psi=ψ zeta=ζ \
    braceleft={ bar=| braceright=} similar=∼ - - - - - - - - - - - - - - - - - - - - - - - - - - - - - - - - - Euro=€ Upsilon1=ϒ \
    minute=′ lessequal=≤ fraction=⁄ infinity=∞ florin=ƒ club=♣ diamond=♦ heart=♥ spade=♠ arrowboth=↔ arrowleft=← arrowup=↑ \
    arrowright=→ arrowdown=↓ degree=° plusminus=± second=″ greaterequal=≥ multiply=× proportional=∝ partialdiff=∂ bullet=• divide=÷ \
    notequal=≠ equivalence=≡ approxequal=≈ ellipsis=… arrowvertex=⏐ arrowhorizex=⎯ carriagereturn=↵ aleph=ℵ Ifraktur=ℑ Rfraktur=ℜ \
    weierstrass=℘ circlemultiply=⊗ circleplus=⊕ emptyset=∅ intersection=∩ union=∪ propersuperset=⊃ reflexsuperset=⊇ notsubset=⊄ \
    propersubset=⊂ reflexsubset=⊆ element=∈ notelement=∉ angle=∠ gradient=∇ registerserif=® copyrightserif=© trademarkserif=™ \
    product=∏ radical=√ dotmath=⋅ logicalnot=¬ logicaland=∧ logicalor=∨ arrowdblboth=⇔ arrowdblleft=⇐ arrowdblup=⇑ arrowdblright=⇒ \
    arrowdbldown=⇓ lozenge=◊ angleleft=〈 registersans=® copyrightsans=© trademarksans=™ summation=∑ parenlefttp=⎛ parenleftex=⎜ \
    parenleftbt=⎝ bracketlefttp=⎡ bracketleftex=⎢ bracketleftbt=⎣ bracelefttp=⎧ braceleftmid=⎨ braceleftbt=⎩ braceex=⎪ - angleright=〉 \
    integral=∫ integraltp=⌠ integralex=⎮ integralbt=⌡ parenrighttp=⎞ parenrightex=⎟ parenrightbt=⎠ bracketrighttp=⎤ bracketrightex=⎥ \
    bracketrightbt=⎦ bracerighttp=⎫ bracerightmid=⎬ bracerightbt=⎭";

/// ITC Zapf Dingbats' codes from 32 on, as in [`SYMBOL`].
const ZAPF_DINGBATS: &str = "space= a1=✁ a2=✂ a202=✃ a3=✄ a4=☎ a5=✆ a119=✇ a118=✈ a117=✉ a11=☛ a12=☞ a13=✌ a14=✍ a15=✎ a16=✏ a105=✐ a17=✑ a18=✒ a19=✓ a20=✔ \
    a21=✕ a22=✖ a23=✗ a24=✘ a25=✙ a26=✚ a27=✛ a28=✜ a6=✝ a7=✞ a8=✟ a9=✠ a10=✡ a29=✢ a30=✣ a31=✤ a32=✥ a33=✦ a34=✧ a35=★ a36=✩ a37=✪ \
    a38=✫ a39=✬ a40=✭ a41=✮ a42=✯ a43=✰ a44=✱ a45=✲ a46=✳ a47=✴ a48=✵ a49=✶ a50=✷ a51=✸ a52=✹ a53=✺ a54=✻ a55=✼ a56=✽ a57=✾ a58=✿ \
    a59=❀ a60=❁ a61=❂ a62=❃ a63=❄ a64=❅ a65=❆ a66=❇ a67=❈ a68=❉ a69=❊ a70=❋ a71=● a72=❍ a73=■ a74=❏ a203=❐ a75=❑ a204=❒ a76=▲ a77=▼ \
    a78=◆ a79=❖ a81=◗ a82=❘ a83=❙ a84=❚ a97=❛ a98=❜ a99=❝ a100=❞ - a89=❨ a90=❩ a93=❪ a94=❫ a91=❬ a92=❭ a205=❮ a85=❯ a206=❰ a86=❱ a87=❲ \
    a88=❳ a95=❴ a96=❵ - - - - - - - - - - - - - - - - - - - a101=❡ a102=❢ a103=❣ a104=❤ a106=❥ a107=❦ a108=❧ a112=♣ a111=♦ a110=♥ \
    a109=♠ a120=① a121=② a122=③ a123=④ a124=⑤ a125=⑥ a126=⑦ a127=⑧ a128=⑨ a129=⑩ a130=❶ a131=❷ a132=❸ a133=❹ a134=❺ a135=❻ a136=❼ \
    a137=❽ a138=❾ a139=❿ a140=➀ a141=➁ a142=➂ a143=➃ a144=➄ a145=➅ a146=➆ a147=➇ a148=➈ a149=➉ a150=➊ a151=➋ a152=➌ a153=➍ a154=➎ \
    a155=➏ a156=➐ a157=➑ a158=➒ a159=➓ a160=➔ a161=→ a163=↔ a164=↕ a196=➘ a165=➙ a192=➚ a166=➛ a167=➜ a168=➝ a169=➞ a170=➟ a171=➠ \
    a172=➡ a173=➢ a162=➣ a174=➤ a175=➥ a176=➦ a177=➧ a178=➨ a179=➩ a193=➪ a180=➫ a199=➬ a181=➭ a200=➮ a182=➯ - a201=➱ a183=➲ a184=➳ \
    a197=➴ a185=➵ a194=➶ a198=➷ a186=➸ a195=➹ a187=➺ a188=➻ a189=➼ a190=➽ a191=➾";

/// The glyph name and character of each code of `table` from 32 on, `None` for a code without a glyph.
fn codes(table: &'static str) -> impl Iterator<Item = Option<(&'static str, char)>> {
    table.split(' ').map(|entry| {
        let (name, c) = entry.split_once('=')?;
        Some((name, c.chars().next().unwrap_or(' ')))
    })
}

/// The table of the font of PostScript name `font`, when it is Symbol or ITC Zapf Dingbats.
pub(super) fn table(font: &str) -> Option<&'static str> {
    // `SymbolMT,Italic`: a style after a comma, as TrueType fonts are named in PostScript.
    let name = bare_name(font).split(',').next()?;
    if name.to_ascii_lowercase().contains("zapfdingbats") {
        return Some(ZAPF_DINGBATS);
    }
    split_name(name).0.eq_ignore_ascii_case("Symbol").then_some(SYMBOL)
}

/// The key a font with an encoding from here keeps its PostScript name under, for [`left_out`]. A
/// program's copy of the font has it too, whatever name and encoding the program gives the copy.
pub(super) const BUILT_IN: &str = ".BuiltInEncoding";

/// The codes that the built-in encoding of font `font` has no glyph for: they show nothing, also in a
/// copy whose encoding doesn't name them. The other codes without a name in a copy's encoding read as
/// in other fonts, since the standard encodings a program makes its own from are nameless here.
pub(super) fn left_out(font: &Dict) -> Option<&'static [bool; 256]> {
    fn gaps(table: &'static str) -> [bool; 256] {
        let mut out = [true; 256];
        for (gap, code) in out.iter_mut().skip(32).zip(codes(table)) {
            *gap = code.is_none();
        }
        out
    }
    static GAPS: [LazyLock<[bool; 256]>; 2] = [LazyLock::new(|| gaps(SYMBOL)), LazyLock::new(|| gaps(ZAPF_DINGBATS))];
    let [symbol, dingbats] = &GAPS;
    let table = table(&font_name(font.get(&Key::name(BUILT_IN))?)?)?;
    Some(&**if table == SYMBOL { symbol } else { dingbats })
}

/// Has the font of PostScript name `font` an encoding here?
pub(super) fn has_encoding(font: &str) -> bool {
    table(font).is_some()
}

/// The built-in `Encoding` of the font of PostScript name `font`, when it is Symbol or ITC Zapf
/// Dingbats.
///
/// Old dingbats fonts have their ornaments at the codes of Latin letters and don't know their
/// characters. Type stays in the codes when one of those is installed as this font.
pub(super) fn encoding(font: &str) -> Option<Obj> {
    let table = table(font)?;
    if table == ZAPF_DINGBATS {
        let (family, style, ..) = document_font_kept(font, None, None);
        let found = FontDb::global().resolve(&family, &style);
        let by_code = |face: &FontFace| !face.covers('❁') && ('!'..='~').any(|c| face.covers(c));
        if found.is_some_and(|(face, found)| found != FontMatch::Missing && by_code(&face)) {
            return None;
        }
    }
    let mut names = vec![Obj::name(".notdef"); 256];
    for (slot, code) in names.iter_mut().skip(32).zip(codes(table)) {
        if let Some((name, _)) = code {
            *slot = Obj::name(name);
        }
    }
    Some(Obj::array(names))
}

/// The character that glyph name `name` of [`SYMBOL`] or [`ZAPF_DINGBATS`] stands for.
pub(super) fn char_named(name: &str) -> Option<char> {
    static CHARS: LazyLock<HashMap<&str, char>> = LazyLock::new(|| codes(SYMBOL).chain(codes(ZAPF_DINGBATS)).flatten().collect());
    CHARS.get(name).copied()
}

/// The glyph names of both fonts.
pub(super) fn names() -> impl Iterator<Item = &'static str> {
    codes(SYMBOL).chain(codes(ZAPF_DINGBATS)).flatten().map(|(n, _)| n)
}

/// Does `table` have glyph `name`?
pub(super) fn has_glyph(table: &'static str, name: &str) -> bool {
    codes(table).flatten().any(|(n, _)| n == name)
}
